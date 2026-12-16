//! Regression cases for custom futures, including poll/drop isolation.
use jx_concurrency_probe::{
    buffer::{Access, Buffer},
    graph::Mode,
    runtime::{Control, Exit, Fault, Group, Policy},
};
use std::{
    future::{pending, poll_fn},
    pin::{Pin, pin},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::channel,
    },
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

struct Forward(AtomicBool, Waker);
impl Wake for Forward {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Release);
        self.1.wake_by_ref();
    }
}

#[test]
fn join_wakes_the_nested_future_and_retains_its_own_result() {
    let mut g = Group::new(Policy::All);
    g.spawn(|t| async move {
        let mut first = pin!(t.join(&[2], Mode::All, "first"));
        let mut next = pin!(t.join_until(
            &[],
            Mode::Any,
            "next",
            Some(Instant::now() + Duration::from_secs(60))
        ));
        let mut forwarding: Option<Arc<Forward>> = None;
        poll_fn(|cx| {
            if let Some(inner) = &forwarding {
                assert!(inner.0.load(Ordering::Acquire));
                assert!(next.as_mut().poll(cx).is_pending());
                return first.as_mut().poll(cx);
            }
            let inner = Arc::new(Forward(AtomicBool::new(false), cx.waker().clone()));
            forwarding = Some(inner.clone());
            // Task 2 runs on our lane after this poll. A parent-only wake
            // would leave the nested future unaware of its own completion.
            first.as_mut().poll(&mut Context::from_waker(&inner.into()))
        })
        .await
    });
    for _ in 0..2 {
        g.spawn(|_| async { Ok(()) });
    }
    assert_eq!(g.run(), [Exit::Completed, Exit::Completed, Exit::Completed]);
}

#[test]
fn pending_close_cannot_be_polled_by_another_task_on_the_same_thread() {
    type Wait = Pin<Box<dyn Future<Output = Result<(), Fault>> + Send>>;
    let (tx, rx) = channel::<Wait>();
    let b = Buffer::new(b"a");
    let v = b.view();
    let mut g = Group::new(Policy::All);
    g.spawn(move |t| async move {
        let mut future: Wait = Box::pin(async move { t.closed(&v).await });
        poll_fn(|cx| {
            assert!(future.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        tx.send(future).unwrap();
        Ok(())
    });
    g.spawn(|_| async { Ok(()) });
    g.spawn(move |t| async move {
        let wait = rx.try_recv().unwrap();
        let _own = t.pin(&b.view(), Access::Read).unwrap();
        b.close();
        wait.await
    });
    assert_eq!(g.run(), [Exit::Completed, Exit::Completed, Exit::Panicked]);
}

struct Failed(Control);
impl Future for Failed {
    type Output = Result<(), Fault>;
    fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Self::Output> {
        Poll::Ready(Err(Fault::Error("fail")))
    }
}
impl Drop for Failed {
    fn drop(&mut self) {
        self.0.expire();
    }
}

#[test]
fn commit_failure_before_dropping_the_user_future() {
    let mut g = Group::new(Policy::FailFast);
    let ctl = g.control();
    g.spawn(move |_| Failed(ctl));
    g.spawn(|_| pending());
    assert_eq!(
        g.run(),
        [Exit::Failed(Fault::Error("fail")), Exit::Cancelled]
    );
}

struct Double;
impl Future for Double {
    type Output = Result<(), Fault>;
    fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Self::Output> {
        panic!("poll")
    }
}
impl Drop for Double {
    fn drop(&mut self) {
        panic!("drop");
    }
}

#[test]
fn poll_and_drop_panics_are_contained_separately() {
    let mut g = Group::new(Policy::All);
    g.spawn(|_| Double);
    g.spawn(|t| async move { t.join(&[0], Mode::All, "observer").await });
    assert_eq!(g.run(), [Exit::Panicked, Exit::Completed]);
}

#[test]
fn prestart_cancellation_disposes_captures_without_running_user_code() {
    let b = Buffer::new(b"captured");
    let view = b.view();
    let mut g = Group::new(Policy::All);
    g.spawn(move |_| async move {
        drop(b);
        panic!("body started")
    });
    g.control().cancel();
    assert_eq!(g.run(), [Exit::Cancelled]);
    assert_eq!(view.wait_closed(Duration::ZERO), Ok(()));
}

#[test]
fn one_panicking_close_waker_cannot_strand_the_following_task() {
    struct BadWake;
    impl Wake for BadWake {
        fn wake(self: Arc<Self>) {
            panic!("wake");
        }
    }
    let b = Buffer::new(b"x");
    let view = b.view();
    let mut bad = pin!(view.closed_for(&jx_concurrency_probe::buffer::TaskKey::new()));
    assert!(
        bad.as_mut()
            .poll(&mut Context::from_waker(&Arc::new(BadWake).into()))
            .is_pending()
    );
    let mut g = Group::new(Policy::All);
    g.spawn(move |t| async move { t.closed(&view).await });
    g.spawn(|_| async { Ok(()) });
    g.spawn(move |_| async move {
        b.close();
        Ok(())
    });
    assert_eq!(g.run(), [Exit::Completed, Exit::Completed, Exit::Completed]);
}
