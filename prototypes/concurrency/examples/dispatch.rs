//! Repeated forced worker migrations. Time the same workload on two builds;
//! group startup and joining are included, group construction is not.
use jx_concurrency_probe::runtime::{Exit, Group, Policy};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Instant,
};

fn main() {
    const TASKS: usize = 128;
    const STEPS: usize = 256;
    let completed = Arc::new(AtomicUsize::new(0));
    let mut group = Group::new(Policy::All);
    for _ in 0..TASKS {
        let completed = completed.clone();
        group.spawn(move |task| async move {
            let mut previous = thread::current().id();
            for _ in 0..STEPS {
                task.yield_now().await?;
                let here = thread::current().id();
                assert_ne!(here, previous);
                previous = here;
            }
            completed.fetch_add(1, Ordering::Relaxed);
            Ok(())
        });
    }
    let start = Instant::now();
    let exits = group.run();
    let ns = start.elapsed().as_nanos();
    assert_eq!(exits.len(), TASKS);
    assert!(exits.iter().all(|exit| exit == &Exit::Completed));
    assert_eq!(completed.load(Ordering::Relaxed), TASKS);
    println!("{TASKS},{STEPS},{ns}");
}
