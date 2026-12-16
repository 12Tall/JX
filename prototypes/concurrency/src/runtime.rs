//! Two real worker threads. A suspended future is always polled next on the
//! other worker. This deliberately stresses migration rather than locality.
use crate::buffer::{Access, Error, MobileLease, MobilePin, TaskKey, View};
use crate::graph::{Graph, Reject, TaskId, Token};
use crate::{WaitError, handoff, locks};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::task::{Context, Poll, Wake, Waker};
use std::thread;
use std::time::Instant;

#[cfg(target_os = "linux")]
mod io;
#[cfg(target_os = "linux")]
pub use io::ReadRequest;
mod leaf;
mod routes;
mod waits;
pub use routes::{Area, Channel, Grant, Message};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Policy {
    #[default]
    FailFast,
    All,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Fault {
    Error(&'static str),
    Wait(WaitError),
    UnknownTask(TaskId),
    Buffer(Error),
    WrongGroup,
    WrongEndpoint,
    Disconnected,
    AlreadySent,
    Revoked,
    Rejected(Reject<'static>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Exit {
    Completed,
    Failed(Fault),
    Panicked,
    Cancelled,
    Deadline,
}

#[derive(Clone, Copy)]
enum Stop {
    Cancel,
    Deadline,
}

type Body = Pin<Box<dyn Future<Output = Result<(), Fault>> + Send>>;

// Do not wrap the user future in an async block: that would drop it while
// unwinding a failed poll, before the scheduler can contain a second panic.
enum Work {
    Start(Option<Box<dyn FnOnce() -> Body + Send>>),
    Running(Body),
}
impl Work {
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Fault>> {
        if let Self::Start(start) = self {
            *self = Self::Running(start.take().unwrap()());
        }
        let Self::Running(body) = self else {
            unreachable!()
        };
        body.as_mut().poll(cx)
    }
}
type Cleanup = (bool, Box<dyn FnOnce() + Send>);

struct Slot {
    key: TaskKey,
    waker: Waker,
    lane: usize,
    queued: bool,
    polling: bool,
    notified: bool,
    body: Option<Work>,
    stop: Option<Stop>,
    // The body outcome is committed before dropping it. Done additionally
    // requires all callbacks, scoped leaves and registered cleanup to finish.
    exit: Option<Exit>,
    callbacks: usize,
    callback_failed: bool,
    parent: Option<TaskId>,
    leaves: usize,
    draining: bool,
    leaf_failed: bool,
    cleanup: Vec<Cleanup>,
    grants: BTreeMap<u64, routes::Held>,
    done: bool,
}

impl Slot {
    fn cleanup_ready(&self) -> bool {
        self.callbacks == 0 && self.leaves == 0
    }
}

struct State {
    policy: Policy,
    slots: Vec<Slot>,
    leaf_slots: usize, // Total admitted, including completed leaves.
    ready: [VecDeque<TaskId>; 2],
    remaining: usize,
    stop: Option<Stop>,
    graph: Graph<'static>,
    waits: BTreeMap<TaskId, waits::Registration>,
    routes: routes::Routes,
}

struct Shared {
    state: Mutex<State>,
    workers: [Condvar; 2],
    timer: Condvar,
}

struct Signal(Weak<Shared>, TaskId, TaskKey);
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        // Self-wakes cannot schedule another poll until this one returns.
        // Merge them locally. External wakers still take the scheduler lock.
        if CURRENT.with_borrow(|key| key.as_ref() == Some(&self.2)) {
            LOCAL_WAKE.set(true);
            return;
        }
        if let Some(shared) = self.0.upgrade() {
            let mut state = shared.state.lock().unwrap();
            if state.slots[self.1 as usize].exit.is_none() {
                shared.schedule(&mut state, self.1);
            }
        }
    }
}

thread_local! {
    static CURRENT: RefCell<Option<TaskKey>> = const {RefCell::new(None)};
    static LOCAL_WAKE: Cell<bool> = const {Cell::new(false)};
}
pub(crate) fn on_worker() -> bool {
    CURRENT.with_borrow(Option::is_some)
}

pub struct Group(Arc<Shared>);
#[derive(Clone)]
pub struct Control(Weak<Shared>);

impl Control {
    fn stop(&self, why: Stop) {
        if let Some(shared) = self.0.upgrade() {
            let mut state = shared.state.lock().unwrap();
            shared.stop(&mut state, why);
        }
    }
    pub fn cancel(&self) {
        self.stop(Stop::Cancel);
    }
    pub fn expire(&self) {
        self.stop(Stop::Deadline);
    }
}

impl Group {
    pub fn new(policy: Policy) -> Self {
        Self(Arc::new(Shared {
            state: Mutex::new(State {
                policy,
                slots: vec![],
                leaf_slots: 0,
                ready: Default::default(),
                remaining: 0,
                stop: None,
                graph: Graph::default(),
                waits: BTreeMap::new(),
                routes: routes::Routes::default(),
            }),
            workers: Default::default(),
            timer: Condvar::new(),
        }))
    }
    pub fn control(&self) -> Control {
        Control(Arc::downgrade(&self.0))
    }

    pub fn spawn<F: Future<Output = Result<(), Fault>> + Send + 'static>(
        &mut self,
        start: impl FnOnce(Task) -> F + Send + 'static,
    ) -> TaskId {
        let key = TaskKey::new();
        let mut state = self.0.state.lock().unwrap();
        self.0.add_task(&mut state, key, None, start)
    }

    /// Blocking group boundary, not callable from a managed critical section
    /// or another worker. Results retain creation order, including dynamic
    /// leaves and accepted tasks that never started.
    pub fn run(self) -> Vec<Exit> {
        self.run_until(None)
    }

    /// Request a cooperative group stop at the deadline, then drain cleanup.
    /// Returning by that instant is not guaranteed.
    pub fn run_until(self, deadline: Option<Instant>) -> Vec<Exit> {
        assert!(!locks::in_sync() && !on_worker() && !handoff::in_cleanup());
        if deadline.is_some_and(|at| at <= Instant::now()) {
            self.control().expire();
        }
        thread::scope(|s| {
            for lane in 0..2 {
                let shared = &self.0;
                s.spawn(move || shared.worker(lane));
            }
            self.0.drive_timers(deadline);
        });
        let mut state = self.0.state.lock().unwrap();
        debug_assert!(state.waits.is_empty());
        state
            .slots
            .iter_mut()
            .map(|s| s.exit.take().unwrap())
            .collect()
    }
}

impl Shared {
    fn add_task<F: Future<Output = Result<(), Fault>> + Send + 'static>(
        self: &Arc<Self>,
        state: &mut State,
        key: TaskKey,
        parent: Option<TaskId>,
        start: impl FnOnce(Task) -> F + Send + 'static,
    ) -> TaskId {
        let id = state.slots.len() as TaskId;
        let task = Task {
            id,
            key: key.clone(),
            shared: Arc::downgrade(self),
        };
        let waker = Waker::from(Arc::new(Signal(task.shared.clone(), id, key.clone())));
        state.slots.push(Slot {
            key,
            lane: id as usize % 2,
            waker,
            stop: state.stop,
            queued: false,
            polling: false,
            notified: false,
            body: Some(Work::Start(Some(Box::new(move || Box::pin(start(task)))))),
            exit: None,
            callbacks: 0,
            callback_failed: false,
            parent,
            leaves: 0,
            draining: false,
            leaf_failed: false,
            cleanup: vec![],
            grants: BTreeMap::new(),
            done: false,
        });
        state.remaining += 1;
        self.schedule(state, id);
        id
    }

    // All transitions between polling, parked and queued are serialized
    // here. Wake during poll sets one bit, never a second runnable copy.
    fn schedule(&self, state: &mut State, id: TaskId) {
        let slot = &mut state.slots[id as usize];
        if slot.done || slot.queued {
            return;
        }
        if slot.polling {
            slot.notified = true;
            return;
        }
        slot.queued = true;
        let queue = &mut state.ready[slot.lane];
        queue.push_back(id);
        if queue.len() == 1 {
            self.workers[slot.lane].notify_one();
        }
    }

    fn stop(&self, state: &mut State, why: Stop) {
        if state.stop.is_some() {
            return;
        }
        state.stop = Some(why);
        for id in 0..state.slots.len() {
            let slot = &mut state.slots[id];
            if slot.exit.is_none() {
                // A scoped stop may already have won for this root or leaf.
                slot.stop.get_or_insert(why);
                self.retire(state, id as TaskId);
                self.schedule(state, id as TaskId);
            }
        }
    }

    fn fail(&self, state: &mut State) {
        if state.policy == Policy::FailFast {
            self.stop(state, Stop::Cancel);
        }
    }

    fn worker(&self, lane: usize) {
        loop {
            let mut state = self.state.lock().unwrap();
            let id = loop {
                if state.remaining == 0 {
                    return;
                }
                if let Some(id) = state.ready[lane].pop_front() {
                    break id;
                }
                state = self.workers[lane].wait(state).unwrap();
            };
            let slot = &mut state.slots[id as usize];
            slot.queued = false;
            slot.polling = true;
            slot.notified = false;
            slot.lane = 1 - lane;
            if let Some(mut body) = slot.body.take() {
                let stop = slot.stop;
                let waker = slot.waker.clone();
                let key = slot.key.clone();
                drop(state);
                LOCAL_WAKE.set(false);
                let outcome = if let Some(stop) = stop {
                    Poll::Ready(match stop {
                        Stop::Cancel => Exit::Cancelled,
                        Stop::Deadline => Exit::Deadline,
                    })
                } else {
                    CURRENT.replace(Some(key));
                    let result = catch_unwind(AssertUnwindSafe(|| {
                        body.poll(&mut Context::from_waker(&waker))
                    }));
                    CURRENT.replace(None);
                    match result {
                        Ok(poll) => poll.map(|r| match r {
                            Ok(()) => Exit::Completed,
                            Err(e) => Exit::Failed(e),
                        }),
                        Err(payload) => {
                            handoff::cleanup(|| drop(payload));
                            Poll::Ready(Exit::Panicked)
                        }
                    }
                };
                state = self.state.lock().unwrap();
                let slot = &mut state.slots[id as usize];
                match outcome {
                    Poll::Pending => {
                        slot.body = Some(body);
                        slot.polling = false;
                        if slot.notified || LOCAL_WAKE.get() {
                            self.schedule(&mut state, id);
                        }
                        continue;
                    }
                    Poll::Ready(exit) => {
                        let failed = matches!(exit, Exit::Failed(_) | Exit::Panicked);
                        slot.exit = Some(exit);
                        self.retire(&mut state, id);
                        if failed {
                            self.fail(&mut state);
                        }
                    }
                }
                drop(state);
                let clean = handoff::cleanup(|| drop(body));
                state = self.state.lock().unwrap();
                if !clean {
                    state.slots[id as usize].exit = Some(Exit::Panicked);
                    self.fail(&mut state);
                }
            }
            let slot = &mut state.slots[id as usize];
            if !slot.cleanup_ready() {
                slot.polling = false;
                continue;
            }
            if slot.callback_failed {
                slot.exit = Some(Exit::Panicked);
            } else if slot.leaf_failed
                && !matches!(slot.exit, Some(Exit::Failed(_) | Exit::Panicked))
            {
                slot.exit = Some(Exit::Failed(Fault::Error("leaf task failed")));
            }
            let mut rollback = !matches!(slot.exit, Some(Exit::Completed));
            let actions = std::mem::take(&mut slot.cleanup);
            drop(state);
            for (error_only, action) in actions.into_iter().rev() {
                if !handoff::cleanup(|| {
                    if rollback || !error_only {
                        action()
                    } else {
                        drop(action)
                    }
                }) {
                    rollback = true;
                    let mut state = self.state.lock().unwrap();
                    state.slots[id as usize].exit = Some(Exit::Panicked);
                    self.fail(&mut state);
                }
            }
            self.complete(id);
        }
    }
}

/// Only valid during a poll of its own coroutine. Never holds a strong
/// reference back to the scheduler, including when a future is abandoned.
pub struct Task {
    id: TaskId,
    key: TaskKey,
    shared: Weak<Shared>,
}

impl Task {
    fn check(&self) {
        CURRENT.with_borrow(|key| assert_eq!(key.as_ref(), Some(&self.key), "wrong task context"));
    }
    pub fn id(&self) -> TaskId {
        self.id
    }
    pub fn borrow(&self, view: &View, access: Access) -> Result<MobileLease, Error> {
        self.check();
        view.borrow_for(&self.key, access)
    }
    pub fn pin(&self, view: &View, access: Access) -> Result<MobilePin, Error> {
        self.check();
        view.pin_for(&self.key, access)
    }
    pub async fn closed(&self, view: &View) -> Result<(), Fault> {
        let mut wait = std::pin::pin!(view.closed_for(&self.key));
        std::future::poll_fn(|cx| {
            self.check();
            wait.as_mut().poll(cx).map_err(Fault::Wait)
        })
        .await
    }
    fn register(&self, error_only: bool, action: impl FnOnce() + Send + 'static) {
        self.check();
        let shared = self.shared.upgrade().unwrap();
        shared.state.lock().unwrap().slots[self.id as usize]
            .cleanup
            .push((error_only, Box::new(action)));
    }
    pub fn defer(&self, action: impl FnOnce() + Send + 'static) {
        self.register(false, action);
    }
    pub fn errdefer(&self, action: impl FnOnce() + Send + 'static) {
        self.register(true, action);
    }

    /// Simulates a foreign async operation on its own thread. It must not
    /// depend on its parent being joined. A callback cannot retain the pin.
    pub fn issue(
        &self,
        view: &View,
        access: Access,
        callback: impl FnOnce(&MobilePin) + Send + 'static,
    ) -> Result<(), Error> {
        self.check();
        assert!(!locks::in_sync());
        let pin = view.pin_for(&TaskKey::new(), access)?;
        let shared = self.shared.upgrade().unwrap();
        let id = self.id;
        shared.state.lock().unwrap().slots[id as usize].callbacks += 1;
        let execution = shared.clone();
        let start = thread::Builder::new().spawn(move || {
            let result = catch_unwind(AssertUnwindSafe(|| callback(&pin)));
            let failed = result.is_err();
            handoff::cleanup(|| drop(result));
            pin.unpin();
            execution.ack(id, failed);
        });
        if start.is_err() {
            shared.ack(id, true);
            return Err(Error::Capacity);
        }
        Ok(())
    }
}

impl Shared {
    fn ack(&self, id: TaskId, failed: bool) {
        let mut state = self.state.lock().unwrap();
        let slot = &mut state.slots[id as usize];
        slot.callbacks -= 1;
        slot.callback_failed |= failed;
        if failed && slot.exit.is_none() {
            // A failed callback must also stop its own suspended parent in
            // All mode. Other group members are unaffected in that mode.
            slot.stop = Some(Stop::Cancel);
            self.retire(&mut state, id);
            self.schedule(&mut state, id);
        } else if slot.cleanup_ready() && slot.exit.is_some() && !slot.polling {
            self.schedule(&mut state, id);
        }
        if failed {
            self.fail(&mut state);
        }
    }
}
