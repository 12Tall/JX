use jx_concurrency_probe::{
    WaitError,
    buffer::{
        Access::{Read, Write},
        Buffer, Error, Phase,
    },
    handoff::{Outcome, Rejected, Rejection, Stop, Ticket, Transfer, submit},
};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, OnceLock, mpsc::sync_channel},
    thread,
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(5);

struct OnDrop(Option<Box<dyn FnOnce() + Send>>);
impl Transfer for OnDrop {}
impl Drop for OnDrop {
    fn drop(&mut self) {
        self.0.take().unwrap()();
    }
}
fn cleanup(f: impl FnOnce() + Send + 'static) -> OnDrop {
    OnDrop(Some(Box::new(f)))
}

#[test]
fn transfer_rejects_live_leases_rolls_back_on_full_and_invalidates_old_views() {
    let (tx, rx) = sync_channel(1);
    let owner = Buffer::new(b"abc");
    let old = owner.view();
    let alias = old.slice(1..2).unwrap();
    let writer = alias.borrow(Write).unwrap();
    let Err(Rejected(Rejection::Borrowed, owner)) = submit(&tx, owner) else {
        panic!("active writer")
    };
    writer.set(0, 7).unwrap();
    drop(writer);
    let pin = old.pin(Read).unwrap();
    let address = pin.address();
    let Err(Rejected(Rejection::Borrowed, owner)) = submit(&tx, owner) else {
        panic!("active pin")
    };
    pin.unpin();
    let occupied = submit(&tx, Buffer::new(b"busy")).unwrap();
    let Err(Rejected(Rejection::Full, owner)) = submit(&tx, owner) else {
        panic!("queue full")
    };
    assert_eq!(alias.borrow(Read).unwrap().get(0), Ok(7));
    drop(rx.recv().unwrap());
    assert_eq!(
        occupied.wait(LIMIT),
        Ok(Outcome::Stopped(Stop::QueueDropped))
    );
    let ticket = submit(&tx, owner).unwrap();
    assert!(matches!(old.borrow(Write), Err(Error::Transferred)));
    assert!(matches!(alias.pin(Read), Err(Error::Transferred)));
    assert!(rx.recv().unwrap().run(|b, _| {
        let pin = b.view().pin(Read).unwrap();
        assert_eq!(pin.address(), address);
        assert_eq!(pin.lease().get(1), Ok(7));
    }));
    assert_eq!(ticket.wait(LIMIT), Ok(Outcome::Completed));
    assert_eq!(old.phase(), Phase::Closed);
}

#[test]
fn submission_racing_queue_shutdown_has_exactly_one_owner() {
    use std::sync::Barrier;
    let gate = Barrier::new(2);
    let (shutdown, incoming) = sync_channel(1);
    thread::scope(|s| {
        let start = &gate;
        s.spawn(move || {
            while let Ok(rx) = incoming.recv() {
                start.wait();
                drop(rx);
            }
        });
        for _ in 0..500 {
            let owner = Buffer::new(b"a");
            let alias = owner.view();
            let (tx, rx) = sync_channel(1);
            shutdown.send(rx).unwrap();
            gate.wait();
            match submit(&tx, owner) {
                Ok(t) => {
                    assert_eq!(t.wait(LIMIT), Ok(Outcome::Stopped(Stop::QueueDropped)));
                    assert!(matches!(alias.borrow(Read), Err(Error::Transferred)));
                }
                Err(Rejected(Rejection::Disconnected, original)) => {
                    assert_eq!(alias.borrow(Read).unwrap().get(0), Ok(b'a'));
                    assert!(original.try_close());
                }
                Err(e) => panic!("unexpected rejection {e:?}"),
            }
            assert_eq!(alias.phase(), Phase::Closed);
        }
        drop(shutdown);
    });
}

#[test]
fn borrow_and_transfer_cannot_both_win() {
    use std::sync::Barrier;
    let (tx, rx) = sync_channel(1);
    let gate = Barrier::new(2);
    let (views, reader) = sync_channel::<jx_concurrency_probe::buffer::View>(1);
    thread::scope(|s| {
        let launch = &gate;
        s.spawn(move || {
            while let Ok(view) = reader.recv() {
                launch.wait();
                let lease = view.borrow(Write);
                if let Ok(w) = &lease {
                    w.set(0, 1).unwrap();
                }
                launch.wait();
                drop(lease);
                launch.wait();
            }
        });
        for _ in 0..500 {
            let owner = Buffer::new(&[0]);
            views.send(owner.view()).unwrap();
            gate.wait();
            let result = submit(&tx, owner);
            gate.wait();
            gate.wait();
            let (ticket, expected) = match result {
                Ok(t) => (t, 0),
                Err(Rejected(Rejection::Borrowed, b)) => (submit(&tx, b).unwrap(), 1),
                Err(e) => panic!("unexpected rejection: {e:?}"),
            };
            assert!(
                rx.recv()
                    .unwrap()
                    .run(|b, _| assert_eq!(b.view().borrow(Read).unwrap().get(0), Ok(expected)))
            );
            assert_eq!(ticket.wait(LIMIT), Ok(Outcome::Completed));
        }
        drop(views);
    });
}

#[test]
fn one_panicking_destructor_cannot_strand_siblings_on_disconnect() {
    let (tx, rx) = sync_channel(2);
    let owner = Buffer::new(b"x");
    let view = owner.view();
    let a = submit(&tx, cleanup(|| panic!("bad cleanup"))).unwrap();
    let b = submit(&tx, cleanup(move || drop(owner))).unwrap();
    drop(rx);
    assert_eq!(a.wait(Duration::ZERO), Ok(Outcome::Panicked));
    assert_eq!(
        b.wait(Duration::ZERO),
        Ok(Outcome::Stopped(Stop::QueueDropped))
    );
    assert_eq!(view.phase(), Phase::Closed);
}

#[test]
fn nested_panic_payload_is_disposed_before_publication_and_cannot_wait() {
    let (tx, rx) = sync_channel(2);
    let tickets = Arc::new(OnceLock::<[Ticket<OnDrop>; 2]>::new());
    let refs = tickets.clone();
    let (observed, result) = sync_channel(1);
    let first = submit(
        &tx,
        cleanup(move || {
            std::panic::panic_any(cleanup(move || {
                let [own, sibling] = refs.get().unwrap();
                observed
                    .send((own.wait(Duration::ZERO), sibling.wait(LIMIT)))
                    .unwrap();
                panic!("panic during error disposal");
            }));
        }),
    )
    .unwrap();
    let owner = Buffer::new(b"remaining");
    let view = owner.view();
    let second = submit(&tx, cleanup(move || drop(owner))).unwrap();
    tickets.set([first, second]).ok().unwrap();
    drop(rx);
    assert_eq!(
        result.recv_timeout(LIMIT).unwrap(),
        (Err(WaitError::SelfWait), Err(WaitError::DuringCleanup))
    );
    let [first, second] = tickets.get().unwrap();
    assert_eq!(first.wait(Duration::ZERO), Ok(Outcome::Panicked));
    assert_eq!(
        second.wait(Duration::ZERO),
        Ok(Outcome::Stopped(Stop::QueueDropped))
    );
    assert_eq!(view.phase(), Phase::Closed);
}

#[test]
fn unrelated_unwind_is_not_a_job_panic() {
    let (tx, rx) = sync_channel(1);
    let t = submit(&tx, ()).unwrap();
    assert!(
        catch_unwind(AssertUnwindSafe(move || {
            let _rx = rx;
            panic!("unrelated");
        }))
        .is_err()
    );
    assert_eq!(
        t.wait(Duration::ZERO),
        Ok(Outcome::Stopped(Stop::QueueDropped))
    );
}

#[test]
fn exit_reason_precedes_disposal_and_completion_follows_it() {
    let (tx, rx) = sync_channel(1);
    let (entered, until) = sync_channel(1);
    let (resume, go) = sync_channel(1);
    let t = submit(
        &tx,
        cleanup(move || {
            entered.send(()).unwrap();
            go.recv_timeout(LIMIT).unwrap();
        }),
    )
    .unwrap();
    let worker = thread::spawn(move || rx.recv().unwrap().run(|_, _| {}));
    until.recv_timeout(LIMIT).unwrap();
    assert_eq!(t.wait(Duration::ZERO), Err(WaitError::Timeout));
    assert!(!t.cancel());
    assert!(!t.expire());
    resume.send(()).unwrap();
    assert!(worker.join().unwrap());
    assert_eq!(t.wait(LIMIT), Ok(Outcome::Completed));
}

#[test]
fn cleanup_cannot_wait_for_another_queued_cleanup() {
    let (tx, rx) = sync_channel(2);
    let peer = Arc::new(OnceLock::<Ticket<OnDrop>>::new());
    let alias = peer.clone();
    let (observed, result) = sync_channel(1);
    let t = submit(
        &tx,
        cleanup(move || {
            observed.send(alias.get().unwrap().wait(LIMIT)).unwrap();
        }),
    )
    .unwrap();
    let second = submit(&tx, cleanup(|| {})).unwrap();
    peer.set(second).ok().unwrap();
    drop(rx);
    assert_eq!(
        result.recv_timeout(LIMIT).unwrap(),
        Err(WaitError::DuringCleanup)
    );
    for ticket in [&t, peer.get().unwrap()] {
        assert_eq!(
            ticket.wait(Duration::ZERO),
            Ok(Outcome::Stopped(Stop::QueueDropped))
        );
    }
}
