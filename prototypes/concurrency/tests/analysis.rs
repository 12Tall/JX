use jx_concurrency_probe::{
    analysis::{
        Action,
        Base::{self, Input, Local},
        Compiled, Decision, Diagnostic as D, Escape as Destination, FlowError, Function, Lifetime,
        Mode::{Checked, Optimized},
        Op::{self, *},
        Place, Program, Transfer, Trap,
    },
    buffer::{
        Access::{Read as R, Write as W},
        Buffer, Error, Site,
    },
};
use std::ops::Range;

fn here(r: Range<usize>) -> Place {
    Place::new(Local(0), r)
}
fn program(ops: Vec<Op>) -> Program {
    Program {
        locals: vec![8],
        ops,
        ..Default::default()
    }
}
fn compile(ops: Vec<Op>) -> Compiled {
    program(ops).compile().unwrap()
}
fn reject(ops: Vec<Op>) -> D {
    program(ops).compile().unwrap_err()
}
fn pair(code: &Compiled, choices: &[bool], expected: &[u8], checked: usize) {
    for mode in [Checked, Optimized] {
        let run = code.run(mode, &[], choices, 1000).unwrap();
        assert_eq!(run.output, expected);
        assert_eq!(run.checks, if mode == Checked { checked } else { 0 });
    }
}

#[test]
fn branch_and_backedge_release_on_the_selected_edge_not_at_the_last_source_line() {
    let code = compile(vec![
        Borrow(here(0..4), W),
        Write(0, 9),
        Alias(0),
        Branch(4, 6),
        Read(2),
        Jump(3),
        Borrow(here(0..2), R),
        Read(6),
        End,
    ]);
    assert_eq!(code.decision(0), Some(Decision::Direct));
    for n in 0..32 {
        let mut path = vec![true; n];
        path.push(false);
        pair(&code, &path, &vec![9; n + 1], 2);
    }
    assert_eq!(
        code.run(Checked, &[], &[], 10).unwrap_err(),
        Trap::MissingChoice(3)
    );
    assert_eq!(
        code.run(Checked, &[], &[true; 10], 10).unwrap_err(),
        Trap::Budget
    );
    assert_eq!(
        reject(vec![
            Borrow(here(0..1), R),
            Branch(2, 4),
            Borrow(here(0..1), W),
            Jump(1),
            Read(0),
            End
        ]),
        D::Overlap { loan: 0, at: 2 }
    );
}

#[test]
fn branch_skipping_a_definition_is_invalid_but_dead_conflicts_do_not_extend_loans() {
    assert_eq!(
        reject(vec![Branch(1, 2), Borrow(here(0..1), R), Read(1), End]),
        D::Flow(FlowError::UninitializedRead { pc: 2, slot: 1 })
    );
    let code = compile(vec![
        Borrow(here(0..1), R),
        Jump(4),
        Read(0),
        Jump(5),
        Borrow(here(0..1), W),
        End,
    ]);
    pair(&code, &[], &[], 2);
    assert_eq!(
        reject(vec![End, Jump(usize::MAX)]),
        D::Flow(FlowError::InvalidSuccessor {
            pc: 1,
            successor: usize::MAX
        })
    );
}

#[test]
fn closure_and_call_result_preserve_true_origin_and_field_offsets() {
    let field = here(0..8)
        .field("record", 1..7)
        .unwrap()
        .field("bytes", 1..5)
        .unwrap()
        .slice(1..3)
        .unwrap();
    assert_eq!(field.field_name(), Some("bytes"));
    assert!(field.clone().slice(1..usize::MAX).is_none());
    let overlap = here(0..8).field("other", 4..6).unwrap();
    let build = |part| Program {
        functions: vec![Function {
            arity: 2,
            body: vec![Action::Write(1, 55), Action::Read(0)],
            returns: Some(1),
        }],
        ..program(vec![
            Borrow(here(0..1), R),
            Borrow(field.clone(), W),
            Call {
                function: 0,
                args: vec![0, 1],
            },
            Alias(2),
            Capture(vec![3]),
            Borrow(part, W),
            Write(5, 44),
            Invoke(4),
            End,
        ])
    };
    assert_eq!(
        build(overlap).compile().unwrap_err(),
        D::Overlap { loan: 1, at: 5 }
    );
    pair(&build(here(0..3)).compile().unwrap(), &[], &[0, 55], 3);
    let mut readonly = build(here(0..3));
    readonly.ops[1] = Borrow(field, R);
    assert_eq!(
        readonly.compile().unwrap_err(),
        D::ReadOnly { loan: 1, at: 2 }
    );
}

#[test]
fn distinct_inputs_guard_actual_identity_and_failed_runs_drop_permits() {
    let a = Buffer::new(b"abc");
    let b = Buffer::new(b"XYZ");
    let code = Program {
        inputs: 2,
        ..program(vec![
            Borrow(Place::new(Input(0), 0..2), R),
            Capture(vec![0]),
            Borrow(Place::new(Input(1), 1..3), W),
            Invoke(1),
            End,
        ])
    }
    .compile()
    .unwrap();
    assert_eq!(code.decision(0), Some(Decision::Checked));
    for mode in [Checked, Optimized] {
        let r = code.run(mode, &[&a, &b], &[], 10).unwrap();
        assert_eq!((r.checks, r.output), (2, vec![b'a']));
        assert_eq!(
            code.run(mode, &[&a, &a], &[], 10).unwrap_err(),
            Trap::Buffer(
                2,
                Error::Conflict {
                    held: Site::Instruction(0),
                    requested: Site::Instruction(2)
                }
            )
        );
        assert!(a.view().borrow(W).is_ok());
        let external = b.view().pin(R).unwrap();
        assert!(matches!(
            code.run(mode, &[&a, &b], &[], 10),
            Err(Trap::Buffer(2, Error::Conflict { .. }))
        ));
        external.unpin();
    }
    assert!(a.try_close() && b.try_close());
}

#[test]
fn deferred_uses_are_path_sensitive_and_repeat_in_reverse_order() {
    let code = compile(vec![
        Borrow(here(0..1), W),
        Write(0, 1),
        Borrow(here(1..2), W),
        Write(2, 2),
        Branch(5, 6),
        DeferRead(0),
        DeferRead(2),
        Branch(6, 8),
        End,
    ]);
    pair(&code, &[false, false], &[2], 2);
    pair(&code, &[true, true, true, false], &[2, 2, 2, 1], 2);
    assert_eq!(
        reject(vec![
            Borrow(here(1..2), R),
            Alias(0),
            DeferRead(1),
            Borrow(here(1..2), W),
            End
        ]),
        D::Overlap { loan: 0, at: 3 }
    );
    assert_eq!(
        reject(vec![Borrow(here(1..2), R), DeferRead(0), Jump(0)]),
        D::Reentered { loan: 0, at: 0 }
    );
}

#[test]
fn scoped_reads_stay_live_through_suspension_and_release_at_join() {
    let head = vec![Borrow(here(0..1), R), Capture(vec![0]), Spawn(1), Suspend];
    let with = |tail: Vec<Op>| head.clone().into_iter().chain(tail).collect();
    assert_eq!(
        reject(with(vec![Borrow(here(0..2), W), Join(2), End])),
        D::Overlap { loan: 0, at: 4 }
    );
    assert_eq!(reject(with(vec![Join(2), Join(2), End])), D::Child(5));
    let code = compile(with(vec![
        Join(2),
        Borrow(here(0..2), W),
        Write(5, 11),
        Read(5),
        End,
    ]));
    assert_eq!(code.lifetime(0), Some(Lifetime::Frame));
    assert_eq!(code.decision(2), Some(Decision::ScopedRead));
    pair(&code, &[], &[0, 11], 2);
    assert_eq!(
        reject(vec![Borrow(here(0..2), W), Capture(vec![0]), Spawn(1), End]),
        D::Borrowed { loan: 0, at: 2 }
    );
    let implicit = compile(vec![
        Borrow(here(0..1), W),
        Write(0, 3),
        DeferRead(0),
        Borrow(here(1..2), R),
        Capture(vec![3]),
        Spawn(4),
        End,
    ]);
    pair(&implicit, &[], &[0, 3], 2);
}

#[test]
fn local_survives_yield_even_when_no_loan_spans_it() {
    let code = compile(vec![
        Borrow(here(0..1), W),
        Write(0, 8),
        Suspend,
        Borrow(here(0..1), R),
        Read(3),
        End,
    ]);
    assert_eq!(code.lifetime(0), Some(Lifetime::Frame));
    pair(&code, &[], &[8], 2);
}

fn submit(how: Transfer, accepted: usize, rejected: usize) -> Op {
    Submit {
        local: 0,
        how,
        accepted,
        rejected,
    }
}
#[test]
fn submission_moves_only_on_acceptance_failure_allows_retry() {
    for how in [Transfer::Auto, Transfer::Move] {
        let code = compile(vec![
            Borrow(here(0..1), W),
            Write(0, 8),
            submit(how, 6, 3),
            Borrow(here(0..1), R),
            Read(3),
            Jump(2),
            End,
        ]);
        assert_eq!(code.decision(2), Some(Decision::Move));
        for mode in [Checked, Optimized] {
            let run = code.run(mode, &[], &[false, false, true], 100).unwrap();
            assert_eq!(run.output, [8, 8]);
            assert_eq!(run.sent.len(), 1);
            assert_eq!(run.sent[0].bytes(), [8, 0, 0, 0, 0, 0, 0, 0]);
        }
        assert_eq!(
            reject(vec![submit(how, 1, 2), Jump(2), Borrow(here(0..1), R), End]),
            D::Moved { transfer: 0, at: 2 }
        );
        assert_eq!(
            reject(vec![
                Borrow(here(1..2), R),
                Alias(0),
                submit(how, 3, 4),
                Read(1),
                End
            ]),
            D::Borrowed { loan: 0, at: 2 }
        );
        assert_eq!(
            reject(vec![
                Borrow(here(1..2), R),
                Capture(vec![0]),
                Spawn(1),
                submit(how, 4, 4),
                End
            ]),
            D::Borrowed { loan: 0, at: 3 }
        );
    }
}

#[test]
fn explicit_copy_is_independent_and_not_a_way_around_writers() {
    let code = compile(vec![
        Borrow(here(0..1), W),
        Write(0, 1),
        submit(Transfer::Copy, 3, 3),
        Borrow(here(0..1), W),
        Write(3, 2),
        Read(3),
        End,
    ]);
    assert_eq!(code.decision(2), Some(Decision::Copy));
    for mode in [Checked, Optimized] {
        let run = code.run(mode, &[], &[true], 10).unwrap();
        assert_eq!(run.sent[0].bytes()[0], 1);
        assert_eq!(run.output, [2]);
    }
    assert_eq!(
        reject(vec![
            Borrow(here(0..1), W),
            submit(Transfer::Copy, 2, 2),
            Write(0, 1),
            End
        ]),
        D::Borrowed { loan: 0, at: 1 }
    );
}

#[test]
fn escape_preserves_range_and_access_or_is_rejected() {
    let code = compile(vec![
        Borrow(here(2..5), W),
        Write(0, 5),
        Suspend,
        Borrow(here(2..5), R),
        Alias(3),
        Escape(4, Destination::Return),
    ]);
    assert_eq!(code.lifetime(0), Some(Lifetime::Heap));
    assert_eq!(code.decision(5), Some(Decision::Promote));
    for mode in [Checked, Optimized] {
        let p = code.run(mode, &[], &[], 10).unwrap().escaped.unwrap();
        assert_eq!(p.bytes(), [5, 0, 0]);
        assert_eq!(p.access(), R);
    }
    for kind in [Destination::Background, Destination::Foreign] {
        assert_eq!(
            reject(vec![Borrow(here(0..1), R), Escape(0, kind)]),
            D::UnsafeEscape(1)
        );
    }
    let external = Program {
        inputs: 1,
        ..program(vec![
            Borrow(Place::new(Input(0), 0..1), R),
            Escape(0, Destination::Return),
        ])
    };
    assert_eq!(external.compile().unwrap_err(), D::UnsafeEscape(1));
    assert_eq!(
        reject(vec![Borrow(Place::new(Base::Opaque, 0..1), R), End]),
        D::Untracked(0)
    );
}

#[test]
fn malformed_and_explosive_graphs_fail_closed() {
    assert_eq!(reject(vec![Alias(usize::MAX), End]), D::Invalid(0));
    assert_eq!(
        reject(vec![Borrow(here(0..usize::MAX), W), End]),
        D::Invalid(0)
    );
    let mut ops = vec![];
    for i in 0..14 {
        let pc = ops.len();
        ops.push(Submit {
            local: i,
            how: Transfer::Auto,
            accepted: pc + 1,
            rejected: pc + 1,
        });
    }
    ops.push(End);
    let p = Program {
        locals: vec![1; 14],
        ops,
        ..Default::default()
    };
    assert_eq!(p.compile().unwrap_err(), D::Limit);
}
