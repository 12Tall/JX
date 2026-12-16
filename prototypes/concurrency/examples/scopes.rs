//! Mix real ownership jobs and borrowed readers with group and local stops.
use jx_concurrency_probe::{
    analysis::{
        Base::{Input, Local},
        Mode::{Checked, Optimized},
        Op::*,
        Place, Program, Schedule, Transfer,
    },
    buffer::{
        Access::{Read as R, Write as W},
        Buffer,
    },
    runtime::{Exit, Group, Policy},
};
use std::sync::Arc;

fn main() {
    let n = std::env::args()
        .nth(1)
        .map_or(10000, |s| s.parse::<usize>().unwrap());
    assert!((128..=100000).contains(&n));
    let local = Place::new(Local(0), 0..1);
    let program = Arc::new(
        Program {
            inputs: 1,
            locals: vec![1],
            ops: vec![
                Borrow(Place::new(Input(0), 0..1), W),
                Write(0, 7),
                DeferRead(0),
                ErrDeferRead(0),
                Borrow(local.clone(), W),
                Write(4, 42),
                Borrow(Place::new(Input(0), 1..2), R),
                Capture(vec![6]),
                Spawn(7),
                Submit {
                    local: 0,
                    how: Transfer::Auto,
                    accepted: 12,
                    rejected: 10,
                },
                Borrow(local, R),
                Read(10),
                Branch(13, 14),
                Cancel,
                Suspend,
                Join(8),
                Read(0),
                End,
            ],
            ..Default::default()
        }
        .compile()
        .unwrap(),
    );
    let mut reports = 0;
    let mut completed = 0;
    let mut cancelled = 0;
    let mut deadline = 0;
    let mut accepted = 0;
    let mut rejected = 0;
    let mut delivered = 0;
    let mut reclaimed = 0;
    let mut leaves = 0;
    for start in (0..n).step_by(128) {
        let mut g = Group::new(Policy::All);
        let batch = start / 128;
        let mut jobs = vec![];
        for i in start..n.min(start + 128) {
            let buf = Buffer::new(&[0, 3]);
            let cfg = Schedule {
                mode: if i % 2 == 0 { Checked } else { Optimized },
                capacity: usize::from(i % 5 != 0),
                branches: vec![i % 7 == 0],
                ..Schedule::default()
            };
            let r = program.schedule(&mut g, vec![buf.view()], cfg).unwrap();
            jobs.push((buf, r));
        }
        let control = g.control();
        g.spawn(move |t| async move {
            if batch % 3 != 0 {
                for _ in 0..batch % 4 {
                    t.yield_now().await?;
                }
                if batch % 3 == 1 {
                    control.cancel();
                } else {
                    control.expire();
                }
            }
            Ok(())
        });
        let exits = g.run();
        let mut spawned = 0;
        for (buf, r) in jobs.iter() {
            let status = &exits[r.parent as usize];
            match status {
                Exit::Completed => completed += 1,
                Exit::Cancelled => cancelled += 1,
                Exit::Deadline => deadline += 1,
                _ => panic!("unexpected root: {status:?}"),
            }
            if let Some(report) = r.take() {
                reports += 1;
                let x = report.execution;
                assert_eq!(report.rollback, *status != Exit::Completed);
                assert_eq!(report.accepted, x.sent.len() + report.reclaimed);
                assert!(x.sent.iter().all(|payload| payload.bytes() == [42]));
                assert!(x.output.ends_with(&[7, 7]));
                if *status == Exit::Completed {
                    assert_eq!(report.joined, 1);
                    assert_eq!(report.reclaimed, 0);
                    assert_eq!(report.accepted + report.rejected, 1);
                    assert_eq!(report.child_migrations, 1 + report.accepted);
                    assert_eq!(
                        x.output,
                        if report.rejected == 1 {
                            vec![42, 3, 7, 7]
                        } else {
                            vec![3, 7, 7]
                        }
                    );
                }
                spawned += report.spawned + report.accepted;
                accepted += report.accepted;
                rejected += report.rejected;
                reclaimed += report.reclaimed;
                delivered += x.sent.len();
            } else {
                assert_ne!(*status, Exit::Completed);
            }
            assert!(buf.try_close());
        }
        assert_eq!(exits.len(), jobs.len() + 1 + spawned);
        assert!(
            exits
                .into_iter()
                .all(|e| matches!(e, Exit::Completed | Exit::Cancelled | Exit::Deadline))
        );
        leaves += spawned;
    }
    assert_eq!(n, completed + cancelled + deadline);
    assert_eq!(accepted, delivered + reclaimed);
    println!(
        "roots={n} reports={reports} completed={completed} cancelled={cancelled} deadline={deadline} leaves={leaves} accepted={accepted} rejected={rejected} delivered={delivered} reclaimed={reclaimed}"
    );
}
