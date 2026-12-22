//! Linked standard-module calls, selected by declaration identity, not spelling.
#[path = "math.rs"]
mod math;
#[path = "system.rs"]
mod system;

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
            #[cfg(feature = "c-abi-probe")]
            ProbeMix | ProbeSum => return self.probe_call(dst, b, args),
            MakeDir | RemoveDir | ReadDir | CurrentDir | GetEnv | RunProcess | ReadText
            | ReadStdin | JoinPath | WriteTextNew | WriteStdout | WriteStderr | Arg => {
                return self.file_tools(dst, b, args, pos);
            }
            UnixMillis | MonotonicNanos => self.clock_value(b, pos),
            SecureI32 => self.secure_int(pos)?,
            ProcessId if self.windows.is_some() => self.windows_pid(),
            ProcessId => self.emit(&[0xb8, 39, 0, 0, 0, 0x0f, 0x05]), // getpid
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
            Numeric(_) | Regex(_) | Tui(_) => return self.library_call(dst, b, args, pos),
            DeepEqual => return self.deep_equal(dst, args[0], args[1], pos),
            Abs | AbsI64 | AbsF64 | Clamp | ClampI64 | ClampF64 | IsNaN | IsFinite | IsInfinite
            | IsNormal | IsSubnormal | IsNegativeZero | Floor | Ceil | Trunc | Round | Sqrt => {
                self.scalar_math(b, args, pos)?
            }
            Elementary(op) => {
                self.load(6, args[0]); // rsi = first argument bits
                if args.len() == 2 {
                    self.load(2, args[1]); // rdx = second argument bits
                }
                self.emit(&[0xbf]); // mov edi, command
                self.emit(&(op as u32).to_le_bytes());
                let at = self.offset(&[0xe8]);
                self.elementary_calls.push(at);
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
            // Private to generated protobuf code. $readText checks the whole
            // UTF-8 payload before packing each scalar into a little-endian word.
            Utf8Char => {
                self.load(2, args[0]);
                self.load(1, args[1]);
                self.emit(&[0x8d, 0x41, 0xff, 0x83, 0xf8, 3]); // size - 1 <= 3
                self.guard(0x76, pos, "invalid UTF-8 character");
                self.alloc_text();
                self.check_text(pos);
                self.emit(&[0xc7, 0x40, 8, 1, 0, 0, 0]); // one scalar
                self.emit(&[0x89, 0x50, 12]); // small text records occupy a page
                self.finish_text(dst);
                return Ok(());
            }
            ByteLength | ByteAt | Utf8Length | Utf8ByteAt => {
                self.load(7, args[0]);
                self.text_address();
                if matches!(b, ByteLength | Utf8Length) {
                    self.emit(&[0x8b, 0x06]);
                } else {
                    self.load(0, args[1]);
                    self.emit(&[0x3b, 0x06]);
                    self.guard(0x72, pos, "byte index out of bounds");
                    self.emit(&[0x0f, 0xb6, 0x44, 0x06, 8]);
                }
            }
            HashString => {
                // FNV-1a over the byte count, including embedded NULs.
                self.load(7, args[0]);
                self.text_address();
                self.emit(&[0xb8]);
                self.emit(&2166136261u32.to_le_bytes());
                self.emit(&[0x8b, 0x0e, 0x85, 0xc9]); // ecx = bytes
                let empty = self.offset(&[0x0f, 0x84]);
                let next = self.bytes.len();
                self.emit(&[0x32, 0x46, 8, 0x69, 0xc0]); // xor al,[rsi+8]; imul eax,eax,prime
                self.emit(&16777619u32.to_le_bytes());
                self.emit(&[0x48, 0xff, 0xc6, 0xff, 0xc9]); // inc rsi; dec ecx
                let more = self.offset(&[0x0f, 0x85]);
                self.patch(more, next)?;
                self.here(empty)?;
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

    #[cfg(feature = "c-abi-probe")]
    fn probe_call(&mut self, dst: Slot, builtin: Builtin, args: &[Slot]) -> Result<(), String> {
        // Save JX locals and arena bounds. RBX is callee-saved under SysV
        // and holds our exact stack pointer across the aligned C call.
        self.emit(&[0x53, 0x41, 0x50, 0x41, 0x51, 0x41, 0x52, 0x41, 0x53]);
        self.emit(&[0x48, 0x89, 0xe3, 0x48, 0x83, 0xe4, 0xf0]);
        use crate::machine::link::Symbol;
        let symbol = if builtin == Builtin::ProbeMix {
            self.load(7, args[0]); // edi
            self.load(6, args[1]); // rsi, full i64
            self.load(2, args[2]); // edx
            Symbol::Mix
        } else {
            self.load(7, args[0]);
            self.text_address(); // rsi -> byte count, scalar count, bytes
            self.emit(&[0x48, 0x8d, 0x7e, 8, 0x8b, 0x36]); // rdi = bytes, esi = available
            self.emit(&[0x85, 0xf6, 0x75, 2, 0x31, 0xff]); // NULL for empty text
            self.load(2, args[1]); // edx = requested prefix
            self.emit(&[0x48, 0x83, 0xec, 16, 0x48, 0x89, 0xe1]); // rcx = caller-owned out
            Symbol::Sum
        };
        // Reserve a RIP-relative GOT call. The static linker changes this
        // to NOP + CALL rel32 without moving any following code.
        let displacement = self.offset(&[0xff, 0x15]);
        self.probe_calls.push((displacement, symbol));
        if builtin == Builtin::ProbeSum {
            self.emit(&[0x48, 0x63, 0xc0, 0x85, 0xc0, 0x75, 4]); // sign-extend status
            self.emit(&[0x48, 0x8b, 4, 0x24]); // read out only on success
        }
        self.emit(&[
            0x48, 0x89, 0xdc, 0x41, 0x5b, 0x41, 0x5a, 0x41, 0x59, 0x41, 0x58, 0x5b,
        ]);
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
