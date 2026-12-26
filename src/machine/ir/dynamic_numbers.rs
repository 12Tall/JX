//! Dispatch on the immutable value read from the property. The initializer's
//! type may be stale after a write through any alias.
use super::{Kind, Lower, Op, Slot, Unsigned};
use crate::lexer::{Pos, Result};
use crate::stdlib::Builtin;
use crate::value::Type;

impl Lower<'_> {
    // Only a program that uses u64 pays for testing its tag.
    pub(super) fn u64s(&self) -> bool {
        self.module.is_some_and(|(prepared, _)| prepared.u64s())
    }

    // At this point operands are either i32 or immutable property snapshots.
    // Branch on the widest tag present, not every combination of argument tags.
    pub(super) fn dynamic_math(&mut self, op: Builtin, args: &[Slot], pos: Pos) -> Result<Slot> {
        use Kind::{Float, Int, Long, Variant};
        let dst = self.slot(Variant, pos)?;
        let mut exits = Vec::new();
        for (width, ty) in [(Float, Type::Number), (Long, Type::I64), (Int, Type::I32)] {
            let skip = if width != Int {
                let mut matches = Vec::new();
                for &arg in args.iter().filter(|arg| arg.1 == Variant) {
                    let test = self.is_kind(arg, width, pos)?;
                    let next = self.emit(pos, Op::Unless(test, 0));
                    matches.push(self.emit(pos, Op::Jump(0)));
                    self.bind(next);
                }
                let skip = self.emit(pos, Op::Jump(0));
                for branch in matches {
                    self.bind(branch);
                }
                Some(skip)
            } else {
                None
            };
            let mut inputs = Vec::with_capacity(args.len());
            for &arg in args {
                if width == Long && arg.1 == Variant && self.u64s() {
                    self.reject_layout(arg, Kind::ULong, pos, &op.wrong_type(pos).message)?;
                }
                let value = if width == Int && arg.1 == Variant {
                    let valid = self.is_kind(arg, Int, pos)?;
                    self.emit(pos, Op::Require(valid, op.wrong_type(pos).message.into()));
                    self.unbox(arg, Int, pos)?
                } else {
                    self.convert(arg, width, pos)?
                };
                inputs.push(value);
            }
            let result = self.slot(width, pos)?;
            self.emit(
                pos,
                Op::Builtin(result, op.math_overload(&[ty], pos)?, inputs),
            );
            let boxed = self.box_value(result, pos)?;
            self.emit(pos, Op::Copy(dst, boxed));
            if let Some(skip) = skip {
                exits.push(self.emit(pos, Op::Jump(0)));
                self.bind(skip);
            }
        }
        for branch in exits {
            self.bind(branch);
        }
        Ok(dst)
    }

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

    fn numbers(&self, kinds: &[Kind]) -> Vec<Kind> {
        let mut kinds = kinds.to_vec();
        if self.u64s() {
            kinds.push(Kind::ULong);
        }
        kinds
    }

    pub(super) fn unsigned_cast(
        &mut self,
        src: Slot,
        ty: Kind,
        width: Unsigned,
        pos: Pos,
    ) -> Result<Slot> {
        use Kind::{Float, Int, Long, Variant};
        let cast = |lower: &mut Self, value| {
            let dst = lower.slot(ty, pos)?;
            lower.emit(pos, Op::Unsigned(dst, value, width));
            Ok(dst)
        };
        match src.1 {
            Variant => {
                let accepted = self.numbers(&[Int, Long, Float]);
                self.tagged_number(src, ty, &accepted, width.error(), pos, cast)
            }
            Int | Long | Kind::ULong | Float => cast(self, src),
            _ => Err(pos.error("numeric conversion expects a number")),
        }
    }

    pub(super) fn dynamic_cast(
        &mut self,
        src: Slot,
        ty: Kind,
        explicit: bool,
        pos: Pos,
    ) -> Result<Slot> {
        use Kind::{Float, Int, Long, ULong};
        let message = match ty {
            Int => "expected an in-range i32 integer",
            Long => "expected an in-range i64 integer",
            Float => "expected a number",
            ULong => crate::value::U64_EXPECTED,
            _ => unreachable!(),
        };
        // An annotation permits i32 widening or checked f64 to i32. Crossing
        // between i64 and f64, or narrowing i64, requires an explicit cast.
        let accepted = match (explicit, ty) {
            (true, _) => self.numbers(&[Int, Long, Float]),
            (false, Long) => vec![Int, Long],
            (false, Int) => vec![Int, Float],
            (false, ULong) => vec![ULong],
            (false, Float) => {
                self.reject_layout(src, Long, pos, "i64 and f64 require an explicit conversion")?;
                if self.u64s() {
                    self.reject_layout(
                        src,
                        ULong,
                        pos,
                        "u64 and f64 require an explicit conversion",
                    )?;
                }
                vec![Int, Float]
            }
            _ => unreachable!(),
        };
        self.tagged_number(src, ty, &accepted, message, pos, |lower, value| {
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
        let (accepted, message) = match op {
            "-" => (self.numbers(&[Int, Long, Float]), "expected a number"),
            "~" => (
                self.numbers(&[Int, Long]),
                "bitwise operators require integer operands",
            ),
            _ => unreachable!(),
        };
        self.tagged_number(src, Variant, &accepted, message, pos, |lower, value| {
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
                } else if src.1 == Kind::ULong {
                    self.ulong(pos, u64::MAX)?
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
