//! Caller-saved scalar locals. Keep the verified stack assignment as a
//! spill location, so promotion never increases the physical frame size.
use super::{Convention, Frame, Function, Home, Kind, Op, Slot, Usage};

// Reserve the arena bound (R8) and all argument carriers that may be
// written in the prologue or during any outgoing call, including tail calls.
// Return the low three encoding bits used by Home::Register.
pub(super) fn registers(abi: Convention, arena: bool, width: usize) -> impl Iterator<Item = u8> {
    let args = &abi.registers[..width.min(abi.registers.len())];
    abi.volatile_locals
        .iter()
        .copied()
        .filter(move |&r| (!arena || r != 8) && !args.contains(&r))
        .map(|r| r - 8)
}

// In the call-loop sample a net six accesses still added a spill pair
// with no consistent gain. Keep infrequently used values in memory.
const MIN_NET_ACCESSES: usize = 7;

#[derive(Debug)]
pub(in crate::machine::x64) struct Spill {
    slot: usize,
    first: usize,
    last: usize,
    pub(in crate::machine::x64) reg: u8,
    pub(in crate::machine::x64) disp: i32,
}

impl Spill {
    pub(in crate::machine::x64) fn live_across(&self, pc: usize, dst: Slot) -> bool {
        self.first < pc && pc < self.last && self.slot != dst.0
    }
}

impl Frame {
    pub(super) fn promote_locals(&mut self, f: &Function, uses: &[Usage], abi: Convention) {
        // No implicit calls, destructors or landing pads. A failing direct
        // call exits this frame, so only the success edge reloads locals.
        if f.result.is_none()
            || f.slots
                .iter()
                .any(|k| !matches!(k, Kind::Int | Kind::Bool) && !k.wide())
        {
            return;
        }
        let mut calls = Vec::new();
        let mut width = f.params;
        for (index, (_, op)) in f.ops.iter().enumerate() {
            match op {
                Op::Call(dst, _, args) => {
                    width = width.max(args.len());
                    if dst.is_some() {
                        calls.push(index + 1);
                    }
                }
                _ if op.effects().needs_runtime_or_cleanup() => return,
                _ => {}
            }
        }
        let mut candidates = Vec::new();
        for (i, u) in uses.iter().enumerate() {
            let Home::Stack(disp) = self.homes[i] else {
                continue;
            };
            if u.reads == 0 || u.first >= u.last {
                continue;
            }
            // Usage positions are inclusive. Last-use arguments die at
            // the call and a fresh result only starts there. Each crossing
            // costs one store and one reload. Never reuse a register for a
            // second value, even when the stack allocator reuses its word.
            let crossings = calls.partition_point(|&pc| pc < u.last)
                - calls.partition_point(|&pc| pc <= u.first);
            let score = (u.reads + u.writes).saturating_sub(2 * crossings);
            if crossings == 0 || score >= MIN_NET_ACCESSES {
                candidates.push((std::cmp::Reverse(score), i, disp, crossings));
            }
        }
        candidates.sort_unstable();
        for (reg, (_, i, disp, crossings)) in registers(abi, true, width).zip(candidates) {
            self.homes[i] = Home::Register(reg);
            if crossings != 0 {
                self.spills.push(Spill {
                    slot: i,
                    first: uses[i].first,
                    last: uses[i].last,
                    reg,
                    disp,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::Pos;
    use crate::machine::x64::INTERNAL;
    const P: Pos = Pos { line: 1, col: 1 };

    #[test]
    fn only_unused_volatile_carriers_are_available() {
        let pool = |width| registers(INTERNAL, true, width).collect::<Vec<_>>();
        assert_eq!(pool(4), [1, 2, 3]);
        assert_eq!(pool(5), [1, 3]);
        assert_eq!(pool(6), [1]);
        assert_eq!(pool(4097), [1]);
        let restricted = Convention {
            volatile_locals: &[8, 11],
            ..INTERNAL
        };
        assert_eq!(registers(restricted, true, 4).collect::<Vec<_>>(), [3]);
        assert_eq!(registers(restricted, true, 6).next(), None);
    }

    #[test]
    fn caller_spills_use_checked_homes_only_for_live_through_values() {
        let x = Slot(0, Kind::Int);
        let y = Slot(1, Kind::Int);
        let result = Slot(2, Kind::Float);
        let mut f = Function {
            params: 2,
            result: Some(Kind::Int),
            slots: vec![x.1, y.1, result.1],
            ops: vec![(P, Op::Call(Some(result), 1, vec![x, y]))],
        };
        for _ in 0..5 {
            f.ops.push((P, Op::Binary(x, "+", x, x)));
        }
        f.ops.push((P, Op::Return(x)));
        for frame in [
            Frame::standalone(&f, true, None).unwrap(),
            Frame::jit(&f, true).unwrap(),
        ] {
            assert_eq!(frame.spills.len(), 1);
            let spill = &frame.spills[0];
            assert_eq!(frame.homes[x.0], Home::Register(spill.reg));
            assert_eq!(spill.disp, -4);
            assert!(matches!(frame.homes[y.0], Home::Register(_)));
            assert_eq!(frame.homes[result.0], Home::Double(-16));
            assert_eq!(frame.bytes, 16);
            assert!(spill.live_across(1, result));
            assert!(!spill.live_across(1, x));
            assert!(!spill.live_across(spill.first, result));
            assert!(!spill.live_across(spill.last, result));
        }
        f.ops.insert(1, (P, Op::Print(vec![x])));
        let fallback = Frame::standalone(&f, true, None).unwrap();
        assert_eq!(fallback.homes[x.0], Home::Stack(-4));
        assert!(fallback.spills.is_empty());
    }
}
