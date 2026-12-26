//! A dynamic assignment captures the receiver and (for updates) the old
//! value before any RHS effects. Dispatch only the final store by layout.
use super::{E, Expr, Kind, Lower, Op, Slot, unsigned_literal};
use crate::lexer::{Pos, Result};
use crate::syntax::IndexUpdate;

/// The target of a dynamic store. Its receiver is already evaluated.
pub(super) enum Place<'a> {
    Index,
    Push,
    Field(&'a str),
}

impl Lower<'_> {
    // The boxed value of a dynamic store. Literals become u64 when the
    // target declares one, which only the receiver's tag can tell. Like the
    // VM, test the target before evaluating the value.
    pub(super) fn dynamic_store(
        &mut self,
        rhs: &Expr,
        base: Slot,
        place: Place<'_>,
        pos: Pos,
    ) -> Result<Slot> {
        let layouts = if self.u64s()
            && crate::unsigned::adapts(rhs)
            && !matches!(rhs.kind, E::Array(_) | E::Spread(..))
        {
            self.u64_targets(&place, pos)?
        } else {
            Vec::new()
        };
        if layouts.is_empty() {
            let value = self.expr(rhs)?;
            return self.box_value(value, pos);
        }
        let wide = self.imm(pos, Kind::Bool, 0)?;
        for layout in layouts {
            let test = self.is_kind(base, layout, pos)?;
            let next = self.emit(pos, Op::Unless(test, 0));
            if layout.fixed_len().is_some() {
                let array = self.unbox(base, layout, pos)?;
                self.emit(pos, Op::Constrained(wide, array));
            } else {
                self.emit(pos, Op::Imm(wide, 1));
            }
            self.bind(next);
        }
        let dst = self.slot(Kind::Variant, pos)?;
        let other = self.emit(pos, Op::Unless(wide, 0));
        let mark = self.pending;
        let value = self.adapted(rhs, pos)?;
        self.emit(pos, Op::Copy(dst, value));
        self.leave(pos, mark, true);
        let end = self.emit(pos, Op::Jump(0));
        self.bind(other);
        let value = self.expr(rhs)?;
        let value = self.box_value(value, pos)?;
        self.emit(pos, Op::Copy(dst, value));
        self.leave(pos, mark, true);
        self.bind(end);
        Ok(dst)
    }

    // Receiver layouts whose element or field is declared u64.
    fn u64_targets(&self, place: &Place<'_>, pos: Pos) -> Result<Vec<Kind>> {
        let mut layouts = self.dynamic_layouts(pos)?;
        layouts.retain(|&layout| match place {
            Place::Index => layout.element() == Some(Kind::ULong),
            Place::Push => layout.dynamic() && layout.element() == Some(Kind::ULong),
            Place::Field(name) => {
                matches!((layout, self.module), (Kind::Record(id), Some((prepared, _)))
                if prepared.record_fields(id).and_then(|def| def.slot(name)).is_some_and(|i| {
                    !prepared.inferred_field(id, i)
                        && self.field(Slot(0, layout), name, pos).is_ok_and(|f| f.1 == Kind::ULong)
                }))
            }
        });
        Ok(layouts)
    }

    // Lower a value for which `unsigned::adapts` holds with its literals as
    // u64. Errors stay at runtime: the program may never take this path.
    fn adapted(&mut self, e: &Expr, at: Pos) -> Result<Slot> {
        if let Some(n) = unsigned_literal(e) {
            let value = self.ulong(e.pos, n)?;
            return self.box_value(value, at);
        }
        let value = match &e.kind {
            E::Choose(test, yes, no) => {
                let dst = self.slot(Kind::Variant, e.pos)?;
                let other = self.condition(test)?;
                let mark = self.pending;
                let value = self.adapted(yes, at)?;
                self.emit(e.pos, Op::Copy(dst, value));
                self.leave(e.pos, mark, true);
                let end = self.emit(e.pos, Op::Jump(0));
                self.bind(other);
                let value = self.adapted(no, at)?;
                self.emit(e.pos, Op::Copy(dst, value));
                self.leave(e.pos, mark, true);
                self.bind(end);
                dst
            }
            E::Binary(op, ..) | E::Arithmetic(op, _) if crate::unsigned::adapts(e) => {
                let (a, b) = e.kind.operands();
                let left = self.adapted(a, at)?;
                let right = self.adapted(b, at)?;
                if matches!(*op, "==" | "!=") {
                    self.equality(e.pos, op, left, right)?
                } else {
                    self.dynamic_binary(e.pos, op, left, right, None)?
                }
            }
            _ => self.expr(e)?,
        };
        self.box_value(value, at)
    }

    // The address and old value are already captured. Even the store and
    // its cleanup must be skipped when the condition fails.
    pub(super) fn conditional_store(
        &mut self,
        old: Slot,
        op: &'static str,
        pos: Pos,
        write: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let test = if op == "??" {
            if old.1 != Kind::Variant {
                return Ok(());
            }
            let null = self.imm(pos, Kind::Variant, 0)?;
            self.equality(pos, "==", old, null)?
        } else {
            let flag = self.require_bool(old, pos)?;
            if !matches!(old.1, Kind::Variant | Kind::Bool) {
                return Ok(());
            }
            if op == "&&" {
                flag
            } else {
                let zero = self.imm(pos, Kind::Bool, 0)?;
                self.equality(pos, "==", flag, zero)?
            }
        };
        let end = self.emit(pos, Op::Unless(test, 0));
        let mark = self.pending;
        write(self)?;
        self.leave(pos, mark, true);
        self.bind(end);
        Ok(())
    }

    pub(super) fn constrain_array(&mut self, array: Slot, pos: Pos) {
        if self.module.is_some() && array.1.fixed_numeric_array() {
            self.emit(pos, Op::ConstrainArray(array));
        }
    }

    pub(super) fn set_dynamic_index(
        &mut self,
        base: Slot,
        index: Slot,
        rhs: &Expr,
        update: Option<&IndexUpdate>,
        pos: Pos,
    ) -> Result<()> {
        let value = if let Some(u) = update {
            self.reject_layout(
                base,
                Kind::Text,
                u.index_pos,
                "cannot assign to string index",
            )?;
            let old = self.dynamic_index(base, index, u.index_pos)?;
            if matches!(u.op, "??" | "&&" | "||") {
                return self.conditional_store(old, u.op, u.op_pos, |s| {
                    s.set_dynamic_index(base, index, rhs, None, pos)
                });
            }
            let right = self.expr(rhs)?;
            self.dynamic_binary(u.op_pos, u.op, old, right, unsigned_literal(rhs))?
        } else {
            let right = self.dynamic_store(rhs, base, Place::Index, pos)?;
            self.reject_layout(base, Kind::Text, pos, "cannot assign to string index")?;
            right
        };
        let arrays = self.dynamic_layouts(pos)?.into_iter().filter(|k| {
            k.array() || (*k == Kind::Object && matches!(index.1, Kind::Variant | Kind::Text))
        });
        self.dynamic_branches(base, arrays, pos, "cannot index non-array", |s, array| {
            if array.1 == Kind::Object {
                let key = s.json_key(index, pos)?;
                s.emit(pos, Op::JsonSet(array, key, value));
                return Ok(());
            }
            let index = s.checked_subscript(index, false, pos)?;
            let element = array.1.element().unwrap();
            // The RHS may have resized the array. Match Value::set_index
            // by checking bounds again before any element conversion.
            s.emit(pos, Op::CheckStore(array, index, value));
            // Row constraints depend on the live outer descriptor. The
            // store propagates them only after its cycle check succeeds.
            let stored = if element.fixed_numeric_array() {
                s.unbox(value, element, pos)?
            } else {
                s.convert(value, element, pos)?
            };
            s.emit(pos, Op::Store(array, index, stored));
            Ok(())
        })
    }

    pub(super) fn set_dynamic_field(
        &mut self,
        base: Slot,
        name: &str,
        pos: Pos,
        rhs: &Expr,
        update: Option<(&'static str, Pos)>,
    ) -> Result<()> {
        let layouts = self.dynamic_receivers(name, pos)?;
        // Plain assignment checks the target after the RHS. A compound
        // update must reject a read-only target before evaluating the RHS.
        let check_target = |lower: &mut Self| -> Result<()> {
            if name != "length" {
                return Ok(());
            }
            for &ty in &layouts {
                if ty.array() || ty == Kind::Text {
                    lower.reject_layout(
                        base,
                        ty,
                        pos,
                        "cannot assign to read-only property 'length'",
                    )?;
                }
            }
            Ok(())
        };
        let value = if let Some((op, at)) = update {
            check_target(self)?;
            let old = self.dynamic_property(base, name, pos)?;
            if matches!(op, "??" | "&&" | "||") {
                return self.conditional_store(old, op, at, |s| {
                    s.set_dynamic_field(base, name, pos, rhs, None)
                });
            }
            let right = self.expr(rhs)?;
            self.dynamic_binary(at, op, old, right, unsigned_literal(rhs))?
        } else {
            let right = self.dynamic_store(rhs, base, Place::Field(name), pos)?;
            check_target(self)?;
            right
        };
        let objects = layouts
            .into_iter()
            .filter(|k| matches!(k, Kind::Object | Kind::Record(_)));
        self.dynamic_branches(
            base,
            objects,
            pos,
            format!("property '{name}' not found"),
            |s, target| {
                if target.1 == Kind::Object {
                    s.emit(pos, Op::Set(target, name.into(), value));
                } else {
                    let (offset, ty) = s.field(target, name, pos)?;
                    let stored = s.convert(value, ty, pos)?;
                    s.emit(pos, Op::SetField(target, offset, stored));
                }
                Ok(())
            },
        )
    }

    pub(super) fn resize_dynamic(
        &mut self,
        base: Slot,
        arg: Option<Slot>,
        pos: Pos,
    ) -> Result<Slot> {
        let (name, ty) = if arg.is_some() {
            ("push", Kind::Int)
        } else {
            ("pop", Kind::Variant)
        };
        let dst = self.imm(pos, ty, 0)?;
        let arrays = self.dynamic_layouts(pos)?.into_iter().filter(|k| k.array());
        self.dynamic_branches(
            base,
            arrays,
            pos,
            format!("method '{name}' requires an array"),
            |s, array| {
                let element = array.1.element().unwrap();
                if element == Kind::Variant && array.1.dynamic() {
                    // Parsed, unannotated arrays have no element constraint in the VM.
                    let never = s.imm(pos, Kind::Bool, 0)?;
                    s.emit(
                        pos,
                        Op::Require(
                            never,
                            format!("method '{name}' requires a dynamic array (T[])").into(),
                        ),
                    );
                } else if !array.1.dynamic() {
                    let never = s.imm(pos, Kind::Bool, 0)?;
                    s.emit(
                        pos,
                        Op::Require(
                            never,
                            format!("cannot call '{name}' on a fixed-length array").into(),
                        ),
                    );
                } else if let Some(value) = arg {
                    let stored = s.convert(value, element, pos)?;
                    s.emit(pos, Op::Push(dst, array, stored));
                } else {
                    let v = s.slot(element, pos)?;
                    s.emit(pos, Op::Pop(v, array));
                    let value = s.box_value(v, pos)?;
                    s.emit(pos, Op::Copy(dst, value));
                }
                Ok(())
            },
        )?;
        Ok(dst)
    }
}
