//! Uncontended plumbing costs, not the throughput of a JX program. Both sides
//! perform the same useful work, but only the probe implements extra checks.
use jx_concurrency_probe::{
    buffer::{Access, Buffer},
    handoff::{Outcome, submit},
    locks::{Cell, sync},
};
use std::{
    hint::black_box,
    sync::{
        Mutex, RwLock,
        atomic::{AtomicU8, Ordering},
        mpsc::sync_channel,
    },
    time::{Duration, Instant},
};

fn timed(n: u64, mut op: impl FnMut(u64) -> u64) -> (u64, u128) {
    let start = Instant::now();
    let mut sum = 0;
    for i in 0..n {
        sum += black_box(op(black_box(i)));
    }
    (sum, start.elapsed().as_nanos())
}

fn compare(
    name: &str,
    n: u64,
    expected: u64,
    mut base: impl FnMut() -> (u64, u128),
    mut probe: impl FnMut() -> (u64, u128),
) {
    let mut results = [vec![], vec![]];
    for round in 0..22 {
        let pair = if round % 2 == 0 {
            [base(), probe()]
        } else {
            let p = probe();
            [base(), p]
        };
        for (index, (value, ns)) in pair.into_iter().enumerate() {
            assert_eq!(value, expected);
            if round >= 2 {
                results[index].push(ns);
            }
        }
        if round >= 2 {
            println!("{name},{},{n},{},{}", round - 1, pair[0].1, pair[1].1);
        }
    }
    let [a, b] = results.map(|mut times| {
        times.sort_unstable();
        (times[9] + times[10]) as f64 / (2. * n as f64)
    });
    eprintln!(
        "{name}: baseline {a:.2} ns/op, probe {b:.2} ns/op, delta {:+.2} ns/op",
        b - a
    );
}

fn main() {
    println!("case,pair,operations,baseline_ns,probe_ns");
    for (batch, n) in [(1, 100_000), (64, 20_000)] {
        let plain = RwLock::new([const { AtomicU8::new(3) }; 64]);
        let owner = Buffer::new(&[3; 64]);
        let view = owner.view();
        compare(
            &format!("read-{batch}"),
            n,
            3 * n * batch,
            || {
                timed(n, |_| {
                    let data = plain.try_read().unwrap();
                    (0..batch)
                        .map(|j| u64::from(data[j as usize].load(Ordering::Relaxed)))
                        .sum()
                })
            },
            || {
                timed(n, |_| {
                    let lease = view.borrow(Access::Read).unwrap();
                    (0..batch)
                        .map(|j| u64::from(lease.get(j as usize).unwrap()))
                        .sum()
                })
            },
        );
    }
    let n = 50_000;
    let (a, b) = (Mutex::new(n), Mutex::new(n));
    let (x, y) = (Cell::new(n), Cell::new(n));
    compare(
        "two-lock-transfer",
        n,
        n * n - n / 2,
        || {
            timed(n, |i| {
                let mut a = a.lock().unwrap();
                let mut b = b.lock().unwrap();
                if i % 2 == 0 {
                    *a -= 1;
                    *b += 1;
                } else {
                    *a += 1;
                    *b -= 1;
                }
                *a
            })
        },
        || {
            timed(n, |i| {
                let pair = if i % 2 == 0 { [&x, &y] } else { [&y, &x] };
                sync(&pair, |v| {
                    *v[0] -= 1;
                    *v[1] += 1;
                    *v[(i % 2) as usize]
                })
                .unwrap()
            })
        },
    );
    assert_eq!((*a.lock().unwrap(), *b.lock().unwrap()), (n, n));
    assert_eq!(sync(&[&x, &y], |v| (*v[0], *v[1])), Ok((n, n)));

    let (tx, rx) = sync_channel(1);
    let (work, queue) = sync_channel(1);
    compare(
        "queue-roundtrip",
        n,
        n * (n - 1) / 2,
        || {
            timed(n, |i| {
                tx.try_send(i).unwrap();
                rx.try_recv().unwrap()
            })
        },
        || {
            timed(n, |i| {
                let ticket = submit(&work, i).unwrap();
                let mut result = None;
                assert!(
                    queue
                        .try_recv()
                        .unwrap()
                        .run(|value, _| result = Some(*value))
                );
                assert_eq!(ticket.wait(Duration::ZERO), Ok(Outcome::Completed));
                result.unwrap()
            })
        },
    );
}
