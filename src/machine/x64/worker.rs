//! ELF-only glue. The host assembler encodes the fixed, relocation-free Linux
//! syscall shim once when building JX. Building a JX program invokes no tools.
use super::{Code, Pos, Slot, cleanup, mailbox, resource};
use crate::stdlib::Builtin;

pub(super) const WORK: u32 = mailbox::TICKET + 1;
const OVERFLOW: &str = "worker i32 overflow";
const REMAINDER: &str = "worker remainder by zero";
const CLOCK: &str = "cannot read monotonic clock";
const EXPIRED: &str = "task group deadline exceeded";
const CANCELLED: &str = "task group cancelled";
const OUTSIDE: &str = "task group operation requires a parallel or parallel all block";

#[derive(Clone, Copy)]
#[repr(usize)]
enum Entry {
    Enter = 1,
    Check,
    Spawn,
    Stop,
    Join,
    Drain,
    Leave,
    Abort,
    Limit,
    Cancel,
    Plan,
    Run,
    After,
    Reserve,
    Confirm,
}

#[derive(Default)]
pub(super) struct Workers {
    pub state: Option<u32>,
    pub function: usize,
    sources: Vec<String>,
    calls: Vec<(usize, Entry)>,
    pub diagnostics: Vec<usize>,
}

impl Code {
    pub(super) fn worker_state(&mut self, sources: &[&str], json: bool) -> Result<(), String> {
        self.workers.sources = sources
            .iter()
            .map(|s| {
                if json {
                    let quoted = crate::diagnostic::quote(s);
                    quoted[1..quoted.len() - 1].to_owned()
                } else {
                    (*s).to_owned()
                }
            })
            .collect();
        let longest = self
            .workers
            .sources
            .iter()
            .map(String::len)
            .max()
            .unwrap_or(0);
        // 16 sites, each with a u32 id, two usize coordinates and separators.
        // Reserve only BSS; long paths must never truncate a JSON escape.
        let base = self.reserve_cell()?;
        for _ in 0..longest + 96 {
            self.reserve_cell()?;
        }
        self.workers.state = Some(base);
        Ok(())
    }
    fn worker_call(&mut self, entry: Entry) {
        self.emit(&[0xbf]);
        self.emit(&self.workers.state.expect("task registry").to_le_bytes());
        let at = self.offset(&[0xe8]);
        self.workers.calls.push((at, entry));
    }
    pub(super) fn emit_workers(&mut self, runtime: &super::Runtime) -> Result<(), String> {
        if self.workers.calls.is_empty() {
            return Ok(());
        }
        let bytes = runtime
            .workers
            .ok_or("JX backend: missing worker runtime")?;
        let offset = |i: usize| -> Result<usize, String> {
            let field = bytes
                .get(i * 4..i * 4 + 4)
                .ok_or("JX backend: truncated worker table")?;
            Ok(u32::from_le_bytes(field.try_into().unwrap()) as usize)
        };
        let start = self.bytes.len();
        let len = offset(0)?;
        self.emit(bytes.get(..len).ok_or("invalid worker image")?);
        for (at, entry) in std::mem::take(&mut self.workers.calls) {
            let dest = offset(entry as usize)?;
            if !(4 * (Entry::Confirm as usize + 1)..len).contains(&dest) {
                return Err("JX backend: invalid worker relocation".into());
            }
            self.patch(at, start + dest)?;
        }
        Ok(())
    }
    fn reject_status(&mut self, status: u8, pos: Pos, reason: &'static str) {
        self.emit(&[0x83, 0xf8, status]);
        self.guard(0x75, pos, reason);
    }
    pub(super) fn enter_group(&mut self, fast: bool, pos: Pos) {
        self.emit(&[0xbe, u8::from(fast), 0, 0, 0]);
        self.worker_call(Entry::Enter);
        self.emit(&[0x48, 0x85, 0xc0]);
        self.guard(0x74, pos, "task group allocation failed");
        self.register_action(pos, false, cleanup::Action::Group, &[]);
    }
    // The group pointer is unchanged once all inner groups have left.
    // Preserve RAX (the exception payload) on the way into a handler.
    pub(super) fn group_boundary(&mut self, enter: bool) {
        if let Some(registry) = self.workers.state {
            self.emit(&[0xb9]);
            self.emit(&registry.to_le_bytes());
            self.emit(&[0x48, 0x8b, 0x09, 0x48, 0x85, 0xc9, 0x74, 6]); // rcx = active group or null
            self.emit(&[0xff, if enter { 0x81 } else { 0x89 }]); // inc/dec dword [rcx+1272]
            self.emit(&1272u32.to_le_bytes());
        }
    }
    pub(super) fn abort_groups(&mut self) {
        if self.workers.state.is_some() {
            self.worker_call(Entry::Abort);
        }
    }
    pub(super) fn leave_group(&mut self, pos: Pos, failing: bool) -> Result<(), String> {
        if !failing {
            self.worker_call(Entry::Run);
        }
        let next = self.bytes.len();
        self.worker_call(Entry::Drain);
        self.emit(&[0x85, 0xc0]);
        let done = self.offset(&[0x0f, 0x84]);
        self.confirm_worker()?;
        let again = self.offset(&[0xe9]);
        self.patch(again, next)?;
        self.here(done)?;
        if self.exceptions {
            // Any previous diagnostic now belongs to its exception object.
            self.emit(&[0xb9]);
            self.emit(&self.workers.state.unwrap().to_le_bytes());
            self.emit(&[0xc7, 0x41, 12, 0, 0, 0, 0]);
        }
        self.worker_call(Entry::Leave);
        if !failing {
            self.reject_status(5, pos, CANCELLED);
            self.reject_status(6, pos, EXPIRED);
            self.reject_status(8, pos, CLOCK);
            self.dynamic_fault(pos)?;
        }
        Ok(())
    }
    fn dynamic_fault(&mut self, pos: Pos) -> Result<(), String> {
        if self.exceptions && self.secondary.is_none() {
            self.emit(&[0x83, 0xf8, 13]);
            return self.buffer_guard(
                0x75,
                pos,
                "parallel group failed",
                self.workers.state.unwrap() + 12,
            );
        }
        if self.secondary.is_none() {
            self.workers.diagnostics.push(self.errors.len());
        }
        self.reject_status(13, pos, "parallel group failed");
        Ok(())
    }
    fn group_status(&mut self, pos: Pos, outside: &'static str) {
        for (code, message) in [
            (3, OVERFLOW),
            (4, REMAINDER),
            (5, CANCELLED),
            (6, EXPIRED),
            (7, "task group is unwinding"),
            (8, CLOCK),
            (11, outside),
        ] {
            self.reject_status(code, pos, message);
        }
    }
    fn plan_rule(&mut self, b: Builtin, args: &[Slot], pos: Pos) -> Result<(), String> {
        if b == Builtin::RunPlan {
            self.worker_call(Entry::Run);
        } else {
            for (reg, arg) in [
                (6, args[0]),
                (2, args[1]),
                (1, *args.get(2).unwrap_or(&args[1])),
            ] {
                self.load(reg, arg);
                self.emit(&[0xf7, 0xd8 + reg]);
            }
            self.emit(&[0x41, 0xb9, u8::from(b == Builtin::AfterEither), 0, 0, 0]);
            let site = format!("{}:{pos}\0", self.workers.sources[self.workers.function]);
            let at = self.offset(&[0x4c, 0x8d, 0x15]);
            let skip = self.offset(&[0xe9]);
            self.here(at)?;
            self.emit(site.as_bytes());
            self.here(skip)?;
            self.worker_call(Entry::After);
            self.reject_status(
                14,
                pos,
                "dependencies require workers in the same open plan",
            );
            self.reject_status(15, pos, "worker already has a dependency rule");
            self.dynamic_fault(pos)?;
        }
        self.group_status(pos, OUTSIDE);
        Ok(())
    }
    // EAX is the tagged reference removed from the group registry. Return
    // permissions before dropping it, including on the exceptional join path.
    fn confirm_worker(&mut self) -> Result<(), String> {
        self.emit(&[0x50, 0x89, 0xc6, 0xf7, 0xde]);
        self.worker_call(Entry::Confirm);
        self.emit(&[0x85, 0xc0]);
        let detached = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x52, 0x50, 0x89, 0xc7]);
        self.finish_close()?;
        self.emit(&[0x58, 0xf7, 0xd8]);
        self.release_text();
        let next = self.bytes.len();
        self.emit(&[0x58, 0x85, 0xc0]);
        let done = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x8b, 0x50, 120, 0x52, 0xf7, 0xd8]);
        self.release_text();
        let more = self.offset(&[0xe9]);
        self.patch(more, next)?;
        self.here(done)?;
        self.here(detached)?;
        self.emit(&[0x58]);
        self.release_text();
        Ok(())
    }
    fn borrowed_worker(&mut self, b: Builtin, args: &[Slot], pos: Pos) {
        // EDI=owner, ESI=inert work. Input is read directly by a lane;
        // independent output storage is allocated before acquiring the loan.
        let mode = match b {
            Builtin::PlanReadScan => 1,
            Builtin::PlanRangeScan => 2,
            _ => 3,
        };
        self.emit(&[0x89, 0x7e, 104, 0xc6, 0x46, 108, mode]);
        if mode == 1 {
            self.emit(&[0x8b, 0x47, 20, 0x89, 0x46, 116]);
        } else {
            self.load(0, args[1]);
            self.emit(&[0x89, 0x46, 112]);
            self.load(0, args[2]);
            self.emit(&[0x89, 0x46, 116]);
            if mode == 3 {
                self.load(0, args[3]);
                self.emit(&[0x89, 0x46, 52]);
            }
        }
        self.worker_call(Entry::Reserve);
        self.reject_status(
            16,
            pos,
            if mode == 3 {
                "buffer write range out of bounds"
            } else {
                "buffer read range out of bounds"
            },
        );
        self.reject_status(17, pos, "buffer borrow conflict");
        self.reject_status(18, pos, "overlapping buffer write ranges");
        self.reject_status(19, pos, "cannot start worker thread");
        self.reject_status(20, pos, "buffer allocation failed");
    }
    fn launch(&mut self, dst: Slot, b: Builtin, args: &[Slot], pos: Pos) -> Result<(), String> {
        self.worker_call(Entry::Check);
        let outside = match b {
            Builtin::StartScan => "startScan requires a parallel all block or parallel block",
            Builtin::StartMap => "startMap requires a parallel block or parallel all block",
            Builtin::PlanScan => "planScan requires a parallel block or parallel all block",
            Builtin::PlanReadScan => "planReadScan requires a parallel block or parallel all block",
            Builtin::PlanRangeScan => {
                "planRangeScan requires a parallel block or parallel all block"
            }
            Builtin::PlanWriteMap => "planWriteMap requires a parallel block or parallel all block",
            _ => "planMap requires a parallel block or parallel all block",
        };
        self.group_status(pos, outside);
        self.reject_status(12, pos, "worker limit exceeded (16 unjoined workers)");
        let borrowed = matches!(
            b,
            Builtin::PlanReadScan | Builtin::PlanRangeScan | Builtin::PlanWriteMap
        );
        if borrowed {
            self.resource_handle(args[0]);
            self.open_buffer(pos);
        } else {
            self.require_delivery(args[0], pos);
        }
        // Root an inert handle before attempting clone. The registry takes
        // its own strong reference only on success, never a raw parent slot.
        self.emit(&[0xb9, 0xf4, 0x0f, 0, 0]); // one page, including 12-byte header
        self.alloc_text();
        self.emit(&[0x85, 0xc0]);
        self.guard(0x75, pos, "task allocation failed");
        self.header(WORK);
        self.emit(&[0x31, 0xc9]);
        for disp in (20..128).step_by(8) {
            self.emit(&[0x48, 0x89, 0x48, disp]);
        }
        self.emit(&[0x48, 0x89, 0x88, 128, 0, 0, 0]);
        self.emit(&[0xf7, 0xd8]);
        self.save_owned(dst);
        self.resource_handle(args[0]);
        self.load(6, dst);
        self.emit(&[0xf7, 0xde]);
        if borrowed {
            self.borrowed_worker(b, args, pos);
            return Ok(());
        }
        if let Some(&kernel) = args.get(1) {
            self.load(0, kernel);
            self.emit(&[0x89, 0x46, 52]);
        }
        self.emit(&[
            0x8b, 0x47, 20, 0x89, 0x46, 20, 0x48, 0x8b, 0x47, 24, 0x48, 0x89, 0x46, 24,
        ]);
        self.worker_call(if matches!(b, Builtin::PlanScan | Builtin::PlanMap) {
            Entry::Plan
        } else {
            Entry::Spawn
        });
        self.emit(&[0x48, 0x85, 0xc0]);
        let started = self.offset(&[0x0f, 0x89]);
        self.load(1, dst);
        self.emit(&[0xf7, 0xd9, 0xc7, 0x41, 20, 0, 0, 0, 0]); // delivery still owns mapping
        self.emit(&[0x48, 0x85, 0xc0]);
        self.guard(0x79, pos, "cannot start worker thread");
        self.here(started)?;
        self.resource_handle(args[0]);
        self.emit(&[0x31, 0xc0, 0x89, 0x47, 20, 0x48, 0x89, 0x47, 24]);
        self.finish_ticket("started", false)
    }
    fn wait_worker(
        &mut self,
        dst: Slot,
        args: &[Slot],
        pos: Pos,
        take: bool,
    ) -> Result<(), String> {
        if let Some(&ms) = args.get(1) {
            self.load(2, ms);
            self.emit(&[0x85, 0xd2]);
            self.guard(0x79, pos, "timeout must be non-negative");
        } else {
            self.emit(&[0xba, 255, 255, 255, 255]);
        }
        self.worker_call(Entry::Join);
        self.emit(&[0x85, 0xd2]);
        let cached = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x50, 0x89, 0xf0, 0xf7, 0xd8]);
        self.confirm_worker()?;
        self.emit(&[0x58]);
        self.here(cached)?;
        self.reject_status(3, pos, OVERFLOW);
        self.reject_status(4, pos, REMAINDER);
        self.reject_status(8, pos, CLOCK);
        if !take {
            let cancelled = self.pool.intern("cancelled")?;
            self.emit(&[0xb9]);
            self.emit(&cancelled.to_le_bytes());
            for (status, name) in [(0, "timeout"), (1, "completed"), (6, "expired")] {
                let value = self.pool.intern(name)?;
                self.emit(&[0x83, 0xf8, status, 0x75, 5, 0xb9]);
                self.emit(&value.to_le_bytes());
            }
            self.emit(&[0x89, 0xc8]);
        } else {
            self.reject_status(5, pos, CANCELLED);
            self.reject_status(6, pos, EXPIRED);
            self.reject_status(9, pos, OVERFLOW);
            self.reject_status(10, pos, REMAINDER);
            self.emit(&[0x83, 0xf8, 1]);
            self.guard(0x74, pos, "worker was cancelled");
            self.resource_handle(args[0]);
            self.emit(&[0x83, 0x7f, 108, 3]);
            self.guard(
                0x75,
                pos,
                "planWriteMap writes back to its input; use join instead",
            );
            self.emit(&[0x83, 0x7f, 36, 0]);
            self.guard(0x74, pos, "worker result already taken");
            self.mailbox_record(resource::BUFFER, pos);
            self.emit(&[
                0xc6, 0x47, 36, 1, 0x31, 0xc9, 0x87, 0x4f, 20, 0x89, 0x48, 20,
            ]);
            self.emit(&[0x48, 0x87, 0x4f, 24, 0x48, 0x89, 0x48, 24, 0xf7, 0xd8]);
        }
        self.save_owned(dst);
        Ok(())
    }
    pub(super) fn worker(
        &mut self,
        dst: Slot,
        b: Builtin,
        args: &[Slot],
        pos: Pos,
    ) -> Result<(), String> {
        use Builtin::*;
        self.text.mailboxes = true;
        match b {
            StartScan | StartMap | PlanScan | PlanMap | PlanReadScan | PlanRangeScan
            | PlanWriteMap => return self.launch(dst, b, args, pos),
            RunPlan | After | AfterBoth | AfterEither => self.plan_rule(b, args, pos)?,
            SetDeadline | CancelGroup => {
                if b == SetDeadline {
                    self.load(6, args[0]);
                    self.emit(&[0x85, 0xf6]);
                    self.guard(0x79, pos, "timeout must be non-negative");
                }
                self.emit(&[0xbf]);
                self.emit(&self.workers.state.unwrap().to_le_bytes());
                self.emit(&[0x48, 0x83, 0x3f, 0]);
                self.guard(0x75, pos, OUTSIDE);
                self.worker_call(if b == SetDeadline {
                    Entry::Limit
                } else {
                    Entry::Cancel
                });
                self.emit(&[0x85, 0xc0]);
                self.guard(0x79, pos, CLOCK);
            }
            _ => {
                self.load(6, args[0]);
                self.emit(&[0xf7, 0xde]);
                match b {
                    Joined => self.emit(&[0x8b, 0x46, 16]),
                    RequestStop => self.worker_call(Entry::Stop),
                    Join | JoinFor | ResultBuffer => {
                        return self.wait_worker(dst, args, pos, b == ResultBuffer);
                    }
                    _ => return Err("invalid worker operation".into()),
                }
            }
        }
        self.save(0, dst);
        Ok(())
    }
}
