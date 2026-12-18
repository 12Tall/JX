//! Consume the front end's checked loan operations. A loan is an array
//! identity plus checked indices, never a cached pointer into movable data.
use super::{Kind, Lower, Op, Slot};
use crate::lexer::{Pos, Result};
use crate::syntax::CallArgs;
use crate::vm::loan::{self, Kind as Loan};

impl Lower<'_> {
    fn compare_indices(&mut self, pos: Pos, a: Slot, op: &'static str, b: Slot) -> Result<Slot> {
        let test = self.slot(Kind::Bool, pos)?;
        self.emit(pos, Op::Binary(test, op, a, b));
        Ok(test)
    }
    fn check_index(
        &mut self,
        pos: Pos,
        a: Slot,
        op: &'static str,
        b: Slot,
        message: &'static str,
    ) -> Result<()> {
        let test = self.compare_indices(pos, a, op, b)?;
        self.emit(pos, Op::Require(test, message.into()));
        Ok(())
    }
    pub(super) fn loan(&mut self, pos: Pos, kind: Loan, args: &CallArgs) -> Result<Slot> {
        let (operands, message) = kind.operands(args, pos)?;
        let mut values = Vec::new();
        for (i, e) in operands.iter().enumerate() {
            let s = self.expr(e)?;
            if kind.is_index(i) && s.1 != Kind::Int {
                return Err(pos.error(loan::INDEX_ERROR));
            }
            values.push(s);
        }
        let first = values[0];
        let last = *values.last().unwrap();
        match kind {
            Loan::Scalar => {
                if first.1.array()
                    || matches!(first.1, Kind::Record(_) | Kind::Object | Kind::Variant)
                {
                    return Err(pos.error(loan::SCALAR_ERROR));
                }
            }
            Loan::Index | Loan::Range => {
                if first.1.element() != Some(Kind::Int) {
                    return Err(pos.error(loan::ARRAY_ERROR));
                }
                if matches!(kind, Loan::Index) {
                    // Even an unused loan checks its captured index immediately.
                    let unused = self.slot(Kind::Int, pos)?;
                    self.emit(pos, Op::Index(unused, first, last));
                } else {
                    let zero = self.imm(pos, Kind::Int, 0)?;
                    let length = self.length(first, pos)?;
                    self.check_index(pos, zero, "<=", values[1], loan::RANGE_ERROR)?;
                    self.check_index(pos, values[1], "<=", last, loan::RANGE_ERROR)?;
                    self.check_index(pos, last, "<=", length, loan::RANGE_ERROR)?;
                }
            }
            Loan::Offset => {
                let zero = self.imm(pos, Kind::Int, 0)?;
                let len = self.slot(Kind::Int, pos)?;
                self.emit(pos, Op::Binary(len, "-", values[1], first));
                self.check_index(pos, zero, "<=", last, loan::OFFSET_ERROR)?;
                self.check_index(pos, last, "<", len, loan::OFFSET_ERROR)?;
                let index = self.slot(Kind::Int, pos)?;
                self.emit(pos, Op::Binary(index, "+", first, last));
                return Ok(index);
            }
            Loan::FieldGuard => {
                if !matches!((first.1, last.1), (Kind::Record(_), Kind::Record(_))) {
                    return Err(pos.error("unsupported JX backend field borrow"));
                }
                let distinct = self.equality(pos, "!=", first, last)?;
                self.emit(pos, Op::Require(distinct, message.unwrap().clone()));
            }
            Loan::Guard { .. } | Loan::Move => {
                let mut skip = Vec::new();
                let other = if let Loan::Guard { left, right } = kind {
                    let offset = 2 + usize::from(left);
                    let (i, j) = (values[1], values[offset + 1]);
                    // Test overlap without adding one to an arbitrary index.
                    // Check emptiness as well as both cross inequalities.
                    let mut overlap = |a, op, b| -> Result<()> {
                        let test = self.compare_indices(pos, a, op, b)?;
                        skip.push(self.emit(pos, Op::Unless(test, 0)));
                        Ok(())
                    };
                    match (left, right) {
                        (false, false) => overlap(i, "==", j)?,
                        (true, false) => {
                            overlap(i, "<=", j)?;
                            overlap(j, "<", values[2])?;
                        }
                        (false, true) => {
                            overlap(j, "<=", i)?;
                            overlap(i, "<", last)?;
                        }
                        (true, true) => {
                            overlap(i, "<", values[2])?;
                            overlap(j, "<", last)?;
                            overlap(i, "<", last)?;
                            overlap(j, "<", values[2])?;
                        }
                    }
                    values[offset]
                } else {
                    last
                };
                if !first.1.array() || !other.1.array() {
                    return Err(pos.error(loan::ARRAY_ERROR));
                }
                let distinct = self.equality(pos, "!=", first, other)?;
                self.emit(pos, Op::Require(distinct, message.unwrap().clone()));
                for jump in skip {
                    self.bind(jump);
                }
            }
        }
        // A guard's final operand may be a writable binding. Never make an
        // implicit capture alias that binding's mutable storage.
        self.snapshot(last, pos)
    }
}
