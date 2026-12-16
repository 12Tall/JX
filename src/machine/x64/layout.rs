//! Storage decisions for one verified function. Never reuse a register for
//! two slots: loop backedges and merge points need no moves or spill repair.
use super::{Function, Op, comparison};
use crate::machine::ir::{Kind, Slot};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Home {
    Stack,
    Literal(i32),
    Register(u8), // low three bits of R8D..R11D
    Eax,
    Flags(u8), // condition code for the sole, immediately following Unless
}

#[derive(Default)]
struct Usage {
    writes: usize,
    reads: usize,
    literal: Option<i32>,
}

pub(super) fn plan(f: &Function) -> Vec<Home> {
    let mut uses: Vec<_> = f.slots.iter().map(|_| Usage::default()).collect();
    for u in &mut uses[..f.params] {
        u.writes = 1;
    }
    let mut target = vec![false; f.ops.len() + 1];
    let mut leaf = true;
    for (_, op) in &f.ops {
        let mut read = |s: Slot| uses[s.0].reads += 1;
        let dst = match op {
            Op::Imm(d, n) => {
                uses[d.0].literal = Some(*n);
                *d
            }
            Op::Binary(d, _, a, b) => {
                read(*a);
                read(*b);
                *d
            }
            Op::Copy(d, s) => {
                read(*s);
                *d
            }
            Op::Call(d, _, args) => {
                leaf = false;
                for s in args {
                    read(*s);
                }
                *d
            }
            Op::Unless(s, to) => {
                read(*s);
                target[*to] = true;
                continue;
            }
            Op::Jump(to) => {
                target[*to] = true;
                continue;
            }
            Op::Print(s) => {
                leaf = false;
                read(*s);
                continue;
            }
            Op::Return(s) => {
                read(*s);
                continue;
            }
        };
        uses[dst.0].writes += 1;
    }
    let mut homes = vec![Home::Stack; uses.len()];
    for (home, u) in homes.iter_mut().zip(&uses) {
        if u.writes == 1
            && let Some(n) = u.literal
        {
            *home = Home::Literal(n);
        }
    }
    // Do not depend on flags or EAX at a join, even if both instructions
    // happen to be consecutive in the linear IR. Keep every label intact.
    for (pc, pair) in f.ops.windows(2).enumerate() {
        let Op::Binary(dst, op, _, _) = &pair[0].1 else {
            continue;
        };
        let u = &uses[dst.0];
        if u.reads != 1 || u.writes != 1 || target[pc + 1] {
            continue;
        }
        match &pair[1].1 {
            Op::Unless(test, _) if dst.1 == Kind::Bool && test.0 == dst.0 => {
                homes[dst.0] = Home::Flags(comparison(op).expect("verified comparison"));
            }
            Op::Copy(_, s) | Op::Return(s) | Op::Binary(_, _, s, _) if s.0 == dst.0 => {
                homes[dst.0] = Home::Eax;
            }
            _ => (),
        }
    }
    if leaf {
        // Prefer frequently referenced bindings. EAX, ECX and EDX are reserved
        // for instruction selection; no incoming SysV argument uses R8 or R9.
        let mut slots: Vec<_> = (0..uses.len())
            .filter(|&i| homes[i] == Home::Stack && uses[i].reads != 0)
            .collect();
        slots.sort_unstable_by_key(|&i| (std::cmp::Reverse(uses[i].reads + uses[i].writes), i));
        for (reg, i) in (0..4).zip(slots) {
            homes[i] = Home::Register(reg);
        }
    }
    homes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::Pos;

    #[test]
    fn flags_require_a_single_fallthrough_consumer() {
        let p = Pos { line: 1, col: 1 };
        let x = Slot(0, Kind::Int);
        let test = Slot(1, Kind::Bool);
        let mut f = Function {
            params: 1,
            slots: vec![x.1, test.1],
            ops: vec![
                (p, Op::Binary(test, "<", x, x)),
                (p, Op::Unless(test, 3)),
                (p, Op::Jump(0)),
                (p, Op::Return(x)),
            ],
        };
        f.verify().unwrap();
        assert_eq!(plan(&f)[test.0], Home::Flags(12));
        f.ops[2].1 = Op::Jump(1);
        f.verify().unwrap();
        assert!(matches!(plan(&f)[test.0], Home::Register(_)));
        f.ops[2].1 = Op::Unless(test, 0);
        f.verify().unwrap();
        assert!(matches!(plan(&f)[test.0], Home::Register(_)));
    }

    #[test]
    fn mutable_immediates_and_live_values_across_calls_need_storage() {
        let p = Pos { line: 1, col: 1 };
        let a = Slot(0, Kind::Int);
        let b = Slot(1, Kind::Int);
        let mut f = Function {
            params: 0,
            slots: vec![a.1, b.1],
            ops: vec![
                (p, Op::Imm(a, 2)),
                (p, Op::Imm(b, 3)),
                (p, Op::Binary(a, "+", a, b)),
                (p, Op::Return(a)),
            ],
        };
        f.verify().unwrap();
        assert_eq!(plan(&f), [Home::Register(0), Home::Literal(3)]);
        f.ops.insert(3, (p, Op::Print(b)));
        assert_eq!(plan(&f), [Home::Stack, Home::Literal(3)]);
        f.ops[3].1 = Op::Call(b, 1, vec![a]);
        f.verify().unwrap();
        assert_eq!(plan(&f), [Home::Stack, Home::Stack]);
    }
}
