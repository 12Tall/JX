use super::super::{Function, Kind, Op, Slot};
use super::{Block, Slots, analyze};
use crate::lexer::Pos;
use std::collections::HashSet;

impl PartialEq<HashSet<usize>> for Slots {
    fn eq(&self, expected: &HashSet<usize>) -> bool {
        self.iter().collect::<HashSet<_>>() == *expected
    }
}

#[test]
fn low_and_sparse_ids_remain_distinct_across_block_edges() {
    let pos = Pos { line: 1, col: 1 };
    let ids = [0, 63, 64, 127, 4096];
    let mut slots = Slots::default();
    for &i in &ids {
        assert!(!slots.contains(i));
        assert!(slots.insert(i));
        assert!(slots.contains(i));
        assert!(!slots.insert(i));
    }
    assert_eq!(slots, HashSet::from(ids));
    let f = Function {
        params: 4097,
        slots: vec![Kind::Int; 4097],
        ops: vec![
            (pos, Op::Jump(1)),
            (pos, Op::Print(ids.map(|id| Slot(id, Kind::Int)).to_vec())),
        ],
        ..Function::default()
    };
    f.verify().unwrap();
    let cfg = analyze(&f).unwrap();
    assert_eq!(cfg[0].live_in, HashSet::from(ids));
    assert_eq!(cfg[0].live_out, cfg[1].live_in);
    let mut analysis = super::super::liveness::analyze(&f);
    super::verify_intervals(&f, &analysis.uses).unwrap();
    analysis.uses[4096].first = 2;
    assert!(super::verify_intervals(&f, &analysis.uses).is_err());
}

fn blocks(params: usize, slots: Vec<Kind>, result: Option<Kind>, ops: Vec<Op>) -> Vec<Block> {
    let pos = Pos { line: 1, col: 1 };
    let f = Function {
        params,
        slots,
        result,
        ops: ops.into_iter().map(|op| (pos, op)).collect(),
    };
    f.verify().unwrap();
    analyze(&f).unwrap()
}

#[test]
fn loop_keeps_the_header_operand_live_across_the_backedge() {
    let i = Slot(0, Kind::Int);
    let limit = Slot(1, Kind::Int);
    let test = Slot(2, Kind::Bool);
    let cfg = blocks(
        1,
        vec![i.1, limit.1, test.1],
        Some(i.1),
        vec![
            Op::Imm(limit, 5),
            Op::Binary(test, "<", i, limit),
            Op::Unless(test, 5),
            Op::Imm(i, 5),
            Op::Jump(1),
            Op::Return(i),
        ],
    );
    let ranges: Vec<_> = cfg.iter().map(|b| (b.start, b.end)).collect();
    assert_eq!(ranges, [(0, 1), (1, 3), (3, 5), (5, 6)]);
    assert_eq!(cfg[0].successors, [1]);
    assert_eq!(cfg[0].live_in, HashSet::from([i.0]));
    assert_eq!(cfg[1].live_in, HashSet::from([i.0, limit.0]));
    assert_eq!(cfg[2].successors, [1]);
    // Only the next iteration reads limit. The body replaces i first.
    assert_eq!(cfg[2].live_in, HashSet::from([limit.0]));
    assert_eq!(cfg[2].live_out, cfg[1].live_in);
}

#[test]
fn diamond_merges_arm_inputs_and_kills_the_overwritten_parameter() {
    let test = Slot(0, Kind::Bool);
    let left = Slot(1, Kind::Int);
    let right = Slot(2, Kind::Int);
    let value = Slot(3, Kind::Int);
    let cfg = blocks(
        4,
        vec![test.1, left.1, right.1, value.1],
        Some(value.1),
        vec![
            Op::Unless(test, 3),
            Op::Copy(value, left),
            Op::Jump(4),
            Op::Copy(value, right),
            Op::Return(value),
        ],
    );
    assert_eq!(cfg.len(), 4);
    let mut arms = cfg[0].successors.clone();
    arms.sort_unstable();
    assert_eq!(arms, [1, 2]);
    assert_eq!(cfg[0].live_in, HashSet::from([test.0, left.0, right.0]));
    assert_eq!(cfg[0].live_out, HashSet::from([left.0, right.0]));
    assert_eq!(cfg[3].live_in, HashSet::from([value.0]));
    for (arm, input) in [(1, left), (2, right)] {
        assert_eq!(cfg[arm].successors, [3]);
        assert_eq!(cfg[arm].live_in, HashSet::from([input.0]));
        assert_eq!(cfg[arm].live_out, cfg[3].live_in);
    }
}

#[test]
fn return_and_tail_call_do_not_inherit_unreachable_reads() {
    let value = Slot(0, Kind::Int);
    let dead = Slot(1, Kind::Int);
    for exit in [Op::Return(value), Op::Call(None, 7, vec![value])] {
        let cfg = blocks(
            2,
            vec![value.1, dead.1],
            Some(value.1),
            vec![exit, Op::Return(dead)],
        );
        assert_eq!(cfg.len(), 2);
        assert_eq!(cfg[1].start, 1);
        assert!(cfg[0].successors.is_empty());
        assert!(cfg[0].live_out.iter().next().is_none());
        assert_eq!(cfg[0].live_in, HashSet::from([value.0]));
    }
}

#[test]
fn errdefer_capture_crosses_a_jump_only_for_a_possible_fault() {
    let captured = Slot(0, Kind::Int);
    let test = Slot(1, Kind::Bool);
    let copy = Slot(2, Kind::Bool);
    for (op, expected) in [
        (Op::Require(test, "guard".into()), true),
        (Op::Copy(copy, test), false),
    ] {
        // Omit Leave to isolate the implicit read at the guard.
        let cfg = blocks(
            2,
            vec![captured.1, test.1, copy.1],
            None,
            vec![
                Op::Defer {
                    on_error: true,
                    target: None,
                    args: vec![captured],
                },
                Op::Jump(2),
                op,
                Op::Copy(copy, test),
            ],
        );
        assert_eq!(cfg.len(), 2);
        assert_eq!(cfg[0].successors, [1]);
        assert_eq!(cfg[0].live_out, cfg[1].live_in);
        assert_eq!(cfg[1].live_in.contains(captured.0), expected);
        assert!(cfg[1].successors.is_empty());
        assert!(cfg[1].live_out.iter().next().is_none());
    }
}

#[test]
fn a_last_textual_use_in_the_header_is_not_the_end_of_a_loop_value() {
    use super::super::liveness;
    let flag = Slot(0, Kind::Bool);
    let pos = Pos { line: 1, col: 1 };
    let f = Function {
        params: 1,
        slots: vec![Kind::Bool; 2],
        ops: vec![
            (pos, Op::Unless(flag, 3)),
            (pos, Op::Imm(Slot(1, Kind::Bool), 1)),
            (pos, Op::Jump(0)),
        ],
        ..Function::default()
    };
    f.verify().unwrap();
    let mut analysis = liveness::analyze(&f);
    super::verify_intervals(&f, &analysis.uses).unwrap();
    analysis.uses[0].last = 1;
    assert_eq!(
        super::verify_intervals(&f, &analysis.uses),
        Err("JX backend: live value outside storage interval")
    );
}

#[test]
fn early_cleanup_preserves_the_lexical_stack_and_unwinds_outer_handlers() {
    let outer = Slot(0, Kind::Int);
    let inner = Slot(1, Kind::Int);
    let flag = Slot(2, Kind::Bool);
    let cfg = blocks(
        3,
        vec![outer.1, inner.1, flag.1],
        Some(inner.1),
        vec![
            Op::Defer {
                on_error: true,
                target: None,
                args: vec![outer],
            },
            Op::Defer {
                on_error: false,
                target: None,
                args: vec![inner],
            },
            Op::Unless(flag, 5),
            Op::Leave {
                count: 2,
                end: false,
            },
            Op::Return(inner),
            Op::Leave {
                count: 1,
                end: true,
            },
            Op::Jump(7),
            Op::Leave {
                count: 1,
                end: true,
            },
            Op::Return(inner),
        ],
    );
    // Either invocation of the inner printer can fail and reach the
    // outer error handler. The final pure error-only Leave skips it.
    assert_eq!(cfg[1].live_in, HashSet::from([outer.0, inner.0]));
    assert_eq!(cfg[2].live_in, HashSet::from([outer.0, inner.0]));
    assert_eq!(cfg[3].live_in, HashSet::from([inner.0]));
}

#[test]
fn a_fault_reads_the_previous_value_before_the_destination_is_defined() {
    let captured = Slot(0, Kind::Int);
    let n = Slot(1, Kind::Int);
    let cfg = blocks(
        2,
        vec![captured.1, n.1],
        None,
        vec![
            Op::Defer {
                on_error: true,
                target: None,
                args: vec![captured],
            },
            Op::Jump(2),
            Op::Binary(captured, "%", n, n),
            Op::Leave {
                count: 1,
                end: true,
            },
        ],
    );
    assert_eq!(cfg[1].live_in, HashSet::from([captured.0, n.0]));
}

#[test]
fn invalid_cleanup_suffix_is_rejected_without_slicing_past_the_stack() {
    let pos = Pos { line: 1, col: 1 };
    let f = Function {
        ops: vec![(
            pos,
            Op::Leave {
                count: 1,
                end: true,
            },
        )],
        ..Function::default()
    };
    assert_eq!(analyze(&f).err(), Some("invalid IR cleanup suffix"));
}

#[test]
fn cleanup_can_read_the_zero_root_when_iteration_skips_the_first_write() {
    use super::super::liveness;
    let p = Pos { line: 1, col: 1 };
    let flag = Slot(0, Kind::Bool);
    for kind in [Kind::Lease, Kind::Endpoint] {
        let item = Slot(1, kind);
        let mut f = Function {
            params: 1,
            slots: vec![flag.1, kind],
            ops: vec![
                (p, Op::Unless(flag, 3)),
                (p, Op::Omitted(item)),
                (p, Op::Drop(item)),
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
        f.verify().unwrap();
        assert!(analyze(&f).unwrap()[0].live_in.contains(item.0));
        let analysis = liveness::analyze(&f);
        assert_eq!(analysis.uses[item.0].first, 0);
        super::verify_intervals(&f, &analysis.uses).unwrap();
        // Root initialization is not a language-level definition.
        f.ops.push((p, Op::Drop(item)));
        assert_eq!(f.verify(), Err("uninitialized IR slot"));
    }
}
