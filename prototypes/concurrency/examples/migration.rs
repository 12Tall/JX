//! Run under an external timeout: a stalled scheduler is a test failure.
#![forbid(unsafe_code)]

use jx_concurrency_probe::{
    buffer::{Access, Buffer},
    graph::Mode,
    runtime::{Exit, Group, Policy, Task},
};
use std::{
    collections::HashSet,
    env,
    future::{pending, poll_fn},
    pin::pin,
    sync::{
        Arc, Barrier, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        mpsc,
    },
    task::Poll,
    thread::{self, ThreadId},
};

const DEFAULT_N: usize = 1_000;
const MAX_N: usize = 10_000;
const STEPS: usize = 4;
const WIDTH: usize = 4;
const STOP_BATCH: usize = 32;

fn word(i: usize, step: usize) -> [u8; WIDTH] {
    ((i * (STEPS + 1) + step + 1) as u32).to_le_bytes()
}

#[derive(Default)]
struct WriterAudit {
    cleanup: AtomicUsize,
    trace: OnceLock<([ThreadId; 2], usize)>,
}

fn migrations(n: usize) {
    let buffer = Buffer::new(&vec![0; n * WIDTH]);
    let view = buffer.view();
    let writers: Arc<[WriterAudit]> = (0..n).map(|_| WriterAudit::default()).collect();
    let arrived = Arc::new(AtomicUsize::new(0));
    let caller = thread::current().id();
    let mut g = Group::new(Policy::All);

    let ids: Vec<u64> = (1..=n as u64).collect();
    let (audit, whole) = (writers.clone(), view.clone());
    assert_eq!(
        g.spawn(move |t: Task| async move {
            t.join(&ids, Mode::All, "migration/writers").await?;
            // A join must not publish completion before deferred cleanup.
            for (i, writer) in audit.iter().enumerate() {
                assert_eq!(writer.cleanup.load(SeqCst), 1, "writer {i}");
            }
            let read = whole.borrow(Access::Read).unwrap();
            for i in 0..audit.len() {
                for (j, expected) in word(i, STEPS).into_iter().enumerate() {
                    assert_eq!(read.get(i * WIDTH + j).unwrap(), expected, "writer {i}");
                }
            }
            Ok(())
        }),
        0
    );

    for i in 0..n {
        let slot = view.slice(i * WIDTH..(i + 1) * WIDTH).unwrap();
        let (audit, cleanup, arrived) = (writers.clone(), writers.clone(), arrived.clone());
        assert_eq!(
            g.spawn(move |t: Task| async move {
                t.defer(move || {
                    cleanup[i].cleanup.fetch_add(1, SeqCst);
                });
                let lease = t.borrow(&slot, Access::Write).unwrap();
                for (j, byte) in word(i, 0).into_iter().enumerate() {
                    assert_eq!(lease.get(j).unwrap(), 0, "writer {i}");
                    lease.set(j, byte).unwrap();
                }

                let first = thread::current().id();
                let mut previous = first;
                let mut peer = None;
                let mut switches = 0;
                let mut step = 0;
                arrived.fetch_add(1, SeqCst);
                while step < STEPS {
                    // Wait cooperatively until all disjoint leases coexist.
                    // Count and verify these yields too, not just the fixed steps.
                    let advance = arrived.load(SeqCst) == n;
                    let mut yielding = pin!(t.yield_now());
                    let mut polls = 0;
                    poll_fn(|cx| {
                        polls += 1;
                        let state = yielding.as_mut().poll(cx);
                        assert!(
                            matches!((polls, &state), (1, Poll::Pending) | (2, Poll::Ready(_))),
                            "writer {i}: yield did not suspend exactly once"
                        );
                        state
                    })
                    .await?;
                    let current = thread::current().id();
                    assert_ne!(previous, current, "writer {i} did not migrate");
                    if current != first {
                        assert_eq!(*peer.get_or_insert(current), current, "writer {i}");
                    }
                    previous = current;
                    switches += 1;

                    for (j, expected) in word(i, step).into_iter().enumerate() {
                        assert_eq!(lease.get(j).unwrap(), expected, "writer {i}, step {step}");
                    }
                    if advance {
                        step += 1;
                        for (j, byte) in word(i, step).into_iter().enumerate() {
                            lease.set(j, byte).unwrap();
                        }
                    }
                }
                assert!(
                    audit[i]
                        .trace
                        .set(([first, peer.unwrap()], switches))
                        .is_ok()
                );
                Ok(())
            }),
            i as u64 + 1
        );
    }

    let exits = g.run();
    assert_eq!(exits.len(), n + 1);
    for (id, exit) in exits.iter().enumerate() {
        assert!(
            matches!(exit, Exit::Completed),
            "migration task {id} did not complete"
        );
    }
    assert_eq!(arrived.load(SeqCst), n);
    let mut workers = HashSet::new();
    let mut switches = 0;
    let mut cleanups = 0;
    for (i, audit) in writers.iter().enumerate() {
        let &(threads, count) = audit.trace.get().expect("missing writer trace");
        assert!(count >= STEPS, "writer {i}");
        workers.extend(threads);
        switches += count;
        let cleaned = audit.cleanup.load(SeqCst);
        assert_eq!(cleaned, 1, "writer {i}");
        cleanups += cleaned;
    }
    assert_eq!(workers.len(), 2);
    assert!(!workers.contains(&caller), "the caller polled a writer");
    assert!(buffer.try_close(), "a lease survived group exit");
    println!(
        "migration writers={n} completed={} joins=1 workers={} yields={switches} switches={switches} cleanups={cleanups}",
        exits.len(),
        workers.len(),
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    CancelFirst,
    ExpireFirst,
    Race,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    Cancel,
    Deadline,
}

#[derive(Default)]
struct TaskAudit {
    cleanup: AtomicUsize,
    ready_path: AtomicBool,
}

#[derive(Default)]
struct StopCounts {
    completed: usize,
    cancelled: usize,
    deadline: usize,
    ready_paths: usize,
    cleanups: usize,
}

fn stop_batch(pairs: usize, order: Order, counts: &mut StopCounts) {
    let tasks = 1 + 2 * pairs;
    let audit: Arc<[TaskAudit]> = (0..tasks).map(|_| TaskAudit::default()).collect();
    let release = Arc::new(AtomicBool::new(false));
    let (armed_tx, armed_rx) = mpsc::channel();
    let mut g = Group::new(Policy::All);

    let seed = audit.clone();
    assert_eq!(
        g.spawn(move |t: Task| async move {
            let cleanup = seed.clone();
            t.defer(move || {
                cleanup[0].cleanup.fetch_add(1, SeqCst);
            });
            seed[0].ready_path.store(true, SeqCst);
            Ok(())
        }),
        0
    );
    for id in 1..tasks {
        let (audit, release, armed) = (audit.clone(), release.clone(), armed_tx.clone());
        assert_eq!(
            g.spawn(move |t: Task| async move {
                let cleanup = audit.clone();
                t.defer(move || {
                    cleanup[id].cleanup.fetch_add(1, SeqCst);
                });
                t.join(&[0], Mode::All, "stop/seed").await?;
                assert_eq!(audit[0].cleanup.load(SeqCst), 1);
                t.yield_now().await?;

                // Unbounded send; no worker waits on a channel or a barrier.
                armed.send(()).unwrap();
                drop(armed);
                if id <= pairs {
                    while !release.load(SeqCst) {
                        t.yield_now().await?;
                    }
                    audit[id].ready_path.store(true, SeqCst);
                } else {
                    pending::<()>().await;
                    unreachable!("a parked task became ready");
                }
                Ok(())
            }),
            id as u64
        );
    }
    drop(armed_tx);
    let control = g.control();
    let launch = Barrier::new(3);
    let exits = thread::scope(|s| {
        if order == Order::Race {
            let launch = &launch;
            let cancel = control.clone();
            s.spawn(move || {
                launch.wait();
                cancel.cancel();
            });
            s.spawn(move || {
                launch.wait();
                control.expire();
            });
            s.spawn(move || {
                let armed = armed_rx.into_iter().count();
                launch.wait();
                release.store(true, SeqCst);
                assert_eq!(armed, 2 * pairs);
            });
        } else {
            s.spawn(move || {
                let armed = armed_rx.into_iter().count();
                // Keep the completion gate closed in the ordered controls.
                if order == Order::CancelFirst {
                    control.cancel();
                    control.expire();
                } else {
                    control.expire();
                    control.cancel();
                }
                assert_eq!(armed, 2 * pairs);
            });
        }
        g.run()
    });

    assert_eq!(exits.len(), tasks);
    let mut winner = match order {
        Order::CancelFirst => Some(Stop::Cancel),
        Order::ExpireFirst => Some(Stop::Deadline),
        Order::Race => None,
    };
    for (id, (exit, audit)) in exits.iter().zip(audit.iter()).enumerate() {
        let cleaned = audit.cleanup.load(SeqCst);
        assert_eq!(cleaned, 1, "stop task {id}");
        counts.cleanups += cleaned;
        let ready = audit.ready_path.load(SeqCst);
        if ready {
            counts.ready_paths += 1;
        }
        let stopped = match exit {
            Exit::Completed => {
                assert!(ready && id <= pairs, "unexpected completion for task {id}");
                assert!(
                    id == 0 || order == Order::Race,
                    "ordered task {id} completed"
                );
                counts.completed += 1;
                continue;
            }
            Exit::Cancelled => {
                counts.cancelled += 1;
                Stop::Cancel
            }
            Exit::Deadline => {
                counts.deadline += 1;
                Stop::Deadline
            }
            Exit::Failed(_) => panic!("stop task {id} failed"),
            Exit::Panicked => panic!("stop task {id} panicked"),
        };
        assert_ne!(id, 0, "the already joined seed was stopped");
        // The parked cohort guarantees a stop witness. Ready-path tasks may
        // either complete or observe the same winning stop as that cohort.
        assert_eq!(
            *winner.get_or_insert(stopped),
            stopped,
            "split stop at task {id}"
        );
    }
}

fn main() {
    let mut args = env::args().skip(1);
    let n = args.next().map_or(DEFAULT_N, |arg| {
        arg.parse::<usize>().expect("n must be a positive integer")
    });
    assert!(
        args.next().is_none() && (1..=MAX_N).contains(&n),
        "usage: migration [n: 1..={MAX_N}]"
    );

    migrations(n);
    let mut counts = StopCounts::default();
    stop_batch(1, Order::CancelFirst, &mut counts);
    stop_batch(1, Order::ExpireFirst, &mut counts);
    let racing_groups = n.div_ceil(STOP_BATCH);
    for start in (0..n).step_by(STOP_BATCH) {
        stop_batch((n - start).min(STOP_BATCH), Order::Race, &mut counts);
    }
    let tasks = 6 + 2 * n + racing_groups;
    assert_eq!(counts.cleanups, tasks);
    assert_eq!(counts.completed + counts.cancelled + counts.deadline, tasks);
    assert!((racing_groups + 2..=counts.ready_paths).contains(&counts.completed));
    println!(
        "stop ordered_groups=2 racing_groups={racing_groups} tasks={tasks} completed={} cancelled={} deadline={} ready_paths={} cleanups={}",
        counts.completed, counts.cancelled, counts.deadline, counts.ready_paths, counts.cleanups,
    );
}
