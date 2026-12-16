//! A bounded queue is the ownership commit point. Only Job can start work;
//! Ticket can request cancellation but never grants access to the payload.
use crate::{WaitError, locks};
use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, ThreadId};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    Cancel,
    Deadline,
    QueueDropped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Stopped(Stop),
    Panicked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejection {
    Full,
    Disconnected,
    Borrowed,
    Closed,
}

pub struct Rejected<T>(pub Rejection, pub T);
impl<T> std::fmt::Debug for Rejected<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

enum Stage<T> {
    Queued(T),
    Running(ThreadId, Option<Stop>),
    Disposing(ThreadId, Outcome),
    Done(Outcome),
}

struct Core<T> {
    state: Mutex<Stage<T>>,
    done: OnceLock<Condvar>,
}

pub struct Ticket<T>(Arc<Core<T>>);
pub struct Job<T>(Option<Ticket<T>>);

/// Explicit payload contract, not a blanket implementation for all Send types.
/// The default moves a Rust value; owners with external aliases need their own
/// admission protocol (see Buffer). No inference about arbitrary Rust fields.
pub trait Transfer: Sized + Send {
    fn transfer(self, tx: &SyncSender<Job<Self>>) -> Result<Ticket<Self>, Rejected<Self>> {
        enqueue(tx, self)
    }
}
impl Transfer for () {}
impl Transfer for u64 {}
impl Transfer for Box<i32> {}

pub fn submit<T: Transfer>(tx: &SyncSender<Job<T>>, value: T) -> Result<Ticket<T>, Rejected<T>> {
    value.transfer(tx)
}

pub(crate) fn enqueue<T>(tx: &SyncSender<Job<T>>, value: T) -> Result<Ticket<T>, Rejected<T>> {
    let core = Arc::new(Core {
        state: Mutex::new(Stage::Queued(value)),
        done: OnceLock::new(),
    });
    let job = Job(Some(Ticket(core.clone())));
    match tx.try_send(job) {
        Ok(()) => Ok(Ticket(core)),
        Err(error) => {
            // The rejected job was never visible to a worker. Disarm the
            // queue-drop cleanup before returning ownership to the caller.
            let (mut job, why) = match error {
                TrySendError::Full(job) => (job, Rejection::Full),
                TrySendError::Disconnected(job) => (job, Rejection::Disconnected),
            };
            job.0.take();
            let core = Arc::try_unwrap(core).ok().unwrap();
            let Stage::Queued(value) = core.state.into_inner().unwrap() else {
                unreachable!()
            };
            Err(Rejected(why, value))
        }
    }
}

thread_local! { static DISPOSING: Cell<bool> = const {Cell::new(false)}; }
pub(crate) fn in_cleanup() -> bool {
    DISPOSING.get()
}

/// Do not let cleanup or the destruction of a panic payload unwind through
/// another job. Blocking waits are forbidden throughout this boundary.
pub(crate) fn cleanup(action: impl FnOnce()) -> bool {
    let previous = DISPOSING.replace(true);
    let mut result = catch_unwind(AssertUnwindSafe(action));
    let success = result.is_ok();
    while let Err(payload) = result {
        result = catch_unwind(AssertUnwindSafe(|| drop(payload)));
    }
    DISPOSING.set(previous);
    success
}

impl<T> Ticket<T> {
    /// Claim cleanup under the mutex, then destroy outside it. A destructor
    /// must not unwind through the channel drain and strand later jobs.
    fn dispose(&self, value: T, outcome: Outcome) {
        let outcome = if cleanup(|| drop(value)) {
            outcome
        } else {
            Outcome::Panicked
        };
        *self.0.state.lock().unwrap() = Stage::Done(outcome);
        // A waiter installs the condition variable under the state mutex.
        // Once Done is published no new waiter can start blocking.
        if let Some(done) = self.0.done.get() {
            done.notify_all();
        }
    }

    /// First stop request wins until the worker commits its exit reason.
    /// Running work retains its data until the callback returns.
    pub fn cancel(&self) -> bool {
        self.stop(Stop::Cancel)
    }
    pub fn expire(&self) -> bool {
        self.stop(Stop::Deadline)
    }

    fn stop(&self, why: Stop) -> bool {
        let mut state = self.0.state.lock().unwrap();
        match &mut *state {
            Stage::Queued(_) => {
                let result = Outcome::Stopped(why);
                let disposing = Stage::Disposing(thread::current().id(), result);
                let Stage::Queued(value) = std::mem::replace(&mut *state, disposing) else {
                    unreachable!()
                };
                drop(state);
                self.dispose(value, result);
                true
            }
            Stage::Running(_, reason) if reason.is_none() => {
                *reason = Some(why);
                true
            }
            _ => false,
        }
    }

    pub fn stop_requested(&self) -> bool {
        matches!(
            *self.0.state.lock().unwrap(),
            Stage::Running(_, Some(_))
                | Stage::Disposing(_, Outcome::Stopped(_))
                | Stage::Done(Outcome::Stopped(_))
        )
    }

    /// A wait timeout neither stops work nor makes its resources reclaimable.
    pub fn wait(&self, timeout: Duration) -> Result<Outcome, WaitError> {
        if locks::in_sync() {
            return Err(WaitError::HoldingLocks);
        }
        let state = self.0.state.lock().unwrap();
        if matches!(*state, Stage::Running(id, _) | Stage::Disposing(id, _) if id == thread::current().id())
        {
            return Err(WaitError::SelfWait);
        }
        if let Stage::Done(result) = *state {
            return Ok(result);
        }
        if in_cleanup() {
            return Err(WaitError::DuringCleanup);
        }
        if crate::runtime::on_worker() {
            return Err(WaitError::OnWorker);
        }
        let (state, _) = self
            .0
            .done
            .get_or_init(Condvar::new)
            .wait_timeout_while(state, timeout, |s| !matches!(s, Stage::Done(_)))
            .unwrap();
        match *state {
            Stage::Done(outcome) => Ok(outcome),
            _ => Err(WaitError::Timeout),
        }
    }
}

impl<T> Job<T> {
    /// False means cancellation already claimed the queued payload.
    pub fn run(mut self, work: impl FnOnce(&mut T, &Ticket<T>)) -> bool {
        let ticket = self.0.take().unwrap();
        let mut state = ticket.0.state.lock().unwrap();
        if !matches!(*state, Stage::Queued(_)) {
            return false;
        }
        let worker = thread::current().id();
        let running = Stage::Running(worker, None);
        let Stage::Queued(mut value) = std::mem::replace(&mut *state, running) else {
            unreachable!()
        };
        drop(state);
        let result = catch_unwind(AssertUnwindSafe(|| work(&mut value, &ticket)));
        let mut state = ticket.0.state.lock().unwrap();
        let Stage::Running(_, reason) = *state else {
            unreachable!()
        };
        let outcome = if result.is_err() {
            Outcome::Panicked
        } else {
            reason.map_or(Outcome::Completed, Outcome::Stopped)
        };
        *state = Stage::Disposing(worker, outcome);
        drop(state);
        ticket.dispose(value, outcome);
        if let Err(err) = result {
            resume_unwind(err);
        }
        true
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        if let Some(ticket) = self.0.take() {
            ticket.stop(Stop::QueueDropped);
        }
    }
}
