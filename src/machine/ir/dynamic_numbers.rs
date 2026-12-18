//! Dispatch on the immutable value read from the property. The initializer's
//! type may be stale after a write through any alias.
use super::{Kind, Lower, Op, Slot};
use crate::lexer::{Pos, Result};

impl Lower<'_> {
    // Evaluate the operand once. Each successful branch defines the same
    // destination, and the last tag check reports the operation's own error.
    fn tagged_number(
        &mut self,
        src: Slot,
        output: Kind,
        accepted: &[Kind],
        message: &'static str,
        pos: Pos,
        action: impl Fn(&mut Self, Slot) -> Result<Slot>,
    ) -> Result<Slot> {
        let dst = self.slot(output, pos)?;
        self.dynamic_branches(
            src,
            accepted.iter().copied(),
            pos,
            message,
            |lower, value| {
                let result = action(lower, value)?;
                lower.emit(pos, Op::Copy(dst, result));
                Ok(())
            },
        )?;
        Ok(dst)
    }

    pub(super) fn dynamic_cast(
        &mut self,
        src: Slot,
        ty: Kind,
        explicit: bool,
        pos: Pos,
    ) -> Result<Slot> {
        use Kind::{Float, Int, Long};
        let message = match ty {
            Int => "expected an in-range i32 integer",
            Long => "expected an in-range i64 integer",
            Float => "expected a number",
            _ => unreachable!(),
        };
        // An annotation permits i32 widening or checked f64 to i32. Crossing
        // between i64 and f64, or narrowing i64, requires an explicit cast.
        let accepted: &[Kind] = match (explicit, ty) {
            (true, _) => &[Int, Long, Float],
            (false, Long) => &[Int, Long],
            (false, Int) => &[Int, Float],
            (false, Float) => {
                self.reject_layout(src, Long, pos, "i64 and f64 require an explicit conversion")?;
                &[Int, Float]
            }
            _ => unreachable!(),
        };
        self.tagged_number(src, ty, accepted, message, pos, |lower, value| {
            lower.cast_number(value, ty, pos)
        })
    }

    pub(super) fn unary(&mut self, op: &str, src: Slot, arg: Pos, pos: Pos) -> Result<Slot> {
        use Kind::{Bool, Float, Int, Long, Variant};
        if op == "!" {
            let value = if src.1 == Variant {
                self.convert(src, Bool, pos)?
            } else {
                src.expect(Bool, arg)?
            };
            let zero = self.imm(pos, Bool, 0)?;
            let dst = self.slot(Bool, pos)?;
            self.emit(pos, Op::Binary(dst, "==", value, zero));
            return Ok(dst);
        }
        if src.1 != Variant {
            return self.numeric_unary(op, src, arg, pos);
        }
        let (accepted, message): (&[Kind], _) = match op {
            "-" => (&[Int, Long, Float], "expected a number"),
            "~" => (&[Int, Long], "bitwise operators require integer operands"),
            _ => unreachable!(),
        };
        self.tagged_number(src, Variant, accepted, message, pos, |lower, value| {
            let result = lower.numeric_unary(op, value, arg, pos)?;
            lower.box_value(result, pos)
        })
    }

    fn numeric_unary(&mut self, op: &str, src: Slot, arg: Pos, pos: Pos) -> Result<Slot> {
        let dst = self.slot(src.1, pos)?;
        let operation = match op {
            "-" if src.1.wide() => Op::Negate(dst, src),
            "-" => {
                src.expect(Kind::Int, pos)?;
                Op::Binary(dst, "-", self.imm(pos, Kind::Int, 0)?, src)
            }
            "~" => {
                let mask = if src.1 == Kind::Long {
                    self.long(pos, -1)?
                } else {
                    src.expect(Kind::Int, arg)?;
                    self.imm(pos, Kind::Int, -1)?
                };
                Op::Binary(dst, "^", src, mask)
            }
            _ => unreachable!(),
        };
        self.emit(pos, operation);
        Ok(dst)
    }
}
