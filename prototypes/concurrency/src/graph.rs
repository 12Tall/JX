//! Logical waits only. The caller serializes registration and wake handling.
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::sync::Arc;

pub type TaskId = u64;

#[derive(Clone, Copy, Debug)]
pub enum Dependency<'a> {
    /// Task whose progress is required, optionally through a named resource.
    Task(TaskId, Option<&'a str>),
    External,
    Timer,
}

#[derive(Clone, Copy, Debug)]
pub enum Mode {
    All,
    Any,
}

#[derive(Debug)]
pub struct Wait<'a> {
    pub site: &'a str,
    pub mode: Mode,
    pub deps: Vec<Dependency<'a>>,
    /// A deadline that can end the entire wait, even in `All` mode.
    pub timeout: bool,
}

#[derive(Clone, Debug)]
pub struct Token(TaskId, Arc<()>);

#[derive(Debug, PartialEq, Eq)]
pub struct Edge<'a> {
    pub from: TaskId,
    pub to: TaskId,
    pub site: &'a str,
    pub resource: Option<&'a str>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Reject<'a> {
    AlreadyWaiting,
    NoAlternatives,
    /// A cycle through the proposed waiter, after eliminating all escapes.
    Deadlock(Vec<Edge<'a>>),
}

#[derive(Default)]
pub struct Graph<'a> {
    active: BTreeMap<TaskId, (Wait<'a>, Arc<()>)>,
    // (dependency, waiting task). Duplicate dependencies share a reverse
    // entry because one completion retires all copies in that wait.
    incoming: BTreeSet<(TaskId, TaskId)>,
}

#[derive(Default)]
struct Pending<'a> {
    need: usize,
    parents: Vec<(TaskId, Option<&'a str>)>,
}

impl<'a> Graph<'a> {
    /// Tasks without a registered wait are assumed able to make progress.
    /// External and timer dependencies are also possible sources of progress.
    /// Empty `All` is viable; empty `Any` requires a timeout.
    pub fn register(&mut self, task: TaskId, wait: Wait<'a>) -> Result<Token, Reject<'a>> {
        let Entry::Vacant(slot) = self.active.entry(task) else {
            return Err(Reject::AlreadyWaiting);
        };
        if matches!(wait.mode, Mode::Any) && wait.deps.is_empty() && !wait.timeout {
            return Err(Reject::NoAlternatives);
        }
        let may_close = self
            .incoming
            .range((task, 0)..=(task, TaskId::MAX))
            .next()
            .is_some()
            || wait
                .deps
                .iter()
                .any(|d| matches!(d, Dependency::Task(id, _) if *id == task));
        let stamp = Arc::new(());
        slot.insert((wait, Arc::clone(&stamp)));
        if may_close && let Some(path) = self.cycle(task) {
            self.active.remove(&task);
            return Err(Reject::Deadlock(path));
        }
        for dep in &self.active[&task].0.deps {
            if let Dependency::Task(id, _) = *dep {
                self.incoming.insert((id, task));
            }
        }
        Ok(Token(task, stamp))
    }

    pub(crate) fn dependents(&self, task: TaskId) -> Vec<TaskId> {
        self.incoming
            .range((task, 0)..=(task, TaskId::MAX))
            .map(|&(_, waiter)| waiter)
            .collect()
    }

    pub fn waiting(&self, task: TaskId) -> Option<&Wait<'a>> {
        self.active.get(&task).map(|(wait, _)| wait)
    }

    /// Retire all edges to a completed task, including duplicates. An All
    /// wait with remaining dependencies stays live under the same token. This
    /// prevents completed edges from becoming spurious cycles on task reuse.
    /// Returns true only if this event should resume the waiting task.
    pub fn task_completed(&mut self, token: &Token, completed: TaskId) -> bool {
        let Some((wait, stamp)) = self.active.get_mut(&token.0) else {
            return false;
        };
        if !Arc::ptr_eq(stamp, &token.1) {
            return false;
        }
        let before = wait.deps.len();
        wait.deps
            .retain(|d| !matches!(*d, Dependency::Task(id, _) if id == completed));
        let retired = before - wait.deps.len();
        if retired == 0 {
            return false;
        }
        self.incoming.remove(&(completed, token.0));
        let ready = matches!(wait.mode, Mode::Any) || wait.deps.is_empty();
        ready && self.finish(token).is_some()
    }

    /// Only the first completion, cancellation or timeout using the current token wins.
    pub fn finish(&mut self, token: &Token) -> Option<Wait<'a>> {
        let (_, stamp) = self.active.get(&token.0)?;
        if !Arc::ptr_eq(stamp, &token.1) {
            return None;
        }
        let (wait, _) = self.active.remove(&token.0)?;
        for dep in &wait.deps {
            if let Dependency::Task(id, _) = dep {
                self.incoming.remove(&(*id, token.0));
            }
        }
        Some(wait)
    }

    fn cycle(&self, root: TaskId) -> Option<Vec<Edge<'a>>> {
        let mut pending = BTreeMap::from([(root, Pending::default())]);
        let mut visit = vec![root];
        let mut ready = Vec::new();
        while let Some(task) = visit.pop() {
            let wait = &self.active[&task].0;
            let active_dep = |d: &Dependency<'a>| matches!(d, Dependency::Task(id, _) if self.active.contains_key(id));
            let need = if wait.timeout {
                0
            } else {
                match wait.mode {
                    Mode::All => wait.deps.iter().copied().filter(active_dep).count(),
                    Mode::Any => usize::from(wait.deps.iter().all(active_dep)),
                }
            };
            pending.get_mut(&task).expect("discovered task").need = need;
            if need == 0 {
                ready.push(task);
                continue;
            }
            for dep in wait.deps.iter().copied().filter(active_dep) {
                if let Dependency::Task(id, resource) = dep {
                    let node = pending.entry(id).or_insert_with(|| {
                        visit.push(id);
                        Pending::default()
                    });
                    node.parents.push((task, resource));
                }
            }
        }
        // Least fixed point of possible completion. Each edge is processed once.
        while let Some(task) = ready.pop() {
            for i in 0..pending[&task].parents.len() {
                let (parent, _) = pending[&task].parents[i];
                let need = &mut pending.get_mut(&parent).expect("discovered parent").need;
                if *need > 0 {
                    *need -= 1;
                    if *need == 0 {
                        ready.push(parent);
                    }
                }
            }
        }
        if pending[&root].need == 0 {
            return None;
        }

        // Trace backward through blocked edges to find a cycle through root.
        // No old wait was deadlocked before root registered.
        let mut next = BTreeMap::new();
        let mut visit = vec![root];
        while let Some(to) = visit.pop() {
            for &(from, resource) in &pending[&to].parents {
                if from == root {
                    let mut path = vec![self.edge(root, to, resource)];
                    let mut from = to;
                    while from != root {
                        let (to, resource) = next[&from];
                        path.push(self.edge(from, to, resource));
                        from = to;
                    }
                    return Some(path);
                }
                if pending[&from].need > 0
                    && let Entry::Vacant(slot) = next.entry(from)
                {
                    slot.insert((to, resource));
                    visit.push(from);
                }
            }
        }
        unreachable!("a blocked registration must close a cycle")
    }

    fn edge(&self, from: TaskId, to: TaskId, resource: Option<&'a str>) -> Edge<'a> {
        Edge {
            from,
            to,
            site: self.active[&from].0.site,
            resource,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Dependency::{External, Task, Timer};
    use Mode::{All, Any};

    fn wait(site: &'static str, mode: Mode, deps: &[Dependency<'static>]) -> Wait<'static> {
        Wait {
            site,
            mode,
            deps: deps.to_vec(),
            timeout: false,
        }
    }

    #[test]
    fn closes_out_of_order_cycle_with_locations() {
        let mut g = Graph::default();
        g.register(3, wait("L3", All, &[Task(1, None)])).unwrap();
        g.register(1, wait("L1", All, &[Task(2, Some("ch"))]))
            .unwrap();
        let result = g.register(2, wait("L2", All, &[Task(3, None)]));
        let Reject::Deadlock(path) = result.unwrap_err() else {
            panic!("expected cycle")
        };
        let edges: Vec<_> = path
            .iter()
            .map(|e| (e.from, e.to, e.site, e.resource))
            .collect();
        let expected = [
            (2, 3, "L2", None),
            (3, 1, "L3", None),
            (1, 2, "L1", Some("ch")),
        ];
        assert_eq!(edges, expected);
        assert!(g.waiting(2).is_none());
    }

    #[test]
    fn or_escape_can_later_close_in_mixed_graph() {
        let mut g = Graph::default();
        g.register(1, wait("or", Any, &[Task(2, None), Task(3, None)]))
            .unwrap();
        g.register(2, wait("and", All, &[Task(1, None), Task(4, None)]))
            .unwrap();
        let closed = g.register(3, wait("close", All, &[Task(2, None)]));
        assert!(matches!(closed, Err(Reject::Deadlock(_))));
        g.register(4, wait("external", All, &[External])).unwrap();
        g.register(3, wait("escape", Any, &[Task(2, None), Task(4, None)]))
            .unwrap();
    }

    #[test]
    fn external_and_timed_escapes() {
        for escape in [External, Timer] {
            let mut g = Graph::default();
            g.register(1, wait("or", Any, &[Task(1, None), escape]))
                .unwrap();
            let closed = g.register(2, wait("and", All, &[Task(2, None), escape]));
            assert!(matches!(closed, Err(Reject::Deadlock(_))));
            let mut timed = wait("deadline", All, &[Task(2, None)]);
            timed.timeout = true;
            let token = g.register(2, timed).unwrap();
            assert!(g.finish(&token).is_some());
            assert!(g.waiting(2).is_none());
        }
    }

    #[test]
    fn only_current_event_wins() {
        let mut g = Graph::default();
        let old = g.register(1, wait("old", All, &[Task(2, None)])).unwrap();
        let duplicate = g.register(1, wait("duplicate", All, &[]));
        assert_eq!(duplicate.unwrap_err(), Reject::AlreadyWaiting);
        assert!(g.finish(&old).is_some());
        assert!(g.finish(&old).is_none());
        let other = g
            .register(2, wait("reverse", All, &[Task(1, None)]))
            .unwrap();
        let current = g.register(1, wait("new", Any, &[External])).unwrap();
        assert!(g.finish(&old).is_none());
        assert!(g.finish(&current).is_some());
        assert!(g.finish(&other).is_some());
    }

    #[test]
    fn partial_completion_retires_stale_edges_before_task_reuse() {
        let mut g = Graph::default();
        let both = g
            .register(
                0,
                wait("all", All, &[Task(1, None), Task(1, None), Task(2, None)]),
            )
            .unwrap();
        assert!(!g.task_completed(&both, 1));
        assert_eq!(g.waiting(0).unwrap().deps.len(), 1);
        let later = g.register(1, wait("later", All, &[Task(0, None)])).unwrap();
        assert!(g.task_completed(&both, 2));
        assert!(g.finish(&later).is_some());
        let either = g
            .register(0, wait("any", Any, &[Task(1, None), Task(2, None)]))
            .unwrap();
        assert!(!g.task_completed(&both, 1));
        assert!(g.task_completed(&either, 1));
        assert!(!g.task_completed(&either, 2));
        assert!(g.incoming.is_empty());
    }

    #[test]
    fn deep_chain() {
        const N: TaskId = 20_000;
        let mut g = Graph::default();
        for i in (1..N).rev() {
            g.register(i, wait("chain", All, &[Task(i + 1, None)]))
                .unwrap();
        }
        let result = g.register(N, wait("close", All, &[Task(1, None)]));
        let Reject::Deadlock(path) = result.unwrap_err() else {
            panic!("expected cycle")
        };
        assert_eq!(path.len() as u64, N);
        assert_eq!(path.first().unwrap().from, N);
        assert_eq!(path.last().unwrap().to, N);
    }
}
