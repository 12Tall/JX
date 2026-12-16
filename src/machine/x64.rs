//! Linux x86-64. Slots without a register or immediate keep a 4-byte stack home.
//! SysV integer arguments; RAX contains a low 32-bit result or an error index
//! in its high half. Only caller-saved registers and a saved RBP are used.
use super::ir::{Function, Op, Slot};
use crate::lexer::Pos;
mod layout;
use layout::Home;

// Low nibble shared by SETcc and Jcc. Flipping bit zero inverts the test.
fn comparison(op: &str) -> Option<u8> {
    Some(match op {
        "==" => 4,
        "!=" => 5,
        "<" => 12,
        "<=" => 14,
        ">" => 15,
        ">=" => 13,
        _ => return None,
    })
}

#[derive(Default)]
pub(super) struct Code {
    pub bytes: Vec<u8>,
    pub errors: Vec<(Pos, &'static str)>,
    homes: Vec<Home>,
    calls: Vec<(usize, usize)>,
    prints: Vec<usize>,
}

impl Code {
    fn emit(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }
    fn offset(&mut self, opcode: &[u8]) -> usize {
        self.emit(opcode);
        let at = self.bytes.len();
        self.emit(&[0; 4]);
        at
    }
    fn patch(&mut self, at: usize, target: usize) -> Result<(), String> {
        let end = at.checked_add(4).ok_or("invalid relocation")?;
        if target > self.bytes.len() {
            return Err("invalid branch target".into());
        }
        let delta = i32::try_from(target as i64 - end as i64).map_err(|_| "branch out of range")?;
        self.bytes
            .get_mut(at..end)
            .ok_or("invalid relocation")?
            .copy_from_slice(&delta.to_le_bytes());
        Ok(())
    }
    fn here(&mut self, at: usize) -> Result<(), String> {
        self.patch(at, self.bytes.len())
    }
    fn slot(&mut self, opcode: u8, reg: u8, slot: Slot) {
        match self.homes[slot.0] {
            Home::Register(r) => self.emit(&[0x41, opcode, 0xc0 | (reg << 3) | r]),
            Home::Eax => debug_assert_eq!(reg, 0),
            Home::Stack => {
                let disp = -4 * (slot.0 as i32 + 1);
                if let Ok(byte) = i8::try_from(disp) {
                    self.emit(&[opcode, 0x45 | (reg << 3), byte as u8]);
                } else {
                    self.emit(&[opcode, 0x85 | (reg << 3)]);
                    self.emit(&disp.to_le_bytes());
                }
            }
            Home::Literal(_) | Home::Flags(_) => unreachable!("no physical slot"),
        }
    }
    fn load(&mut self, reg: u8, slot: Slot) {
        if let Home::Literal(n) = self.homes[slot.0] {
            self.emit(&[0xb8 + reg]);
            self.emit(&n.to_le_bytes());
        } else {
            self.slot(0x8b, reg, slot);
        }
    }
    fn save(&mut self, reg: u8, slot: Slot) {
        self.slot(0x89, reg, slot);
    }
    fn guard(&mut self, success: u8, pos: Pos, message: &'static str) {
        self.errors.push((pos, message));
        self.emit(&[success, 12, 0x48, 0xb8]); // jcc ok; movabs rax,error<<32
        self.emit(&((self.errors.len() as u64) << 32).to_le_bytes());
        self.emit(&[0xc9, 0xc3]);
    }
    fn arithmetic(&mut self, op: &str, pos: Pos) -> Result<(), String> {
        // EAX = left, ECX = right. EDX is scratch for signed division.
        match op {
            "+" | "-" | "*" => {
                match op {
                    "+" => self.emit(&[0x01, 0xc8]),
                    "-" => self.emit(&[0x29, 0xc8]),
                    _ => self.emit(&[0x0f, 0xaf, 0xc1]),
                }
                self.guard(0x71, pos, "i32 overflow"); // jno
            }
            "&" => self.emit(&[0x21, 0xc8]),
            "|" => self.emit(&[0x09, 0xc8]),
            "^" => self.emit(&[0x31, 0xc8]),
            "<<" | ">>" | ">>>" => {
                // Reject negative counts too, before the CPU masks CL to five bits.
                self.emit(&[0x83, 0xf9, 32]); // cmp ecx,32
                self.guard(0x72, pos, "shift count must be in 0..31"); // jb
                let shift = match op {
                    "<<" => 0xe0,
                    ">>" => 0xf8,
                    _ => 0xe8,
                };
                self.emit(&[0xd3, shift]);
            }
            "%" => {
                // Neither hardware division exception may escape the JX frame.
                self.emit(&[0x85, 0xc9]); // test ecx,ecx
                self.guard(0x75, pos, "remainder by zero");
                self.emit(&[0x83, 0xf9, 0xff]); // cmp ecx,-1
                let safe = self.offset(&[0x0f, 0x85]);
                self.emit(&[0x3d, 0, 0, 0, 0x80]); // cmp eax,INT_MIN
                self.guard(0x75, pos, "i32 overflow");
                self.here(safe)?;
                self.emit(&[0x99, 0xf7, 0xf9, 0x89, 0xd0]); // cdq; idiv ecx; mov eax,edx
            }
            _ => {
                let cc = comparison(op).ok_or("invalid scalar comparison")?;
                self.emit(&[0x39, 0xc8, 0x0f, 0x90 | cc, 0xc0, 0x0f, 0xb6, 0xc0]);
            }
        }
        Ok(())
    }
    fn function(&mut self, f: &Function) -> Result<(), String> {
        f.verify()?;
        self.homes = layout::plan(f);
        const ARGS: [u8; 4] = [7, 6, 2, 1]; // edi, esi, edx, ecx
        self.emit(&[
            0xf3, 0x0f, 0x1e, 0xfa, 0x55, 0x48, 0x89, 0xe5, 0x48, 0x81, 0xec,
        ]); // endbr64; frame
        self.emit(&((f.slots.len() * 4).next_multiple_of(16) as u32).to_le_bytes());
        for (i, reg) in ARGS.iter().take(f.params).enumerate() {
            self.save(*reg, Slot(i, f.slots[i]));
        }
        let mut labels = Vec::new();
        let mut jumps = Vec::new();
        for (pos, op) in &f.ops {
            labels.push(self.bytes.len());
            match op {
                Op::Imm(dst, n) => {
                    if matches!(self.homes[dst.0], Home::Literal(_)) {
                        continue;
                    }
                    self.emit(&[0xb8]);
                    self.emit(&n.to_le_bytes());
                    self.save(0, *dst);
                }
                Op::Copy(dst, arg) => {
                    self.load(0, *arg);
                    self.save(0, *dst);
                }
                Op::Binary(dst, op, l, r) => {
                    self.load(0, *l);
                    self.load(1, *r);
                    if matches!(self.homes[dst.0], Home::Flags(_)) {
                        self.emit(&[0x39, 0xc8]); // cmp eax,ecx
                    } else {
                        self.arithmetic(op, *pos)?;
                        self.save(0, *dst);
                    }
                }
                Op::Unless(test, to) => {
                    let inverse = if let Home::Flags(cc) = self.homes[test.0] {
                        cc ^ 1
                    } else {
                        self.load(0, *test);
                        self.emit(&[0x85, 0xc0]);
                        4 // equal to zero
                    };
                    jumps.push((self.offset(&[0x0f, 0x80 | inverse]), *to));
                }
                Op::Jump(to) => jumps.push((self.offset(&[0xe9]), *to)),
                Op::Call(dst, callee, args) => {
                    for (arg, reg) in args.iter().zip(ARGS) {
                        self.load(reg, *arg);
                    }
                    let at = self.offset(&[0xe8]);
                    self.calls.push((at, *callee));
                    // Propagate an error unchanged before using the low word.
                    self.emit(&[0x48, 0x89, 0xc2, 0x48, 0xc1, 0xea, 32, 0x74, 2, 0xc9, 0xc3]);
                    self.save(0, *dst);
                }
                Op::Return(src) => {
                    self.load(0, *src);
                    self.emit(&[0xc9, 0xc3]);
                }
                Op::Print(src) => {
                    self.load(7, *src);
                    let at = self.offset(&[0xe8]);
                    self.prints.push(at);
                }
            }
        }
        labels.push(self.bytes.len());
        self.emit(&[0x31, 0xc0, 0xc9, 0xc3]); // successful initializer
        for (at, target) in jumps {
            self.patch(at, *labels.get(target).ok_or("invalid IR branch")?)?;
        }
        Ok(())
    }
    pub fn leaf(f: &Function) -> Result<Self, String> {
        let mut code = Self::default();
        code.function(f)?;
        if !code.calls.is_empty() || !code.prints.is_empty() {
            return Err("not a leaf".into());
        }
        Ok(code)
    }
    fn print_int(&mut self) -> Result<(), String> {
        // Use the SysV red zone. Build decimal digits backwards, treating
        // negated INT_MIN as an unsigned magnitude. RSI points to the bytes.
        self.emit(&[0x48, 0x8d, 0x74, 0x24, 0xff, 0xc6, 0x06, 10]); // lea rsi,[rsp-1]; newline
        self.emit(&[0x89, 0xf8, 0x85, 0xff, 0x79, 2, 0xf7, 0xd8]); // eax=abs(edi)
        self.emit(&[0xb9, 10, 0, 0, 0]);
        let digit = self.bytes.len();
        self.emit(&[0x31, 0xd2, 0xf7, 0xf1, 0x80, 0xc2, 48]); // xor edx,edx; div ecx; add dl,'0'
        self.emit(&[0x48, 0xff, 0xce, 0x88, 0x16, 0x85, 0xc0]);
        let again = self.offset(&[0x0f, 0x85]);
        self.patch(again, digit)?;
        self.emit(&[0x85, 0xff, 0x79, 6, 0x48, 0xff, 0xce, 0xc6, 0x06, 45]); // negative sign
        self.emit(&[0x48, 0x89, 0xe2, 0x48, 0x29, 0xf2]); // rdx=rsp-rsi
        self.emit(&[0xbf, 1, 0, 0, 0]); // stdout
        self.write_all()?;
        self.emit(&[0xc3]);
        Ok(())
    }
    fn write_all(&mut self) -> Result<(), String> {
        let retry = self.bytes.len();
        self.emit(&[0xb8, 1, 0, 0, 0, 0x0f, 0x05]); // Linux write
        self.emit(&[0x48, 0x83, 0xf8, 0xfc]); // EINTR
        let interrupted = self.offset(&[0x0f, 0x84]);
        self.patch(interrupted, retry)?;
        self.emit(&[0x48, 0x85, 0xc0, 0x7f, 12]); // positive result
        self.exit(1);
        self.emit(&[0x48, 0x01, 0xc6, 0x48, 0x29, 0xc2]); // consume written prefix
        let more = self.offset(&[0x0f, 0x85]);
        self.patch(more, retry)
    }
    fn exit(&mut self, status: u8) {
        self.emit(&[0xbf, status, 0, 0, 0, 0xb8, 60, 0, 0, 0, 0x0f, 0x05]);
    }
    pub fn program(
        functions: &[Function],
        source: &str,
        header: Option<&str>,
    ) -> Result<Vec<u8>, String> {
        let mut c = Self::default();
        let main = c.offset(&[0xe8]);
        c.emit(&[0x48, 0xc1, 0xe8, 32]); // error ID, zero on success
        let error = c.offset(&[0x0f, 0x85]);
        c.exit(0);
        c.here(main)?;
        let mut entries = Vec::new();
        for f in functions {
            entries.push(c.bytes.len());
            c.function(f)?;
        }
        for (at, target) in std::mem::take(&mut c.calls) {
            c.patch(at, *entries.get(target).ok_or("unknown function")?)?;
        }
        if !c.prints.is_empty() {
            for at in std::mem::take(&mut c.prints) {
                c.here(at)?;
            }
            c.print_int()?;
        }
        c.here(error)?;
        if !c.errors.is_empty() {
            // Preserve the error index across write(2). The prefix is shared
            // by all guards and does not require the original source at runtime.
            let prefix = match header {
                Some(h) => format!("{h}{}", crate::diagnostic::source(Some(source))),
                None => format!("{source}:"),
            };
            c.emit(&[0x50, 0xbf, 2, 0, 0, 0, 0xba]); // push rax; stderr
            c.emit(&(prefix.len() as u32).to_le_bytes());
            let text = c.offset(&[0x48, 0x8d, 0x35]);
            c.write_all()?;
            c.emit(&[0x58]); // pop rax
            let skip = c.offset(&[0xe9]);
            c.here(text)?;
            c.emit(prefix.as_bytes());
            c.here(skip)?;
        }
        let mut writes = Vec::new();
        for (i, (pos, reason)) in std::mem::take(&mut c.errors).into_iter().enumerate() {
            let message = if header.is_some() {
                crate::diagnostic::detail(Some((pos.line, pos.col)), reason) + "\n"
            } else {
                format!("{pos}: {reason}\n")
            };
            c.emit(&[0x3d]);
            c.emit(&((i + 1) as u32).to_le_bytes());
            let next = c.offset(&[0x0f, 0x85]);
            c.emit(&[0xba]); // RDI still holds stderr
            c.emit(&(message.len() as u32).to_le_bytes());
            let text = c.offset(&[0x48, 0x8d, 0x35]);
            writes.push(c.offset(&[0xe9]));
            c.here(text)?;
            c.emit(message.as_bytes());
            c.here(next)?;
        }
        c.exit(1);
        if !writes.is_empty() {
            for at in writes {
                c.here(at)?;
            }
            c.write_all()?;
            c.exit(1);
        }
        Ok(c.bytes)
    }
}
