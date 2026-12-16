#![cfg(target_os = "linux")]

use jx_concurrency_probe::{
    buffer::{Access, Buffer, Error, Phase},
    runtime::{Exit, Group, Policy},
};
use std::{
    future::{Future, poll_fn},
    io::{ErrorKind, Read, Write},
    os::unix::net::UnixStream,
    pin::Pin,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(5);
const IO_LIMIT: Duration = Duration::from_secs(15);

fn deadline() -> Option<Instant> {
    Some(Instant::now() + IO_LIMIT)
}

struct Dropped(Sender<()>);
impl Drop for Dropped {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

struct UnexpectedWake;
impl Wake for UnexpectedWake {
    fn wake(self: Arc<Self>) {
        panic!("stale waker");
    }
}

struct GateWake(Waker, Mutex<Receiver<()>>);
impl Wake for GateWake {
    fn wake(self: Arc<Self>) {
        self.0.wake_by_ref();
        self.1.lock().unwrap().recv_timeout(WAIT).unwrap();
    }
}

#[test]
fn bounded_read_wakes_latest_registration_but_cleanup_waits_for_callback() {
    let (stream, mut peer) = UnixStream::pair().unwrap();
    let owner = Buffer::new(&[b'.'; 4099]);
    let view = owner.view().slice(1..4099).unwrap();
    let (parked, is_parked) = channel();
    let (release, hold) = channel();
    let (read, outcome) = channel();
    let (cleaned, cleanup) = channel();
    let mut g = Group::new(Policy::All);
    g.spawn(move |task| async move {
        task.defer(move || cleaned.send(()).unwrap());
        let mut request = task.read_stream(stream, &view, 4098, deadline()).unwrap();
        let mut hold = Some(hold);
        let n = poll_fn(|cx| {
            if let Some(hold) = hold.take() {
                let old = Arc::new(UnexpectedWake);
                let weak = Arc::downgrade(&old);
                let old = Waker::from(old);
                assert!(
                    Pin::new(&mut request)
                        .poll(&mut Context::from_waker(&old))
                        .is_pending()
                );
                let latest = Waker::from(Arc::new(GateWake(cx.waker().clone(), Mutex::new(hold))));
                assert!(
                    Pin::new(&mut request)
                        .poll(&mut Context::from_waker(&latest))
                        .is_pending()
                );
                drop(old);
                assert!(weak.upgrade().is_none());
                Poll::Pending
            } else {
                Pin::new(&mut request).poll(cx)
            }
        })
        .await
        .unwrap();
        assert!(!request.cancel(), "completion won the commit race");
        read.send(n).unwrap();
        Ok(())
    });
    g.spawn(|_| async { Ok(()) });
    // Task 2 runs on task 0's initial lane after task 0's Pending poll.
    g.spawn(move |_| async move {
        parked.send(()).unwrap();
        Ok(())
    });
    let group = thread::spawn(move || g.run());
    is_parked.recv_timeout(WAIT).unwrap();
    assert!(matches!(
        owner.view().slice(1..2).unwrap().borrow(Access::Read),
        Err(Error::Conflict { .. })
    ));
    assert!(
        owner
            .view()
            .slice(0..1)
            .unwrap()
            .borrow(Access::Write)
            .is_ok()
    );
    peer.write_all(&[b'x'; 4097]).unwrap();
    let n = outcome.recv_timeout(WAIT).unwrap();
    assert!((1..=4096).contains(&n));
    assert!(!owner.try_close());
    assert!(cleanup.try_recv().is_err());
    assert!(!group.is_finished());
    release.send(()).unwrap();
    assert_eq!(
        group.join().unwrap(),
        [Exit::Completed, Exit::Completed, Exit::Completed]
    );
    cleanup.try_recv().unwrap();
    let bytes = owner.view().borrow(Access::Read).unwrap();
    for i in 0..4099 {
        assert_eq!(
            bytes.get(i).unwrap(),
            if (1..=n).contains(&i) { b'x' } else { b'.' }
        );
    }
}

#[test]
fn parked_parent_cancels_and_unregisters_before_late_kernel_delivery() {
    let (stream, mut peer) = UnixStream::pair().unwrap();
    let mut probe = stream.try_clone().unwrap();
    let owner = Buffer::new(b"old");
    let view = owner.view();
    let dest = view.clone();
    let (parked, is_parked) = channel();
    let (dropped, body_gone) = channel();
    let (cleaned, cleanup) = channel();
    let (registered, registration) = channel();
    let mut g = Group::new(Policy::All);
    let control = g.control();
    g.spawn(move |task| async move {
        let _guard = Dropped(dropped);
        let after = dest.clone();
        task.defer(move || cleaned.send(after.phase()).unwrap());
        let mut request = task.read_stream(stream, &dest, 3, deadline()).unwrap();
        let wake = Arc::new(UnexpectedWake);
        let weak = Arc::downgrade(&wake);
        let mut waker = Some(Waker::from(wake));
        poll_fn(|_| {
            let waker = waker.take().expect("unexpected second poll");
            assert!(
                Pin::new(&mut request)
                    .poll(&mut Context::from_waker(&waker))
                    .is_pending()
            );
            drop(waker);
            registered.send(weak.clone()).unwrap();
            Poll::Pending
        })
        .await
    });
    g.spawn(|_| async { Ok(()) });
    g.spawn(move |_| async move {
        parked.send(()).unwrap();
        Ok(())
    });
    let group = thread::spawn(move || g.run());
    is_parked.recv_timeout(WAIT).unwrap();
    let weak = registration.try_recv().unwrap();
    assert!(weak.upgrade().is_some());
    control.cancel();
    body_gone.recv_timeout(WAIT).unwrap();
    assert!(weak.upgrade().is_none());
    owner.close();
    assert_eq!(view.phase(), Phase::Closing);
    assert!(cleanup.try_recv().is_err());
    assert!(!group.is_finished());
    peer.write_all(b"n").unwrap();
    assert_eq!(cleanup.recv_timeout(WAIT).unwrap(), Phase::Closed);
    assert_eq!(group.join().unwrap()[0], Exit::Cancelled);
    // No one but the callback read this direction. It consumed the late
    // delivery; the cloned descriptor was only an observer after group exit.
    probe.set_nonblocking(true).unwrap();
    assert_eq!(
        probe.read(&mut [0]).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
}

#[test]
fn explicit_cancel_preserves_pin_and_discards_late_bytes() {
    let (stream, mut peer) = UnixStream::pair().unwrap();
    let (cancelled, is_cancelled) = channel();
    let owner = Buffer::new(b"old");
    let view = owner.view();
    let dest = view.clone();
    let mut g = Group::new(Policy::All);
    g.spawn(move |task| async move {
        let mut req = task.read_stream(stream, &dest, 3, deadline()).unwrap();
        assert!(req.cancel());
        assert!(!req.cancel());
        assert!(
            Pin::new(&mut req)
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        cancelled.send(()).unwrap();
        assert_eq!(req.await.unwrap_err().kind(), ErrorKind::Interrupted);
        Ok(())
    });
    let group = thread::spawn(move || g.run());
    is_cancelled.recv_timeout(WAIT).unwrap();
    assert!(!owner.try_close());
    assert!(matches!(
        view.borrow(Access::Read),
        Err(Error::Conflict { .. })
    ));
    peer.write_all(b"new").unwrap();
    assert_eq!(group.join().unwrap(), [Exit::Completed]);
    let bytes = view.borrow(Access::Read).unwrap();
    assert_eq!(
        [
            bytes.get(0).unwrap(),
            bytes.get(1).unwrap(),
            bytes.get(2).unwrap()
        ],
        *b"old"
    );
}

#[test]
fn reports_eof_kernel_error_and_io_deadlines() {
    let (eof, peer) = UnixStream::pair().unwrap();
    drop(peer);
    let (mut reset, peer) = UnixStream::pair().unwrap();
    // On Linux, closing a Unix stream with unread input resets its peer.
    reset.write_all(b"unread").unwrap();
    drop(peer);
    let (idle, _idle_peer) = UnixStream::pair().unwrap();
    let (expired, mut expired_peer) = UnixStream::pair().unwrap();
    expired_peer.write_all(b"already queued").unwrap();
    let elapsed = Instant::now();
    let mut g = Group::new(Policy::All);
    g.spawn(move |task| async move {
        let owner = Buffer::new(b".");
        let view = owner.view();
        assert_eq!(
            task.read_stream(eof, &view, 1, None)
                .unwrap()
                .await
                .unwrap(),
            0
        );
        // Use distinct buffers: awaiting a result does not promise unpin.
        for (stream, at, expected) in [
            (reset, None, ErrorKind::ConnectionReset),
            (expired, Some(elapsed), ErrorKind::TimedOut),
            (
                idle,
                Some(Instant::now() + Duration::from_millis(100)),
                ErrorKind::TimedOut,
            ),
        ] {
            let dest = Buffer::new(b".");
            let req = task.read_stream(stream, &dest.view(), 1, at).unwrap();
            assert_eq!(req.await.unwrap_err().kind(), expected);
        }
        Ok(())
    });
    assert_eq!(g.run(), [Exit::Completed]);
}
