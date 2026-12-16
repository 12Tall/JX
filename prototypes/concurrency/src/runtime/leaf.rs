use super::*;

const MAX_LEAF_SLOTS: usize = 65_536;

impl Task {
    pub(crate) fn borrow_at(
        &self,
        view: &View,
        access: Access,
        site: crate::buffer::Site,
    ) -> Result<MobileLease, Error> {
        self.check();
        view.borrow_for_at(&self.key, access, site)
    }

    /// Terminal wait used only by the directly polled IR root. Leaves cannot
    /// wait on other tasks, so a counter is sufficient here. Explicit joins
    /// and arbitrary user waits still use the graph and their own wakers.
    pub(crate) async fn drain_leaves(&self) {
        std::future::poll_fn(|_| {
            self.check();
            let shared = self.shared.upgrade().unwrap();
            let mut state = shared.state.lock().unwrap();
            let parent = &mut state.slots[self.id as usize];
            if parent.stop.is_some() {
                return Poll::Pending;
            }
            parent.draining = parent.leaves != 0;
            if parent.draining {
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        })
        .await
    }

    /// Stop this scope without cancelling unrelated roots in the group.
    pub(crate) async fn cancel_current(&self) {
        self.check();
        {
            let shared = self.shared.upgrade().unwrap();
            let mut state = shared.state.lock().unwrap();
            for index in 0..state.slots.len() {
                let slot = &mut state.slots[index];
                if (index == self.id as usize || slot.parent == Some(self.id))
                    && slot.exit.is_none()
                {
                    slot.stop.get_or_insert(Stop::Cancel);
                    shared.retire(&mut state, index as TaskId);
                    shared.schedule(&mut state, index as TaskId);
                }
            }
        }
        std::future::pending().await
    }

    /// Cheap rejection before an explicit copy. This is not a reservation:
    /// final admission still races stop and other producers under the lock.
    pub(crate) fn leaf_available(&self) -> bool {
        self.check();
        let shared = self.shared.upgrade().unwrap();
        let state = shared.state.lock().unwrap();
        state.stop.is_none()
            && state.slots[self.id as usize].stop.is_none()
            && state.leaf_slots < MAX_LEAF_SLOTS
    }

    /// Admit a scoped task on the group's workers and transfer `value` to it.
    /// A leaf is trusted to have no dependencies: it may use `yield_now` and
    /// `defer`, but must not join or spawn. Nested leaf admission is refused.
    /// Refusal returns `value` untouched; `start` is never called on refusal
    /// or if an accepted leaf is cancelled before its first poll.
    ///
    /// Both implicit parent cleanup and explicit joins wait for full leaf
    /// disposal. A failed leaf stops its parent even under `Policy::All`;
    /// the leaf's own exit retains the detailed failure.
    pub(crate) fn try_leaf<
        T: Send + 'static,
        F: Future<Output = Result<(), Fault>> + Send + 'static,
    >(
        &self,
        value: T,
        start: impl FnOnce(Task, T) -> F + Send + 'static,
    ) -> Result<TaskId, T> {
        self.check();
        if locks::in_sync() {
            return Err(value);
        }
        let shared = self.shared.upgrade().unwrap();
        let key = TaskKey::new();
        let mut state = shared.state.lock().unwrap();
        let parent = &state.slots[self.id as usize];
        if state.stop.is_some()
            || parent.stop.is_some()
            || parent.parent.is_some()
            || state.leaf_slots == MAX_LEAF_SLOTS
        {
            // Dropping `start` may itself run user code.
            drop(state);
            return Err(value);
        }
        state.leaf_slots += 1;
        state.slots[self.id as usize].leaves += 1;
        Ok(
            shared.add_task(&mut state, key, Some(self.id), move |task| {
                start(task, value)
            }),
        )
    }
}

impl Shared {
    /// Called only after the leaf has finished disposal and become joinable.
    pub(super) fn leaf_completed(&self, state: &mut State, parent: TaskId, failed: bool) {
        let slot = &mut state.slots[parent as usize];
        slot.leaves -= 1;
        slot.leaf_failed |= failed;
        if failed && slot.exit.is_none() && slot.stop.is_none() {
            slot.stop = Some(Stop::Cancel);
            self.retire(state, parent);
            self.schedule(state, parent);
        } else if (slot.exit.is_some() && !slot.polling && slot.cleanup_ready())
            || (slot.exit.is_none() && slot.draining && slot.leaves == 0)
        {
            self.schedule(state, parent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::Mode;
    use std::future::pending;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::sync::mpsc::channel;
    use std::time::Duration;

    struct OnDrop<F: FnOnce()>(Option<F>);
    impl<F: FnOnce()> Drop for OnDrop<F> {
        fn drop(&mut self) {
            self.0.take().unwrap()();
        }
    }

    #[test]
    fn implicit_scope_drains_every_leaf_before_parent_cleanup() {
        let mut group = Group::new(Policy::All);
        let events = Arc::new(Mutex::new(Vec::new()));
        let log = events.clone();
        group.spawn(move |task| async move {
            let parent = log.clone();
            task.defer(move || parent.lock().unwrap().push(0));
            task.errdefer(|| panic!("successful scope should not roll back"));
            for n in 1..=2 {
                assert_eq!(
                    task.try_leaf((n, log.clone()), |leaf, (n, log)| async move {
                        leaf.defer(move || log.lock().unwrap().push(n));
                        leaf.yield_now().await
                    })
                    .unwrap(),
                    n
                );
            }
            Ok(())
        });
        assert_eq!(
            group.run(),
            [Exit::Completed, Exit::Completed, Exit::Completed]
        );
        let mut events = events.lock().unwrap();
        assert_eq!(events.pop(), Some(0));
        events.sort_unstable();
        assert_eq!(*events, [1, 2]);
    }

    #[test]
    fn explicit_join_sees_full_completion_and_leaf_cannot_spawn() {
        let mut group = Group::new(Policy::All);
        group.spawn(|task| async move {
            let cleaned = Arc::new(AtomicUsize::new(0));
            let id = task
                .try_leaf(cleaned.clone(), |leaf, cleaned| async move {
                    assert_eq!(
                        leaf.try_leaf(42, |_, _| async { panic!("nested leaf") }),
                        Err(42)
                    );
                    leaf.defer(move || {
                        cleaned.fetch_add(1, SeqCst);
                    });
                    let first_lane = thread::current().id();
                    leaf.yield_now().await?;
                    assert_ne!(thread::current().id(), first_lane);
                    Ok(())
                })
                .unwrap();
            task.join(&[id], Mode::All, "explicit leaf join").await?;
            assert_eq!(cleaned.load(SeqCst), 1);
            Ok(())
        });
        assert_eq!(group.run(), [Exit::Completed, Exit::Completed]);
    }

    #[test]
    fn cancelled_parent_and_running_leaf_both_finish_cleanup() {
        let mut group = Group::new(Policy::All);
        let control = group.control();
        let (ready, running) = channel();
        group.spawn(move |task| async move {
            let completed = Arc::new(AtomicUsize::new(0));
            let seen = completed.clone();
            task.errdefer(move || assert_eq!(seen.load(SeqCst), 1));
            task.try_leaf(completed, move |leaf, count| async move {
                leaf.defer(move || {
                    count.fetch_add(1, SeqCst);
                });
                ready.send(()).unwrap();
                loop {
                    leaf.yield_now().await?;
                }
            })
            .unwrap();
            pending().await
        });
        let runner = thread::spawn(move || group.run());
        running.recv_timeout(Duration::from_secs(2)).unwrap();
        control.cancel();
        assert_eq!(runner.join().unwrap(), [Exit::Cancelled, Exit::Cancelled]);
    }

    #[test]
    fn a_later_group_deadline_does_not_replace_a_scoped_stop() {
        let mut group = Group::new(Policy::All);
        let control = group.control();
        group.spawn(move |task| async move {
            // Leaf 2 cannot run before this poll on lane 0 has returned.
            task.try_leaf((), |_, _| async { panic!("cancelled leaf started") })
                .unwrap();
            std::future::poll_fn(|cx| {
                assert!(std::pin::pin!(task.cancel_current()).poll(cx).is_pending());
                control.expire();
                Poll::Pending
            })
            .await
        });
        group.spawn(|_| async { pending().await });
        assert_eq!(
            group.run(),
            [Exit::Cancelled, Exit::Deadline, Exit::Cancelled]
        );
    }

    #[test]
    fn prestart_cancellation_disposes_payload_before_parent_rollback() {
        let mut group = Group::new(Policy::All);
        let control = group.control();
        group.spawn(move |task| async move {
            let completed = Arc::new(AtomicUsize::new(0));
            let seen = completed.clone();
            task.errdefer(move || assert_eq!(seen.load(SeqCst), 1));
            // Slot 2 is on the parent's lane: it cannot start before stop.
            let payload = OnDrop(Some(move || {
                completed.fetch_add(1, SeqCst);
            }));
            assert!(
                task.try_leaf(payload, |_, _| async { panic!("started after stop") })
                    .is_ok()
            );
            control.cancel();
            let value = Box::new(17);
            let original = std::ptr::from_ref(&*value).addr();
            let value = task
                .try_leaf(value, |_, _| async { panic!("admitted after stop") })
                .unwrap_err();
            assert_eq!(std::ptr::from_ref(&*value).addr(), original);
            pending().await
        });
        group.spawn(|_| async { Ok(()) });
        let exits = group.run();
        assert_eq!(exits.len(), 3);
        assert_eq!(exits[0], Exit::Cancelled);
        assert_eq!(exits[2], Exit::Cancelled);
    }

    #[test]
    fn leaf_body_error_and_cleanup_panic_fail_only_their_parent_under_all() {
        let mut group = Group::new(Policy::All);
        let count = Arc::new(AtomicUsize::new(0));
        group.spawn(move |task| async move {
            let cleaned = count.clone();
            task.errdefer(move || assert_eq!(cleaned.load(SeqCst), 2));
            // Slot 2 cannot fail until this first poll on lane 0 returns.
            assert!(
                task.try_leaf(count.clone(), |leaf, count| async move {
                    leaf.defer(move || {
                        count.fetch_add(1, SeqCst);
                    });
                    Err(Fault::Error("leaf body"))
                })
                .is_ok()
            );
            assert!(
                task.try_leaf(count, |leaf, count| async move {
                    leaf.defer(move || {
                        count.fetch_add(1, SeqCst);
                    });
                    leaf.defer(|| panic!("leaf cleanup"));
                    Ok(())
                })
                .is_ok()
            );
            pending().await
        });
        group.spawn(|task| async move { task.join(&[0], Mode::All, "observe parent").await });
        assert_eq!(
            group.run(),
            [
                Exit::Failed(Fault::Error("leaf task failed")),
                Exit::Completed,
                Exit::Failed(Fault::Error("leaf body")),
                Exit::Panicked,
            ]
        );
    }

    #[test]
    fn stop_sync_and_capacity_refuse_without_consuming_the_value() {
        let mut group = Group::new(Policy::All);
        let control = group.control();
        group.spawn(move |task| async move {
            let value = Box::new(17);
            let address = |v: &i32| std::ptr::from_ref(v).addr();
            let original = address(&value);
            let refuse = |_, _| async { panic!("refused start ran") };
            let value = locks::sync::<(), _>(&[], |_| task.try_leaf(value, refuse))
                .unwrap()
                .unwrap_err();
            assert_eq!(address(&value), original);
            // Fill the actual group-wide slot budget, including a leaf that
            // has already completed and whose exit must be retained.
            let id = task.try_leaf((), |_, ()| async { Ok(()) }).unwrap();
            task.join(&[id], Mode::All, "first leaf").await?;
            for _ in 1..MAX_LEAF_SLOTS {
                task.try_leaf((), |_, ()| async { Ok(()) }).unwrap();
            }
            let shared = task.shared.clone();
            let guard = OnDrop(Some(move || {
                // Reenter the scheduler from a refused start's destructor.
                drop(shared.upgrade().unwrap().state.lock().unwrap());
            }));
            let start = move |_, _| {
                drop(guard);
                async { panic!("capacity refusal started") }
            };
            let value = task.try_leaf(value, start).unwrap_err();
            assert_eq!(address(&value), original);
            control.cancel();
            let value = task.try_leaf(value, refuse).unwrap_err();
            assert_eq!(address(&value), original);
            Ok(())
        });
        let exits = group.run();
        assert_eq!(exits.len(), MAX_LEAF_SLOTS + 1);
        assert_eq!(exits[..2], [Exit::Completed, Exit::Completed]);
        assert!(
            exits
                .iter()
                .all(|exit| matches!(exit, Exit::Completed | Exit::Cancelled))
        );
    }
}
