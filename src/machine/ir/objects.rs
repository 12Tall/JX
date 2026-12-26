//! Object properties hold immutable boxes. Capture the box before evaluating
//! the RHS of an update; the RHS may replace the property through an alias.
use super::{Kind, Lower, Op, Slot, binary_kind, float_kind, unsigned_literal};
use crate::lexer::{Pos, Result};
use crate::stdlib::Builtin;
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
        message: &str,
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
            self.dynamic_binary(at, op, old, right, unsigned_literal(rhs))?
        } else {
            self.expr(rhs)?
        };
        let boxed = self.box_value(value, access)?;
        self.emit(access, Op::Set(object, name.into(), boxed));
        Ok(())
    }

    // `literal` is the value of the one operand written as a non-negative
    // integer literal. Next to a u64 it is a u64, like in the VM.
    pub(super) fn dynamic_binary(
        &mut self,
        pos: Pos,
        op: &'static str,
        lhs: Slot,
        rhs: Slot,
        literal: Option<u64>,
    ) -> Result<Slot> {
        use Kind::{Bool, Float, Int, Long, Text, ULong, Variant};
        // Only the operation is dispatched. Both operands are snapshots, so
        // calls and earlier dynamic subexpressions are never emitted twice.
        let ty = if binary_kind(op) == Some(Bool) {
            Bool
        } else {
            Variant
        };
        let dst = self.slot(ty, pos)?;
        let mut exits = Vec::new();
        if let Some((value, n)) = self.next_to_literal(lhs, rhs, literal) {
            let test = self.is_kind(value, ULong, pos)?;
            let skip = self.emit(pos, Op::Unless(test, 0));
            if op == "/" {
                self.fail(pos, "u64 and f64 require an explicit conversion")?;
            }
            let value = self.unbox(value, ULong, pos)?;
            let n = self.ulong(pos, n)?;
            let (a, b) = if lhs.1 == Variant {
                (value, n)
            } else {
                (n, value)
            };
            if op != "/" {
                let result = self.typed_binary(pos, op, a, b)?;
                self.emit(pos, Op::Copy(dst, result));
                exits.push(self.emit(pos, Op::Jump(0)));
            }
            self.bind(skip);
        }
        let cases = [
            (Int, Int),
            (Long, Int),
            (Int, Long),
            (Long, Long),
            (Float, Int),
            (Int, Float),
            (Float, Float),
            (Text, Text),
            (ULong, ULong),
        ];
        for (a, b) in cases {
            if (lhs.1 != Variant && lhs.1 != a)
                || (rhs.1 != Variant && rhs.1 != b)
                || (a == Text && op != "+")
                || (a == ULong && !self.u64s())
                || ((matches!(a, Long | ULong) || b == Long) && op == "/")
                || ((a == Float || b == Float) && float_kind(op).is_none())
            {
                continue;
            }
            let skip = self.unless_kinds([(lhs, a), (rhs, b)], pos)?;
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
            for branch in skip {
                self.bind(branch);
            }
        }
        self.reject_operands(pos, op, lhs, rhs)?;
        // Require has a fallthrough edge in the verifier.
        self.emit(pos, Op::Imm(dst, 0));
        for exit in exits {
            self.bind(exit);
        }
        Ok(dst)
    }

    // A dynamic operand that may hold a u64, and the literal next to it.
    pub(super) fn next_to_literal(
        &self,
        lhs: Slot,
        rhs: Slot,
        literal: Option<u64>,
    ) -> Option<(Slot, u64)> {
        let value = match (lhs.1, rhs.1) {
            (Kind::Variant, Kind::Int | Kind::Long) => lhs,
            (Kind::Int | Kind::Long, Kind::Variant) => rhs,
            _ => return None,
        };
        if self.u64s() {
            Some((value, literal?))
        } else {
            None
        }
    }

    // Branches taken unless every dynamic value holds the given kind.
    fn unless_kinds<const N: usize>(
        &mut self,
        values: [(Slot, Kind); N],
        pos: Pos,
    ) -> Result<Vec<usize>> {
        let mut skip = Vec::new();
        for (s, k) in values {
            if s.1 == Kind::Variant {
                let test = self.is_kind(s, k, pos)?;
                skip.push(self.emit(pos, Op::Unless(test, 0)));
            }
        }
        Ok(skip)
    }

    // Fail when the values hold these kinds. A static kind needs no test.
    fn reject_kinds<const N: usize>(
        &mut self,
        values: [(Slot, Kind); N],
        pos: Pos,
        reason: &str,
    ) -> Result<()> {
        if values
            .iter()
            .any(|&(s, k)| s.1 != Kind::Variant && s.1 != k)
        {
            return Ok(());
        }
        let skip = self.unless_kinds(values, pos)?;
        self.fail(pos, reason)?;
        for branch in skip {
            self.bind(branch);
        }
        Ok(())
    }

    fn fail(&mut self, pos: Pos, reason: &str) -> Result<()> {
        let never = self.imm(pos, Kind::Bool, 0)?;
        self.emit(pos, Op::Require(never, reason.into()));
        Ok(())
    }

    // No case accepted the operands. Report the first failing check of
    // Value::dynamic_binary, in its order.
    fn reject_operands(&mut self, pos: Pos, op: &str, lhs: Slot, rhs: Slot) -> Result<()> {
        use Kind::{Float, Int, Long, Object, Text, ULong};
        const MIXED: &str = "i64 and f64 require an explicit conversion";
        let bitwise = float_kind(op).is_none();
        if bitwise {
            self.reject_kinds([(lhs, Long), (rhs, Float)], pos, MIXED)?;
            self.reject_kinds([(lhs, Float), (rhs, Long)], pos, MIXED)?;
        }
        if self.u64s() {
            for (kind, name) in [(Int, "i32"), (Long, "i64"), (Float, "f64")] {
                let reason = format!("u64 and {name} require an explicit conversion");
                self.reject_kinds([(lhs, ULong), (rhs, kind)], pos, &reason)?;
                self.reject_kinds([(lhs, kind), (rhs, ULong)], pos, &reason)?;
            }
        }
        if bitwise {
            return self.fail(pos, "bitwise operators require integer operands");
        }
        self.reject_kinds([(lhs, Object)], pos, crate::value::RESTRICTED_ARITHMETIC)?;
        if op == "+" {
            for s in [lhs, rhs] {
                self.reject_kinds(
                    [(s, Text)],
                    pos,
                    "string concatenation requires two strings; use String(value)",
                )?;
            }
        }
        self.reject_number(lhs, pos, Some("expected a number"))?;
        self.reject_number(rhs, pos, None)?;
        self.fail(pos, "expected a number")
    }

    // The checks of Value::number. Without `other` the caller reports a
    // value that is no number at all.
    pub(super) fn reject_number(&mut self, s: Slot, pos: Pos, other: Option<&str>) -> Result<()> {
        use Kind::{Float, Int, Long, ULong, Variant};
        self.reject_kinds(
            [(s, Long)],
            pos,
            "i64 and f64 require an explicit conversion",
        )?;
        if self.u64s() {
            self.reject_kinds(
                [(s, ULong)],
                pos,
                "u64 and f64 require an explicit conversion",
            )?;
        }
        let Some(reason) = other else {
            return Ok(());
        };
        if s.1 != Variant {
            return if matches!(s.1, Int | Float) {
                Ok(())
            } else {
                self.fail(pos, reason)
            };
        }
        let mut valid = Vec::new();
        for kind in [Int, Float] {
            let test = self.is_kind(s, kind, pos)?;
            let next = self.emit(pos, Op::Unless(test, 0));
            valid.push(self.emit(pos, Op::Jump(0)));
            self.bind(next);
        }
        self.fail(pos, reason)?;
        for branch in valid {
            self.bind(branch);
        }
        Ok(())
    }

    // Integer min and max on the values' own tags. A static operand fixes
    // the type of the result.
    pub(super) fn dynamic_extreme(
        &mut self,
        b: Builtin,
        x: Slot,
        y: Slot,
        pos: Pos,
    ) -> Result<Slot> {
        use Kind::{Int, Long, ULong, Variant};
        let op = if b == Builtin::Min { "min" } else { "max" };
        let ty = match (x.1, y.1) {
            (ULong, _) | (_, ULong) => ULong,
            (Long, _) | (_, Long) => Long,
            (Variant, Variant) if self.u64s() => Variant,
            _ => Int,
        };
        let dst = self.slot(ty, pos)?;
        let mut exits = Vec::new();
        for (a, c) in [
            (Int, Int),
            (Long, Int),
            (Int, Long),
            (Long, Long),
            (ULong, ULong),
        ] {
            if (x.1 != Variant && x.1 != a)
                || (y.1 != Variant && y.1 != c)
                || (a == ULong && !self.u64s())
                || (ty == Int && (a, c) != (Int, Int))
            {
                continue;
            }
            let skip = self.unless_kinds([(x, a), (y, c)], pos)?;
            let mut inputs = Vec::new();
            for (s, k) in [(x, a), (y, c)] {
                inputs.push(if s.1 == Variant {
                    self.unbox(s, k, pos)?
                } else {
                    s
                });
            }
            let result = if a == ULong {
                self.ulong_binary(pos, op, inputs[0], inputs[1])?
            } else if a == Long || c == Long {
                self.long_binary(pos, op, inputs[0], inputs[1])?
            } else {
                let result = self.slot(Int, pos)?;
                self.emit(pos, Op::Builtin(result, b, inputs));
                result
            };
            let result = if ty == Variant {
                self.box_value(result, pos)?
            } else {
                result
            };
            self.emit(pos, Op::Copy(dst, result));
            exits.push(self.emit(pos, Op::Jump(0)));
            for branch in skip {
                self.bind(branch);
            }
        }
        let reason = b.wrong_type(pos).message;
        if ty != Int {
            self.reject_number(x, pos, Some(&reason))?;
            self.reject_number(y, pos, None)?;
        } else if self.u64s() {
            if !matches!(x.1, Int | Variant) {
                self.fail(pos, &reason)?;
            }
            for s in [x, y] {
                self.reject_kinds(
                    [(s, ULong)],
                    pos,
                    "u64 and f64 require an explicit conversion",
                )?;
            }
        }
        self.fail(pos, &reason)?;
        self.emit(
            pos,
            if ty.wide() {
                Op::Long(dst, 0)
            } else {
                Op::Imm(dst, 0)
            },
        );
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
