//! A lexical registration needs no runtime stack: the active scopes are known
//! at each instruction. Faults branch to one shared landing pad per action.
//! A normal early exit emits its own suffix, retaining the lexical stack for
//! following code reached via other branches.
use super::{Code, Pos, Slot};

#[derive(Clone, Copy)]
pub(super) enum Action {
    Call(usize),
    Catch(usize),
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
            Action::Catch(_) => unreachable!("handler is a control transfer"),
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
        if self.exceptions && !failing {
            self.propagate();
        }
        if self.text.returns.contains(&target) {
            // Discard a returned handle or a suppressed error message.
            self.emit(&[0x50]);
            self.release_text();
            self.emit(&[0x58]);
        } else if self.exceptions && self.text.managed && failing {
            self.emit(&[0x48, 0x89, 0xc2, 0x48, 0xc1, 0xea, 32]);
            let success = self.offset(&[0x0f, 0x84]);
            self.release_text();
            self.here(success)?;
        }
        if let Some(skip) = skip {
            self.here(skip)?;
        } else if !self.exceptions {
            self.propagate();
        }
        Ok(())
    }

    pub(super) fn leave(&mut self, count: usize, end: bool) -> Result<(), String> {
        let mut removed = Vec::new();
        for _ in 0..count {
            let handler = self.handlers.pop().ok_or("invalid IR cleanup suffix")?;
            if matches!(handler.action, Action::Catch(_)) {
                self.group_boundary(false);
            }
            if !handler.on_error {
                self.invoke(&handler, false)?;
            }
            if !end {
                removed.push(handler);
            } else if let Action::Catch(target) = handler.action {
                self.catch_jumps
                    .extend(handler.faults.into_iter().map(|at| (at, target)));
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

impl Code {
    // Snapshot the reader or task registry's reusable [length, UTF-8]
    // buffer before cleanup can overwrite it. Count non-continuation bytes
    // because a worker dependency diagnostic may contain a source path.
    pub(super) fn buffer_guard(
        &mut self,
        success: u8,
        pos: Pos,
        message: &'static str,
        error: u32,
    ) -> Result<(), String> {
        let ok = self.offset(&[0x0f, success + 0x10]);
        self.emit(&[0xbe]);
        self.emit(&error.to_le_bytes());
        self.emit(&[0x8b, 0x0e]); // ecx = byte count
        self.alloc_text();
        self.emit(&[0x85, 0xc0]);
        let oom = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x8d, 0x78, 12, 0x83, 0xc6, 4, 0x31, 0xd2]); // edi=payload, esi=source, edx=0
        let count = self.bytes.len();
        self.emit(&[0x85, 0xc9]);
        let done = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x80, 0x3e, 0xc0, 0x7c, 2, 0xff, 0xc2, 0xa4, 0xff, 0xc9]); // signed byte < -64 skips inc edx; movsb
        let again = self.offset(&[0xe9]);
        self.patch(again, count)?;
        self.here(done)?;
        self.emit(&[0x89, 0x50, 8, 0xf7, 0xd8]); // scalar count; tag
        let have = self.offset(&[0xe9]);
        self.here(oom)?;
        let fallback = self.pool.intern(message)?;
        self.emit(&[0xb8]);
        self.emit(&fallback.to_le_bytes());
        self.here(have)?;
        self.raise(pos);
        self.here(ok)
    }

    // EAX holds an owned text handle. RAX transports it through the same
    // landing pads and frame exits as static faults.
    pub(super) fn raise(&mut self, pos: Pos) {
        self.throws.insert(self.errors.len());
        self.errors.push((pos, "#exception".into()));
        self.emit(&[0x48, 0xba]); // movabs rdx, error ID << 32
        self.emit(&((self.errors.len() as u64) << 32).to_le_bytes());
        self.emit(&[0x48, 0x09, 0xd0]); // or rax,rdx
        self.failure();
    }

    // Each entry contains a length and up to seven output bytes. Zero
    // means copy the original UTF-8 bytes. No allocation during failure.
    pub(super) fn exception_writer(&mut self, json: bool, helper: &[u8]) -> usize {
        let entry = self.bytes.len();
        self.emit(&[0x44, 0x89, 0xef]); // edi = message
        self.text_address();
        self.emit(helper);
        for ch in ('\0'..='\u{9f}').chain(['\u{2028}', '\u{2029}']) {
            let raw = ch.to_string();
            let mut escaped = crate::module::diagnostic_text(&raw);
            if json {
                let quoted = crate::diagnostic::quote(&escaped);
                escaped = quoted[1..quoted.len() - 1].into();
            }
            let mut row = [0; 8];
            if escaped != raw {
                row[0] = escaped.len() as u8;
                row[1..=escaped.len()].copy_from_slice(escaped.as_bytes());
            }
            self.emit(&row);
        }
        entry
    }

    pub(super) fn write_exception(&mut self, before: &str, entry: usize) -> Result<(), String> {
        let text = self.offset(&[0x48, 0x8d, 0x35]);
        self.emit(&[0xba]);
        self.emit(&(before.len() as u32).to_le_bytes());
        let failed = self.write_all()?;
        self.here(failed)?;
        let skip = self.offset(&[0xe9]);
        self.here(text)?;
        self.emit(before.as_bytes());
        self.here(skip)?;
        let call = self.offset(&[0xe8]);
        self.patch(call, entry)
    }
}
