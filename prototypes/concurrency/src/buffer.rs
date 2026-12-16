//! Range leases on movable storage. The registry is shared by all aliases;
//! resource admission and close have a single serialization point.
//!
//! A scheduler should allocate one [`TaskKey`] per coroutine, reuse it after
//! migration, and use the `_for` methods consistently. Drop that task's
//! permits before awaiting final close. For independent callback work, admit
//! a pin with a separate key and pass the pin itself to the callback; a stop
//! request does not release that pin. Use a scheduler waker to resume a pending
//! close wait, and drop the future on cancellation. A wake already claimed by
//! final close can still race with cancellation.
//!
//! Self-wait checks cover only permits in the calling identity model (task or
//! thread), not general dependency cycles. The async wait has no built-in
//! timeout. Pin addresses are for identity tests, not a foreign-memory ABI.
use crate::handoff::{self, Job, Rejected, Rejection, Ticket, Transfer};
use crate::{WaitError, locks};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::future::Future;
use std::marker::PhantomData;
use std::ops::Range;
use std::panic::Location;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};
use std::thread::{self, ThreadId};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

impl Access {
    pub(crate) fn conflicts(self, a: &Range<usize>, other: Self, b: &Range<usize>) -> bool {
        (self == Self::Write || other == Self::Write)
            && !a.is_empty()
            && !b.is_empty()
            && a.start < b.end
            && b.start < a.end
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Site {
    Caller(&'static Location<'static>),
    Instruction(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Closed,
    Transferred,
    Borrowed,
    Capacity,
    Bounds,
    ReadOnly,
    Conflict { held: Site, requested: Site },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Open,
    Closing,
    Closed,
}

/// A logical task identity, independent of the worker polling that task.
/// Create one per task, then clone/reuse it across polls and worker migration.
/// Independent external work should have its own key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskKey(u64);

impl TaskKey {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // `try_update` is not available on Rust 1.88.
        #[allow(deprecated)]
        let id = NEXT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .expect("task IDs exhausted");
        Self(id)
    }
}

impl Default for TaskKey {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(PartialEq, Eq)]
enum Owner {
    Thread(ThreadId),
    Task(u64),
}

struct Holder {
    id: u64,
    owner: Owner,
    range: Range<usize>,
    access: Access,
    site: Site,
}

// Relaxed atomic bytes keep this model safe even if the admission algorithm
// has a bug. Synchronization across leases comes from the registry mutex.
type Storage = Pin<Box<[AtomicU8]>>;
struct State {
    epoch: Arc<()>,
    phase: Phase,
    data: Option<Arc<Storage>>,
    next_id: u64,
    holders: Vec<Holder>,
    // Only populated for large, nonempty, disjoint write leases. A read
    // or empty range falls back to the general overlapping-interval logic.
    writes: Option<BTreeMap<usize, usize>>,
    waiters: Vec<(u64, u64, Option<Waker>)>,
}

impl State {
    #[inline(never)]
    fn conflict(&self, range: &Range<usize>, access: Access) -> Option<&Holder> {
        if let Some(writes) = &self.writes {
            // Every indexed interval is exclusive and intervals are disjoint.
            // If the last start before our end doesn't overlap, none can.
            let (_, &index) = writes.range(..range.end).next_back()?;
            let h = &self.holders[index];
            return access.conflicts(range, h.access, &h.range).then_some(h);
        }
        self.holders
            .iter()
            .find(|h| access.conflicts(range, h.access, &h.range))
    }

    const THRESHOLD: usize = 32;
    #[inline(never)]
    fn update_index(&mut self) {
        let index = self.holders.len() - 1;
        let holder = &self.holders[index];
        let exclusive = |h: &Holder| h.access == Access::Write && !h.range.is_empty();
        if !exclusive(holder) {
            self.writes = None;
        } else if let Some(writes) = &mut self.writes {
            writes.insert(holder.range.start, index);
        } else if self.holders.iter().all(exclusive) {
            let entries = self.holders.iter().enumerate();
            self.writes = Some(entries.map(|(i, h)| (h.range.start, i)).collect());
        }
    }

    #[inline(never)]
    fn remove(&mut self, start: usize, id: u64) {
        if let Some(writes) = &mut self.writes {
            let index = writes.remove(&start).unwrap();
            assert_eq!(self.holders[index].id, id);
            self.holders.swap_remove(index);
            if let Some(moved) = self.holders.get(index) {
                *writes.get_mut(&moved.range.start).unwrap() = index;
            }
            if self.holders.len() < Self::THRESHOLD / 2 {
                self.writes = None;
            }
        } else {
            let index = self.holders.iter().position(|h| h.id == id).unwrap();
            self.holders.swap_remove(index);
        }
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = id.checked_add(1).expect("buffer registry IDs exhausted");
        id
    }

    fn remove_waiter(&mut self, registration: &mut Option<u64>) -> Option<Waker> {
        let id = registration.take()?;
        // Final close may already have taken the whole list.
        let index = self.waiters.iter().position(|(entry, _, _)| *entry == id)?;
        self.waiters.swap_remove(index).2
    }
}

struct Core {
    state: Mutex<State>,
    closed: Condvar,
}

impl Core {
    fn finish_if_idle(&self, state: MutexGuard<'_, State>) {
        if state.phase == Phase::Closing && state.holders.is_empty() {
            self.finish_close(state);
        }
    }

    #[cold]
    fn finish_close(&self, mut state: MutexGuard<'_, State>) {
        // All lease copies have been dropped before returning their permits.
        drop(state.data.take());
        state.phase = Phase::Closed;
        let waiters = std::mem::take(&mut state.waiters);
        drop(state);
        self.closed.notify_all();
        for (_, _, waker) in waiters {
            if let Some(waker) = waker {
                handoff::cleanup(|| waker.wake());
            }
        }
    }
}

/// The owner controls closing. Views have no right to close the storage.
pub struct Buffer(View);

#[derive(Clone)]
pub struct View {
    core: Arc<Core>,
    epoch: Arc<()>,
    range: Range<usize>,
}

impl Buffer {
    pub fn new(bytes: &[u8]) -> Self {
        let data: Box<[_]> = bytes.iter().copied().map(AtomicU8::new).collect();
        let epoch = Arc::new(());
        let state = State {
            epoch: epoch.clone(),
            phase: Phase::Open,
            data: Some(Arc::new(Box::into_pin(data))),
            next_id: 0,
            holders: vec![],
            writes: None,
            waiters: vec![],
        };
        Self(View {
            epoch,
            core: Arc::new(Core {
                state: Mutex::new(state),
                closed: Condvar::new(),
            }),
            range: 0..bytes.len(),
        })
    }

    pub fn view(&self) -> View {
        self.0.clone()
    }

    /// A growth may relocate storage. Even a lease on an unrelated prefix
    /// forbids it. Unborrowed views keep their old bounds, never an address.
    pub fn grow(&mut self, extra: usize) -> Result<(), Error> {
        let mut state = self.0.core.state.lock().unwrap();
        if state.phase != Phase::Open {
            return Err(Error::Closed);
        }
        if extra == 0 {
            return Ok(());
        }
        if !state.holders.is_empty() {
            return Err(Error::Borrowed);
        }
        let old = state.data.as_ref().unwrap();
        let len = old.len().checked_add(extra).ok_or(Error::Capacity)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).map_err(|_| Error::Capacity)?;
        bytes.extend(old.iter().map(|b| AtomicU8::new(b.load(Ordering::Relaxed))));
        bytes.resize_with(len, || AtomicU8::new(0));
        state.data = Some(Arc::new(Box::into_pin(bytes.into_boxed_slice())));
        self.0.range.end = len;
        Ok(())
    }

    /// Stop admission, without waiting for outstanding users.
    pub fn close(&self) {
        let mut state = self.0.core.state.lock().unwrap();
        if state.phase == Phase::Open {
            state.phase = Phase::Closing;
            self.0.core.finish_if_idle(state);
        }
    }

    /// Busy leaves the state unchanged. Already closed counts as success.
    pub fn try_close(&self) -> bool {
        let mut state = self.0.core.state.lock().unwrap();
        if !state.holders.is_empty() {
            return false;
        }
        if state.phase == Phase::Open {
            state.phase = Phase::Closing;
            self.0.core.finish_if_idle(state);
        }
        true
    }
}

impl Transfer for Buffer {
    fn transfer(mut self, tx: &SyncSender<Job<Self>>) -> Result<Ticket<Self>, Rejected<Self>> {
        // Serialize admission with publication. Even a worker that starts
        // immediately cannot access storage before the new epoch is installed.
        let core = self.0.core.clone();
        let mut state = core.state.lock().unwrap();
        if state.phase != Phase::Open {
            return Err(Rejected(Rejection::Closed, self));
        }
        if !state.holders.is_empty() {
            return Err(Rejected(Rejection::Borrowed, self));
        }
        let next = Arc::new(());
        self.0.epoch = next.clone();
        match handoff::enqueue(tx, self) {
            Ok(ticket) => {
                state.epoch = next;
                Ok(ticket)
            }
            Err(Rejected(reason, mut original)) => {
                original.0.epoch = state.epoch.clone();
                Err(Rejected(reason, original))
            }
        }
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.close();
    }
}

impl View {
    pub fn slice(&self, range: Range<usize>) -> Result<Self, Error> {
        if range.start > range.end || range.end > self.range.len() {
            return Err(Error::Bounds);
        }
        let start = self.range.start;
        Ok(Self {
            core: self.core.clone(),
            epoch: self.epoch.clone(),
            range: start + range.start..start + range.end,
        })
    }

    pub fn phase(&self) -> Phase {
        self.core.state.lock().unwrap().phase
    }

    #[track_caller]
    pub fn borrow(&self, access: Access) -> Result<Lease, Error> {
        self.borrow_at(access, Site::Caller(Location::caller()))
    }

    pub(crate) fn borrow_at(&self, access: Access, site: Site) -> Result<Lease, Error> {
        self.admit(None, access, site)
            .map(|inner| Lease(inner, PhantomData))
    }

    /// Borrow for a logical task rather than the current worker thread.
    #[track_caller]
    pub fn borrow_for(&self, task: &TaskKey, access: Access) -> Result<MobileLease, Error> {
        self.borrow_for_at(task, access, Site::Caller(Location::caller()))
    }

    pub(crate) fn borrow_for_at(
        &self,
        task: &TaskKey,
        access: Access,
        site: Site,
    ) -> Result<MobileLease, Error> {
        self.admit(Some(task), access, site)
            .map(|inner| MobileLease(inner, PhantomData))
    }

    fn admit(
        &self,
        task: Option<&TaskKey>,
        access: Access,
        site: Site,
    ) -> Result<LeaseInner, Error> {
        let mut state = self.core.state.lock().unwrap();
        if !Arc::ptr_eq(&state.epoch, &self.epoch) {
            return Err(Error::Transferred);
        }
        if state.phase != Phase::Open {
            return Err(Error::Closed);
        }
        if !state.holders.is_empty()
            && let Some(h) = state.conflict(&self.range, access)
        {
            return Err(Error::Conflict {
                held: h.site,
                requested: site,
            });
        }
        let id = state.alloc_id();
        state.holders.push(Holder {
            id,
            owner: match task {
                Some(task) => Owner::Task(task.0),
                None => Owner::Thread(thread::current().id()),
            },
            range: self.range.clone(),
            access,
            site,
        });
        if state.holders.len() == State::THRESHOLD + 1 || state.writes.is_some() {
            state.update_index();
        }
        let lease = LeaseInner {
            data: state.data.as_ref().unwrap().clone(),
            permit: Permit {
                core: self.core.clone(),
                start: self.range.start,
                id,
            },
            len: self.range.len(),
            access,
        };
        // Another branch of a future may have already parked on this close.
        // Prompt it to re-check ownership without executing a waker under lock.
        if let Some(task) = task
            && !state.waiters.is_empty()
        {
            let wake: Vec<_> = state
                .waiters
                .iter_mut()
                .filter(|(_, owner, _)| *owner == task.0)
                .filter_map(|(_, _, waker)| waker.take())
                .collect();
            drop(state);
            for waker in wake {
                handoff::cleanup(|| waker.wake());
            }
        }
        Ok(lease)
    }

    /// An explicit pin owns a distinct lease. A simulated foreign caller must
    /// retain the token until it has stopped using the address.
    #[track_caller]
    pub fn pin(&self, access: Access) -> Result<Pinned, Error> {
        self.borrow(access).map(Pinned)
    }

    /// Pin on behalf of `task` until the work actually stops. Moving the pin
    /// does not change its task; acquire it with a separate key for independent
    /// callback work, before closing stops admission.
    #[track_caller]
    pub fn pin_for(&self, task: &TaskKey, access: Access) -> Result<MobilePin, Error> {
        self.borrow_for(task, access).map(MobilePin)
    }

    /// Wait asynchronously for final close. The future owns its inputs,
    /// registers on poll, and unregisters if dropped while pending.
    /// Self-wait checks use this task's mobile permits, not thread-local ones.
    /// Like `wait_closed`, this observes the backing buffer even after transfer.
    pub fn closed_for(
        &self,
        task: &TaskKey,
    ) -> impl Future<Output = Result<(), WaitError>> + Send + 'static + use<> {
        CloseWait {
            view: self.clone(),
            task: task.clone(),
            registration: None,
        }
    }

    /// Blocking wait for thread-local users; it cannot infer who owns a mobile
    /// permit. Use `closed_for` with the owning task key in mobile code.
    pub fn wait_closed(&self, timeout: Duration) -> Result<(), WaitError> {
        if locks::in_sync() {
            return Err(WaitError::HoldingLocks);
        }
        let state = self.core.state.lock().unwrap();
        let me = Owner::Thread(thread::current().id());
        if state.holders.iter().any(|h| h.owner == me) {
            return Err(WaitError::SelfWait);
        }
        if state.phase == Phase::Closed {
            return Ok(());
        }
        if handoff::in_cleanup() {
            return Err(WaitError::DuringCleanup);
        }
        if crate::runtime::on_worker() {
            return Err(WaitError::OnWorker);
        }
        let (state, _) = self
            .core
            .closed
            .wait_timeout_while(state, timeout, |s| s.phase != Phase::Closed)
            .unwrap();
        if state.phase == Phase::Closed {
            Ok(())
        } else {
            Err(WaitError::Timeout)
        }
    }
}

struct CloseWait {
    view: View,
    task: TaskKey,
    registration: Option<u64>,
}

impl CloseWait {
    fn unregister(&mut self) {
        if self.registration.is_some() {
            let removed = {
                let mut state = self.view.core.state.lock().unwrap();
                state.remove_waiter(&mut self.registration)
            };
            drop(removed);
        }
    }
}

impl Future for CloseWait {
    type Output = Result<(), WaitError>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        if locks::in_sync() {
            this.unregister();
            return Poll::Ready(Err(WaitError::HoldingLocks));
        }
        // Waker clone, drop and wake can run arbitrary code. Keep all three
        // outside the registry lock; only compare/move the wakers inside it.
        let waker = cx.waker().clone();
        let mut state = this.view.core.state.lock().unwrap();
        let owner = Owner::Task(this.task.0);
        let ready = if state.holders.iter().any(|h| h.owner == owner) {
            Some(Err(WaitError::SelfWait))
        } else if state.phase == Phase::Closed {
            Some(Ok(()))
        } else if handoff::in_cleanup() {
            Some(Err(WaitError::DuringCleanup))
        } else {
            None
        };
        if let Some(result) = ready {
            let removed = state.remove_waiter(&mut this.registration);
            drop(state);
            drop(removed);
            return Poll::Ready(result);
        }
        if let Some(id) = this.registration {
            let (_, _, old) = state
                .waiters
                .iter_mut()
                .find(|(entry, _, _)| *entry == id)
                .unwrap();
            if !old.as_ref().is_some_and(|old| old.will_wake(&waker)) {
                let old = old.replace(waker);
                drop(state);
                drop(old);
            }
        } else {
            let id = state.alloc_id();
            state.waiters.push((id, this.task.0, Some(waker)));
            this.registration = Some(id);
        }
        Poll::Pending
    }
}

impl Drop for CloseWait {
    fn drop(&mut self) {
        self.unregister();
    }
}

struct Permit {
    core: Arc<Core>,
    start: usize,
    id: u64,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut state = self.core.state.lock().unwrap();
        if state.holders.len() == 1 && state.holders[0].id == self.id {
            state.holders.pop();
        } else {
            state.remove(self.start, self.id);
        }
        self.core.finish_if_idle(state);
    }
}

struct LeaseInner {
    // Field drop order matters: release the storage reference before notifying
    // the last-lease waiter. Never expose an Arc to the storage to callers.
    data: Arc<Storage>,
    permit: Permit,
    len: usize,
    access: Access,
}

impl LeaseInner {
    #[inline]
    fn byte(&self, index: usize) -> Result<&AtomicU8, Error> {
        // Check the relative index without reconstructing a checked subslice
        // per byte. Safe indexing still checks the backing allocation, and the
        // validated range ensures the addition cannot overflow.
        if index >= self.len {
            return Err(Error::Bounds);
        }
        Ok(&self.data[self.permit.start + index])
    }

    #[inline]
    fn get(&self, index: usize) -> Result<u8, Error> {
        Ok(self.byte(index)?.load(Ordering::Relaxed))
    }

    #[inline]
    fn set(&self, index: usize, byte: u8) -> Result<(), Error> {
        if self.access != Access::Write {
            return Err(Error::ReadOnly);
        }
        self.byte(index)?.store(byte, Ordering::Relaxed);
        Ok(())
    }

    fn address(&self) -> *const AtomicU8 {
        self.data.as_ptr().wrapping_add(self.permit.start)
    }
}

// Thread-local permits cannot migrate; mobile permits can move, but cannot
// be used simultaneously through shared references from multiple workers.
pub struct Lease(LeaseInner, PhantomData<Rc<()>>);

impl Lease {
    #[inline]
    pub fn get(&self, index: usize) -> Result<u8, Error> {
        self.0.get(index)
    }

    #[inline]
    pub fn set(&self, index: usize, byte: u8) -> Result<(), Error> {
        self.0.set(index, byte)
    }
}

/// A lease that can migrate with its task (`Send` but not `Sync`).
///
/// ```compile_fail
/// use jx_concurrency_probe::buffer::MobileLease;
/// fn require_sync<T: Sync>() {}
/// require_sync::<MobileLease>();
/// ```
pub struct MobileLease(LeaseInner, PhantomData<Cell<()>>);

// A scoped child may share an existing read admission even if close has
// already begun. Consume the mobile token; never expose write authority.
#[derive(Clone)]
pub(crate) struct ScopedRead(Arc<LeaseInner>);
impl ScopedRead {
    pub(crate) fn first(&self) -> u8 {
        self.0.get(0).expect("validated nonempty capture")
    }
}

impl MobileLease {
    pub(crate) fn into_scoped_read(self) -> ScopedRead {
        assert_eq!(self.0.access, Access::Read);
        assert!(self.0.len > 0);
        ScopedRead(Arc::new(self.0))
    }
    #[inline]
    pub fn get(&self, index: usize) -> Result<u8, Error> {
        self.0.get(index)
    }

    #[inline]
    pub fn set(&self, index: usize, byte: u8) -> Result<(), Error> {
        self.0.set(index, byte)
    }
}

pub struct Pinned(Lease);

impl Pinned {
    /// Address for identity checks only. No pointer dereference or C ABI here.
    pub fn address(&self) -> *const AtomicU8 {
        self.lease().0.address()
    }
    pub fn lease(&self) -> &Lease {
        &self.0
    }
    pub fn unpin(self) {
        drop(self);
    }
}

/// A distinct mobile permit that keeps an address stable (`Send`, not `Sync`).
///
/// ```compile_fail
/// use jx_concurrency_probe::buffer::MobilePin;
/// fn require_sync<T: Sync>() {}
/// require_sync::<MobilePin>();
/// ```
pub struct MobilePin(MobileLease);

impl MobilePin {
    /// Address for identity checks only. Move/retain the pin, not the address.
    pub fn address(&self) -> *const AtomicU8 {
        self.lease().0.address()
    }

    pub fn lease(&self) -> &MobileLease {
        &self.0
    }

    pub fn unpin(self) {
        drop(self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn growth_never_moves_live_storage_or_detaches_old_views() {
        let mut b = Buffer::new(b"ab");
        let old = b.view();
        let first = old.slice(0..1).unwrap();
        let writer = first.borrow(Access::Write).unwrap();
        writer.set(0, 7).unwrap();
        assert_eq!(b.grow(5), Err(Error::Borrowed));
        drop(writer);
        let pin = first.pin(Access::Read).unwrap();
        let addr = pin.address();
        assert_eq!(b.grow(5), Err(Error::Borrowed));
        assert_eq!(pin.address(), addr);
        pin.unpin();
        assert_eq!(b.grow(usize::MAX), Err(Error::Capacity));
        b.grow(5).unwrap();
        assert!(matches!(old.slice(0..7), Err(Error::Bounds)));
        let writer = first.borrow(Access::Write).unwrap();
        assert_eq!(writer.get(0), Ok(7));
        writer.set(0, 11).unwrap();
        assert!(matches!(
            b.view().borrow(Access::Read),
            Err(Error::Conflict { .. })
        ));
        drop(writer);
        let data = b.view().borrow(Access::Read).unwrap();
        assert_eq!(data.get(0), Ok(11));
        assert_eq!(data.get(6), Ok(0));
        b.close();
        assert_eq!(b.grow(1), Err(Error::Closed));
    }

    #[test]
    fn last_pin_releases_actual_data_not_just_a_handle() {
        let owner = Buffer::new(b"abc");
        let v = owner.view();
        let a = v.pin(Access::Read).unwrap();
        let b = v.slice(1..3).unwrap().pin(Access::Read).unwrap();
        let weak = Arc::downgrade(&a.lease().0.data);
        assert_eq!(a.address().wrapping_add(1), b.address());
        let address = b.address();
        drop(owner);
        a.unpin();
        assert!(weak.upgrade().is_some());
        assert_eq!(b.address(), address);
        assert_eq!(b.lease().get(0), Ok(b'b'));
        assert_eq!(v.phase(), Phase::Closing);
        assert_eq!(v.wait_closed(Duration::ZERO), Err(WaitError::SelfWait));
        b.unpin();
        assert!(weak.upgrade().is_none());
        assert_eq!(v.wait_closed(Duration::ZERO), Ok(()));
    }
}
