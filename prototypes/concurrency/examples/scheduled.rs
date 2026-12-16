//! Same compiled IR in two scheduled modes, including real roots, leaves,
//! cleanup and result publication. Keep construction and verification outside.
use jx_concurrency_probe::{
    analysis::{
        Base::{self, Input, Local},
        Compiled,
        Mode::{self, Checked, Optimized},
        Op::*,
        Place, Program, Schedule, Transfer,
    },
    buffer::{
        Access::{Read as R, Write as W},
        Buffer,
    },
    runtime::{Exit, Group, Policy},
};
use std::{sync::Arc, time::Instant};

const ROOTS: usize = 128;
const ROUNDS: usize = 512;
fn compile(base: Base, external: bool) -> Arc<Compiled> {
    let p = Place::new(base, 0..1);
    let q = Place::new(if external { Input(1) } else { Local(1) }, 0..1);
    Arc::new(
        Program {
            inputs: if external {
                2
            } else if matches!(base, Input(_)) {
                1
            } else {
                0
            },
            locals: if external { vec![] } else { vec![1, 1] },
            ops: vec![
                Borrow(p, R),
                Read(0),
                Borrow(q.clone(), W),
                Write(2, 41),
                Read(2),
                Branch(0, 6),
                Borrow(q, R),
                Capture(vec![6, 6]),
                Spawn(7),
                Suspend,
                Join(8),
                Read(6),
                End,
            ],
            ..Default::default()
        }
        .compile()
        .unwrap(),
    )
}
fn sample(c: &Arc<Compiled>, count: usize, mode: Mode) -> u128 {
    let mut g = Group::new(Policy::All);
    let inputs: Vec<_> = (0..ROOTS)
        .map(|_| [Buffer::new(&[0]), Buffer::new(&[0])])
        .collect();
    let mut mask = vec![true; ROUNDS];
    mask[ROUNDS - 1] = false;
    let mut tickets = vec![];
    for pair in &inputs {
        let views = pair[..count].iter().map(Buffer::view).collect();
        tickets.push(
            c.schedule(
                &mut g,
                views,
                Schedule {
                    mode,
                    branches: mask.clone(),
                    ..Schedule::default()
                },
            )
            .unwrap(),
        );
    }
    let now = Instant::now();
    let exits = g.run();
    let ns = now.elapsed().as_nanos();
    assert_eq!(exits.len(), 2 * ROOTS);
    assert!(exits.into_iter().all(|e| e == Exit::Completed));
    let mut expected = [0, 41].repeat(ROUNDS);
    expected.extend([41; 3]);
    for (ticket, pair) in tickets.into_iter().zip(inputs) {
        let r = ticket.take().unwrap();
        assert_eq!(r.execution.output, expected);
        assert_eq!(
            r.execution.checks,
            if mode == Checked || count == 2 {
                2 * ROUNDS + 1
            } else {
                count * ROUNDS
            }
        );
        assert_eq!(
            (r.migrations, r.spawned, r.joined, r.child_migrations),
            (4, 1, 1, 1)
        );
        if count == 2 {
            assert_eq!(pair[1].view().borrow(R).unwrap().get(0), Ok(41));
        }
        assert!(pair.iter().all(Buffer::try_close));
    }
    ns
}
fn burst(n: usize) -> u128 {
    let code = Arc::new(
        Program {
            locals: vec![1],
            ops: vec![
                Submit {
                    local: 0,
                    how: Transfer::Copy,
                    accepted: 1,
                    rejected: 2,
                },
                Branch(0, 3),
                Cancel,
                End,
            ],
            ..Default::default()
        }
        .compile()
        .unwrap(),
    );
    let mut g = Group::new(Policy::All);
    let mut branches = vec![true; n];
    branches[n - 1] = false;
    let r = code
        .schedule(
            &mut g,
            vec![],
            Schedule {
                branches,
                capacity: n,
                ..Schedule::default()
            },
        )
        .unwrap();
    let now = Instant::now();
    let exits = g.run();
    let ns = now.elapsed().as_nanos();
    assert_eq!(exits.len(), n + 1);
    assert!(exits.into_iter().all(|e| e == Exit::Completed));
    let r = r.take().unwrap();
    assert_eq!((r.accepted, r.reclaimed, r.child_migrations), (n, 0, n));
    assert_eq!(r.execution.sent.len(), n);
    assert!(r.execution.sent.iter().all(|p| p.bytes() == [0]));
    ns
}
fn main() {
    if let Some(arg) = std::env::args().nth(1) {
        let n: usize = arg.parse().unwrap();
        assert!((1..=65536).contains(&n));
        println!("burst,{n},{}", burst(n));
        return;
    }
    println!("case,pair,checked_ns,optimized_ns");
    for (name, count) in [("private", 0), ("mixed", 1), ("external", 2)] {
        let c = compile(if count == 0 { Local(0) } else { Input(0) }, count == 2);
        for k in 0..18 {
            let mut times = [0, 0];
            for i in [k % 2, 1 - k % 2] {
                times[i] = sample(&c, count, [Checked, Optimized][i]);
            }
            if k >= 2 {
                println!("{name},{},{},{}", k - 1, times[0], times[1]);
            }
        }
    }
}
