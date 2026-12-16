//! Pin ownership races with close. Run under an external timeout.
use jx_concurrency_probe::{
    buffer::{Access::Write, Error},
    runtime::{Exit, Fault, Group, Message, Policy},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
};

fn main() {
    let n: usize = std::env::args().nth(1).map_or(1000, |v| v.parse().unwrap());
    assert!((1..=10000).contains(&n));
    let sent = Arc::new(AtomicUsize::new(0));
    let busy = Arc::new(AtomicUsize::new(0));
    let reclaimed = Arc::new(AtomicUsize::new(0));
    for i in 0..n {
        let mut g = Group::new(Policy::All);
        let region = g.area("packet", b"data");
        let data = region.clone();
        let out = g.channel("offer", 0, 2);
        let inbox = out.clone();
        let (moved, rejected, ended) = (sent.clone(), busy.clone(), reclaimed.clone());
        let initialized = Arc::new(AtomicBool::new(false));
        let ready = initialized.clone();
        g.spawn(move |task| async move {
            let original = task.acquire(&data, 1..3, Write)?;
            task.write(&original, 0, i as u8)?;
            ready.store(true, SeqCst);
            if i % 2 == 0 {
                task.yield_now().await?;
            }
            match task.send(&out, &Message::Pin(original.clone())) {
                Ok(()) => {
                    moved.fetch_add(1, SeqCst);
                    assert_eq!(task.read(&original, 0), Err(Fault::Revoked));
                }
                Err(Fault::Buffer(Error::Closed)) => {
                    rejected.fetch_add(1, SeqCst);
                    assert_eq!(task.read(&original, 0)?, i as u8);
                    task.release(&original)?;
                    task.send(&out, &Message::Word(0))?;
                }
                Err(error) => return Err(error),
            }
            Ok(())
        });
        g.spawn(move |task| async move {
            while !initialized.load(SeqCst) {
                task.yield_now().await?;
            }
            task.close_area(&region, "shutdown", None).await?;
            assert!(task.try_close_area(&region)?);
            assert!(matches!(
                task.acquire(&region, 0..1, Write),
                Err(Fault::Buffer(Error::Closed))
            ));
            ended.fetch_add(1, SeqCst);
            Ok(())
        });
        g.spawn(move |task| async move {
            match task.receive(&inbox, "consume").await? {
                Message::Pin(loan) => {
                    task.yield_now().await?;
                    assert_eq!(task.read(&loan, 0)?, i as u8);
                    task.write(&loan, 1, 42)?;
                    // Exercise explicit return and automatic task-exit cleanup.
                    if i % 3 != 0 {
                        task.release(&loan)?;
                    }
                }
                Message::Word(n) => assert_eq!(n, 0),
            }
            Ok(())
        });
        assert_eq!(g.run(), [Exit::Completed, Exit::Completed, Exit::Completed]);
        assert_eq!(sent.load(SeqCst) + busy.load(SeqCst), i + 1);
        assert_eq!(reclaimed.load(SeqCst), i + 1);
    }
    println!(
        "races={n} moved={} rejected={} reclaimed={}",
        sent.load(SeqCst),
        busy.load(SeqCst),
        reclaimed.load(SeqCst)
    );
}
