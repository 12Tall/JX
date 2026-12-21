//! JXB map and scan workers own plain i32 cells. Only the interpreter thread ever
//! touches a JX value, and the bytecode sees a bounded slot number.
use super::value::{List, V};
use std::{
    cell::RefCell,
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const COMPLETED: u8 = 1;
const CANCELLED: u8 = 2;
const OVERFLOW: u8 = 3;

struct Scan {
    outcome: Arc<AtomicU8>,
    group: Shared,
    thread: Option<JoinHandle<Vec<i32>>>,
    observer: Option<Observer>,
    planned: Option<usize>,
}

// A completed computation may still have thread-local cleanup pending.
// One observer per timed worker confirms exit without blocking a poll.
// Keep late notifications available for the next wait on any alias.
type Notification = (Instant, Option<Vec<i32>>);

struct Observer {
    thread: Option<JoinHandle<()>>,
    receiver: mpsc::Receiver<Notification>,
    late: Option<Notification>,
}

impl Scan {
    fn observe(&mut self, until: Instant) -> Result<Option<Vec<i32>>, i32> {
        if self.observer.is_none() {
            let (send, receive) = mpsc::sync_channel::<JoinHandle<Vec<i32>>>(1);
            let (publish, receiver) = mpsc::sync_channel(1);
            let thread = thread::Builder::new()
                .spawn(move || {
                    if let Ok(worker) = receive.recv() {
                        let data = worker.join().ok();
                        let _ = publish.send((Instant::now(), data));
                    }
                })
                .map_err(|_| -2)?;
            if let Err(e) = send.send(self.thread.take().unwrap()) {
                self.thread = Some(e.0);
                let _ = thread.join();
                return Err(-2);
            }
            self.observer = Some(Observer {
                thread: Some(thread),
                receiver,
                late: None,
            });
        }
        let observer = self.observer.as_mut().unwrap();
        if observer.late.is_none() {
            let left = until.saturating_duration_since(Instant::now());
            observer.late = match observer.receiver.recv_timeout(left) {
                Ok(note) => Some(note),
                Err(mpsc::RecvTimeoutError::Timeout) => return Err(0),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(None),
            };
        }
        if observer.late.as_ref().unwrap().0 > until {
            return Err(0);
        }
        Ok(observer.late.take().unwrap().1)
    }

    fn wait(&mut self, ms: i32) -> Result<Option<Vec<i32>>, i32> {
        if let Some(id) = self.planned {
            let mut group = self.group.lock().unwrap();
            if group.waits.draft(id) {
                group.release(&self.group);
            }
        }
        let data = if ms >= 0 {
            self.observe(Instant::now() + Duration::from_millis(ms as u64))?
        } else if let Some(observer) = &mut self.observer {
            observer
                .late
                .take()
                .or_else(|| observer.receiver.recv().ok())
                .and_then(|note| note.1)
        } else {
            self.thread.take().unwrap().join().ok()
        };
        if let Some(t) = self.observer.take().and_then(|observer| observer.thread) {
            let _ = t.join();
        }
        Ok(data)
    }
}

// Match worker.S: one latch serializes the deadline, cancellation and
// result publication. No thread waits for a child while holding it.
type Shared = Arc<Mutex<Group>>;

#[derive(Default)]
struct Group {
    fast: bool,
    deadline: Option<Instant>,
    cause: u8,
    first: i32,
    launches: i32,
    waits: super::waits::Waits,
    queue: VecDeque<Plan>,
    lanes: Vec<JoinHandle<()>>,
    closing: bool,
}

impl Group {
    fn poll(&mut self) -> u8 {
        if self.cause == 0 && self.deadline.is_some_and(|t| Instant::now() >= t) {
            self.cause = 6;
            self.waits.changed.notify_all();
        }
        self.cause
    }

    fn publish(&mut self, status: &AtomicU8, result: u8, index: i32) {
        if status.load(Ordering::Acquire) != 0 {
            return;
        }
        let code = match self.poll() {
            0 => {
                if self.fast && matches!(result, 3 | 4) {
                    self.cause = result;
                    self.first = index;
                    self.waits.changed.notify_all();
                }
                result
            }
            fault @ (3 | 4) => fault + 6,
            other => other,
        };
        status.store(code, Ordering::Release);
    }
}

thread_local! {
    static JOBS: RefCell<[Option<Scan>; 16]> = const { RefCell::new([const { None }; 16]) };
    static GROUPS: RefCell<Vec<Shared>> = const { RefCell::new(Vec::new()) };
}

fn integers(list: &List, limit: usize) -> Option<Vec<i32>> {
    let values = list.items.borrow();
    if values.len() > limit {
        return None;
    }
    values
        .iter()
        .map(|v| match v {
            V::Int(n) => Some(*n),
            _ => None,
        })
        .collect()
}

fn compute(data: &mut [i32], code: &[i32], group: &Shared, status: &AtomicU8, sum: &mut i32) -> u8 {
    for chunk in data.chunks_mut(256) {
        if status.load(Ordering::Acquire) != 0 || group.lock().unwrap().poll() != 0 {
            break;
        }
        for value in chunk {
            if code.is_empty() {
                let Some(next) = sum.checked_add(*value) else {
                    return OVERFLOW;
                };
                *sum = next;
                *value = next;
            } else {
                match super::kernel::eval(*value, code) {
                    Ok(result) => *value = result,
                    Err(error) => return error as u8,
                }
            }
        }
    }
    COMPLETED
}

fn start(cells: &List, code: Vec<i32>, group: Shared) -> Option<Scan> {
    let mut data = integers(cells, 1048576)?;
    let outcome = Arc::new(AtomicU8::new(0));
    let status = outcome.clone();
    let child = group.clone();
    let index = group.lock().unwrap().launches.checked_add(1)?;
    let thread = thread::Builder::new()
        .spawn(move || {
            let result = compute(&mut data, &code, &child, &status, &mut 0);
            child.lock().unwrap().publish(&status, result, index);
            data
        })
        .ok()?;
    group.lock().unwrap().launches = index;
    Some(Scan {
        outcome,
        group,
        thread: Some(thread),
        observer: None,
        planned: None,
    })
}

pub fn launch(program: Option<&List>, cells: &List, planned: bool) -> i32 {
    let code = match program {
        Some(program) => match integers(program, 256) {
            Some(code) => code,
            None => return -1,
        },
        None => Vec::new(),
    };
    let Some(group) = GROUPS.with_borrow(|g| g.last().cloned()) else {
        return -1;
    };
    JOBS.with_borrow_mut(|jobs| {
        let Some(i) = jobs.iter().position(Option::is_none) else {
            return -1;
        };
        jobs[i] = if planned {
            plan(cells, code, group)
        } else {
            start(cells, code, group)
        };
        if jobs[i].is_some() { i as i32 } else { -1 }
    })
}

fn control(op: i32, id: i32) -> i32 {
    GROUPS.with_borrow_mut(|groups| {
        if op == 0 {
            let mut group = Group {
                fast: id != 0,
                ..Group::default()
            };
            if let Some(parent) = groups.last() {
                let mut parent = parent.lock().unwrap();
                group.deadline = parent.deadline;
                if matches!(parent.poll(), 5 | 6) {
                    group.cause = parent.cause;
                }
            }
            groups.push(Arc::new(Mutex::new(group)));
            return 0;
        }
        let Some(current) = groups.last().cloned() else {
            return 11;
        };
        let mut group = current.lock().unwrap();
        let cause = group.poll() as i32;
        match op {
            1 => {
                groups.pop();
                let result = group.first * 16 + cause;
                group.closing = true;
                group.waits.changed.notify_all();
                let lanes = std::mem::take(&mut group.lanes);
                drop(group);
                for t in lanes {
                    let _ = t.join();
                }
                result
            }
            2 if cause == 0 && JOBS.with_borrow(|jobs| jobs.iter().all(Option::is_some)) => 12,
            2 => cause,
            6 if cause == 0 && id >= 0 => {
                let deadline = Instant::now() + Duration::from_millis(id as u64);
                if group.deadline.is_some_and(|t| t <= deadline) {
                    return 0;
                }
                group.deadline = Some(deadline);
                group.waits.changed.notify_all();
                group.poll();
                1
            }
            7 if cause == 0 => {
                group.cause = 5;
                group.waits.changed.notify_all();
                1
            }
            8 if cause != 0 => cause,
            8 => i32::from(group.release(&current)),
            _ => 0,
        }
    })
}

pub fn call(op: i32, id: i32, ms: i32, cells: &List) -> i32 {
    if !matches!(op, 4 | 5) {
        return control(op, id);
    }
    JOBS.with_borrow_mut(|jobs| {
        let Some(slot) = jobs.get_mut(id as usize) else {
            return -1;
        };
        let Some(job) = slot.as_mut() else { return -1 };
        if op == 5 {
            let mut group = job.group.lock().unwrap();
            if group.poll() != 0 {
                return 0;
            }
            let accepted = job
                .outcome
                .compare_exchange(0, CANCELLED, Ordering::AcqRel, Ordering::Acquire)
                .is_ok();
            if accepted && let Some(id) = job.planned {
                group.waits.stop(id);
            }
            return i32::from(accepted);
        }
        let data = match job.wait(ms) {
            Ok(data) => data,
            Err(code) => return code,
        };
        let job = slot.take().unwrap();
        let Some(data) = data else { return -1 };
        let status = job.outcome.load(Ordering::Acquire);
        if status == COMPLETED {
            let mut dest = cells.items.borrow_mut();
            if dest.len() != data.len() || !dest.iter().all(|v| matches!(v, V::Int(_))) {
                return -1;
            }
            for (dst, n) in dest.iter_mut().zip(data) {
                *dst = V::Int(n)
            }
        }
        status as i32
    })
}

// Lanes own plain integer continuations. The dependency graph keys jobs
// by launch sequence, so reusing one of the 16 public slots is harmless.
struct Plan {
    index: usize,
    cells: Vec<i32>,
    code: Vec<i32>,
    offset: usize,
    sum: i32,
    outcome: Arc<AtomicU8>,
    send: mpsc::SyncSender<Notification>,
}

impl Group {
    fn add_lane(&mut self, group: &Shared) -> std::io::Result<()> {
        let shared = group.clone();
        self.lanes
            .push(super::scheduling::spawn("jxb-plan", move || lane(shared))?);
        Ok(())
    }

    fn expand(&mut self, group: &Shared) {
        let demand = self.waits.ready_large().min(8);
        if demand <= self.lanes.len().max(2) {
            return;
        }
        let target = demand.min(super::scheduling::parallelism().unwrap_or(2));
        while self.lanes.len() < target {
            if self.add_lane(group).is_err() {
                break;
            }
        }
    }

    fn release(&mut self, group: &Shared) -> bool {
        let changed = self.waits.release();
        if changed {
            self.expand(group);
        }
        changed
    }
}

fn plan(cells: &List, code: Vec<i32>, group: Shared) -> Option<Scan> {
    let cells = integers(cells, 1048576)?;
    let (send, receiver) = mpsc::sync_channel(1);
    let outcome = Arc::new(AtomicU8::new(0));
    let mut parent = group.lock().unwrap();
    if parent.lanes.len() < 2 {
        parent.add_lane(&group).ok()?;
    }
    parent.launches = parent.launches.checked_add(1)?;
    let index = parent.launches as usize;
    parent.waits.insert(index, cells.len() >= 65536);
    parent.queue.push_back(Plan {
        index,
        cells,
        code,
        offset: 0,
        sum: 0,
        outcome: outcome.clone(),
        send,
    });
    drop(parent);
    Some(Scan {
        group,
        outcome,
        thread: None,
        planned: Some(index),
        observer: Some(Observer {
            thread: None,
            receiver,
            late: None,
        }),
    })
}

fn lane(group: Shared) {
    let mut parent = group.lock().unwrap();
    let changed = parent.waits.changed.clone();
    while !parent.closing {
        let stopped = parent.poll() != 0;
        let Some(at) = parent.queue.iter().position(|p| {
            stopped || p.outcome.load(Ordering::Acquire) != 0 || parent.waits.ready(p.index)
        }) else {
            let until = if stopped { None } else { parent.deadline };
            parent = changed.wait(&group, parent, until).0;
            continue;
        };
        let mut task = parent.queue.remove(at).unwrap();
        drop(parent);
        let end = task.cells.len().min(task.offset + 4096);
        let code = compute(
            &mut task.cells[task.offset..end],
            &task.code,
            &group,
            &task.outcome,
            &mut task.sum,
        );
        parent = group.lock().unwrap();
        if end < task.cells.len()
            && code == COMPLETED
            && parent.poll() == 0
            && task.outcome.load(Ordering::Acquire) == 0
        {
            task.offset = end;
            parent.queue.push_back(task);
            continue;
        }
        parent.publish(&task.outcome, code, task.index as i32);
        if parent.waits.commit(task.index) {
            parent.expand(&group);
        }
        let _ = task.send.send((Instant::now(), Some(task.cells)));
    }
}

pub fn edge(op: i32, id: i32, pair: i32, site: &str) -> Result<V, String> {
    let Some(group) = GROUPS.with_borrow(|g| g.last().cloned()) else {
        return Ok(V::Int(11));
    };
    JOBS.with_borrow(|jobs| {
        let index = |slot: i32| {
            jobs.get(slot as usize)?
                .as_ref()
                .filter(|j| Arc::ptr_eq(&j.group, &group))?
                .planned
        };
        let (Some(root), Some(a), Some(b)) = (index(id), index(pair >> 4), index(pair & 15)) else {
            return Ok(V::Int(14));
        };
        let mut parent = group.lock().unwrap();
        let cause = parent.poll();
        if cause != 0 {
            return Ok(V::Int(cause as i32));
        }
        parent.waits.register(root, [a, b], op == 10, site)?;
        Ok(V::Int(1))
    })
}

pub fn abort(count: usize) {
    GROUPS.with_borrow(|groups| {
        for group in groups.iter().rev().take(count) {
            let mut parent = group.lock().unwrap();
            if parent.poll() == 0 {
                parent.cause = 7;
                parent.waits.changed.notify_all();
            }
        }
    });
}
