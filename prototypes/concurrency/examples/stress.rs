//! Run with an external timeout: a stalled probe must never count as a pass.
use jx_concurrency_probe::{
    buffer::{
        Access::{Read, Write},
        Buffer, Error, Phase,
    },
    handoff::{Job, Outcome, Stop, Ticket, Transfer, submit},
    locks::Cell,
    locks::sync,
};
use std::sync::{
    Arc, Barrier,
    atomic::{AtomicUsize, Ordering::SeqCst},
    mpsc::sync_channel,
};
use std::{thread, time::Duration};

#[derive(Debug)]
struct Payload<'a> {
    dropped: &'a AtomicUsize,
    id: usize,
}
impl Transfer for Payload<'_> {}
impl Drop for Payload<'_> {
    fn drop(&mut self) {
        self.dropped.fetch_add(1, SeqCst);
    }
}

fn handoffs(n: usize) {
    let dropped = AtomicUsize::new(0);
    let (work, queue) = sync_channel::<Job<Payload<'_>>>(1);
    let started = AtomicUsize::new(0);
    let gate = Barrier::new(3);
    let mut outcomes = [0usize; 3];
    thread::scope(|s| {
        let meet = &gate;
        let starts = &started;
        s.spawn(move || {
            for i in 0..n {
                let job = queue.recv().unwrap();
                meet.wait();
                job.run(|data, _| {
                    assert_eq!(i, data.id);
                    starts.fetch_add(1, SeqCst);
                });
            }
        });
        let senders = [false, true].map(|deadline| {
            let (tx, rx) = sync_channel::<Arc<Ticket<Payload<'_>>>>(1);
            s.spawn(move || {
                for _ in 0..n {
                    let ticket = rx.recv().unwrap();
                    meet.wait();
                    if deadline {
                        ticket.expire();
                    } else {
                        ticket.cancel();
                    }
                }
            });
            tx
        });
        for id in 0..n {
            let ticket = Arc::new(
                submit(
                    &work,
                    Payload {
                        id,
                        dropped: &dropped,
                    },
                )
                .unwrap(),
            );
            // Alternate the last signalled contender to avoid always giving
            // the same event the last arrival at the launch barrier.
            senders[id % 2].send(ticket.clone()).unwrap();
            senders[1 - id % 2].send(ticket.clone()).unwrap();
            let result = ticket.wait(Duration::from_secs(5)).unwrap();
            let bucket = match result {
                Outcome::Completed => 0,
                Outcome::Stopped(Stop::Cancel) => 1,
                Outcome::Stopped(Stop::Deadline) => 2,
                _ => panic!("unexpected outcome {result:?}"),
            };
            outcomes[bucket] += 1;
            assert_eq!(dropped.load(SeqCst), id + 1);
            assert!(!ticket.cancel());
            assert_eq!(ticket.wait(Duration::ZERO), Ok(result));
        }
    });
    assert_eq!(outcomes.iter().sum::<usize>(), n);
    assert!(outcomes[0] <= started.load(SeqCst));
    println!(
        "handoffs={n} completed={} cancelled={} deadline={} dropped={}",
        outcomes[0],
        outcomes[1],
        outcomes[2],
        dropped.load(SeqCst)
    );
}

fn close_races(n: usize) {
    let buffers: Vec<_> = (0..n).map(|_| Buffer::new(&[0])).collect();
    let gate = Barrier::new(4);
    let admitted = AtomicUsize::new(0);
    thread::scope(|s| {
        for role in 0..4 {
            let (buffers, gate, admitted) = (&buffers, &gate, &admitted);
            s.spawn(move || {
                for b in buffers {
                    let v = b.view();
                    gate.wait();
                    if role == 0 {
                        b.close();
                    } else {
                        let result = v.pin(if role == 1 { Write } else { Read });
                        match result {
                            Ok(p) => {
                                assert_ne!(v.phase(), Phase::Closed);
                                if role == 1 {
                                    p.lease().set(0, 1).unwrap();
                                } else {
                                    assert!(p.lease().get(0).unwrap() <= 1);
                                }
                                assert!(!b.try_close());
                                admitted.fetch_add(1, SeqCst);
                            }
                            Err(Error::Closed | Error::Conflict { .. }) => {}
                            _ => panic!("unexpected admission result"),
                        }
                    }
                    gate.wait();
                    assert_eq!(v.phase(), Phase::Closed);
                    assert!(matches!(v.borrow(Read), Err(Error::Closed)));
                }
            });
        }
    });
    println!(
        "close_races={n} admitted_pins={} closed={n}",
        admitted.load(SeqCst)
    );
}

fn transfers(n: usize) {
    let a = Cell::new(n as i64 * 4);
    let b = Cell::new(n as i64 * 4);
    let gate = Barrier::new(8);
    thread::scope(|s| {
        for i in 0..8 {
            let pair = if i % 2 == 0 { [&a, &b] } else { [&b, &a] };
            let gate = &gate;
            s.spawn(move || {
                gate.wait();
                for _ in 0..n {
                    sync(&pair, |v| {
                        *v[0] -= 1;
                        *v[1] += 1;
                        assert_eq!(*v[0] + *v[1], n as i64 * 8);
                    })
                    .unwrap();
                }
            });
        }
    });
    assert_eq!(
        sync(&[&a, &b], |v| (*v[0], *v[1])),
        Ok((n as i64 * 4, n as i64 * 4))
    );
    println!("transfers={} workers=8 conserved=true", n * 8);
}

fn main() {
    let n = std::env::args()
        .nth(1)
        .map_or(10_000, |s| s.parse().unwrap());
    assert!((1..=1_000_000).contains(&n));
    handoffs(n);
    close_races(n);
    transfers(n);
}
