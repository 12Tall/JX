use jx_concurrency_probe::{
    WaitError,
    buffer::{
        Access::{Read, Write},
        Error,
    },
    graph::{
        Mode::{All, Any},
        Reject,
    },
    locks::{Cell, sync},
    runtime::{
        Exit, Fault, Group,
        Message::{self, Pin, Word},
        Policy,
    },
};
use std::{
    pin::pin,
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};

fn pin_message(message: Message) -> jx_concurrency_probe::runtime::Grant {
    let Pin(grant) = message else {
        panic!("missing grant")
    };
    grant
}

#[test]
fn close_channel_and_join_form_a_real_cycle_with_three_distinct_edges() {
    let mut group = Group::new(Policy::All);
    let region = group.area("bytes", b"x");
    let data = region.clone();
    let ch = group.channel("reply", 1, 0);
    group.spawn(move |t| async move {
        let _loan = t.acquire(&data, 0..1, Read)?;
        t.receive(&ch, "inbox").await?;
        Ok(())
    });
    group.spawn(|t| async move { t.join(&[2], All, "finish").await });
    // Task 2 starts on task 0's lane, after grant acquisition.
    group.spawn(move |t| async move { t.close_area(&region, "free", None).await });
    let results = group.run();
    let paths: Vec<_> = results
        .iter()
        .filter_map(|exit| match exit {
            Exit::Failed(Fault::Rejected(Reject::Deadlock(path))) => Some(path),
            _ => None,
        })
        .collect();
    assert_eq!(paths.len(), 1, "{results:?}");
    assert_eq!(paths[0].len(), 3);
    for edge in paths[0] {
        assert_eq!(edge.to, (edge.from + 1) % 3);
        assert_eq!(edge.site, ["inbox", "finish", "free"][edge.from as usize]);
        assert_eq!(
            edge.resource,
            Some(["reply", "join", "bytes"][edge.from as usize])
        );
    }
}

#[test]
fn alternative_completion_breaks_mixed_ring_before_holder_exits() {
    let mut g = Group::new(Policy::All);
    let bytes = g.area("resource", b"abc");
    let region = bytes.clone();
    let ack = g.channel("reply", 2, 1);
    let incoming = ack.clone();
    g.spawn(move |t| async move {
        let grant = t.acquire(&bytes, 0..3, Read)?;
        t.join(&[1, 3], Any, "alternative").await?;
        t.release(&grant)?;
        // Only the release, not this task exiting, can unblock close.
        t.join(&[1, 2], All, "acknowledged").await
    });
    g.spawn(move |t| async move {
        assert!(matches!(t.receive(&incoming, "channel").await?, Word(42)));
        Ok(())
    });
    g.spawn(move |t| async move {
        t.close_area(&region, "close", None).await?;
        t.send(&ack, &Word(42))?;
        // Sending, rather than task completion, must wake task 1.
        t.join(&[1], All, "after send").await
    });
    g.spawn(|t| async move { t.yield_now().await });
    assert!(g.run().iter().all(|exit| *exit == Exit::Completed));
}

#[test]
fn two_pin_transfers_preserve_address_and_never_restore_old_authority() {
    let mut g = Group::new(Policy::All);
    let area = g.area("area", b"abc");
    let dest = area.clone();
    let out = g.channel("out", 0, 1);
    let input = out.clone();
    let back = g.channel("back", 1, 0);
    let ret = back.clone();
    g.spawn(move |t| async move {
        let grant = t.acquire(&area, 1..3, Write)?;
        let alias = grant.clone();
        let addr = t.address(&grant)?;
        t.write(&grant, 0, 7)?;
        t.send(&out, &Pin(grant.clone()))?;
        assert_eq!(t.release(&alias), Err(Fault::Revoked));
        assert_eq!(t.read(&grant, 0), Err(Fault::Revoked));
        let returned = pin_message(t.receive(&ret, "return").await?);
        assert_eq!(t.address(&returned)?, addr);
        assert_eq!(t.read(&returned, 0)?, 8);
        assert_eq!(t.write(&alias, 0, 9), Err(Fault::Revoked));
        t.release(&returned)?;
        assert_eq!(t.release(&returned), Err(Fault::Revoked));
        assert!(t.try_close_area(&area)?);
        Ok(())
    });
    g.spawn(move |t| async move {
        let pin = pin_message(t.receive(&input, "borrow").await?);
        t.yield_now().await?;
        assert_eq!(t.read(&pin, 0)?, 7);
        assert_eq!(t.read(&pin, 2), Err(Fault::Buffer(Error::Bounds)));
        assert!(matches!(
            t.acquire(&dest, 0..2, Read),
            Err(Fault::Buffer(Error::Conflict { .. }))
        ));
        t.write(&pin, 0, 8)?;
        t.send(&back, &Pin(pin.clone()))?;
        assert_eq!(t.write(&pin, 0, 0), Err(Fault::Revoked));
        Ok(())
    });
    assert_eq!(g.run(), [Exit::Completed, Exit::Completed]);
}

#[test]
fn failed_publication_and_foreign_route_keep_the_original_permit() {
    let mut foreign = Group::new(Policy::All);
    let outside = foreign.channel("foreign", 0, 1);
    let mut g = Group::new(Policy::All);
    let area = g.area("area", b"x");
    let to = g.channel("late", 0, 1);
    g.spawn(move |t| async move {
        t.join(&[1], All, "already done").await?;
        let grant = t.acquire(&area, 0..1, Read)?;
        let msg = Pin(grant.clone());
        assert_eq!(t.send(&outside, &msg), Err(Fault::WrongGroup));
        assert_eq!(t.send(&to, &msg), Err(Fault::Disconnected));
        assert_eq!(t.read(&grant, 0)?, b'x');
        assert_eq!(t.write(&grant, 0, 1), Err(Fault::Buffer(Error::ReadOnly)));
        assert_eq!(
            t.close_area(&area, "self", None).await,
            Err(Fault::Wait(WaitError::SelfWait))
        );
        t.release(&grant)?;
        assert!(t.try_close_area(&area)?);
        Ok(())
    });
    g.spawn(|_| async { Ok(()) });
    assert_eq!(g.run(), [Exit::Completed, Exit::Completed]);
}

#[test]
fn receiver_exit_without_consuming_releases_queued_pin() {
    let mut g = Group::new(Policy::All);
    let area = g.area("area", b"a");
    let ch = g.channel("queued", 0, 2);
    g.spawn(move |t| async move {
        let grant = t.acquire(&area, 0..1, Write)?;
        t.send(&ch, &Pin(grant))?;
        assert_eq!(t.send(&ch, &Word(1)), Err(Fault::AlreadySent));
        t.close_area(&area, "drain", None).await?;
        assert!(t.try_close_area(&area)?);
        Ok(())
    });
    g.spawn(|_| async { Ok(()) });
    g.spawn(|_| async { Err(Fault::Error("no receive")) });
    assert_eq!(
        g.run(),
        [
            Exit::Completed,
            Exit::Completed,
            Exit::Failed(Fault::Error("no receive"))
        ]
    );
}

#[test]
fn distinct_progress_events_cannot_wake_the_wrong_receiver_or_close() {
    let mut g = Group::new(Policy::All);
    let area = g.area("bytes", b"12");
    let waiting = area.clone();
    let ch = g.channel("real", 0, 1);
    let other = g.channel("other", 0, 1);
    let recv = ch.clone();
    g.spawn(move |t| async move {
        let a = t.acquire(&area, 0..1, Read)?;
        let b = t.acquire(&area, 1..2, Read)?;
        t.yield_now().await?;
        t.send(&other, &Word(0))?;
        t.release(&a)?;
        t.yield_now().await?;
        t.send(&ch, &Word(33))?;
        t.release(&b)?;
        t.join(&[1, 2], All, "done").await
    });
    g.spawn(move |t| async move {
        assert!(matches!(t.receive(&recv, "message").await?, Word(33)));
        Ok(())
    });
    g.spawn(move |t| async move {
        t.close_area(&waiting, "close", None).await?;
        assert!(t.try_close_area(&waiting)?);
        Ok(())
    });
    assert_eq!(g.run(), [Exit::Completed, Exit::Completed, Exit::Completed]);
}

#[test]
fn unknown_endpoint_never_aliases_a_real_slot() {
    let mut g = Group::new(Policy::All);
    let unknown = 1u64 << 32;
    let send = g.channel("invalid target", 0, unknown);
    let recv = g.channel("invalid source", unknown, 0);
    g.spawn(move |t| async move {
        assert_eq!(t.send(&send, &Word(1)), Err(Fault::UnknownTask(unknown)));
        assert_eq!(
            t.receive(&recv, "invalid").await.unwrap_err(),
            Fault::UnknownTask(unknown)
        );
        assert_eq!(
            t.join(&[unknown], All, "invalid").await,
            Err(Fault::UnknownTask(unknown))
        );
        Ok(())
    });
    assert_eq!(g.run(), [Exit::Completed]);
}

#[test]
fn lock_guard_checks_before_closing_or_waiting_on_any_channel() {
    let mut g = Group::new(Policy::All);
    let area = g.area("a", b"x");
    let link = g.channel("link", 0, 0);
    g.spawn(move |t| async move {
        let indirect = || {
            let mut cx = Context::from_waker(Waker::noop());
            assert!(matches!(
                pin!(t.receive(&link, "locked")).poll(&mut cx),
                Poll::Ready(Err(Fault::Wait(WaitError::HoldingLocks)))
            ));
            assert_eq!(
                pin!(t.close_area(&area, "locked", None)).poll(&mut cx),
                Poll::Ready(Err(Fault::Wait(WaitError::HoldingLocks)))
            );
        };
        sync(&[&Cell::new(1)], |_| indirect()).unwrap();
        let grant = t.acquire(&area, 0..1, Read)?;
        t.release(&grant)?;
        // A timed wait on oneself has an escape, unlike an ordinary receive.
        assert!(matches!(
            t.receive_until(
                &link,
                "timed",
                Some(Instant::now() + Duration::from_millis(3))
            )
            .await,
            Err(Fault::Wait(WaitError::Timeout))
        ));
        t.send(&link, &Word(6))?;
        assert!(matches!(t.receive(&link, "after timeout").await?, Word(6)));
        Ok(())
    });
    assert_eq!(g.run(), [Exit::Completed]);
}
