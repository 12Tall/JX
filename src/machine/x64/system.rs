//! Linux x86-64 runtime calls. Restore RSP before any diagnostic branch.
use super::{Builtin, Code, Pos};

impl Code {
    pub(super) fn clock_value(&mut self, op: Builtin, pos: Pos) {
        let (id, scale, unavailable, overflow) = match op {
            Builtin::UnixMillis => (
                0,
                1000i32,
                "wall clock unavailable",
                "wall clock out of range",
            ),
            Builtin::MonotonicNanos => (
                1,
                1_000_000_000,
                "monotonic clock unavailable",
                "monotonic clock out of range",
            ),
            _ => unreachable!(),
        };
        self.emit(&[0x48, 0x83, 0xec, 16, 0x48, 0x89, 0xe6]); // timespec on stack, rsi = rsp
        self.emit(&[0xbf, id, 0, 0, 0, 0xb8, 228, 0, 0, 0, 0x0f, 0x05]); // clock_gettime
        self.emit(&[0x5f, 0x59, 0x85, 0xc0]); // pop rdi (sec), pop rcx (ns), test eax,eax
        self.guard(0x74, pos, unavailable);
        self.emit(&[0x48, 0x81, 0xf9]);
        self.emit(&1_000_000_000i32.to_le_bytes());
        self.guard(0x72, pos, unavailable); // unsigned ns < 1e9
        if op == Builtin::UnixMillis {
            self.emit(&[0x89, 0xc8, 0x31, 0xd2, 0xbe]); // eax = ns, edx = 0
            self.emit(&1_000_000i32.to_le_bytes());
            self.emit(&[0xf7, 0xf6, 0x89, 0xc1]); // div esi, ecx = ms
        } else {
            self.emit(&[0x48, 0x85, 0xff]); // monotonic seconds must be nonnegative
            self.guard(0x79, pos, unavailable);
        }
        self.emit(&[0x48, 0x69, 0xc7]); // imul rax,rdi,scale
        self.emit(&scale.to_le_bytes());
        self.guard(0x71, pos, overflow);
        self.emit(&[0x48, 0x01, 0xc8]); // add rax,rcx
        self.guard(0x71, pos, overflow);
    }

    pub(super) fn secure_int(&mut self, pos: Pos) -> Result<(), String> {
        self.emit(&[0x50, 0x48, 0x89, 0xe7]); // reserve a word, rdi = rsp
        self.emit(&[0xbe, 4, 0, 0, 0, 0x31, 0xd2]); // remaining bytes, flags = 0
        let next = self.bytes.len();
        self.emit(&[0xb8, 0x3e, 1, 0, 0, 0x0f, 0x05]); // getrandom
        self.emit(&[0x48, 0x83, 0xf8, 0xfc]); // retry -EINTR
        let interrupted = self.offset(&[0x0f, 0x84]);
        self.patch(interrupted, next)?;
        self.emit(&[0x48, 0x85, 0xc0]);
        let failed = self.offset(&[0x0f, 0x8e]); // zero or negative
        self.emit(&[0x48, 0x01, 0xc7, 0x48, 0x29, 0xc6]); // advance buffer and reduce remaining
        let partial = self.offset(&[0x0f, 0x8f]); // more bytes needed
        self.patch(partial, next)?;
        self.here(failed)?;
        self.emit(&[0x58, 0x85, 0xf6]); // pop rax, test esi,esi
        self.guard(0x74, pos, "system random source unavailable");
        Ok(())
    }
}
