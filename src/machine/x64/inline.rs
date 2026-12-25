//! Lower a single-use integer leaf directly in the caller. The original
//! graph, ABI checks and frame plans remain intact. Only EAX, ECX and EDX
//! are scratch, so the caller's register homes need no spill or repair.
use super::{Code, Function, Kind, Op, Pos, Slot};

#[derive(Clone, Copy)]
enum Operand {
    Param(usize),
    Const(i32),
}

pub(super) struct Leaf {
    start: Operand,
    ops: Vec<(Pos, &'static str, Operand)>,
}

impl Leaf {
    pub(super) fn plan(f: &Function) -> Option<Self> {
        if f.result != Some(Kind::Int)
            || f.params > 4
            || f.ops.len() > 5
            || f.slots.len() > 8
            || f.slots.iter().any(|&k| k != Kind::Int)
        {
            return None;
        }
        let ((_, Op::Return(result)), body) = f.ops.split_last()? else {
            return None;
        };
        // The accumulator holds only the most recent binary result.
        // Parameters and immediates may be reread, never overwritten.
        let mut inputs = [None; 8];
        for (i, operand) in inputs[..f.params].iter_mut().enumerate() {
            *operand = Some(Operand::Param(i));
        }
        let mut start = None;
        let mut ops = Vec::new();
        let mut last = None;
        for (pos, op) in body {
            match op {
                Op::Imm(dst, n) if inputs[dst.0].is_none() && last != Some(dst.0) => {
                    inputs[dst.0] = Some(Operand::Const(*n));
                }
                Op::Binary(dst, op, l, r)
                    if inputs[dst.0].is_none() && last != Some(dst.0) && ops.len() < 2 =>
                {
                    let rhs = match last {
                        None => {
                            start = Some(inputs[l.0]?);
                            inputs[r.0]?
                        }
                        Some(i) if i == l.0 => inputs[r.0]?,
                        Some(i) if i == r.0 && matches!(*op, "+" | "*" | "&" | "|" | "^") => {
                            inputs[l.0]?
                        }
                        _ => return None,
                    };
                    ops.push((*pos, *op, rhs));
                    last = Some(dst.0);
                }
                _ => return None,
            }
        }
        if last != Some(result.0) {
            return None;
        }
        Some(Self { start: start?, ops })
    }
}

impl Code {
    fn leaf_value(&mut self, reg: u8, v: Operand, args: &[Slot]) {
        match v {
            Operand::Param(i) => self.load(reg, args[i]),
            Operand::Const(n) => {
                self.emit(&[0xb8 + reg]);
                self.emit(&n.to_le_bytes());
            }
        }
    }
    pub(super) fn emit_leaf(
        &mut self,
        leaf: &Leaf,
        id: usize,
        args: &[Slot],
    ) -> Result<(), String> {
        // Depth checking belongs to the current source (possibly a
        // default argument). Arithmetic faults belong to the callee and
        // unwind through the caller's existing cleanup chain.
        self.error_functions
            .resize(self.errors.len(), self.workers.function);
        self.leaf_value(0, leaf.start, args);
        for &(pos, op, right) in &leaf.ops {
            if op == "%"
                && let Operand::Const(n) = right
                && self.remainder_mask(n)
            {
                continue;
            }
            self.leaf_value(1, right, args);
            self.arithmetic(op, pos)?;
        }
        self.error_functions.resize(self.errors.len(), id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::ir::Candidate;
    use std::rc::Rc;

    const P: Pos = Pos { line: 1, col: 1 };
    const X: Slot = Slot(0, Kind::Int);
    const Y: Slot = Slot(1, Kind::Int);
    const Z: Slot = Slot(2, Kind::Int);

    fn function(ops: Vec<Op>) -> Function {
        Function {
            params: 1,
            slots: vec![Kind::Int; 3],
            result: Some(Kind::Int),
            ops: ops.into_iter().map(|op| (P, op)).collect(),
        }
    }

    #[test]
    fn only_a_single_ordinary_edge_can_replace_a_linked_entry() {
        let leaf = Rc::new(function(vec![Op::Binary(Y, "+", X, X), Op::Return(Y)]));
        let compile = |ops| {
            Code::jit(&Candidate {
                args: vec![Kind::Int],
                result: Kind::Int,
                group: vec![(31, Rc::new(function(ops))), (7, leaf.clone())],
            })
            .unwrap()
        };
        let call = || Op::Call(Some(Y), 7, vec![X]);
        let entries = |code: &Code| {
            code.bytes
                .windows(4)
                .filter(|b| *b == [0xf3, 0x0f, 0x1e, 0xfa])
                .count()
        };
        let direct = compile(vec![call(), Op::Return(Y)]);
        assert_eq!(entries(&direct), 1);
        // Caller depth guard precedes the addition in the callee.
        assert_eq!(direct.error_functions, [31, 7]);
        assert_eq!(direct.errors[0].1, "call depth exceeded");
        assert_eq!(direct.errors[1].1, "i32 overflow");
        assert_eq!(entries(&compile(vec![call(), call(), Op::Return(Y)])), 2);
        assert_eq!(entries(&compile(vec![Op::Call(None, 7, vec![X])])), 2);
        assert_eq!(
            entries(&compile(vec![call(), Op::Call(None, 7, vec![Y])])),
            2
        );
    }

    #[test]
    fn accumulator_respects_order_and_never_discards_a_fault() {
        let chain = |op| {
            function(vec![
                Op::Binary(Y, "%", X, X),
                Op::Binary(Z, op, X, Y),
                Op::Return(Z),
            ])
        };
        assert!(Leaf::plan(&chain("+")).is_some());
        assert!(Leaf::plan(&chain("-")).is_none());
        let unused = function(vec![
            Op::Binary(Y, "%", X, X),
            Op::Binary(Z, "+", X, X),
            Op::Return(Z),
        ]);
        assert!(Leaf::plan(&unused).is_none());
        let write = function(vec![Op::Binary(X, "+", X, X), Op::Return(X)]);
        assert!(Leaf::plan(&write).is_none());
    }

    #[test]
    fn successful_checks_fall_through_to_the_return() {
        let code = Code::jit(&Candidate {
            args: vec![Kind::Int],
            result: Kind::Int,
            group: vec![(
                0,
                Rc::new(function(vec![Op::Binary(Y, "+", X, X), Op::Return(Y)])),
            )],
        })
        .unwrap();
        let id = code.errors.iter().position(|e| e.1 == "i32 overflow");
        let mut fail = vec![0x48, 0xb8]; // movabs rax, error << 32
        fail.extend(((id.unwrap() as u64 + 1) << 32).to_le_bytes());
        let find = |b: &[u8]| code.bytes.windows(b.len()).position(|w| w == b).unwrap();
        let add = find(&[0x01, 0xc8, 0x0f, 0x80]); // add eax,ecx; jo
        let delta = i32::from_le_bytes(code.bytes[add + 4..add + 8].try_into().unwrap());
        assert_eq!(add + 8 + delta as usize, find(&fail));
        // The return lies between the check and its failure code.
        assert!(code.bytes[add + 8..find(&fail)].contains(&0xc3));
    }

    #[test]
    fn only_positive_powers_of_two_bypass_division_guards() {
        let mut code = Code::default();
        for d in [i32::MIN, -8, -1, 0, 3, 127, i32::MAX] {
            assert!(!code.remainder_mask(d));
            assert!(code.bytes.is_empty());
        }
        for shift in 0..31 {
            let before = code.bytes.len();
            assert!(code.remainder_mask(1 << shift));
            assert!(code.bytes.len() > before);
        }
    }
}
