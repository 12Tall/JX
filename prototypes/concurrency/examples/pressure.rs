//! Separate a dynamic range-registry workload from two-worker dispatch.
//! Each invocation verifies all values. Compare identical workloads across builds.
use jx_concurrency_probe::{
    buffer::{
        Access::{Read, Write},
        Buffer, TaskKey,
    },
    runtime::{Exit, Group, Message, Policy},
};
use std::time::Instant;

fn ranges(n: usize) {
    let buffer = Buffer::new(&vec![0; n]);
    let task = TaskKey::new();
    let views: Vec<_> = (0..n)
        .map(|i| {
            let at = (i * 4051) % n;
            buffer.view().slice(at..at + 1).unwrap()
        })
        .collect();
    let start = Instant::now();
    let mut permits = Vec::with_capacity(n);
    for (i, view) in views.iter().enumerate() {
        let writer = view.borrow_for(&task, Write).unwrap();
        writer.set(0, (i % 251) as u8).unwrap();
        permits.push(writer);
    }
    assert!(!buffer.try_close());
    for (i, writer) in permits.into_iter().enumerate() {
        assert_eq!(writer.get(0), Ok((i % 251) as u8));
    }
    let ns = start.elapsed().as_nanos();
    let read = buffer.view().borrow(Read).unwrap();
    for i in 0..n {
        assert_eq!(read.get((i * 4051) % n), Ok((i % 251) as u8));
    }
    println!("ranges,{n},{ns}");
}

fn messages(n: usize) {
    let mut g = Group::new(Policy::All);
    let channels: Vec<_> = (0..n)
        .map(|i| g.channel("value", (i + n) as u64, i as u64))
        .collect();
    for ch in &channels {
        let ch = ch.clone();
        g.spawn(move |t| async move {
            let Message::Word(word) = t.receive(&ch, "peer").await? else {
                panic!("missing word")
            };
            assert_eq!(word, t.id());
            Ok(())
        });
    }
    for ch in channels {
        g.spawn(move |t| async move { t.send(&ch, &Message::Word(t.id() - n as u64)) });
    }
    let start = Instant::now();
    let exits = g.run();
    let ns = start.elapsed().as_nanos();
    assert_eq!(exits.len(), 2 * n);
    assert!(exits.iter().all(|e| *e == Exit::Completed));
    println!("messages,{n},{ns}");
}
fn main() {
    let n: usize = std::env::args().nth(1).map_or(4096, |s| s.parse().unwrap());
    assert!(n.is_power_of_two() && (2..=16384).contains(&n));
    ranges(n);
    messages(n);
}
