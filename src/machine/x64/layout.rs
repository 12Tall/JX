//! Storage decisions for one verified function. Never reuse a register for
//! two slots: loop backedges and merge points need no moves or spill repair.
use super::{Function, INTERNAL, JIT_ENTRY, Op, comparison};
mod calls;
use crate::machine::abi::Convention;
use crate::machine::ir::{
    Kind, Slot, cfg,
    liveness::{self, Usage},
};
pub(super) use calls::Spill;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Home {
    Unassigned,
    Stack(i32),
    // One-based word distance below RBP. The handle is an immediate, and
    // all words are reserved for this site for the entire invocation.
    Inline { first: u16, words: u16 },
    Batch,
    Double(i32), // signed byte displacement from RBP, never register allocated
    Literal(i32),
    Register(u8), // low three bits of R8D..R11D
    Eax,
    Flags(u8), // condition code for the sole, immediately following Unless
}

pub(in crate::machine) struct Frame {
    pub(in crate::machine) bytes: usize,
    pub(super) homes: Vec<Home>,
    pub(super) transfer_bytes: u32,
    pub(super) roots: Vec<Slot>,
    pub(super) spills: Vec<Spill>,
    // Instructions whose bounds check always succeeds. Debug builds only,
    // which test the proofs: no check is removed.
    #[cfg(debug_assertions)]
    pub(super) proved: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Standalone,
    Jit,
}

impl Mode {
    fn convention(self) -> Convention {
        match self {
            Self::Standalone => INTERNAL,
            Self::Jit => JIT_ENTRY,
        }
    }
}

impl Frame {
    pub(in crate::machine) fn standalone(
        f: &Function,
        arena: bool,
        shrinks: &[bool],
    ) -> Result<Self, String> {
        Self::plan(f, arena, Mode::Standalone, shrinks)
    }

    pub(super) fn jit(f: &Function, arena: bool) -> Result<Self, String> {
        Self::plan(f, arena, Mode::Jit, &[])
    }

    fn plan(f: &Function, arena: bool, mode: Mode, shrinks: &[bool]) -> Result<Self, String> {
        let incoming = f.verify_for(mode.convention())?;
        if mode == Mode::Jit {
            f.verify_inline_arrays()?;
        }
        let analysis = liveness::analyze(f);
        cfg::verify_intervals(f, &analysis.uses)?;
        let homes = select(f, &analysis, arena);
        let mut frame = Self::allocate(f, homes, &analysis.uses, incoming.transfer_bytes, mode)?;
        if arena && !analysis.leaf {
            frame.promote_locals(f, &analysis.uses, INTERNAL);
        }
        #[cfg(debug_assertions)]
        if mode == Mode::Standalone {
            frame.proved = crate::machine::ir::proof::prove(f, shrinks, &analysis.uses);
            frame.proved.extend(crate::machine::ir::proof::confirmed(
                f,
                shrinks,
                &analysis.uses,
            ));
            frame.proved.sort_unstable();
        }
        #[cfg(not(debug_assertions))]
        let _ = shrinks;
        Ok(frame)
    }

    // A Copy or conditional join can keep an alias alive after the last
    // read of the allocating slot. Reserve each backing range separately
    // from the linear scan. Distinct empty arrays still need unique handles.
    fn inline_prefix(
        f: &Function,
        homes: &mut [Home],
        uses: &[Usage],
        mode: Mode,
    ) -> Result<u32, String> {
        let mut bytes = 0u32;
        // The JIT verifier excludes pushes on backedges and escaping
        // handles. Charge every push to every dynamic array, even across
        // branches or aliases, so mutation never needs a runtime allocator.
        let pushes = if mode == Mode::Jit {
            f.ops
                .iter()
                .filter(|(_, op)| matches!(op, Op::Push(..)))
                .count()
        } else {
            0
        };
        for (_, op) in &f.ops {
            let Op::Fixed(dst, values) = op else { continue };
            if mode != Mode::Jit || uses[dst.0].writes != 1 {
                return Err("JX backend: invalid inline array definition".into());
            }
            let words = if dst.1.element() == Some(Kind::Float) {
                // One shared length word, then two words per f64 payload.
                let extra = if dst.1.fixed_len().is_none() {
                    pushes
                } else {
                    0
                };
                values
                    .len()
                    .checked_add(extra)
                    .and_then(|n| n.checked_mul(2))
                    .and_then(|n| n.checked_add(1))
                    .ok_or("JIT inline array too large")?
            } else {
                values.len().max(1)
            };
            let words = u16::try_from(words).map_err(|_| "JIT inline array too large")?;
            let first = bytes / 4 + 1;
            bytes = bytes
                .checked_add(u32::from(words) * 4)
                .filter(|&end| end <= JIT_ENTRY.frame_limit)
                .ok_or("JIT inline array exceeds frame limit")?;
            homes[dst.0] = Home::Inline {
                first: first as u16,
                words,
            };
        }
        Ok(bytes)
    }

    // Recheck the final homes independently of the allocator's free lists.
    // Scan the same definitions in start order. Each physical word is free
    // only after its previous inclusive interval, including both halves of
    // a double. Pinned ranges interfere with all intervals in either order.
    fn verify_storage(&self, uses: &[Usage], order: &[usize]) -> Result<(), &'static str> {
        let mut until = vec![0; self.bytes / 4];
        for &i in order {
            let u = &uses[i];
            let (range, first, last) = match self.homes[i] {
                Home::Inline { first, words } => {
                    let start = usize::from(first)
                        .checked_sub(1)
                        .ok_or("invalid inline handle")?;
                    if words == 0 {
                        return Err("JX backend: empty inline range");
                    }
                    (start..start + usize::from(words), 0, usize::MAX)
                }
                Home::Stack(d) | Home::Double(d) => {
                    let width = if matches!(self.homes[i], Home::Double(_)) {
                        2
                    } else {
                        1
                    };
                    let end = d.unsigned_abs() as usize / 4;
                    if d >= 0 || d % 4 != 0 || end < width {
                        return Err("JX backend: invalid frame location");
                    }
                    (end - width..end, u.first, u.last)
                }
                _ => return Err("JX backend: missing frame location"),
            };
            for word in until
                .get_mut(range)
                .ok_or("JX backend: invalid frame location")?
            {
                if *word > first {
                    return Err("JX backend: overlapping live frame values");
                }
                *word = last.saturating_add(1);
            }
        }
        Ok(())
    }

    // Linear scan. At an instruction all operands interfere with the
    // destination: Pack, in particular, roots its result before reading them.
    fn allocate(
        f: &Function,
        mut homes: Vec<Home>,
        uses: &[Usage],
        transfer_bytes: u32,
        mode: Mode,
    ) -> Result<Self, String> {
        let abi = mode.convention();
        let mut order: Vec<_> = (0..homes.len())
            .filter(|&i| homes[i] == Home::Unassigned)
            .collect();
        // Include the allocation sites in the final overlap check as well.
        let mut bytes = Self::inline_prefix(f, &mut homes, uses, mode)?;
        order.sort_unstable_by_key(|&i| (uses[i].first, i));
        let mut active = BinaryHeap::<Reverse<(usize, usize)>>::new();
        let mut free = Free::default();
        let mut roots = Vec::new();
        for &i in &order {
            if matches!(homes[i], Home::Inline { .. }) {
                continue;
            }
            let kind = f.slots[i];
            while let Some(&Reverse((end, old))) = active.peek() {
                if end >= uses[i].first {
                    break;
                }
                active.pop();
                free.list(f.slots[old]).push(homes[old]);
            }
            homes[i] = if kind.reusable()
                && let Some(home) = free.list(kind).pop()
            {
                home
            } else {
                // One root per physical word, regardless of how many virtual
                // values it holds. save_owned releases the previous occupant.
                if mode == Mode::Standalone && kind.managed() {
                    roots.push(Slot(i, kind));
                }
                bytes = abi.frame_end(bytes, kind).ok_or(match mode {
                    Mode::Standalone => "JX backend: frame exceeds standalone arena limit",
                    Mode::Jit => "JX backend: frame exceeds JIT arena limit",
                })?;
                if kind.wide() {
                    Home::Double(-(bytes as i32))
                } else {
                    Home::Stack(-(bytes as i32))
                }
            };
            if kind.reusable() {
                active.push(Reverse((uses[i].last, i)));
            }
        }
        let frame = Self {
            bytes: bytes as usize,
            transfer_bytes,
            homes,
            roots,
            spills: Vec::new(),
            #[cfg(debug_assertions)]
            proved: Vec::new(),
        };
        frame.verify_storage(uses, &order)?;
        Ok(frame)
    }
}

// The three common scalar kinds need no hashing. Other kinds retain exact
// type identity, including every distinct container and record layout.
#[derive(Default)]
struct Free {
    ints: Vec<Home>,
    bools: Vec<Home>,
    floats: Vec<Home>,
    other: HashMap<Kind, Vec<Home>>,
}

impl Free {
    fn list(&mut self, kind: Kind) -> &mut Vec<Home> {
        match kind {
            Kind::Int => &mut self.ints,
            Kind::Bool => &mut self.bools,
            Kind::Float => &mut self.floats,
            _ => self.other.entry(kind).or_default(),
        }
    }
}

fn select(f: &Function, analysis: &liveness::Analysis, arena: bool) -> Vec<Home> {
    let liveness::Analysis { uses, target, leaf } = analysis;
    let mut homes = vec![Home::Unassigned; uses.len()];
    for ((home, u), kind) in homes.iter_mut().zip(uses).zip(&f.slots) {
        if matches!(kind, Kind::Batch { .. }) {
            *home = Home::Batch;
        } else if u.writes == 1
            && let Some(n) = u.literal
        {
            *home = Home::Literal(n);
        }
    }
    // Do not depend on flags or EAX at a join, even if both instructions
    // happen to be consecutive in the linear IR. Keep every label intact.
    for (pc, pair) in f.ops.windows(2).enumerate() {
        let Op::Binary(dst, op, left, _) = &pair[0].1 else {
            continue;
        };
        // EAX forwarding is for 32-bit scalars only. Float flags also
        // encode unordered and cannot use integer condition codes.
        if left.1.wide() || matches!(left.1, Kind::Text | Kind::Variant) {
            continue;
        }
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
    if *leaf && f.params <= JIT_ENTRY.registers.len() {
        // Wider ELF calls arrive in R10 and R11. Do not clobber their
        // incoming values while spilling earlier parameters.
        // Prefer frequently referenced bindings. EAX, ECX and EDX are reserved
        // for instruction selection; no incoming SysV argument uses R8 or R9.
        let mut slots: Vec<_> = (0..uses.len())
            .filter(|&i| homes[i] == Home::Unassigned && !f.slots[i].wide() && uses[i].reads != 0)
            .collect();
        slots.sort_unstable_by_key(|&i| (std::cmp::Reverse(uses[i].reads + uses[i].writes), i));
        for (reg, i) in calls::registers(INTERNAL, arena, f.params).zip(slots) {
            homes[i] = Home::Register(reg);
        }
    }
    homes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::Pos;

    fn plan(f: &Function) -> Vec<Home> {
        Frame::standalone(f, false, &[]).unwrap().homes
    }

    #[test]
    fn overlap_checker_rejects_same_instruction_and_partial_wide_aliases() {
        let mut uses = [
            Usage {
                first: 1,
                last: 3,
                ..Usage::default()
            },
            Usage {
                first: 3,
                last: 4,
                ..Usage::default()
            },
        ];
        let mut frame = Frame {
            bytes: 12,
            transfer_bytes: 0,
            homes: vec![Home::Double(-8), Home::Stack(-12)],
            roots: vec![],
            spills: Vec::new(),
            #[cfg(debug_assertions)]
            proved: Vec::new(),
        };
        frame.verify_storage(&uses, &[0, 1]).unwrap();
        for offset in [-4, -8] {
            frame.homes[1] = Home::Stack(offset);
            assert_eq!(
                frame.verify_storage(&uses, &[0, 1]),
                Err("JX backend: overlapping live frame values")
            );
        }
        frame.homes = vec![Home::Stack(-4), Home::Stack(-4)];
        assert!(frame.verify_storage(&uses, &[0, 1]).is_err());
        uses[1].first = 4;
        frame.verify_storage(&uses, &[0, 1]).unwrap();
    }

    #[test]
    fn jit_arrays_have_pinned_backing_independent_of_virtual_ids() {
        let p = Pos { line: 1, col: 1 };
        let x = Slot(0, Kind::Int);
        let mut f = Function {
            params: 1,
            slots: vec![Kind::Int],
            ..Function::default()
        };
        for n in [0, 0, 2, 4] {
            let dst = Slot(f.slots.len(), Kind::Fixed(n));
            f.slots.push(dst.1);
            f.ops.push((p, Op::Fixed(dst, vec![x; n])));
        }
        let frame = Frame::jit(&f, true).unwrap();
        assert!(frame.roots.is_empty());
        assert_eq!(frame.bytes, 36);
        assert_eq!(
            frame.homes,
            [
                Home::Stack(-36),
                Home::Inline { first: 1, words: 1 },
                Home::Inline { first: 2, words: 1 },
                Home::Inline { first: 3, words: 2 },
                Home::Inline { first: 5, words: 4 },
            ]
        );
        assert!(Frame::standalone(&f, true, &[]).is_err());
        // A second definition cannot silently change an inline handle.
        f.ops.push((
            p,
            Op::Copy(Slot(1, Kind::Fixed(0)), Slot(2, Kind::Fixed(0))),
        ));
        assert!(Frame::jit(&f, false).is_err());
    }

    #[test]
    fn inline_storage_outlives_the_defining_handle_and_cannot_overlap_a_double() {
        let uses = [
            Usage::default(),
            Usage {
                first: 5,
                last: 6,
                ..Usage::default()
            },
        ];
        let mut frame = Frame {
            bytes: 16,
            transfer_bytes: 0,
            roots: vec![],
            spills: Vec::new(),
            #[cfg(debug_assertions)]
            proved: Vec::new(),
            homes: vec![Home::Inline { first: 1, words: 2 }, Home::Double(-16)],
        };
        frame.verify_storage(&uses, &[0, 1]).unwrap();
        for invalid in [
            Home::Double(-12),
            Home::Stack(-4),
            Home::Inline { first: 2, words: 2 },
            Home::Inline { first: 4, words: 2 },
            Home::Inline { first: 0, words: 1 },
            Home::Inline { first: 3, words: 0 },
        ] {
            frame.homes[1] = invalid;
            assert!(frame.verify_storage(&uses, &[0, 1]).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn self_tail_jump_inside_a_loop_preserves_the_later_backedge() {
        let p = Pos { line: 1, col: 1 };
        let [enter, step, stop] = std::array::from_fn(|i| Slot(i, Kind::Bool));
        let x = Slot(3, Kind::Float);
        let y = Slot(4, Kind::Float);
        let f = Function {
            params: 4,
            slots: vec![enter.1, step.1, stop.1, x.1, y.1],
            result: Some(Kind::Float),
            ops: vec![
                (p, Op::Unless(enter, 8)),
                (p, Op::Unless(step, 6)),
                (p, Op::Unless(stop, 4)),
                (p, Op::Return(x)),
                (p, Op::Negate(x, x)),
                (p, Op::Jump(0)),
                (p, Op::Float(y, 1.0)),
                (p, Op::Jump(1)),
                (p, Op::Float(y, 0.0)),
                (p, Op::Return(y)),
            ],
        };
        // The next visit to instruction 1 can still lead to Return(x).
        // The write to y must not reuse x's two words.
        let frame = Frame::standalone(&f, false, &[]).unwrap();
        assert_eq!(frame.bytes, 16);
        assert_ne!(frame.homes[x.0], frame.homes[y.0]);
    }

    #[test]
    fn physical_budget_counts_live_bytes_and_keeps_float_payloads_wide() {
        let p = Pos { line: 1, col: 1 };
        let standalone_wide = 8193;
        let make = |n, overlap| {
            let mut f = Function {
                slots: vec![Kind::Float; n],
                ..Function::default()
            };
            let mut tail = vec![];
            for i in 0..n {
                let v = Slot(i, Kind::Float);
                f.ops.push((p, Op::Float(v, 1.25)));
                let ops = if overlap { &mut tail } else { &mut f.ops };
                ops.push((p, Op::Negate(v, v)));
            }
            f.ops.extend(tail);
            f
        };
        let jit_limit = JIT_ENTRY.frame_limit as usize / 8;
        let jit = Frame::jit(&make(jit_limit * 2, false), false).unwrap();
        assert_eq!(jit.bytes, 8);
        assert_eq!(
            Frame::jit(&make(jit_limit, true), true).unwrap().bytes,
            jit_limit * 8
        );
        assert!(Frame::jit(&make(jit_limit + 1, true), true).is_err());
        let frame = Frame::standalone(&make(standalone_wide * 3, false), false, &[]).unwrap();
        assert_eq!(frame.bytes, 8);
        assert!(frame.homes.iter().all(|h| *h == Home::Double(-8)));
        assert_eq!(
            Frame::standalone(&make(standalone_wide, true), true, &[])
                .unwrap()
                .bytes,
            standalone_wide * 8
        );
    }

    #[test]
    fn physical_roots_survive_backedges_and_cleanup_captures() {
        let p = Pos { line: 1, col: 1 };
        let [outer, snapshot, x, y] = std::array::from_fn(|i| Slot(i, Kind::Text));
        let f = Function {
            slots: vec![Kind::Text; 4],
            ops: vec![
                (p, Op::Text(outer, "outer".into())),
                (p, Op::Copy(snapshot, outer)),
                (
                    p,
                    Op::Defer {
                        on_error: false,
                        target: None,
                        args: vec![snapshot],
                    },
                ),
                (p, Op::Print(vec![outer])),
                (p, Op::Text(x, "x".into())),
                (p, Op::Text(y, "y".into())),
                (p, Op::Jump(3)),
                (
                    p,
                    Op::Leave {
                        count: 1,
                        end: true,
                    },
                ),
            ],
            ..Function::default()
        };
        let frame = Frame::standalone(&f, false, &[]).unwrap();
        assert_eq!(frame.roots.len(), 3);
        assert_eq!(frame.bytes, 12);
        assert_ne!(frame.homes[0], frame.homes[2]);
        assert_ne!(frame.homes[1], frame.homes[2]);
        assert_eq!(frame.homes[2], frame.homes[3]);
    }

    #[test]
    fn flags_require_a_single_fallthrough_consumer() {
        let p = Pos { line: 1, col: 1 };
        let x = Slot(0, Kind::Int);
        let test = Slot(1, Kind::Bool);
        let mut f = Function {
            params: 1,
            result: Some(Kind::Int),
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
            result: Some(Kind::Int),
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
        f.ops.insert(3, (p, Op::Print(vec![b])));
        assert_eq!(plan(&f), [Home::Stack(-4), Home::Literal(3)]);
        f.ops[3].1 = Op::Call(Some(b), 1, vec![a]);
        f.verify().unwrap();
        assert_eq!(plan(&f), [Home::Stack(-4), Home::Stack(-8)]);
    }
}
