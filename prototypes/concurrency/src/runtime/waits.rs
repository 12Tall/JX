//! Join, receive and close share one wait graph. Only progress on the exact
//! resource being awaited may retire an edge before the task itself exits.
use super::*;
use crate::graph::{Dependency, Mode, Wait};
use std::future::poll_fn;
use std::sync::OnceLock;

// Outcome belongs to a particular registration, not a slot: the scheduler
// can retire the edge and admit a new wait before the old future is dropped.
struct Event {
    result: OnceLock<Result<(), WaitError>>,
    waker: Mutex<Option<Waker>>,
}

impl Event {
    // A nested future can supply a forwarding waker instead of the task's
    // own signal. No waker callback runs under either scheduler lock.
    fn notify(&self, shared: &Shared, id: TaskId) {
        let waker = self.waker.lock().unwrap().take();
        if let Some(waker) = waker
            && !handoff::cleanup(|| waker.wake())
        {
            let mut state = shared.state.lock().unwrap();
            if state.slots[id as usize].exit.is_none() {
                shared.schedule(&mut state, id);
            }
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Cause {
    Join,
    Receive(usize),
    Close(usize),
}
pub(super) enum Target<'a> {
    Join(&'a [TaskId]),
    Receive(usize),
    Close(usize),
}

pub(super) struct Registration {
    cause: Cause,
    token: Token,
    deadline: Option<Instant>,
    event: Arc<Event>,
}

impl Task {
    pub async fn yield_now(&self) -> Result<(), Fault> {
        let mut yielded = false;
        poll_fn(|cx| {
            self.check();
            if locks::in_sync() {
                return Poll::Ready(Err(Fault::Wait(WaitError::HoldingLocks)));
            }
            if yielded {
                return Poll::Ready(Ok(()));
            }
            yielded = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        })
        .await
    }

    pub async fn join(&self, ids: &[TaskId], mode: Mode, site: &'static str) -> Result<(), Fault> {
        self.join_until(ids, mode, site, None).await
    }

    pub async fn join_until(
        &self,
        ids: &[TaskId],
        mode: Mode,
        site: &'static str,
        deadline: Option<Instant>,
    ) -> Result<(), Fault> {
        Park::new(self, Target::Join(ids), mode, site, deadline).await
    }
}

pub(super) struct Park<'a> {
    task: &'a Task,
    target: Target<'a>,
    mode: Mode,
    site: &'static str,
    deadline: Option<Instant>,
    registration: Option<(Token, Arc<Event>)>,
}

impl<'a> Park<'a> {
    pub(super) fn new(
        task: &'a Task,
        target: Target<'a>,
        mode: Mode,
        site: &'static str,
        deadline: Option<Instant>,
    ) -> Self {
        Self {
            task,
            target,
            mode,
            site,
            deadline,
            registration: None,
        }
    }
}
impl Drop for Park<'_> {
    fn drop(&mut self) {
        if let Some((token, _)) = &self.registration
            && let Some(shared) = self.task.shared.upgrade()
        {
            let mut state = shared.state.lock().unwrap();
            if state.graph.finish(token).is_some() {
                state.waits.remove(&self.task.id);
                shared.timer.notify_one();
            }
        }
    }
}

impl Future for Park<'_> {
    type Output = Result<(), Fault>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.task.check();
        if locks::in_sync() {
            return Poll::Ready(Err(Fault::Wait(WaitError::HoldingLocks)));
        }
        let waker = cx.waker().clone();
        if let Some((_, event)) = &self.registration {
            // Replace before checking readiness so a concurrent event can
            // never both miss this waker and leave this poll parked.
            let old = event.waker.lock().unwrap().replace(waker);
            drop(old);
            return match event.result.get() {
                Some(result) => Poll::Ready((*result).map_err(Fault::Wait)),
                None => Poll::Pending,
            };
        }
        let shared = self.task.shared.upgrade().unwrap();
        let mut state = shared.state.lock().unwrap();
        let me = self.task.id;
        if state.slots[me as usize].stop.is_some() {
            return Poll::Pending;
        }
        let (cause, deps) = match self.target {
            Target::Join(ids) => {
                let mut deps = Vec::new();
                for &id in ids {
                    let slot = state.slot(id)?;
                    if !slot.done {
                        deps.push(Dependency::Task(id, Some("join")));
                    }
                }
                if matches!(self.mode, Mode::Any) && deps.len() != ids.len() {
                    return Poll::Ready(Ok(()));
                }
                (Cause::Join, deps)
            }
            Target::Receive(id) => (Cause::Receive(id), state.channel_deps(me, id)?),
            Target::Close(id) => (Cause::Close(id), state.close_deps(me, id)?),
        };
        if matches!(self.mode, Mode::All) && deps.is_empty() {
            return Poll::Ready(Ok(()));
        }
        if self.deadline.is_some_and(|at| at <= Instant::now()) {
            return Poll::Ready(Err(Fault::Wait(WaitError::Timeout)));
        }
        let wait = Wait {
            deps,
            mode: self.mode,
            timeout: self.deadline.is_some(),
            site: self.site,
        };
        let token = state.graph.register(me, wait).map_err(Fault::Rejected)?;
        let event = Arc::new(Event {
            result: OnceLock::new(),
            waker: Mutex::new(Some(waker)),
        });
        state.waits.insert(
            me,
            Registration {
                cause,
                token: token.clone(),
                deadline: self.deadline,
                event: event.clone(),
            },
        );
        self.registration = Some((token, event));
        if self.deadline.is_some() {
            shared.timer.notify_one();
        }
        Poll::Pending
    }
}

impl Shared {
    pub(super) fn retire(&self, state: &mut State, id: TaskId) {
        if let Some(Registration {
            token, deadline, ..
        }) = state.waits.remove(&id)
        {
            state.graph.finish(&token);
            if deadline.is_some() {
                self.timer.notify_one();
            }
        }
    }

    pub(super) fn complete(&self, id: TaskId) {
        let mut state = self.state.lock().unwrap();
        let slot = &mut state.slots[id as usize];
        // Includes accepted messages whose recipient never polled receive.
        slot.grants.clear();
        slot.done = true;
        slot.polling = false;
        let parent = slot.parent;
        let failed = matches!(slot.exit, Some(Exit::Failed(_) | Exit::Panicked));
        state.remaining -= 1;
        if let Some(parent) = parent {
            self.leaf_completed(&mut state, parent, failed);
        }
        self.progress(state, id, None);
    }

    pub(super) fn progress(
        &self,
        mut state: std::sync::MutexGuard<'_, State>,
        id: TaskId,
        cause: Option<Cause>,
    ) {
        let State { graph, waits, .. } = &mut *state;
        let mut ready = Vec::new();
        for waiter in graph.dependents(id) {
            let reg = &waits[&waiter];
            if cause.is_some_and(|c| c != reg.cause) || !graph.task_completed(&reg.token, id) {
                continue;
            }
            let reg = waits.remove(&waiter).unwrap();
            reg.event.result.set(Ok(())).unwrap();
            ready.push((waiter, reg.event));
        }
        if state.remaining == 0 {
            for lane in &self.workers {
                lane.notify_one();
            }
            self.timer.notify_one();
        }
        drop(state);
        for (waiter, event) in ready {
            event.notify(self, waiter);
        }
    }

    /// The group owner services deadlines without blocking either worker.
    pub(super) fn drive_timers(&self, group_deadline: Option<Instant>) {
        let mut state = self.state.lock().unwrap();
        while state.remaining != 0 {
            let deadline = state
                .waits
                .iter()
                .filter_map(|(&id, reg)| reg.deadline.map(|t| (t, id)))
                .min();
            if state.stop.is_none()
                && let Some(at) = group_deadline
                && deadline.is_none_or(|(t, _)| at <= t)
            {
                let duration = at.saturating_duration_since(Instant::now());
                if duration.is_zero() {
                    self.stop(&mut state, Stop::Deadline);
                } else {
                    state = self.timer.wait_timeout(state, duration).unwrap().0;
                }
                continue;
            }
            if let Some((at, id)) = deadline {
                let remaining = at.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    let event = state.waits[&id].event.clone();
                    event.result.set(Err(WaitError::Timeout)).unwrap();
                    self.retire(&mut state, id);
                    drop(state);
                    event.notify(self, id);
                    state = self.state.lock().unwrap();
                } else {
                    state = self.timer.wait_timeout(state, remaining).unwrap().0;
                }
            } else {
                state = self.timer.wait(state).unwrap();
            }
        }
    }
}
