use jx_concurrency_probe::{
    WaitError,
    buffer::{
        Access::{Read, Write},
        Buffer, Error, Phase,
    },
    graph::{
        Mode::{All, Any},
        Reject,
    },
    locks::{self, Cell},
    runtime::{Exit, Fault, Group, Policy},
};
use std::{
    future::{pending, poll_fn},
    pin::pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        mpsc::channel,
    },
    task::{Context, Poll, Waker},
    thread,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(5);

#[test]
fn migrated_pin_keeps_identity_and_self_wait_is_logical() {
    let owner = Buffer::new(b"hello");
    let observer = owner.view();
    let mut group = Group::new(Policy::All);
    group.spawn(move |t| async move {
        let view = owner.view();
        let pin = t.pin(&view, Write).unwrap();
        let address = pin.address() as usize;
        let first = thread::current().id();
        owner.close();
        t.yield_now().await?;
        assert_ne!(first, thread::current().id());
        assert_eq!(pin.address() as usize, address);
        assert_eq!(t.closed(&view).await, Err(Fault::Wait(WaitError::SelfWait)));
        assert_eq!(view.wait_closed(LIMIT), Err(WaitError::OnWorker));
        pin.lease().set(0, 12).unwrap();
        pin.unpin();
        t.closed(&view).await
    });
    assert_eq!(group.run(), [Exit::Completed]);
    assert_eq!(observer.phase(), Phase::Closed);
}

#[test]
fn same_lane_different_task_is_not_self_and_close_wakes_a_migrated_waiter() {
    let owner = Buffer::new(b"ab");
    let view = owner.view();
    let started = Arc::new(AtomicBool::new(false));
    let ready = started.clone();
    let mut g = Group::new(Policy::All);
    g.spawn(move |t| async move {
        let lease = t.borrow(&owner.view(), Read).unwrap();
        owner.close();
        while !started.load(SeqCst) {
            t.yield_now().await?;
        }
        assert_eq!(lease.get(0), Ok(b'a'));
        Ok(())
    });
    g.spawn(|_| async { Ok(()) });
    g.spawn(move |t| async move {
        let first = thread::current().id();
        let mut wait = pin!(t.closed(&view));
        poll_fn(|cx| {
            assert!(wait.as_mut().poll(cx).is_pending());
            ready.store(true, SeqCst);
            Poll::Ready(())
        })
        .await;
        // Force this poll to return Pending without registering a second wake.
        let mut parked = false;
        poll_fn(|cx| {
            if !parked {
                parked = true;
                return Poll::Pending;
            }
            wait.as_mut().poll(cx)
        })
        .await?;
        assert_ne!(thread::current().id(), first);
        Ok(())
    });
    assert_eq!(g.run(), [Exit::Completed, Exit::Completed, Exit::Completed]);
}

#[test]
fn mandatory_cycle_is_rejected_with_join_sources_without_a_watchdog_escape() {
    let mut g = Group::new(Policy::All);
    for id in 0..3 {
        g.spawn(move |t| async move {
            t.join(&[(id + 1) % 3], All, ["a", "b", "c"][id as usize])
                .await
        });
    }
    let exits = g.run();
    assert_eq!(exits.iter().filter(|e| **e == Exit::Completed).count(), 2);
    let fault = exits.iter().find(|e| **e != Exit::Completed).unwrap();
    let Exit::Failed(Fault::Rejected(Reject::Deadlock(path))) = fault else {
        panic!("{fault:?}")
    };
    assert_eq!(path.len(), 3);
    for edge in path {
        assert_eq!(edge.to, (edge.from + 1) % 3);
        assert_eq!(edge.site, ["a", "b", "c"][edge.from as usize]);
        assert_eq!(edge.resource, Some("join"));
    }
}

#[test]
fn alternate_completion_and_abandoned_registration_are_not_cycles() {
    let mut g = Group::new(Policy::All);
    g.spawn(|t| async move {
        {
            let mut abandoned = pin!(t.join(&[2], All, "old"));
            poll_fn(|cx| {
                assert!(abandoned.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
        }
        t.join(&[1, 2], Any, "alternative").await?;
        t.join(&[1, 2, 2], All, "remaining").await
    });
    g.spawn(|t| async move { t.join(&[0], All, "back").await });
    g.spawn(|t| async move { t.yield_now().await });
    // After the alternative, waiting for 1 would be a real cycle. The caller
    // handles it by letting the blocked peer finish instead.
    let exits = g.run();
    assert_eq!(exits[2], Exit::Completed);
    assert!(exits.iter().any(|v| matches!(v,Exit::Failed(Fault::Rejected(Reject::Deadlock(path))) if path.iter().any(|edge|edge.site=="remaining") && !path.iter().any(|edge|edge.site=="alternative"))));
}

#[test]
fn a_timed_escape_breaks_the_join_cycle_and_retires_the_timer() {
    let mut g = Group::new(Policy::All);
    g.spawn(|t| async move {
        assert_eq!(
            t.join_until(
                &[1],
                All,
                "timed",
                Some(Instant::now() + Duration::from_millis(5))
            )
            .await,
            Err(Fault::Wait(WaitError::Timeout))
        );
        assert_eq!(t.join(&[9], All, "bad").await, Err(Fault::UnknownTask(9)));
        Ok(())
    });
    g.spawn(|t| async move { t.join(&[0], All, "back").await });
    assert_eq!(g.run(), [Exit::Completed, Exit::Completed]);
}

#[test]
fn fail_fast_requests_stop_but_runs_rollback_in_reverse_before_return() {
    let mut group = Group::new(Policy::FailFast);
    let log = Arc::new(Mutex::new(Vec::new()));
    let armed = Arc::new(AtomicBool::new(false));
    let (marker, events) = (armed.clone(), log.clone());
    group.spawn(move |t| async move {
        let (a, b) = (events.clone(), events.clone());
        t.defer(move || a.lock().unwrap().push(1));
        t.errdefer(move || b.lock().unwrap().push(2));
        t.defer(move || events.lock().unwrap().push(3));
        marker.store(true, SeqCst);
        pending().await
    });
    group.spawn(move |t| async move {
        while !armed.load(SeqCst) {
            t.yield_now().await?;
        }
        Err(Fault::Error("early"))
    });
    assert_eq!(
        group.run(),
        [Exit::Cancelled, Exit::Failed(Fault::Error("early"))]
    );
    assert_eq!(*log.lock().unwrap(), [3, 2, 1]);
}

#[test]
fn all_preserves_failures_and_normal_exit_skips_rollback() {
    let mut g = Group::new(Policy::All);
    for e in ["a", "b"] {
        g.spawn(move |_| async move { Err(Fault::Error(e)) });
    }
    g.spawn(|t| async move {
        t.errdefer(|| panic!("should not roll back"));
        t.join(&[0, 1], All, "collect").await
    });
    assert_eq!(
        g.run(),
        [
            Exit::Failed(Fault::Error("a")),
            Exit::Failed(Fault::Error("b")),
            Exit::Completed
        ]
    );
}

#[test]
fn cancelled_body_drops_before_callback_but_cleanup_and_group_wait_for_ack() {
    struct Dropped(std::sync::mpsc::Sender<()>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.send(()).unwrap();
        }
    }
    let owner = Buffer::new(b"abc");
    let observer = owner.view();
    let v = observer.clone();
    let mut g = Group::new(Policy::All);
    let control = g.control();
    let (ready, issued) = channel();
    let (resume, late) = channel();
    let (released, body_gone) = channel();
    let (cleaned, cleanup) = channel();
    g.spawn(move |t| async move {
        let _guard = Dropped(released);
        let after = v.clone();
        t.defer(move || cleaned.send(after.phase()).unwrap());
        t.issue(&v, Read, move |p| {
            let ptr = p.address() as usize;
            ready.send(()).unwrap();
            late.recv_timeout(LIMIT).unwrap();
            assert_eq!(p.address() as usize, ptr);
            assert_eq!(p.lease().get(2), Ok(b'c'));
        })
        .unwrap();
        pending().await
    });
    let group = thread::spawn(move || g.run());
    issued.recv_timeout(LIMIT).unwrap();
    control.expire();
    body_gone.recv_timeout(LIMIT).unwrap();
    owner.close();
    assert_eq!(observer.phase(), Phase::Closing);
    assert!(matches!(observer.borrow(Read), Err(Error::Closed)));
    assert!(cleanup.try_recv().is_err());
    assert!(!group.is_finished());
    resume.send(()).unwrap();
    assert_eq!(cleanup.recv_timeout(LIMIT).unwrap(), Phase::Closed);
    assert_eq!(group.join().unwrap(), [Exit::Deadline]);
}

#[test]
fn callback_failure_stops_pending_owner_even_in_collect_all_mode() {
    let b = Buffer::new(b"abc");
    let v = b.view();
    let mut g = Group::new(Policy::All);
    g.spawn(move |t| async move {
        t.issue(&v, Read, |_| panic!("callback")).unwrap();
        pending().await
    });
    g.spawn(|t| async move { t.join(&[0], All, "callback").await });
    assert_eq!(g.run(), [Exit::Panicked, Exit::Completed]);
    assert!(b.try_close());
}

#[test]
fn duplicate_wakes_are_coalesced_and_cleanup_panics_do_not_skip_peers() {
    let mut g = Group::new(Policy::All);
    let (send, recv) = channel();
    let cleaned = Arc::new(AtomicUsize::new(0));
    let seen = cleaned.clone();
    g.spawn(move |t| async move {
        t.defer(move || {
            seen.fetch_add(1, SeqCst);
        });
        t.defer(|| panic!("cleanup"));
        let mut count = 0;
        poll_fn(|cx| {
            count += 1;
            if count == 1 {
                send.send(cx.waker().clone()).unwrap();
                for _ in 0..100 {
                    cx.waker().wake_by_ref();
                }
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        })
        .await;
        assert_eq!(count, 2);
        Ok(())
    });
    g.spawn(|t| async move { t.join(&[0], All, "observer").await });
    assert_eq!(g.run(), [Exit::Panicked, Exit::Completed]);
    recv.recv().unwrap().wake();
    assert_eq!(cleaned.load(SeqCst), 1);
}

#[test]
fn managed_await_under_sync_rejected_even_when_indirect() {
    let mut g = Group::new(Policy::All);
    g.spawn(|t| async move {
        let indirect = || {
            let mut cx = Context::from_waker(Waker::noop());
            for poll in [
                pin!(t.yield_now()).poll(&mut cx),
                pin!(t.join(&[0], Any, "locked")).poll(&mut cx),
            ] {
                assert_eq!(poll, Poll::Ready(Err(Fault::Wait(WaitError::HoldingLocks))));
            }
        };
        locks::sync(&[&Cell::new(0)], |_| indirect()).unwrap();
        Ok(())
    });
    assert_eq!(g.run(), [Exit::Completed]);
}
