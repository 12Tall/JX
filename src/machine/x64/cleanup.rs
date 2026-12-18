//! A lexical registration needs no runtime stack: the active scopes are known
//! at each instruction. Faults branch to one shared landing pad per action.
//! A normal early exit emits its own suffix, retaining the lexical stack for
//! following code reached via other branches.
use super::{Code, Pos, Slot};

#[derive(Clone, Copy)]
pub(super) enum Action {
    Call(usize),
    Print,
    Group,
    Drop(Slot),
    Temporary(Slot),
    ReleaseBatch(Slot),
    Builtin(Slot, crate::stdlib::Builtin),
}

pub(super) struct Handler {
    pos: Pos,
    on_error: bool,
    action: Action,
    args: Vec<Slot>,
    faults: Vec<usize>,
}

impl Code {
    pub(super) fn register(
        &mut self,
        pos: Pos,
        on_error: bool,
        target: Option<usize>,
        args: &[Slot],
    ) {
        self.register_action(
            pos,
            on_error,
            target.map_or(Action::Print, Action::Call),
            args,
        );
    }
    pub(super) fn register_action(
        &mut self,
        pos: Pos,
        on_error: bool,
        action: Action,
        args: &[Slot],
    ) {
        self.handlers.push(Handler {
            pos,
            on_error,
            action,
            args: args.to_vec(),
            faults: vec![],
        });
    }
    // A single-use operand is transferred to the callee. A named operand
    // stays live in its lexical scope. Depth errors precede both operations.
    pub(super) fn ordinary_args(&mut self, args: &[Slot]) -> Result<(), String> {
        let mut moved = vec![false; args.len()];
        let mut any_moved = false;
        for (i, &s) in args.iter().enumerate() {
            if !self.text.managed || !s.1.managed() {
                continue;
            }
            if self
                .handlers
                .iter()
                .any(|h| matches!(h.action, Action::Temporary(t) if t.0 == s.0))
                && !args[..i].iter().any(|t| t.0 == s.0)
            {
                moved[i] = true;
                any_moved = true;
            } else {
                self.load(0, s);
                self.retain_text();
            }
        }
        self.load_args(args)?;
        if any_moved {
            // EAX is not part of the incoming register ABI.
            self.emit(&[0x31, 0xc0]);
            for (i, &s) in args.iter().enumerate() {
                if moved[i] {
                    self.save(0, s);
                }
            }
        }
        Ok(())
    }
    pub(super) fn failure_len(&self) -> u8 {
        if self.handlers.is_empty() && self.text.roots.is_empty() {
            2
        } else {
            5
        }
    }

    pub(super) fn failure(&mut self) {
        let start = self.bytes.len();
        if self.handlers.is_empty() {
            self.frame_exit();
        } else {
            let jump = self.offset(&[0xe9]);
            self.handlers.last_mut().unwrap().faults.push(jump);
        }
        debug_assert_eq!(self.bytes.len() - start, self.failure_len() as usize);
    }

    pub(super) fn propagate(&mut self) {
        // Preserve the original error ID in RAX. The low word is a result only
        // after the high word has been checked.
        self.emit(&[
            0x48,
            0x89,
            0xc1, // mov rcx,rax; preserve RDX for f64 and i64
            0x48,
            0xc1,
            0xe9,
            32,
            0x74,
            self.failure_len(),
        ]);
        self.failure();
    }

    fn invoke(&mut self, handler: &Handler, failing: bool) -> Result<(), String> {
        let target = match handler.action {
            Action::Call(target) => target,
            Action::Group => return self.leave_group(handler.pos, failing),
            Action::ReleaseBatch(batch) => return self.release_batch(batch),
            Action::Print => return self.print_values(handler.pos, &handler.args, failing),
            Action::Drop(s) | Action::Temporary(s) => {
                self.clear_root(s);
                return Ok(());
            }
            Action::Builtin(dst, b) => {
                self.secondary = failing.then(Vec::new);
                self.builtin(dst, b, &handler.args, handler.pos)?;
                for at in self.secondary.take().unwrap_or_default() {
                    self.here(at)?;
                }
                if dst.1.managed() {
                    self.clear_root(dst);
                }
                return Ok(());
            }
        };
        if !self.arena {
            return Err("cleanup call without arena".into());
        }
        // R8 points at this arena's depth cell. The next arena starts after
        // that cell and ends at its own cell immediately before descriptors.
        self.data_address(0, self.array_base as u32);
        self.emit(&[0x49, 0x8d, 0x90]); // lea rdx,[r8+arena_span]
        self.emit(&(self.arena_span as u32).to_le_bytes());
        self.emit(&[0x48, 0x39, 0xc2]); // cmp rdx,rax
        let skip = if failing {
            Some(self.offset(&[0x0f, 0x87])) // secondary depth error: keep unwinding
        } else {
            self.guard(0x76, handler.pos, "cleanup depth exceeded");
            None
        };
        self.emit(&[0x41, 0x50, 0x52]); // push r8; push next limit
        self.retain_args(&handler.args);
        self.load_args(&handler.args)?;
        self.emit(&[0x41, 0x58]); // pop r8 (next arena limit)
        self.emit(&[0x4d, 0x8d, 0x88]); // lea r9,[r8-arena_bytes]
        self.emit(&(-(self.arena_bytes as i32)).to_le_bytes());
        self.enter_call();
        let at = self.offset(&[0xe8]);
        self.calls.push((at, target));
        self.leave_call();
        self.emit(&[0x41, 0x58]); // pop r8
        if self.text.returns.contains(&target) {
            // A discarded success owns a handle; a fault has a zero low word.
            self.emit(&[0x50]);
            self.release_text();
            self.emit(&[0x58]);
        }
        if let Some(skip) = skip {
            self.here(skip)?;
        } else {
            self.propagate();
        }
        Ok(())
    }

    pub(super) fn leave(&mut self, count: usize, end: bool) -> Result<(), String> {
        let mut removed = Vec::new();
        for _ in 0..count {
            let handler = self.handlers.pop().ok_or("invalid IR cleanup suffix")?;
            if !handler.on_error {
                self.invoke(&handler, false)?;
            }
            if !end {
                removed.push(handler);
            } else if !handler.faults.is_empty() {
                // An action is consumed before it starts. A secondary failure
                // cannot re-enter it, replace the original error, or suppress
                // the remaining actions. On success skip the entire pad.
                let skip = self.offset(&[0xe9]);
                for &at in &handler.faults {
                    self.here(at)?;
                }
                self.emit(&[0x50]); // push rax
                self.abort_groups();
                self.invoke(&handler, true)?;
                self.emit(&[0x58]); // pop rax
                self.failure();
                self.here(skip)?;
            }
        }
        self.handlers.extend(removed.into_iter().rev());
        Ok(())
    }
}
