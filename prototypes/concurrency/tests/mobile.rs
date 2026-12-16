use jx_concurrency_probe::WaitError;
use jx_concurrency_probe::buffer::{
    Access, Buffer, Error, MobileLease, MobilePin, Phase, TaskKey, View,
};
use jx_concurrency_probe::handoff::{Rejected, Rejection, submit};
use jx_concurrency_probe::locks::{Cell, sync};
use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Barrier};
use std::task::{Context, Poll, Wake, Waker};
use std::thread;

fn poll<F: Future>(future: Pin<&mut F>, waker: &Waker) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(waker))
}

fn require_send_static<T: Send + 'static>(value: T) -> T {
    value
}

#[derive(Default)]
struct WakeCount(AtomicUsize);

impl Wake for WakeCount {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn coroutine_carries_lease_and_pin_across_worker_migration() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<TaskKey>();
    let owner = Buffer::new(b"abc");
    let view = owner.view();
    let task = TaskKey::new();
    assert_eq!(task, task.clone());
    assert_ne!(task, TaskKey::new());
    let mut coroutine = Box::pin(require_send_static(async move {
        let lease: MobileLease = view
            .slice(0..1)
            .unwrap()
            .borrow_for(&task, Access::Write)
            .unwrap();
        let pin: MobilePin = view
            .slice(1..3)
            .unwrap()
            .pin_for(&task, Access::Read)
            .unwrap();
        let address = pin.address() as usize;
        let worker = thread::current().id();
        let mut yielded = false;
        poll_fn(|cx| {
            if std::mem::replace(&mut yielded, true) {
                Poll::Ready(())
            } else {
                cx.waker().wake_by_ref();
                Poll::Pending
            }
        })
        .await;
        assert_ne!(thread::current().id(), worker);
        assert_eq!(pin.address() as usize, address);
        assert_eq!(pin.lease().get(1), Ok(b'c'));
        assert_eq!(lease.set(0, 9), Ok(()));
        assert_eq!(lease.get(0), Ok(9));
        assert_eq!(
            view.closed_for(&task.clone()).await,
            Err(WaitError::SelfWait)
        );
        drop(lease);
        // Even a disjoint view detects a pin owned by this same task.
        assert_eq!(
            view.slice(0..0).unwrap().closed_for(&task).await,
            Err(WaitError::SelfWait)
        );
        pin.unpin();
        view.closed_for(&task).await
    }));
    assert_eq!(poll(coroutine.as_mut(), Waker::noop()), Poll::Pending);
    owner.close();
    assert_eq!(
        thread::spawn(move || poll(coroutine.as_mut(), Waker::noop()))
            .join()
            .unwrap(),
        Poll::Ready(Ok(()))
    );
}

struct ObserveClose(View, AtomicUsize);

impl Wake for ObserveClose {
    fn wake(self: Arc<Self>) {
        // This reacquires the registry. Wake must not run under its mutex.
        assert_eq!(self.0.phase(), Phase::Closed);
        self.1.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn distinct_callback_keeps_storage_live_until_actual_unpin() {
    let mut owner = Buffer::new(b"ab");
    let view = owner.view();
    let task = TaskKey::new();
    let callback = TaskKey::new();
    let local = view.slice(0..1).unwrap().borrow(Access::Read).unwrap();
    let pin = view
        .slice(1..2)
        .unwrap()
        .pin_for(&callback, Access::Write)
        .unwrap();
    assert_eq!(owner.grow(1), Err(Error::Borrowed));
    assert!(!owner.try_close());
    assert_eq!(view.phase(), Phase::Open);
    let observer = Arc::new(ObserveClose(view.clone(), AtomicUsize::new(0)));
    let waker = Waker::from(observer.clone());
    let mut wait = Box::pin(require_send_static(view.closed_for(&task)));
    assert_eq!(poll(wait.as_mut(), &waker), Poll::Pending);
    drop(local);
    drop(owner);
    assert_eq!(view.phase(), Phase::Closing);
    assert!(matches!(
        view.borrow_for(&task, Access::Read),
        Err(Error::Closed)
    ));
    assert_eq!(observer.1.load(Ordering::Relaxed), 0);
    thread::spawn(move || {
        assert_eq!(poll(wait.as_mut(), &waker), Poll::Pending);
        assert_eq!(pin.lease().set(0, 23), Ok(()));
        assert_eq!(pin.lease().get(0), Ok(23));
        pin.unpin();
        assert_eq!(poll(wait.as_mut(), &waker), Poll::Ready(Ok(())));
    })
    .join()
    .unwrap();
    assert_eq!(observer.1.load(Ordering::Relaxed), 1);
}

#[test]
fn mobile_admission_shares_conflicts_bounds_and_transfer_epoch() {
    let owner = Buffer::new(b"abc");
    let view = owner.view();
    let task = TaskKey::new();
    let middle = view.slice(1..2).unwrap();
    let legacy = middle.borrow(Access::Write).unwrap();
    assert!(matches!(
        view.pin_for(&task, Access::Read),
        Err(Error::Conflict { .. })
    ));
    drop(legacy);
    let lease = middle.borrow_for(&task, Access::Read).unwrap();
    assert_eq!(lease.get(0), Ok(b'b'));
    assert_eq!(lease.get(1), Err(Error::Bounds));
    assert_eq!(lease.get(usize::MAX), Err(Error::Bounds));
    assert_eq!(lease.set(0, 0), Err(Error::ReadOnly));
    assert!(matches!(
        view.borrow(Access::Write),
        Err(Error::Conflict { .. })
    ));
    let (tx, rx) = sync_channel(1);
    let Err(Rejected(Rejection::Borrowed, owner)) = submit(&tx, owner) else {
        panic!("live mobile lease must prevent transfer");
    };
    drop(lease);
    let write = middle.borrow_for(&task, Access::Write).unwrap();
    assert_eq!(write.set(1, 0), Err(Error::Bounds));
    assert_eq!(write.set(0, 28), Ok(()));
    drop(write);
    let _ticket = submit(&tx, owner).unwrap();
    assert!(matches!(
        view.borrow_for(&task, Access::Read),
        Err(Error::Transferred)
    ));
    assert!(rx.recv().unwrap().run(|owner, _| {
        let lease = owner.view().borrow_for(&task, Access::Read).unwrap();
        assert_eq!(lease.get(0), Ok(b'a'));
        assert_eq!(lease.get(1), Ok(28));
        assert_eq!(lease.get(2), Ok(b'c'));
    }));
    let mut closed = pin!(view.closed_for(&task));
    assert_eq!(poll(closed.as_mut(), Waker::noop()), Poll::Ready(Ok(())));
}

struct ReenterOnDrop(View);

impl Wake for ReenterOnDrop {
    fn wake(self: Arc<Self>) {
        panic!("stale waker was notified");
    }
}

impl Drop for ReenterOnDrop {
    fn drop(&mut self) {
        assert_eq!(self.0.phase(), Phase::Open);
    }
}

#[test]
fn repoll_replaces_waker_and_cancellation_unregisters_individual_waits() {
    let owner = Buffer::new(b"x");
    let view = owner.view();
    let task = TaskKey::new();
    let mut cancelled = Box::pin(view.closed_for(&task));
    let mut first = pin!(view.closed_for(&task));
    let mut second = pin!(view.closed_for(&task));
    let stale = Arc::new(ReenterOnDrop(view.clone()));
    let weak_stale = Arc::downgrade(&stale);
    let stale = Waker::from(stale);
    assert_eq!(poll(first.as_mut(), &stale), Poll::Pending);
    assert_eq!(poll(cancelled.as_mut(), &stale), Poll::Pending);
    drop(stale);
    let active = Arc::new(WakeCount::default());
    let waker = Waker::from(active.clone());
    assert_eq!(poll(first.as_mut(), &waker), Poll::Pending);
    assert_eq!(poll(first.as_mut(), &waker), Poll::Pending);
    assert_eq!(poll(second.as_mut(), &waker), Poll::Pending);
    assert_eq!(weak_stale.strong_count(), 1);
    drop(cancelled);
    assert!(weak_stale.upgrade().is_none());
    assert!(owner.try_close());
    assert_eq!(active.0.load(Ordering::Relaxed), 2);
    // Final close released both registrations even before either is polled.
    assert_eq!(Arc::strong_count(&active), 2);
    assert_eq!(poll(first.as_mut(), &waker), Poll::Ready(Ok(())));
    assert_eq!(poll(second.as_mut(), &waker), Poll::Ready(Ok(())));
}

#[test]
fn repoll_under_managed_locks_rejects_and_unregisters() {
    let owner = Buffer::new(b"x");
    let view = owner.view();
    let task = TaskKey::new();
    let mut wait = pin!(view.closed_for(&task));
    let count = Arc::new(WakeCount::default());
    let waker = Waker::from(count.clone());
    let cell = Cell::new(());
    assert_eq!(poll(wait.as_mut(), &waker), Poll::Pending);
    let result = sync(&[&cell], |_| poll(wait.as_mut(), &waker)).unwrap();
    assert_eq!(result, Poll::Ready(Err(WaitError::HoldingLocks)));
    assert_eq!(Arc::strong_count(&count), 2);
    owner.close();
    assert_eq!(count.0.load(Ordering::Relaxed), 0);
    sync(&[&cell], |_| {
        let mut closed = pin!(view.closed_for(&task));
        assert_eq!(
            poll(closed.as_mut(), &waker),
            Poll::Ready(Err(WaitError::HoldingLocks))
        );
    })
    .unwrap();
}

#[test]
fn repoll_rechecks_task_ownership_and_unregisters_on_self_wait() {
    let owner = Buffer::new(b"x");
    let view = owner.view();
    let task = TaskKey::new();
    let mut wait = pin!(view.closed_for(&task));
    let count = Arc::new(WakeCount::default());
    let waker = Waker::from(count.clone());
    assert_eq!(poll(wait.as_mut(), &waker), Poll::Pending);
    let lease = view.borrow_for(&task, Access::Read).unwrap();
    // Admission itself must prompt a repoll; final close cannot occur
    // while this task is suspended holding the lease.
    assert_eq!(count.0.load(Ordering::Relaxed), 1);
    assert_eq!(
        poll(wait.as_mut(), &waker),
        Poll::Ready(Err(WaitError::SelfWait))
    );
    assert_eq!(Arc::strong_count(&count), 2);
    owner.close();
    drop(lease);
    assert_eq!(count.0.load(Ordering::Relaxed), 1);
}

#[test]
fn final_unpin_racing_first_poll_never_loses_a_wake() {
    for _ in 0..100 {
        let owner = Buffer::new(b"x");
        let view = owner.view();
        let pin = view.pin_for(&TaskKey::new(), Access::Read).unwrap();
        let mut wait = pin!(view.closed_for(&TaskKey::new()));
        let count = Arc::new(WakeCount::default());
        let waker = Waker::from(count.clone());
        owner.close();
        let gate = Barrier::new(2);
        let first = thread::scope(|scope| {
            scope.spawn(|| {
                gate.wait();
                pin.unpin();
            });
            gate.wait();
            poll(wait.as_mut(), &waker)
        });
        match first {
            Poll::Pending => {
                assert_eq!(count.0.load(Ordering::Relaxed), 1);
                assert_eq!(poll(wait.as_mut(), &waker), Poll::Ready(Ok(())));
            }
            Poll::Ready(Ok(())) => assert_eq!(count.0.load(Ordering::Relaxed), 0),
            other => panic!("unexpected poll: {other:?}"),
        }
    }
}
