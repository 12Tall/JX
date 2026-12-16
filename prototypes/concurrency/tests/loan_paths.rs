//! A small path oracle independent of the liveness solver and release table.
use jx_concurrency_probe::{
    analysis::{
        Action,
        Base::{Input, Local},
        Diagnostic, Function,
        Mode::{Checked, Optimized},
        Op::{self, *},
        Place, Program, Trap,
    },
    buffer::{
        Access::{Read as R, Write as W},
        Buffer, Error,
    },
};

fn branch_case(external: bool, modes: [usize; 2], starts: [usize; 2]) -> Program {
    let mut ops = vec![
        Borrow(
            Place::new(if external { Input(0) } else { Local(0) }, 1..3),
            R,
        ),
        Alias(0),
        Capture(vec![1]),
        Branch(4, 9),
    ];
    for (mode, start) in modes.into_iter().zip(starts) {
        let pc = ops.len();
        ops.push(match mode {
            0 => Read(1),
            2 => DeferRead(1),
            3 => Spawn(2),
            _ => Jump(pc + 1),
        });
        ops.push(Borrow(
            Place::new(if external { Input(1) } else { Local(0) }, start..start + 1),
            W,
        ));
        ops.push(Write(pc + 1, 33));
        ops.push(match mode {
            1 => Invoke(2),
            3 => Join(pc),
            5 => Call {
                function: 0,
                args: vec![1],
            },
            _ => Jump(pc + 4),
        });
        ops.push(Jump(14));
    }
    ops.push(End);
    Program {
        locals: vec![4],
        inputs: if external { 2 } else { 0 },
        functions: vec![Function {
            arity: 1,
            body: vec![Action::Read(0)],
            returns: None,
        }],
        ops,
    }
}

#[test]
fn branch_matrix_matches_explicit_alias_intervals_and_observation_order() {
    let mut cases = 0;
    for a in 0..6 {
        for b in 0..6 {
            for x in 0..4 {
                for y in 0..4 {
                    cases += 1;
                    // 0 = last read before write, 4 = no read. Other modes
                    // retain the input until after the write, including defer.
                    let conflicts = |(mode, at)| mode != 0 && mode != 4 && (1..3).contains(&at);
                    let arms = [(a, x), (b, y)];
                    let local = branch_case(false, [a, b], [x, y]).compile();
                    let dynamic = branch_case(true, [a, b], [x, y]).compile().unwrap();
                    if arms.into_iter().any(conflicts) {
                        assert!(matches!(&local, Err(Diagnostic::Overlap { loan: 0, .. })));
                    } else {
                        assert!(local.is_ok());
                    }
                    for (i, arm) in arms.into_iter().enumerate() {
                        for mode in [Checked, Optimized] {
                            let choices = [i == 0];
                            let same = Buffer::new(b"abcd");
                            let result = dynamic.run(mode, &[&same, &same], &choices, 20);
                            if conflicts(arm) {
                                assert!(matches!(
                                    result,
                                    Err(Trap::Buffer(_, Error::Conflict { .. }))
                                ));
                            } else {
                                let run = result.unwrap();
                                assert_eq!(
                                    run.output,
                                    if arm.0 == 4 { vec![] } else { vec![b'b'] }
                                );
                                assert_eq!(run.checks, 2);
                            }
                            let after = same.view().borrow(W).unwrap();
                            assert_eq!(
                                after.get(arm.1),
                                Ok(if conflicts(arm) { b"abcd"[arm.1] } else { 33 })
                            );
                            if let Ok(code) = &local {
                                let run = code.run(mode, &[], &choices, 20).unwrap();
                                assert_eq!(run.output, if arm.0 == 4 { vec![] } else { vec![0] });
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(cases, 576);
}

#[test]
fn actual_exit_controls_rollback_and_children_finish_before_cleanup() {
    let program = Program {
        inputs: 2,
        ops: vec![
            Borrow(Place::new(Input(0), 0..1), R),
            Borrow(Place::new(Input(0), 1..2), R),
            Borrow(Place::new(Input(0), 2..3), R),
            DeferRead(0),
            ErrDeferRead(1),
            Capture(vec![2]),
            Spawn(5),
            Suspend,
            Branch(9, 10),
            Cancel,
            Borrow(Place::new(Input(1), 1..2), W),
            End,
        ],
        ..Default::default()
    }
    .compile()
    .unwrap();
    for mode in [Checked, Optimized] {
        let a = Buffer::new(b"abc");
        let b = Buffer::new(b"def");
        let ok = program.run(mode, &[&a, &b], &[false], 20).unwrap();
        assert_eq!(ok.output, b"ca");
        let (cancel, status) = program.run_traced(mode, &[&a, &b], &[true], 20);
        assert_eq!(status, Err(Trap::Cancelled(9)));
        assert_eq!(cancel.output, b"cba");
        let (trap, status) = program.run_traced(mode, &[&a, &a], &[false], 20);
        assert!(matches!(
            status,
            Err(Trap::Buffer(10, Error::Conflict { .. }))
        ));
        assert_eq!(trap.output, b"cba");
        let (limit, status) = program.run_traced(mode, &[&a, &a], &[], 7);
        assert_eq!(status, Err(Trap::Budget));
        assert_eq!(limit.output, b"cba");
        assert!(a.try_close() && b.try_close());
    }
}

#[test]
fn repeatedly_recreating_a_loan_cannot_replace_a_live_capture() {
    let make = |tail: Op| Program {
        locals: vec![4],
        ops: vec![
            Borrow(Place::new(Local(0), 0..1), R),
            Capture(vec![0]),
            Spawn(1),
            tail,
            Branch(0, 5),
            End,
        ],
        ..Default::default()
    };
    assert_eq!(
        make(Suspend).compile().unwrap_err(),
        Diagnostic::Reentered { loan: 0, at: 0 }
    );
    let safe = make(Join(2)).compile().unwrap();
    for mode in [Checked, Optimized] {
        let result = safe.run(mode, &[], &[true, true, false], 30).unwrap();
        assert_eq!(result.output, [0, 0, 0]);
    }
}
