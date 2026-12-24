//! Object properties hold immutable boxes. Capture the box before evaluating
//! the RHS of an update; the RHS may replace the property through an alias.
use super::{Kind, Lower, Op, Slot, binary_kind, float_kind};
use crate::lexer::{Pos, Result};
use crate::syntax::{Expr, FieldInit};

impl Lower<'_> {
    pub(super) fn json_has(&mut self, object: &Expr, key: &Expr, pos: Pos) -> Result<Slot> {
        let base = self.expr(object)?;
        let key = self.expr(key)?;
        self.has_key(base, key, pos)
    }

    pub(super) fn has_key(&mut self, base: Slot, key: Slot, pos: Pos) -> Result<Slot> {
        const ERROR: &str = "JSON.has expects an object and a string key";
        let key = match key.1 {
            Kind::Text => key,
            Kind::Variant => {
                let valid = self.is_kind(key, Kind::Text, pos)?;
                self.emit(pos, Op::Require(valid, ERROR.into()));
                self.unbox(key, Kind::Text, pos)?
            }
            _ => return Err(pos.error(ERROR)),
        };
        let dst = self.slot(Kind::Bool, pos)?;
        let check = |s: &mut Self, receiver: Slot| -> Result<()> {
            match receiver.1 {
                Kind::Object => {
                    s.emit(pos, Op::Has(dst, receiver, key));
                }
                Kind::Record(id) => {
                    // Nominal fields are fixed. Never expose private storage.
                    let def = s
                        .module
                        .and_then(|(p, _)| p.record_fields(id))
                        .ok_or_else(|| pos.error(ERROR))?;
                    let mut done = Vec::new();
                    s.emit(pos, Op::Imm(dst, 0));
                    if crate::value::closure_interface(&def.name).is_none() {
                        for name in def.field_names() {
                            if crate::value::private_field(name) {
                                continue;
                            }
                            let literal = s.slot(Kind::Text, pos)?;
                            s.emit(pos, Op::Text(literal, name.as_str().into()));
                            s.emit(pos, Op::Binary(dst, "==", key, literal));
                            let next = s.emit(pos, Op::Unless(dst, 0));
                            done.push(s.emit(pos, Op::Jump(0)));
                            s.bind(next);
                        }
                    }
                    for exit in done {
                        s.bind(exit);
                    }
                }
                _ => return Err(pos.error(ERROR)),
            }
            Ok(())
        };
        if base.1 == Kind::Variant {
            let layouts = self
                .dynamic_layouts(pos)?
                .into_iter()
                .filter(|k| matches!(k, Kind::Object | Kind::Record(_)));
            self.dynamic_branches(base, layouts, pos, ERROR, check)?;
        } else {
            check(self, base)?;
        }
        Ok(dst)
    }

    pub(super) fn box_value(&mut self, src: Slot, pos: Pos) -> Result<Slot> {
        if src.1 == Kind::Variant {
            return Ok(src);
        }
        // Dynamic operations dispatch on signed tags only.
        let mut leaf = src.1;
        while let Some(element) = leaf.element() {
            leaf = element;
        }
        if leaf == Kind::ULong {
            return Err(pos.error(crate::value::U64_DYNAMIC));
        }
        if !self
            .module
            .is_some_and(|(prepared, _)| src.1.can_box(prepared))
        {
            return Err(pos.error("unsupported JX backend dynamic property type"));
        }
        let dst = self.slot(Kind::Variant, pos)?;
        self.emit(pos, Op::BoxValue(dst, src));
        Ok(dst)
    }

    pub(super) fn unbox(&mut self, src: Slot, ty: Kind, pos: Pos) -> Result<Slot> {
        if src.1 == Kind::LeaseChoice {
            if ty.fixed_leaf() != Kind::Lease {
                return Err(pos.error("expected lease or fixed lease array"));
            }
        } else if src.1 != Kind::Variant || !ty.reusable() || ty == Kind::Variant {
            return Err(pos.error("unsupported JX backend dynamic property type"));
        }
        let dst = self.slot(ty, pos)?;
        self.emit(pos, Op::Unbox(dst, src));
        Ok(dst)
    }

    pub(super) fn object(&mut self, fields: &[FieldInit], pos: Pos) -> Result<Slot> {
        if self.module.is_none() {
            return Err(pos.error("JIT cannot allocate a dynamic object"));
        }
        // Evaluate the initializers before making the object visible.
        let values = fields
            .iter()
            .map(|f| self.expr(&f.value))
            .collect::<Result<Vec<_>>>()?;
        let object = self.slot(Kind::Object, pos)?;
        self.emit(pos, Op::Object(object));
        for (field, value) in fields.iter().zip(values) {
            let boxed = self.box_value(value, field.pos)?;
            self.emit(
                field.pos,
                Op::Set(object, field.name.as_str().into(), boxed),
            );
        }
        Ok(object)
    }

    pub(super) fn get(&mut self, object: Slot, name: &str, pos: Pos) -> Result<Slot> {
        let dst = self.slot(Kind::Variant, pos)?;
        self.emit(pos, Op::Get(dst, object, name.into()));
        Ok(dst)
    }

    pub(super) fn is_kind(&mut self, src: Slot, ty: Kind, pos: Pos) -> Result<Slot> {
        let test = self.slot(Kind::Bool, pos)?;
        self.emit(pos, Op::Is(test, src, ty));
        Ok(test)
    }

    // Dispatch on a snapshot. The last alternative is guarded directly
    // so every fallthrough path defines a result, even to the IR verifier.
    pub(super) fn dynamic_branches(
        &mut self,
        base: Slot,
        layouts: impl IntoIterator<Item = Kind>,
        pos: Pos,
        missing: impl Into<std::rc::Rc<str>>,
        mut action: impl FnMut(&mut Self, Slot) -> Result<()>,
    ) -> Result<()> {
        let mut exits = Vec::new();
        let mut choices = layouts.into_iter().peekable();
        let reason = missing.into();
        if choices.peek().is_none() {
            // No branch can produce a value. A failing guard alone would
            // still give the IR verifier an uninitialized fallthrough path.
            let message = self.slot(Kind::Text, pos)?;
            self.emit(pos, Op::Text(message, reason));
            self.emit(pos, Op::Throw(message));
            return Ok(());
        }
        while let Some(ty) = choices.next() {
            let matches = self.is_kind(base, ty, pos)?;
            let next = if choices.peek().is_some() {
                Some(self.emit(pos, Op::Unless(matches, 0)))
            } else {
                self.emit(pos, Op::Require(matches, reason.clone()));
                None
            };
            let target = self.unbox(base, ty, pos)?;
            action(self, target)?;
            if let Some(next) = next {
                exits.push(self.emit(pos, Op::Jump(0)));
                self.bind(next);
            }
        }
        for exit in exits {
            self.bind(exit);
        }
        Ok(())
    }

    pub(super) fn reject_layout(
        &mut self,
        base: Slot,
        ty: Kind,
        pos: Pos,
        message: &'static str,
    ) -> Result<()> {
        let test = self.is_kind(base, ty, pos)?;
        let skip = self.emit(pos, Op::Unless(test, 0));
        let never = self.imm(pos, Kind::Bool, 0)?;
        self.emit(pos, Op::Require(never, message.into()));
        self.bind(skip);
        Ok(())
    }

    pub(super) fn set_object(
        &mut self,
        object: Slot,
        name: &str,
        access: Pos,
        rhs: &Expr,
        update: Option<(&'static str, Pos)>,
    ) -> Result<()> {
        let value = if let Some((op, at)) = update {
            let old = self.get(object, name, access)?;
            if matches!(op, "??" | "&&" | "||") {
                return self.conditional_store(old, op, at, |s| {
                    s.set_object(object, name, access, rhs, None)
                });
            }
            let right = self.expr(rhs)?;
            self.dynamic_binary(at, op, old, right)?
        } else {
            self.expr(rhs)?
        };
        let boxed = self.box_value(value, access)?;
        self.emit(access, Op::Set(object, name.into(), boxed));
        Ok(())
    }

    pub(super) fn dynamic_binary(
        &mut self,
        pos: Pos,
        op: &'static str,
        lhs: Slot,
        rhs: Slot,
    ) -> Result<Slot> {
        use Kind::{Bool, Float, Int, Long, Text, Variant};
        // Only the operation is dispatched. Both operands are snapshots, so
        // calls and earlier dynamic subexpressions are never emitted twice.
        let ty = if binary_kind(op) == Some(Bool) {
            Bool
        } else {
            Variant
        };
        let dst = self.slot(ty, pos)?;
        let mut exits = Vec::new();
        let cases = [
            (Int, Int),
            (Long, Int),
            (Int, Long),
            (Long, Long),
            (Float, Int),
            (Int, Float),
            (Float, Float),
            (Text, Text),
        ];
        for (a, b) in cases {
            if (lhs.1 != Variant && lhs.1 != a)
                || (rhs.1 != Variant && rhs.1 != b)
                || (a == Text && op != "+")
                || ((a == Long || b == Long) && op == "/")
                || ((a == Float || b == Float) && float_kind(op).is_none())
            {
                continue;
            }
            let mut skip = [None; 2];
            for (branch, (s, k)) in skip.iter_mut().zip([(lhs, a), (rhs, b)]) {
                if s.1 == Variant {
                    let test = self.is_kind(s, k, pos)?;
                    *branch = Some(self.emit(pos, Op::Unless(test, 0)));
                }
            }
            let left = if lhs.1 == Variant {
                self.unbox(lhs, a, pos)?
            } else {
                lhs
            };
            let right = if rhs.1 == Variant {
                self.unbox(rhs, b, pos)?
            } else {
                rhs
            };
            let result = self.typed_binary(pos, op, left, right)?;
            self.emit(pos, Op::Copy(dst, result));
            exits.push(self.emit(pos, Op::Jump(0)));
            for branch in skip.into_iter().flatten() {
                self.bind(branch);
            }
        }
        let never = self.imm(pos, Bool, 0)?;
        let bitwise = float_kind(op).is_none();
        if !bitwise {
            for (kind, reason) in [
                (Kind::Object, crate::value::RESTRICTED_ARITHMETIC),
                (
                    Text,
                    "string concatenation requires two strings; use String(value)",
                ),
                (Long, "i64 and f64 require an explicit conversion"),
            ] {
                if kind == Text && op != "+" {
                    continue;
                }
                for s in [lhs, rhs] {
                    if s.1 == Variant {
                        let test = self.is_kind(s, kind, pos)?;
                        let next = self.emit(pos, Op::Unless(test, 0));
                        self.emit(pos, Op::Require(never, reason.into()));
                        self.bind(next);
                    } else if s.1 == kind {
                        self.emit(pos, Op::Require(never, reason.into()));
                    }
                    if kind == Kind::Object {
                        break;
                    }
                }
            }
        }
        let message = if bitwise {
            "bitwise operators require integer operands"
        } else {
            "expected a number"
        };
        self.emit(pos, Op::Require(never, message.into()));
        // Require has a fallthrough edge in the verifier.
        self.emit(pos, Op::Imm(dst, 0));
        for exit in exits {
            self.bind(exit);
        }
        Ok(dst)
    }

    fn typed_binary(
        &mut self,
        pos: Pos,
        op: &'static str,
        left: Slot,
        right: Slot,
    ) -> Result<Slot> {
        let result = if op == "+" && left.1 == Kind::Text {
            self.concat(pos, left, right)?
        } else if left.1 == Kind::ULong || right.1 == Kind::ULong {
            self.ulong_binary(pos, op, left, right)?
        } else if left.1 == Kind::Long || right.1 == Kind::Long {
            self.long_binary(pos, op, left, right)?
        } else if op == "/" || left.1 == Kind::Float || right.1 == Kind::Float {
            self.float_binary(pos, op, left, right)?
        } else {
            left.expect(Kind::Int, pos)?;
            right.expect(Kind::Int, pos)?;
            let ty = binary_kind(op)
                .ok_or_else(|| pos.error("unsupported JX backend property update"))?;
            let dst = self.slot(ty, pos)?;
            self.emit(pos, Op::Binary(dst, op, left, right));
            dst
        };
        if result.1 == Kind::Bool {
            Ok(result)
        } else {
            self.box_value(result, pos)
        }
    }
}
