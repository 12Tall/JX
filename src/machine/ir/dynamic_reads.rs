//! A property box captures a value, not a promise that subsequent reads
//! of this property name will always have the same layout.
use super::{Kind, Lower, Op, Slot, kind};
use crate::lexer::{Pos, Result};
use std::collections::HashSet;

impl Lower<'_> {
    // Keep the tag on an indexed result. A second subscript or a resource
    // operation will check it before accessing the selected payload.
    pub(super) fn lease_projection(
        &mut self,
        base: Slot,
        index: Option<Slot>,
        pos: Pos,
    ) -> Result<Slot> {
        let mut layouts = Vec::new();
        let mut seen = HashSet::new();
        let (prepared, _) = self
            .module
            .ok_or_else(|| pos.error("JIT cannot read a lease array"))?;
        for ty in prepared.dynamic_layouts() {
            let mut layout = kind(ty, pos)?;
            if layout.fixed_leaf() != Kind::Lease {
                continue;
            }
            while let Some(inner) = layout.element() {
                if !seen.insert(layout) {
                    break;
                }
                layouts.push(layout);
                layout = inner;
            }
        }
        let dst = self.slot(
            if index.is_some() {
                Kind::LeaseChoice
            } else {
                Kind::Int
            },
            pos,
        )?;
        let error = if index.is_some() {
            "cannot index non-array"
        } else {
            "property 'length' not found"
        };
        self.dynamic_branches(base, layouts, pos, error, |lower, array| {
            let mark = lower.pending;
            lower.scope_drop(array, pos, true);
            if let Some(index) = index {
                let item = lower.slot(array.1.element().unwrap(), pos)?;
                lower.emit(pos, Op::Index(item, array, index));
                lower.scope_drop(item, pos, true);
                lower.emit(pos, Op::BoxValue(dst, item));
            } else {
                let len = lower.length(array, pos)?;
                lower.emit(pos, Op::Copy(dst, len));
            }
            lower.leave(pos, mark, true);
            Ok(())
        })?;
        Ok(dst)
    }

    // Include layouts reachable through another read, e.g. rows[0][i] or
    // a record's array field. The queue fixes emission order. The set only
    // prevents duplicate work, including through recursive record types.
    pub(super) fn dynamic_layouts(&self, pos: Pos) -> Result<Vec<Kind>> {
        let (prepared, _) = self
            .module
            .ok_or_else(|| pos.error("JIT cannot read a dynamic property"))?;
        let mut layouts = vec![Kind::Object, Kind::Text];
        let mut seen = HashSet::from([Kind::Object, Kind::Text]);
        let mut add = |layouts: &mut Vec<Kind>, k: Kind| {
            if (k.array() || matches!(k, Kind::Record(_)))
                && k.reusable()
                && !self.scoped(k)
                && seen.insert(k)
            {
                layouts.push(k);
            }
        };
        for ty in prepared.dynamic_layouts() {
            add(&mut layouts, kind(ty, pos)?);
        }
        let mut next = 0;
        while next < layouts.len() {
            let current = layouts[next];
            next += 1;
            if let Some(element) = current.element() {
                add(&mut layouts, element);
            } else if let Kind::Record(id) = current
                && let Some(def) = prepared.record_fields(id)
            {
                for ty in def.field_types() {
                    if let Ok(field) = kind(ty, pos) {
                        add(&mut layouts, field);
                    }
                }
            }
        }
        Ok(layouts)
    }

    pub(super) fn dynamic_receivers(&self, name: &str, pos: Pos) -> Result<Vec<Kind>> {
        let mut layouts = self.dynamic_layouts(pos)?;
        layouts.retain(|&layout| match layout {
            Kind::Object => true,
            Kind::Record(id) => self
                .module
                .and_then(|(p, _)| p.record_fields(id))
                .is_some_and(|def| def.slot(name).is_some()),
            _ => name == "length",
        });
        Ok(layouts)
    }

    // Only dispatch the read itself. Both the receiver and any index are
    // already evaluated, so side effects occur once and in source order.
    fn dynamic_read(
        &mut self,
        base: Slot,
        layouts: Vec<Kind>,
        pos: Pos,
        error: &str,
        read: impl Fn(&mut Self, Slot) -> Result<Slot>,
    ) -> Result<Slot> {
        let dst = self.slot(Kind::Variant, pos)?;
        self.dynamic_branches(base, layouts, pos, error.to_owned(), |lower, receiver| {
            let value = read(lower, receiver)?;
            let boxed = lower.box_value(value, pos)?;
            lower.emit(pos, Op::Copy(dst, boxed));
            Ok(())
        })?;
        Ok(dst)
    }

    // Validate only after the receiver is known. The same value can be a
    // valid number yet outside every possible array or string in the ELF.
    pub(super) fn checked_subscript(&mut self, index: Slot, text: bool, pos: Pos) -> Result<Slot> {
        let message = if text {
            "string index must be an integer"
        } else {
            "array index must be an integer"
        };
        match index.1 {
            Kind::Int => Ok(index),
            Kind::Variant => {
                let dst = self.slot(Kind::Int, pos)?;
                self.dynamic_branches(
                    index,
                    [Kind::Int, Kind::Float],
                    pos,
                    message,
                    |lower, value| {
                        let n = lower.checked_subscript(value, text, pos)?;
                        lower.emit(pos, Op::Copy(dst, n));
                        Ok(())
                    },
                )?;
                Ok(dst)
            }
            Kind::Float => {
                let one = self.imm(pos, Kind::Int, 1)?;
                let zero = self.imm(pos, Kind::Int, 0)?;
                let fraction = self.float_binary(pos, "%", index, one)?;
                let integral = self.float_binary(pos, "==", fraction, zero)?;
                self.emit(pos, Op::Require(integral, message.into()));
                let max = self.imm(pos, Kind::Int, i32::MAX)?;
                for (op, bound) in [(">=", zero), ("<=", max)] {
                    let ok = self.float_binary(pos, op, index, bound)?;
                    self.emit(pos, Op::Require(ok, "index out of bounds".into()));
                }
                self.convert(index, Kind::Int, pos)
            }
            _ => {
                let never = self.imm(pos, Kind::Bool, 0)?;
                self.emit(pos, Op::Require(never, message.into()));
                self.imm(pos, Kind::Int, 0)
            }
        }
    }

    pub(super) fn json_key(&mut self, key: Slot, pos: Pos) -> Result<Slot> {
        if key.1 == Kind::Text {
            return Ok(key);
        }
        let ok = self.is_kind(key, Kind::Text, pos)?;
        self.emit(pos, Op::Require(ok, "cannot index non-array".into()));
        self.unbox(key, Kind::Text, pos)
    }
    pub(super) fn dynamic_index(&mut self, base: Slot, index: Slot, pos: Pos) -> Result<Slot> {
        let mut layouts = self.dynamic_layouts(pos)?;
        layouts.retain(|k| {
            k.array()
                || *k == Kind::Text
                || (*k == Kind::Object && matches!(index.1, Kind::Variant | Kind::Text))
        });
        self.dynamic_read(
            base,
            layouts,
            pos,
            "cannot index non-array",
            |lower, receiver| {
                if receiver.1 == Kind::Object {
                    let key = lower.json_key(index, pos)?;
                    let dst = lower.slot(Kind::Variant, pos)?;
                    lower.emit(pos, Op::JsonGet(dst, receiver, key));
                    return Ok(dst);
                }
                let index = lower.checked_subscript(index, receiver.1 == Kind::Text, pos)?;
                if let Some(element) = receiver.1.element() {
                    let dst = lower.slot(element, pos)?;
                    lower.emit(pos, Op::Index(dst, receiver, index));
                    Ok(dst)
                } else {
                    let dst = lower.slot(Kind::Text, pos)?;
                    lower.emit(pos, Op::Slice(dst, receiver, index, None));
                    Ok(dst)
                }
            },
        )
    }

    pub(super) fn dynamic_property(&mut self, base: Slot, name: &str, pos: Pos) -> Result<Slot> {
        self.dynamic_read(
            base,
            self.dynamic_receivers(name, pos)?,
            pos,
            &format!("property '{name}' not found"),
            |lower, receiver| lower.property(receiver, name, pos),
        )
    }
}
