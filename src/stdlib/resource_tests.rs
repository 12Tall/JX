use super::Buffer;
use std::rc::Rc;

#[test]
fn transfer_moves_the_allocation_and_never_links_generations() {
    let old = Buffer::new(1024).unwrap();
    let ptr = old.0.borrow().data.as_ptr();
    old.acquire(true).unwrap().write(1023, 42).unwrap();
    let mut current = old.clone();
    for _ in 0..1024 {
        let prev = current;
        current = prev.transfer().unwrap();
        assert_ne!(current, prev);
        assert_eq!(current.0.borrow().data.as_ptr(), ptr);
        assert_eq!(prev.0.borrow().data.capacity(), 0);
        assert_eq!(prev.state(), "transferred");
        assert!(!prev.close() && !prev.try_close());
        assert_eq!(prev.try_transfer(), prev);
        assert_eq!(prev.transfer().unwrap_err(), "buffer ownership transferred");
    }
    assert_eq!(current.acquire(false).unwrap().read(1023), Ok(42));
    let weak = Rc::downgrade(&current.0);
    drop(current);
    assert!(weak.upgrade().is_none());
    assert_eq!(old.state(), "transferred");
}

#[test]
fn failed_handoffs_neither_displace_leases_nor_start_closing() {
    for write in [false, true] {
        let b = Buffer::new(1).unwrap();
        let lease = b.acquire(write).unwrap();
        assert_eq!(
            b.transfer().unwrap_err(),
            "cannot transfer a borrowed buffer"
        );
        assert_eq!(b.try_transfer(), b);
        assert_eq!(b.state(), "open");
        assert_eq!(lease.read(0), Ok(0));
        assert!(!b.close());
        assert_eq!(b.transfer().unwrap_err(), "buffer is closing");
        assert_eq!(b.try_transfer(), b);
        assert!(lease.release());
        assert_eq!(b.transfer().unwrap_err(), "buffer is closed");
        assert_eq!(b.try_transfer(), b);
        assert!(b.close());
    }
}

#[test]
fn old_permit_cannot_release_a_successor_writer() {
    let b = Buffer::new(0).unwrap();
    let stale = b.acquire(true).unwrap();
    assert!(stale.release());
    let next = b.try_transfer();
    assert_ne!(next, b);
    let writer = next.acquire(true).unwrap();
    assert!(!stale.release());
    assert!(b.acquire(false).is_err());
    assert!(!next.try_close());
    assert!(writer.release());
    assert!(next.close());
    assert!(!b.close());
}

#[test]
fn aliases_revoke_a_single_permit_not_the_next_writer() {
    let b = Buffer::new(1).unwrap();
    let first = b.acquire(true).unwrap();
    let copy = first.clone();
    drop(first);
    assert!(!b.try_close());
    assert!(copy.release());
    let next = b.acquire(true).unwrap();
    assert!(!copy.release());
    drop(copy);
    assert!(b.acquire(false).is_err());
    assert!(!b.close());
    assert_eq!(next.write(0, 42), Ok(42));
    assert_eq!(next.read(0), Ok(42));
    drop(next);
    assert_eq!(b.state(), "closed");
    assert!(b.close() && b.try_close());
}

#[test]
fn read_admissions_only_finish_pending_close_on_final_drop() {
    let b = Buffer::new(0).unwrap();
    let a = b.acquire(false).unwrap();
    assert!(!b.try_close());
    let second = b.acquire(false).unwrap();
    assert!(!b.close());
    assert!(!b.try_close());
    drop(a);
    assert_eq!(b.state(), "closing");
    assert!(b.acquire(false).is_err());
    let copy = second.clone();
    drop(second);
    assert_eq!(b.state(), "closing");
    drop(copy);
    assert_eq!(b.state(), "closed");
    assert!(b.acquire(true).is_err());
}

#[test]
fn lease_keeps_storage_alive_without_a_buffer_binding() {
    let w = Buffer::new(1).unwrap().acquire(true).unwrap();
    assert_eq!(w.read(0), Ok(0));
    assert_eq!(w.write(0, i32::MIN), Ok(i32::MIN));
    assert_eq!(w.read(0), Ok(i32::MIN));
    assert!(w.release());
    assert!(w.read(0).is_err());
}
