use jx_concurrency_probe::{
    WaitError,
    buffer::{
        Access::{Read, Write},
        Buffer, Error, Phase, Site,
    },
    handoff::{Outcome, Rejected, Rejection, Stop, Transfer, submit},
    locks::{Cell, sync},
};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::SeqCst},
        mpsc::sync_channel,
    },
    thread,
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(5);

#[test]
fn overlapping_slices_and_exclusive_access_use_storage_identity() {
    let owner = Buffer::new(b"abcdef");
    let a = owner.view().slice(1..6).unwrap().slice(1..4).unwrap();
    let b = owner.view().slice(4..6).unwrap();
    let writer = a.borrow(Write).unwrap();
    writer.set(2, b'X').unwrap();
    assert_eq!(writer.get(3), Err(Error::Bounds));
    let Err(Error::Conflict {
        held: Site::Caller(held),
        requested: Site::Caller(requested),
    }) = b.borrow(Read)
    else {
        panic!("nested slices alias")
    };
    assert!(held.line() < requested.line());
    assert!(matches!(b.pin(Write), Err(Error::Conflict { .. })));
    assert!(matches!(a.slice(1..usize::MAX), Err(Error::Bounds)));
    assert!(a.slice(1..1).unwrap().borrow(Write).is_ok());
    drop(writer);
    let first = a.borrow(Read).unwrap();
    let second = b.borrow(Read).unwrap();
    assert_eq!(second.get(0), Ok(b'X'));
    assert_eq!(first.set(0, 1), Err(Error::ReadOnly));
    assert!(!owner.try_close());
    assert_eq!(a.phase(), Phase::Open);
    drop((first, second));
    assert!(owner.try_close());
    assert!(owner.try_close());
    owner.close();
    assert!(matches!(b.pin(Read), Err(Error::Closed)));
}

#[test]
fn failed_submission_returns_the_original_allocation_and_retry_commits() {
    let (tx, rx) = sync_channel(1);
    let first = submit(&tx, Box::new(123)).unwrap();
    let value = Box::new(456);
    let addr = std::ptr::from_ref(&*value);
    let Err(Rejected(Rejection::Full, rejected)) = submit(&tx, value) else {
        panic!("queue not full")
    };
    assert_eq!(addr, std::ptr::from_ref(&*rejected));
    assert!(first.cancel());
    assert!(
        !rx.recv()
            .unwrap()
            .run(|_, _| panic!("cancelled job started"))
    );
    let ticket = submit(&tx, rejected).unwrap();
    assert!(rx.recv().unwrap().run(|x, t| {
        assert_eq!(addr, std::ptr::from_ref(&**x));
        assert_eq!(**x, 456);
        assert_eq!(t.wait(Duration::ZERO), Err(WaitError::SelfWait));
    }));
    assert!(!ticket.expire());
    assert_eq!(ticket.wait(Duration::ZERO), Ok(Outcome::Completed));
    drop(rx);
    let Err(Rejected(Rejection::Disconnected, value)) = submit(&tx, Box::new(789)) else {
        panic!("receiver alive")
    };
    assert_eq!(*value, 789);
}

#[test]
fn cancellation_and_close_do_not_release_a_running_workers_pin() {
    let buffer = Buffer::new(b"hello");
    let view = buffer.view();
    let (tx, rx) = sync_channel(1);
    let ticket = submit(&tx, ()).unwrap();
    let borrowed = view.clone();
    let (ready_tx, ready_rx) = sync_channel(1);
    let (go_tx, go_rx) = sync_channel(1);
    let worker = thread::spawn(move || {
        rx.recv().unwrap().run(|_, task| {
            let view = borrowed;
            let p = view.pin(Read).unwrap();
            let addr = p.address();
            ready_tx.send(()).unwrap();
            go_rx.recv_timeout(LIMIT).unwrap();
            assert!(task.stop_requested());
            assert_eq!(p.address(), addr);
            assert_eq!(p.lease().get(1), Ok(b'e'));
            assert_eq!(view.wait_closed(Duration::ZERO), Err(WaitError::SelfWait));
            p.unpin();
        })
    });
    ready_rx.recv_timeout(LIMIT).unwrap();
    assert_eq!(ticket.wait(Duration::ZERO), Err(WaitError::Timeout));
    assert!(!ticket.stop_requested());
    assert!(ticket.expire());
    assert!(!ticket.cancel());
    buffer.close();
    assert_eq!(view.phase(), Phase::Closing);
    assert!(!buffer.try_close());
    assert!(matches!(view.borrow(Read), Err(Error::Closed)));
    assert_eq!(view.wait_closed(Duration::ZERO), Err(WaitError::Timeout));
    assert_eq!(ticket.wait(Duration::ZERO), Err(WaitError::Timeout));
    go_tx.send(()).unwrap();
    assert_eq!(view.wait_closed(LIMIT), Ok(()));
    assert_eq!(ticket.wait(LIMIT), Ok(Outcome::Stopped(Stop::Deadline)));
    assert!(worker.join().unwrap());
}

#[test]
fn queued_callback_after_close_can_only_finish_its_previously_admitted_work() {
    let owner = Buffer::new(b"x");
    let view = owner.view();
    let (ready, registered) = sync_channel(1);
    let (fire, callback) = sync_channel(1);
    let late = view.clone();
    let worker = thread::spawn(move || {
        let pending = late.pin(Read).unwrap();
        ready.send(pending.address() as usize).unwrap();
        callback.recv_timeout(LIMIT).unwrap();
        assert!(matches!(late.pin(Read), Err(Error::Closed)));
        let observed = (pending.address() as usize, pending.lease().get(0).unwrap());
        pending.unpin();
        assert!(matches!(late.borrow(Read), Err(Error::Closed)));
        observed
    });
    let address = registered.recv_timeout(LIMIT).unwrap();
    drop(owner);
    assert_eq!(view.wait_closed(Duration::ZERO), Err(WaitError::Timeout));
    fire.send(()).unwrap();
    assert_eq!(worker.join().unwrap(), (address, b'x'));
    assert_eq!(view.wait_closed(LIMIT), Ok(()));
}

#[derive(Debug)]
struct Counted(Arc<AtomicUsize>);
impl Transfer for Counted {}
impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_add(1, SeqCst);
    }
}

#[test]
fn prestart_cancel_disconnection_and_unwind_each_dispose_once() {
    let dropped = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = sync_channel(2);
    let payload = || Counted(dropped.clone());
    let first = submit(&tx, payload()).unwrap();
    assert!(first.cancel());
    assert_eq!(
        first.wait(Duration::ZERO),
        Ok(Outcome::Stopped(Stop::Cancel))
    );
    assert_eq!(dropped.load(SeqCst), 1);
    drop(rx.recv().unwrap());
    let second = submit(&tx, payload()).unwrap();
    let job = rx.recv().unwrap();
    assert!(catch_unwind(AssertUnwindSafe(|| job.run(|_, _| panic!("worker error")))).is_err());
    assert_eq!(second.wait(Duration::ZERO), Ok(Outcome::Panicked));
    assert_eq!(dropped.load(SeqCst), 2);
    let last = submit(&tx, payload()).unwrap();
    drop(rx);
    assert_eq!(
        last.wait(Duration::ZERO),
        Ok(Outcome::Stopped(Stop::QueueDropped))
    );
    assert_eq!(dropped.load(SeqCst), 3);
}

#[test]
fn indirect_managed_waits_are_refused_under_sync() {
    let buffer = Buffer::new(&[]);
    let (tx, _rx) = sync_channel(1);
    let t = submit(&tx, 42).unwrap();
    let indirect = || {
        assert_eq!(
            buffer.view().wait_closed(LIMIT),
            Err(WaitError::HoldingLocks)
        );
        assert_eq!(t.wait(LIMIT), Err(WaitError::HoldingLocks));
    };
    sync(&[&Cell::new(1)], |_| indirect()).unwrap();
    assert_eq!(t.wait(Duration::ZERO), Err(WaitError::Timeout));
}
