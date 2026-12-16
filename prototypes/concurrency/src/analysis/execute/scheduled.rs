//! Execute immutable proof edges on the migrating scheduler. The synchronous
//! interpreter remains a separate oracle, including its simulated children.
use super::*;
use crate::buffer::{MobileLease, ScopedRead, View};
use crate::graph::{Mode as JoinMode, TaskId};
use crate::runtime::{Fault, Group, Task};
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicBool, AtomicUsize},
    mpsc,
};
use std::thread;

mod data;
use data::{Admission, Capture};

/// Only Branch consumes a choice. Submit uses actual admission, not a script.
#[derive(Debug)]
pub struct Schedule {
    pub mode: Mode,
    pub branches: Vec<bool>,
    pub fuel: usize,
    /// Max concurrently owned jobs for this invocation. Zero rejects all.
    pub capacity: usize,
}
impl Default for Schedule {
    fn default() -> Self {
        Self {
            mode: Mode::Optimized,
            branches: vec![],
            fuel: 1 << 20,
            capacity: 64,
        }
    }
}

/// One receipt per root. Read after group.run() or a successful parent join.
/// Cancellation before its first poll never constructs a frame or a report.
pub struct Receipt {
    pub parent: TaskId,
    result: mpsc::Receiver<Report>,
}
impl Receipt {
    pub fn take(&self) -> Option<Report> {
        self.result.try_recv().ok()
    }
}
#[derive(Debug, Default)]
pub struct Report {
    pub execution: Execution,
    pub trap: Option<Trap>,
    pub rollback: bool,
    pub migrations: usize,
    pub spawned: usize,
    pub joined: usize,
    pub accepted: usize,
    pub rejected: usize,
    /// Accepted ownership jobs that did not deliver, including prestart stop.
    pub reclaimed: usize,
    pub child_migrations: usize,
}

struct Reader {
    pc: Pc,
    id: TaskId,
    bytes: Arc<OnceLock<Vec<u8>>>,
}
struct Machine {
    code: Arc<Compiled>,
    inputs: Vec<View>,
    locals: Vec<Option<Storage>>,
    permits: Vec<Option<Admission>>,
    readers: Vec<Reader>,
    deferred: Vec<(Pc, bool)>,
    deliveries: Vec<Arc<OnceLock<Payload>>>,
    busy: Arc<AtomicUsize>,
    child_migrations: Arc<AtomicUsize>,
    copied: usize,
    reserved: usize,
    escape: Option<Pc>,
    report: Report,
}

// Cancellation can discard an async body at any Pending. Transfer the whole
// frame to the scheduler's cleanup phase rather than dropping its permits here.
struct Running {
    frame: Option<Machine>,
    parked: Arc<Mutex<Option<Machine>>>,
}
impl Drop for Running {
    fn drop(&mut self) {
        *self.parked.lock().unwrap() = self.frame.take();
    }
}

impl Compiled {
    pub fn schedule(
        self: &Arc<Self>,
        group: &mut Group,
        inputs: Vec<View>,
        config: Schedule,
    ) -> Result<Receipt, Trap> {
        if self.program.inputs != inputs.len() {
            return Err(Trap::InputCount);
        }
        let code = self.clone();
        let (tx, result) = mpsc::channel();
        let parent = group.spawn(move |task| async move {
            let parked = Arc::new(Mutex::new(None));
            let mut running = Running {
                frame: Some(Machine::new(code, inputs, config.mode)),
                parked: parked.clone(),
            };
            let rollback = Arc::new(AtomicBool::new(false));
            let failed = rollback.clone();
            task.defer(move || {
                let frame = parked.lock().unwrap().take().unwrap();
                let report = frame.finish(rollback.load(Ordering::Relaxed));
                let _ = tx.send(report);
            });
            task.errdefer(move || failed.store(true, Ordering::Relaxed));
            let frame = running.frame.as_mut().unwrap();
            if let Err(trap) = frame.drive(&task, config).await {
                // If a concurrent stop refused a child, observe that stop
                // before turning a genuine capacity failure into a task error.
                if matches!(trap, Trap::Scheduler(_)) {
                    task.yield_now().await?;
                }
                let cancel = matches!(trap, Trap::Cancelled(_));
                frame.report.trap = Some(trap);
                if cancel {
                    task.cancel_current().await;
                }
                return Err(Fault::Error("scheduled IR trap"));
            }
            Ok(())
        });
        Ok(Receipt { parent, result })
    }
}

impl Machine {
    fn new(code: Arc<Compiled>, inputs: Vec<View>, mode: Mode) -> Self {
        let locals = code
            .program
            .locals
            .iter()
            .map(|&n| {
                Some(match mode {
                    Mode::Checked => Storage::Registered(Buffer::new(&vec![0; n])),
                    Mode::Optimized => {
                        Storage::Parallel((0..n).map(|_| AtomicU8::new(0)).collect())
                    }
                })
            })
            .collect();
        let permits = (0..code.program.ops.len()).map(|_| None).collect();
        Self {
            code,
            inputs,
            locals,
            permits,
            readers: vec![],
            deferred: vec![],
            deliveries: vec![],
            busy: Arc::default(),
            child_migrations: Arc::default(),
            copied: 0,
            reserved: 0,
            escape: None,
            report: Report::default(),
        }
    }
    async fn suspend(&mut self, task: &Task, pc: Pc) -> Result<(), Trap> {
        let from = thread::current().id();
        task.yield_now().await.map_err(|_| Trap::Scheduler(pc))?;
        self.report.migrations += usize::from(from != thread::current().id());
        Ok(())
    }
    async fn drive(&mut self, task: &Task, config: Schedule) -> Result<(), Trap> {
        let code = self.code.clone();
        let mut choices = config.branches.into_iter();
        let mut state = 0;
        for turn in 0..config.fuel {
            let step = &code.steps[state];
            let pc = step.pc;
            // A tight loop with no explicit Suspend must still observe stop.
            if turn != 0 && turn % 1024 == 0 {
                self.suspend(task, pc).await?;
            }
            let mut first = true;
            match &code.program.ops[pc] {
                Op::Borrow(place, access) => self.admit(task, pc, place, *access)?,
                Op::Alias(_) | Op::Capture(_) | Op::Jump(_) => {}
                Op::Read(id) => self.read(code.root(*id))?,
                Op::Write(id, x) => self.write(code.root(*id), *x),
                Op::Invoke(id) => {
                    for &loan in code.values[*id].roots() {
                        self.read(loan)?;
                    }
                }
                Op::Call { function, args } => {
                    for action in &code.program.functions[*function].body {
                        match *action {
                            Action::Read(i) => self.read(code.root(args[i]))?,
                            Action::Write(i, x) => self.write(code.root(args[i]), x),
                        }
                    }
                }
                Op::Branch(..) => first = choices.next().ok_or(Trap::MissingChoice(pc))?,
                Op::DeferRead(id) | Op::ErrDeferRead(id) => {
                    if self.deferred.len() == MAX_EVENTS {
                        return Err(Trap::Budget);
                    }
                    self.deferred.push((
                        code.root(*id),
                        matches!(code.program.ops[pc], Op::ErrDeferRead(_)),
                    ));
                }
                Op::Spawn(_) => self.spawn(task, pc, code.child_roots(pc))?,
                Op::Join(child) => {
                    let index = self.readers.iter().position(|r| r.pc == *child).unwrap();
                    task.join(&[self.readers[index].id], JoinMode::All, "IR explicit join")
                        .await
                        .map_err(|_| Trap::Scheduler(pc))?;
                    let reader = self.readers.remove(index);
                    self.collect(reader)?;
                }
                Op::Suspend => self.suspend(task, pc).await?,
                Op::Submit { local, how, .. } => {
                    first = self.submit(task, pc, *local, *how, config.capacity)?
                }
                Op::Cancel => return Err(Trap::Cancelled(pc)),
                Op::End | Op::Escape(..) => {
                    if !self.readers.is_empty() || !self.deliveries.is_empty() {
                        task.drain_leaves().await;
                    }
                    // Only successful scope exits have to fit normal defers.
                    // Errdefer is not output unless the scope rolls back.
                    let normal = self.deferred.iter().filter(|(_, error)| !error).count();
                    if self.report.execution.output.len() + self.reserved + normal > MAX_EVENTS {
                        // The body succeeded. The first error occurs only once
                        // implicit joins or normal defers fill the last byte.
                        // Earlier errdefers must not take that byte; later ones
                        // cannot produce output after exhaustion either.
                        self.deferred.retain(|(_, error)| !error);
                        return Err(Trap::Budget);
                    }
                    if let Op::Escape(id, _) = code.program.ops[pc] {
                        self.escape = Some(code.root(id));
                    }
                    return Ok(());
                }
            }
            let edge = &step.edges[usize::from(!first)];
            for &root in &edge.release {
                self.permits[root] = None;
            }
            state = edge.next;
        }
        Err(Trap::Budget)
    }
    fn reserve(&mut self, n: usize) -> Result<(), Trap> {
        if self.reserved + n > MAX_EVENTS {
            return Err(Trap::Budget);
        }
        self.reserved += n;
        Ok(())
    }
    fn spawn(&mut self, task: &Task, pc: Pc, roots: &[Pc]) -> Result<(), Trap> {
        self.reserve(roots.len())?;
        let parts: Vec<_> = roots.iter().map(|&root| self.capture(root)).collect();
        let bytes = Arc::new(OnceLock::new());
        let result = bytes.clone();
        let migrations = self.child_migrations.clone();
        let id = task
            .try_leaf(parts, move |child, parts| async move {
                migrate(&child, &migrations).await?;
                let values = parts.iter().map(Capture::first).collect();
                result.set(values).unwrap();
                Ok(())
            })
            .map_err(|_| Trap::Scheduler(pc))?;
        self.report.spawned += 1;
        self.readers.push(Reader { pc, id, bytes });
        Ok(())
    }
    fn collect(&mut self, reader: Reader) -> Result<(), Trap> {
        let bytes = reader.bytes.get().ok_or(Trap::Scheduler(reader.pc))?;
        self.reserved -= bytes.len();
        let output = &mut self.report.execution.output;
        let take = bytes.len().min(MAX_EVENTS - output.len());
        output.extend_from_slice(&bytes[..take]);
        self.report.joined += 1;
        if take != bytes.len() {
            return Err(Trap::Budget);
        }
        Ok(())
    }
    fn finish(mut self, rollback: bool) -> Report {
        self.report.rollback = rollback;
        assert_eq!(self.busy.load(Ordering::Acquire), 0);
        for reader in std::mem::take(&mut self.readers) {
            // During cancellation a leaf may have been disposed before
            // producing bytes. Never replace the original failure here.
            let collected = self.collect(reader);
            debug_assert!(rollback || collected.is_ok());
        }
        for delivery in self.deliveries.drain(..) {
            if let Some(payload) = Arc::into_inner(delivery).unwrap().into_inner() {
                self.report.execution.sent.push(payload);
            } else {
                self.report.reclaimed += 1;
            }
        }
        while let Some((loan, error_only)) = self.deferred.pop() {
            if (!error_only || rollback) && self.report.execution.output.len() < MAX_EVENTS {
                let byte = self.first(loan);
                self.report.execution.output.push(byte);
            }
        }
        if !rollback && let Some(root) = self.escape {
            let (place, access) = self.code.loan(root);
            let Base::Local(i) = place.base else {
                unreachable!()
            };
            self.report.execution.escaped = Some(Payload {
                storage: self.locals[i].take().unwrap(),
                range: place.range.clone(),
                access,
            });
        }
        self.report.child_migrations = self.child_migrations.load(Ordering::Relaxed);
        self.report
    }
}
async fn migrate(task: &Task, count: &AtomicUsize) -> Result<(), Fault> {
    let from = thread::current().id();
    task.yield_now().await?;
    if from != thread::current().id() {
        count.fetch_add(1, Ordering::Relaxed);
    }
    Ok(())
}
