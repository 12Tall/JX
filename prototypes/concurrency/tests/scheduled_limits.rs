use jx_concurrency_probe::{
    analysis::{Base::Local, Mode::Optimized, Op::*, Place, Program, Schedule, Transfer},
    buffer::Access::{Read as R, Write as W},
    runtime::{Exit, Fault, Group, Message, Policy},
};
use std::sync::Arc;

#[test]
fn rollback_only_reads_do_not_cost_normal_output_space() {
    let p = Arc::new(
        Program {
            locals: vec![1],
            ops: vec![
                Borrow(Place::new(Local(0), 0..1), R),
                ErrDeferRead(0),
                Capture(vec![0; 1024]),
                Invoke(2),
                Branch(3, 5),
                End,
            ],
            ..Program::default()
        }
        .compile()
        .unwrap(),
    );
    let mut branches = vec![true; 1024];
    branches[1023] = false;
    let expected = p.run(Optimized, &[], &branches, 3000).unwrap();
    assert_eq!(expected.output.len(), 1 << 20);
    let mut g = Group::new(Policy::All);
    let r = p
        .schedule(
            &mut g,
            vec![],
            Schedule {
                branches,
                ..Schedule::default()
            },
        )
        .unwrap();
    assert_eq!(g.run(), [Exit::Completed]);
    let report = r.take().unwrap();
    assert_eq!(report.execution.output, expected.output);
    assert!(!report.rollback);
}

#[test]
fn output_overflow_during_cleanup_does_not_retroactively_enable_rollback_reads() {
    use jx_concurrency_probe::analysis::{Base::Input, Trap};
    use jx_concurrency_probe::buffer::Buffer;
    let p = Arc::new(
        Program {
            inputs: 1,
            ops: vec![
                Borrow(Place::new(Input(0), 0..1), R),
                Borrow(Place::new(Input(0), 1..2), R),
                DeferRead(0),
                DeferRead(0),
                ErrDeferRead(1),
                Capture(vec![0; 1024]),
                Invoke(5),
                Branch(6, 8),
                Capture(vec![0; 1023]),
                Spawn(8),
                End,
            ],
            ..Default::default()
        }
        .compile()
        .unwrap(),
    );
    let data = Buffer::new(b"ab");
    let mut branches = vec![true; 1023];
    branches[1022] = false;
    let (expected, status) = p.run_traced(Optimized, &[&data], &branches, 3000);
    assert_eq!(status, Err(Trap::Budget));
    let mut g = Group::new(Policy::All);
    let r = p
        .schedule(
            &mut g,
            vec![data.view()],
            Schedule {
                branches,
                ..Schedule::default()
            },
        )
        .unwrap();
    assert!(matches!(g.run()[..], [Exit::Failed(_), Exit::Completed]));
    let report = r.take().unwrap();
    assert_eq!(report.trap, Some(Trap::Budget));
    assert_eq!(report.execution.output.last(), Some(&b'a'));
    assert_eq!(report.execution.output, expected.output);
    assert!(data.try_close());
}

#[test]
fn a_full_group_does_not_charge_rejected_copies_or_lose_the_original() {
    let submit = |local, accepted, rejected| Submit {
        local,
        how: Transfer::Copy,
        accepted,
        rejected,
    };
    let p = Arc::new(
        Program {
            locals: vec![0, 9 << 20],
            ops: vec![
                submit(0, 0, 1),
                submit(1, 5, 2),
                submit(1, 5, 3),
                Borrow(Place::new(Local(1), 0..1), R),
                Read(3),
                End,
            ],
            ..Program::default()
        }
        .compile()
        .unwrap(),
    );
    let mut g = Group::new(Policy::All);
    let r = p
        .schedule(
            &mut g,
            vec![],
            Schedule {
                capacity: usize::MAX,
                ..Schedule::default()
            },
        )
        .unwrap();
    let exits = g.run();
    assert_eq!(exits.len(), 65537);
    assert!(exits.into_iter().all(|e| e == Exit::Completed));
    let report = r.take().unwrap();
    assert_eq!(
        (report.accepted, report.rejected, report.reclaimed),
        (65536, 3, 0)
    );
    assert_eq!(report.execution.output, [0]);
}

#[test]
fn private_child_slot_cannot_become_a_channel_endpoint() {
    let p = Arc::new(
        Program {
            ops: vec![Capture(vec![]), Spawn(0), End],
            ..Program::default()
        }
        .compile()
        .unwrap(),
    );
    let mut g = Group::new(Policy::All);
    let to = g.channel("unassigned target", 2, 3);
    let from = g.channel("unassigned source", 3, 2);
    let a = g.area("original", b"x");
    let r = p.schedule(&mut g, vec![], Schedule::default()).unwrap();
    g.spawn(|_| async { Ok(()) });
    // Same lane as 0. Slot 3 is now allocated but never a public endpoint.
    g.spawn(move |t| async move {
        let pin = t.acquire(&a, 0..1, W)?;
        assert_eq!(
            t.send(&to, &Message::Pin(pin.clone())),
            Err(Fault::UnknownTask(3))
        );
        assert_eq!(t.read(&pin, 0), Ok(b'x'));
        assert!(matches!(
            t.receive(&from, "unexpected private sender").await,
            Err(Fault::UnknownTask(3))
        ));
        t.release(&pin)
    });
    assert!(g.run().into_iter().all(|e| e == Exit::Completed));
    assert_eq!(r.take().unwrap().joined, 1);
}
