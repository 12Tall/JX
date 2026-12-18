//! Linked standard-module calls, selected by declaration identity, not spelling.
#[path = "math.rs"]
mod math;

use super::{Code, Pos, Slot};
use crate::stdlib::Builtin;

impl Code {
    pub(super) fn builtin(
        &mut self,
        dst: Slot,
        b: Builtin,
        args: &[Slot],
        pos: Pos,
    ) -> Result<(), String> {
        use Builtin::*;
        match b {
            ReadText | ReadStdin | JoinPath | WriteTextNew | WriteStdout | WriteStderr | Arg => {
                return self.file_tools(dst, b, args, pos);
            }
            ArgCount => {
                self.data_address(0, self.process_state.expect("process state"));
                // Exclude argv[0], saturating for an empty argument vector.
                self.emit(&[0x48, 0x8b, 0, 0x8b, 0, 0x83, 0xe8, 1, 0x83, 0xd0, 0]);
            }
            SetExitCode => {
                self.load(0, args[0]);
                self.emit(&[0x3d, 255, 0, 0, 0]);
                self.guard(0x76, pos, "exit code must be in 0..255");
                self.data_address(1, self.process_state.expect("process state"));
                self.emit(&[0x89, 0x41, 8, 0x31, 0xc0]);
            }
            DeepEqual => return self.deep_equal(dst, args[0], args[1], pos),
            Abs | AbsI64 | AbsF64 | Clamp | ClampI64 | ClampF64 | IsNaN | IsFinite | IsInfinite
            | IsNormal | IsSubnormal | IsNegativeZero | Floor | Ceil | Trunc | Round | Sqrt => {
                self.scalar_math(b, args, pos)?
            }
            Min | Max => {
                self.load(0, args[0]);
                self.load(1, args[1]);
                self.integer_binary(if b == Min { "min" } else { "max" }, pos, dst.1)?;
            }
            IsEven | IsOdd => {
                self.load(0, args[0]);
                self.emit(&[0x83, 0xe0, 1]);
                if b == IsEven {
                    self.emit(&[0x83, 0xf0, 1]);
                }
            }
            FromCode => {
                self.load(2, args[0]);
                self.emit(&[0x83, 0xfa, 127]);
                self.guard(0x76, pos, "ASCII code must be in 0..127");
                self.emit(&[0xb9, 1, 0, 0, 0]);
                self.alloc_text();
                self.check_text(pos);
                self.emit(&[0x89, 0x48, 8, 0x88, 0x50, 12]);
                self.finish_text(dst);
                return Ok(());
            }
            IsAscii | ToUpper | ToLower | CodeAt => {
                self.load(7, args[0]);
                self.text_address();
                // Valid UTF-8 has one byte per scalar iff every byte is ASCII.
                self.emit(&[0x8b, 0x0e, 0x3b, 0x4e, 4]);
                if b == IsAscii {
                    self.emit(&[0x0f, 0x94, 0xc0, 0x0f, 0xb6, 0xc0]);
                } else {
                    self.guard(0x74, pos, "expected an ASCII string");
                    if b == CodeAt {
                        self.load(0, args[1]);
                        self.emit(&[0x39, 0xc8]);
                        self.guard(0x72, pos, "ASCII index out of bounds");
                        self.emit(&[0x0f, 0xb6, 0x44, 0x06, 8]); // eax = byte [rsi+rax+8]
                    } else {
                        self.ascii_case(dst, b == ToUpper, pos)?;
                        return Ok(());
                    }
                }
            }
            Slot | Submit | Pending | Receive | Cancel | Status | Shutdown => {
                return self.mailbox(dst, b, args, pos);
            }
            _ if crate::machine::ir::worker_builtin(b) => {
                return self.worker(dst, b, args, pos);
            }
            _ => return self.resource(dst, b, args, pos),
        }
        self.save(0, dst);
        Ok(())
    }
    fn ascii_case(&mut self, dst: Slot, upper: bool, pos: Pos) -> Result<(), String> {
        self.alloc_text();
        self.check_text(pos);
        self.emit(&[0x89, 0x48, 8, 0x85, 0xc9]);
        let empty = self.offset(&[0x0f, 0x84]);
        // Copy backwards. Only the inclusive a..z or A..Z interval flips bit 5.
        let next = self.bytes.len();
        self.emit(&[0x8a, 0x54, 0x0e, 7]); // dl = [rsi+rcx+7]
        self.emit(&[0x80, 0xfa, if upper { b'a' } else { b'A' }, 0x72, 8]);
        self.emit(&[0x80, 0xfa, if upper { b'z' } else { b'Z' }, 0x77, 3]);
        self.emit(&[0x80, 0xf2, 32]);
        self.emit(&[0x88, 0x54, 0x08, 11, 0xff, 0xc9]);
        let more = self.offset(&[0x0f, 0x85]);
        self.patch(more, next)?;
        self.here(empty)?;
        self.finish_text(dst);
        Ok(())
    }
}
