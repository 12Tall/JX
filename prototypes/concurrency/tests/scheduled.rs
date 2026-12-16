use jx_concurrency_probe::{
    analysis::{
        Action,
        Base::{Input, Local},
        Compiled, Escape as Dest, Function,
        Mode::{self, Checked, Optimized},
        Op::{self, *},
        Place, Program, Schedule, Transfer, Trap,
    },
    buffer::{
        Access::{Read as R, Write as W},
        Buffer, Error, Phase, Site,
    },
    graph::Mode::All,
    runtime::{Exit, Fault, Group, Policy},
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

fn code(inputs: usize, ops: Vec<Op>) -> Arc<Compiled> {
    Arc::new(
        Program {
            inputs,
            locals: vec![4, 2],
            ops,
            ..Default::default()
        }
        .compile()
        .unwrap(),
    )
}
fn config(mode: Mode) -> Schedule {
    Schedule {
        mode,
        ..Default::default()
    }
}
fn submit(how: Transfer, accepted: usize, rejected: usize) -> Op {
    Submit {
        local: 0,
        how,
        accepted,
        rejected,
    }
}
fn local() -> Place {
    Place::new(Local(0), 0..1)
}
fn input(i: usize) -> Place {
    Place::new(Input(i), 0..1)
}

#[test]
fn loop_and_closure_release_the_lease_only_after_the_last_child_join() {
    let program = Arc::new(
        Program {
            inputs: 1,
            locals: vec![4],
            functions: vec![Function {
                arity: 1,
                body: vec![Action::Write(0, 32), Action::Read(0)],
                returns: Some(0),
            }],
            ops: vec![
                Borrow(local(), W),
                Call {
                    function: 0,
                    args: vec![0],
                },
                Suspend,
                Read(1),
                Borrow(local(), R),
                Borrow(input(0), R),
                Alias(4),
                Capture(vec![5, 6, 4]),
                Spawn(7),
                Spawn(7),
                Borrow(Place::new(Local(0), 1..3), W),
                Write(10, 11),
                Read(10),
                Join(9),
                Suspend,
                Join(8),
                Borrow(local(), W),
                Write(16, 8),
                Branch(0, 19),
                Escape(16, Dest::Return),
            ],
        }
        .compile()
        .unwrap(),
    );
    let data = Buffer::new(b"c");
    for mode in [Checked, Optimized] {
        let mut group = Group::new(Policy::All);
        let mut expected = vec![];
        for n in 1..=16 {
            let mut branches = vec![true; n - 1];
            branches.push(false);
            let sync = program.run(mode, &[&data], &branches, 1000).unwrap();
            let receipt = program
                .schedule(
                    &mut group,
                    vec![data.view()],
                    Schedule {
                        branches,
                        ..config(mode)
                    },
                )
                .unwrap();
            expected.push((receipt, sync, n));
        }
        let exits = group.run();
        assert_eq!(exits.len(), 16 + 2 * 136);
        assert!(exits.iter().all(|e| *e == Exit::Completed));
        for (receipt, sync, n) in expected {
            let r = receipt.take().unwrap();
            assert!(!r.rollback && r.trap.is_none());
            assert_eq!(r.execution.output, sync.output);
            assert_eq!(
                r.execution.output,
                [32, 32, 11, 99, 32, 32, 99, 32, 32].repeat(n)
            );
            assert_eq!(r.execution.checks, sync.checks);
            assert_eq!(
                (r.migrations, r.spawned, r.joined, r.child_migrations),
                (2 * n, 2 * n, 2 * n, 2 * n)
            );
            assert_eq!(r.execution.escaped.unwrap().bytes(), [8]);
            assert!(receipt.take().is_none());
        }
    }
    assert!(data.try_close());
}

#[test]
fn dynamic_alias_trap_joins_readers_before_rollback_and_releases_external_storage() {
    let p = code(
        2,
        vec![
            Borrow(input(0), R),
            DeferRead(0),
            Borrow(Place::new(Input(0), 1..2), R),
            ErrDeferRead(2),
            Capture(vec![2, 0]),
            Spawn(4),
            Suspend,
            Borrow(input(1), W),
            Write(7, 11),
            End,
        ],
    );
    for mode in [Checked, Optimized] {
        for same in [true, false] {
            let a = Buffer::new(b"ab");
            let b = Buffer::new(b"z");
            let mut g = Group::new(Policy::All);
            let v = if same { a.view() } else { b.view() };
            let r = p.schedule(&mut g, vec![a.view(), v], config(mode)).unwrap();
            let done = r.parent;
            let observe = a.view();
            g.spawn(move |t| async move {
                t.join(&[done], All, "parent fully disposed").await?;
                let lease = t.borrow(&observe, W).map_err(Fault::Buffer)?;
                assert_eq!(lease.get(0), Ok(b'a'));
                Ok(())
            });
            let exits = g.run();
            let report = r.take().unwrap();
            assert_eq!(&exits[1..], &[Exit::Completed, Exit::Completed]);
            assert_eq!(report.rollback, same);
            assert_eq!(report.joined, 1);
            if same {
                assert!(matches!(exits[0], Exit::Failed(_)));
                assert_eq!(
                    report.trap,
                    Some(Trap::Buffer(
                        7,
                        Error::Conflict {
                            held: Site::Instruction(0),
                            requested: Site::Instruction(7)
                        }
                    ))
                );
                assert_eq!(report.execution.output, b"baba");
            } else {
                assert_eq!(exits[0], Exit::Completed);
                assert_eq!(report.execution.output, b"baa");
                assert_eq!(b.view().borrow(R).unwrap().get(0), Ok(11));
            }
            assert!(a.try_close() && b.try_close());
        }
    }
}

#[test]
fn real_submission_consumes_only_the_accepted_edge_and_copy_is_independent() {
    for how in [Transfer::Auto, Transfer::Move, Transfer::Copy] {
        let mut ops = vec![
            Borrow(local(), W),
            Write(0, 9),
            submit(how, 3, 4),
            End,
            Borrow(local(), R),
            Read(4),
            End,
        ];
        if how == Transfer::Copy {
            ops[3] = Jump(7);
            ops.extend([Borrow(local(), W), Write(7, 12), Read(7), End]);
        }
        let p = code(0, ops);
        for mode in [Checked, Optimized] {
            for capacity in [0, 1] {
                let sync = p.run(mode, &[], &[capacity > 0], 20).unwrap();
                let mut g = Group::new(Policy::All);
                let r = p
                    .schedule(
                        &mut g,
                        vec![],
                        Schedule {
                            capacity,
                            ..config(mode)
                        },
                    )
                    .unwrap();
                let exits = g.run();
                assert_eq!(exits.len(), capacity + 1);
                assert!(exits.iter().all(|e| *e == Exit::Completed));
                let report = r.take().unwrap();
                assert_eq!(report.execution.output, sync.output);
                assert_eq!(
                    (report.accepted, report.rejected, report.child_migrations),
                    (capacity, 1 - capacity, capacity)
                );
                assert_eq!(report.execution.sent.len(), capacity);
                if capacity > 0 {
                    assert_eq!(report.execution.sent[0].bytes(), [9, 0, 0, 0]);
                } else {
                    assert_eq!(report.execution.output, [9]);
                }
            }
        }
    }
}

#[test]
fn cancelled_before_first_leaf_poll_never_returns_ownership_to_the_parent() {
    let p = code(
        1,
        vec![
            Borrow(input(0), R),
            ErrDeferRead(0),
            submit(Transfer::Move, 3, 4),
            Cancel,
            End,
        ],
    );
    for mode in [Checked, Optimized] {
        let data = Buffer::new(b"x");
        let mut g = Group::new(Policy::All);
        let r = p.schedule(&mut g, vec![data.view()], config(mode)).unwrap();
        // Leaf id 2 must start on the parent's lane, still inside this poll.
        g.spawn(|_| async { Ok(()) });
        assert_eq!(g.run(), [Exit::Cancelled, Exit::Completed, Exit::Cancelled]);
        let report = r.take().unwrap();
        assert_eq!(report.trap, Some(Trap::Cancelled(3)));
        assert_eq!(
            (report.accepted, report.reclaimed, report.child_migrations),
            (1, 1, 0)
        );
        assert!(report.execution.sent.is_empty() && report.rollback);
        assert_eq!(report.execution.output, b"x");
        assert!(data.try_close());
    }
}

#[test]
fn external_expiry_and_cancel_release_after_rollback_even_in_a_pure_loop() {
    let p = code(
        1,
        vec![
            Borrow(input(0), W),
            Write(0, 17),
            DeferRead(0),
            ErrDeferRead(0),
            Jump(4),
        ],
    );
    for deadline in [false, true] {
        let data = Buffer::new(b"a");
        let mut g = Group::new(Policy::All);
        let control = g.control();
        let r = p
            .schedule(
                &mut g,
                vec![data.view()],
                Schedule {
                    fuel: usize::MAX,
                    ..config(Optimized)
                },
            )
            .unwrap();
        // Root 2 shares the writer's initial lane. No competing observation
        // borrow is needed: the writer must have yielded before this poll.
        let view = data.view();
        g.spawn(|_| async { Ok(()) });
        g.spawn(move |_| async move {
            data.close();
            assert_eq!(data.view().phase(), Phase::Closing);
            if !deadline {
                control.cancel();
            }
            Ok(())
        });
        let exits = g.run_until(Some(Instant::now() + Duration::from_millis(200)));
        assert_eq!(exits[2], Exit::Completed);
        assert_eq!(
            exits[0],
            if deadline {
                Exit::Deadline
            } else {
                Exit::Cancelled
            }
        );
        let report = r.take().unwrap();
        assert!(report.rollback && report.trap.is_none());
        assert_eq!(report.execution.output, [17, 17]);
        assert_eq!(view.phase(), Phase::Closed);
    }
}

#[test]
fn prestart_stop_creates_no_frame_and_invalid_arity_creates_no_slot() {
    let p = code(1, vec![Borrow(input(0), R), Read(0), End]);
    let mut g = Group::new(Policy::All);
    assert!(matches!(
        p.schedule(&mut g, vec![], config(Optimized)),
        Err(Trap::InputCount)
    ));
    let data = Buffer::new(b"x");
    let r = p
        .schedule(&mut g, vec![data.view()], config(Checked))
        .unwrap();
    g.control().expire();
    assert_eq!(g.run(), [Exit::Deadline]);
    assert!(r.take().is_none());
    assert!(data.try_close());
}
