//! Paired interpreter: identical CFG and release edges, with either checked
//! storage throughout or ordinary safe Rust indexing for private locals.
use super::*;
use crate::buffer::{Buffer, Error, Lease, Site};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

pub(super) mod scheduled;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Checked,
    Optimized,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Trap {
    InputCount,
    MissingChoice(Pc),
    Cancelled(Pc),
    Scheduler(Pc),
    Budget,
    Buffer(Pc, Error),
}

enum Storage {
    Direct(Box<[u8]>),
    // The scheduled interpreter can lend disjoint regions to other workers.
    Parallel(Arc<[AtomicU8]>),
    Registered(Buffer),
}

/// Owns the actual allocation. Inspecting a result never returns a raw pointer.
pub struct Payload {
    storage: Storage,
    range: Range<usize>,
    access: Access,
}
impl Payload {
    pub fn access(&self) -> Access {
        self.access
    }
    pub fn bytes(&self) -> Vec<u8> {
        match &self.storage {
            Storage::Direct(b) => b[self.range.clone()].to_vec(),
            Storage::Parallel(b) => b[self.range.clone()]
                .iter()
                .map(|v| v.load(Ordering::Relaxed))
                .collect(),
            Storage::Registered(b) => {
                let read = b.view().borrow(Access::Read).unwrap();
                self.range.clone().map(|i| read.get(i).unwrap()).collect()
            }
        }
    }
}
impl std::fmt::Debug for Payload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Payload")
            .field("range", &self.range)
            .field("access", &self.access)
            .finish_non_exhaustive()
    }
}
#[derive(Debug, Default)]
pub struct Execution {
    pub output: Vec<u8>,
    pub sent: Vec<Payload>,
    pub escaped: Option<Payload>,
    /// Dynamic admissions at Borrow instructions only, not array bounds tests.
    pub checks: usize,
}
struct Frame<'a> {
    code: &'a Compiled,
    inputs: &'a [&'a Buffer],
    locals: Vec<Option<Storage>>,
    leases: Vec<Option<Lease>>,
    pending: Vec<Pc>,
    deferred: Vec<(Pc, Pc, bool)>,
    result: Execution,
    copied: usize,
}
const MAX_EVENTS: usize = 1 << 20;

impl Compiled {
    /// One decision per Branch or Submit; true selects the first (accepted)
    /// successor. Children are simulated as retained reads until join, not
    /// scheduled Rust threads. Fuel bounds loop execution.
    pub fn run(
        &self,
        mode: Mode,
        inputs: &[&Buffer],
        choices: &[bool],
        fuel: usize,
    ) -> Result<Execution, Trap> {
        let (result, status) = self.run_traced(mode, inputs, choices, fuel);
        status.map(|()| result)
    }

    /// Preserve observations even on a trap so tests can inspect cleanup and
    /// earlier committed sends. An error never publishes a returned address.
    pub fn run_traced(
        &self,
        mode: Mode,
        inputs: &[&Buffer],
        choices: &[bool],
        fuel: usize,
    ) -> (Execution, Result<(), Trap>) {
        if self.program.inputs != inputs.len() {
            return (Execution::default(), Err(Trap::InputCount));
        }
        let locals = self
            .program
            .locals
            .iter()
            .map(|&size| {
                Some(match mode {
                    Mode::Checked => Storage::Registered(Buffer::new(&vec![0; size])),
                    Mode::Optimized => Storage::Direct(vec![0; size].into_boxed_slice()),
                })
            })
            .collect();
        let mut frame = Frame {
            code: self,
            inputs,
            locals,
            leases: (0..self.program.ops.len()).map(|_| None).collect(),
            pending: vec![],
            deferred: vec![],
            result: Execution::default(),
            copied: 0,
        };
        let exit = self.drive(&mut frame, choices, fuel);
        frame.finish(exit)
    }

    fn drive(&self, frame: &mut Frame<'_>, choices: &[bool], fuel: usize) -> Result<Pc, Trap> {
        let mut choices = choices.iter();
        let mut state = 0;
        for _ in 0..fuel {
            let step = &self.steps[state];
            let pc = step.pc;
            let choose = |v: Option<&bool>| v.copied().ok_or(Trap::MissingChoice(pc));
            let mut first = true;
            match &self.program.ops[pc] {
                Op::Borrow(place, access) => frame.admit(pc, place, *access)?,
                Op::Read(v) => frame.read(pc, self.root(*v))?,
                Op::Write(v, x) => frame.write(pc, self.root(*v), *x)?,
                Op::Invoke(v) => frame.invoke(pc, self.values[*v].roots())?,
                Op::Call { function, args } => {
                    for action in &self.program.functions[*function].body {
                        match *action {
                            Action::Read(i) => frame.read(pc, self.root(args[i]))?,
                            Action::Write(i, x) => frame.write(pc, self.root(args[i]), x)?,
                        }
                    }
                }
                Op::DeferRead(v) | Op::ErrDeferRead(v) => {
                    if frame.deferred.len() == MAX_EVENTS {
                        return Err(Trap::Budget);
                    }
                    frame.deferred.push((
                        pc,
                        self.root(*v),
                        matches!(self.program.ops[pc], Op::ErrDeferRead(_)),
                    ));
                }
                Op::Spawn(_) => frame.pending.push(pc),
                Op::Join(id) => {
                    let index = frame.pending.iter().position(|child| child == id).unwrap();
                    frame.pending.remove(index);
                    frame.invoke(pc, self.child_roots(*id))?;
                }
                Op::Branch(..) => first = choose(choices.next())?,
                Op::Submit { local, how, .. } => {
                    first = choose(choices.next())?;
                    if first {
                        frame.publish(pc, *local, *how)?;
                    }
                }
                Op::Escape(..) | Op::End => return Ok(pc),
                Op::Cancel => return Err(Trap::Cancelled(pc)),
                Op::Jump(_) | Op::Alias(_) | Op::Capture(_) | Op::Suspend => {}
            }
            let edge = &step.edges[usize::from(!first)];
            for &root in &edge.release {
                frame.leases[root] = None;
            }
            state = edge.next;
        }
        Err(Trap::Budget)
    }
}

impl Frame<'_> {
    fn admit(&mut self, pc: Pc, place: &Place, access: Access) -> Result<(), Trap> {
        let b = match place.base {
            Base::Input(i) => self.inputs[i],
            Base::Local(i) => match self.locals[i].as_ref().unwrap() {
                Storage::Direct(_) => return Ok(()),
                Storage::Parallel(_) => unreachable!(),
                Storage::Registered(b) => b,
            },
            Base::Opaque => unreachable!(),
        };
        let lease = b
            .view()
            .slice(place.range.clone())
            .and_then(|v| v.borrow_at(access, Site::Instruction(pc)))
            .map_err(|e| Trap::Buffer(pc, e))?;
        self.leases[pc] = Some(lease);
        self.result.checks += 1;
        Ok(())
    }
    fn direct(&self, loan: Pc) -> (usize, usize) {
        let (place, _) = self.code.loan(loan);
        let Base::Local(i) = place.base else {
            unreachable!()
        };
        (i, place.range.start)
    }
    fn read(&mut self, pc: Pc, loan: Pc) -> Result<(), Trap> {
        if self.result.output.len() == MAX_EVENTS {
            return Err(Trap::Budget);
        }
        let byte = if let Some(lease) = &self.leases[loan] {
            lease.get(0).map_err(|e| Trap::Buffer(pc, e))?
        } else {
            let (i, start) = self.direct(loan);
            let Some(Storage::Direct(data)) = &self.locals[i] else {
                unreachable!()
            };
            data[start]
        };
        self.result.output.push(byte);
        Ok(())
    }
    fn write(&mut self, pc: Pc, loan: Pc, byte: u8) -> Result<(), Trap> {
        if let Some(lease) = &self.leases[loan] {
            lease.set(0, byte).map_err(|e| Trap::Buffer(pc, e))?;
        } else {
            let (i, start) = self.direct(loan);
            let Some(Storage::Direct(data)) = &mut self.locals[i] else {
                unreachable!()
            };
            data[start] = byte;
        }
        Ok(())
    }
    fn invoke(&mut self, pc: Pc, roots: &[Pc]) -> Result<(), Trap> {
        for &root in roots {
            self.read(pc, root)?;
        }
        Ok(())
    }
    fn publish(&mut self, pc: Pc, local: usize, how: Transfer) -> Result<(), Trap> {
        let size = self.code.program.locals[local];
        if self.result.sent.len() == MAX_EVENTS {
            return Err(Trap::Budget);
        }
        let storage = if how == Transfer::Copy {
            self.copied += size;
            if self.copied > 16 * 1024 * 1024 {
                return Err(Trap::Budget);
            }
            let copy = match self.locals[local].as_ref().unwrap() {
                Storage::Direct(b) => b.clone(),
                Storage::Parallel(_) => unreachable!(),
                Storage::Registered(b) => {
                    let read = b
                        .view()
                        .borrow(Access::Read)
                        .map_err(|e| Trap::Buffer(pc, e))?;
                    (0..size).map(|i| read.get(i).unwrap()).collect()
                }
            };
            Storage::Direct(copy)
        } else {
            self.locals[local].take().unwrap()
        };
        self.result.sent.push(Payload {
            storage,
            range: 0..size,
            access: Access::Write,
        });
        Ok(())
    }
    fn finish(mut self, mut exit: Result<Pc, Trap>) -> (Execution, Result<(), Trap>) {
        for child in std::mem::take(&mut self.pending) {
            if let Err(trap) = self.invoke(child, self.code.child_roots(child))
                && exit.is_ok()
            {
                exit = Err(trap);
            }
        }
        while let Some((pc, root, rollback)) = self.deferred.pop() {
            if rollback && exit.is_ok() {
                continue;
            }
            if let Err(trap) = self.read(pc, root)
                && exit.is_ok()
            {
                exit = Err(trap);
            }
        }
        if let Ok(pc) = exit
            && let Op::Escape(slot, _) = self.code.program.ops[pc]
        {
            let (place, access) = self.code.loan(self.code.root(slot));
            let Base::Local(i) = place.base else {
                unreachable!()
            };
            self.result.escaped = Some(Payload {
                storage: self.locals[i].take().unwrap(),
                range: place.range.clone(),
                access,
            });
        }
        (self.result, exit.map(|_| ()))
    }
}
