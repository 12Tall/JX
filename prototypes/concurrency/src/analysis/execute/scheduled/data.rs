//! The only authorities sent to a leaf are a read-only capture or a whole
//! owned allocation. Never publish a frame, an input View, or a writable loan.
use super::*;

pub(super) enum Admission {
    Mobile(MobileLease),
    Shared(ScopedRead),
}
pub(super) enum Capture {
    Registered(ScopedRead),
    Local(Arc<[AtomicU8]>, usize),
}
impl Capture {
    pub(super) fn first(&self) -> u8 {
        match self {
            Self::Registered(read) => read.first(),
            Self::Local(bytes, start) => bytes[*start].load(Ordering::Relaxed),
        }
    }
}

// Releasing a slot and dropping a pre-start payload must not rely on the leaf
// having run. On rejection the parent instead recovers the original storage.
struct Delivery {
    payload: Option<Payload>,
    busy: Arc<AtomicUsize>,
}
impl Drop for Delivery {
    fn drop(&mut self) {
        drop(self.payload.take());
        self.busy.fetch_sub(1, Ordering::Release);
    }
}
impl Machine {
    pub(super) fn admit(
        &mut self,
        task: &Task,
        pc: Pc,
        place: &Place,
        access: Access,
    ) -> Result<(), Trap> {
        let view = match place.base {
            Base::Input(i) => self.inputs[i].slice(place.range.clone()),
            Base::Local(i) => match self.locals[i].as_ref().unwrap() {
                Storage::Parallel(_) => {
                    debug_assert_eq!(self.code.decision(pc), Some(Decision::Direct));
                    return Ok(());
                }
                Storage::Registered(buf) => buf.view().slice(place.range.clone()),
                Storage::Direct(_) => unreachable!(),
            },
            Base::Opaque => unreachable!(),
        };
        let token = view
            .and_then(|view| task.borrow_at(&view, access, Site::Instruction(pc)))
            .map_err(|e| Trap::Buffer(pc, e))?;
        self.permits[pc] = Some(Admission::Mobile(token));
        self.report.execution.checks += 1;
        Ok(())
    }
    fn direct(&self, root: Pc) -> (&Arc<[AtomicU8]>, usize) {
        let (place, _) = self.code.loan(root);
        let Base::Local(i) = place.base else {
            unreachable!()
        };
        let Some(Storage::Parallel(bytes)) = &self.locals[i] else {
            unreachable!()
        };
        (bytes, place.range.start)
    }
    pub(super) fn first(&self, root: Pc) -> u8 {
        match &self.permits[root] {
            Some(Admission::Shared(read)) => read.first(),
            Some(Admission::Mobile(token)) => token.get(0).unwrap(),
            None => {
                let (bytes, start) = self.direct(root);
                bytes[start].load(Ordering::Relaxed)
            }
        }
    }
    pub(super) fn read(&mut self, root: Pc) -> Result<(), Trap> {
        if self.report.execution.output.len() >= MAX_EVENTS {
            return Err(Trap::Budget);
        }
        let byte = self.first(root);
        self.report.execution.output.push(byte);
        Ok(())
    }
    pub(super) fn write(&self, root: Pc, value: u8) {
        match &self.permits[root] {
            Some(Admission::Mobile(token)) => token.set(0, value).unwrap(),
            Some(Admission::Shared(_)) => unreachable!(),
            None => {
                let (bytes, start) = self.direct(root);
                bytes[start].store(value, Ordering::Relaxed);
            }
        }
    }
    pub(super) fn capture(&mut self, root: Pc) -> Capture {
        // Reuse an admitted read, including while the caller is closing the
        // input. Children cannot initiate a fresh borrow through this handle.
        if let Some(admission) = self.permits[root].take() {
            let shared = match admission {
                Admission::Mobile(token) => token.into_scoped_read(),
                Admission::Shared(shared) => shared,
            };
            self.permits[root] = Some(Admission::Shared(shared.clone()));
            Capture::Registered(shared)
        } else {
            let (bytes, start) = self.direct(root);
            Capture::Local(bytes.clone(), start)
        }
    }
    fn copy(&mut self, task: &Task, pc: Pc, i: usize, size: usize) -> Result<Storage, Trap> {
        if self.copied + size > 16 * 1024 * 1024 {
            return Err(Trap::Budget);
        }
        let bytes = match self.locals[i].as_ref().unwrap() {
            Storage::Parallel(bytes) => bytes.iter().map(|b| b.load(Ordering::Relaxed)).collect(),
            Storage::Registered(buf) => {
                let read = task
                    .borrow_at(&buf.view(), Access::Read, Site::Instruction(pc))
                    .map_err(|e| Trap::Buffer(pc, e))?;
                (0..size).map(|i| read.get(i).unwrap()).collect()
            }
            Storage::Direct(_) => unreachable!(),
        };
        Ok(Storage::Direct(bytes))
    }
    pub(super) fn submit(
        &mut self,
        task: &Task,
        pc: Pc,
        local: usize,
        how: Transfer,
        capacity: usize,
    ) -> Result<bool, Trap> {
        // One producer per machine: only this task can increase busy.
        if self.busy.load(Ordering::Acquire) >= capacity
            || (how == Transfer::Copy && !task.leaf_available())
        {
            self.report.rejected += 1;
            return Ok(false);
        }
        let size = self.code.program.locals[local];
        let storage = if how == Transfer::Copy {
            self.copy(task, pc, local, size)?
        } else {
            self.locals[local].take().unwrap()
        };
        let payload = Payload {
            storage,
            range: 0..size,
            access: Access::Write,
        };
        self.busy.fetch_add(1, Ordering::Relaxed);
        let parcel = Delivery {
            payload: Some(payload),
            busy: self.busy.clone(),
        };
        let delivered = Arc::new(OnceLock::new());
        let result = delivered.clone();
        let migrations = self.child_migrations.clone();
        match task.try_leaf(parcel, move |child, mut job| async move {
            migrate(&child, &migrations).await?;
            result.set(job.payload.take().unwrap()).unwrap();
            Ok(())
        }) {
            Ok(_) => {
                if how == Transfer::Copy {
                    self.copied += size;
                }
                self.deliveries.push(delivered);
                self.report.accepted += 1;
                Ok(true)
            }
            Err(mut original) => {
                if how != Transfer::Copy {
                    self.locals[local] = Some(original.payload.take().unwrap().storage);
                }
                self.report.rejected += 1;
                Ok(false)
            }
        }
    }
}
