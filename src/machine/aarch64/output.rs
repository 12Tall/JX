//! Scalar formatting. The target resolves write sites to Linux or PL011.
use super::{Code, EQ, GE, GT, Kind, NE, Pos, Slot};

impl Code {
    fn write(&mut self, fd: u32) {
        self.imm(0, fd);
        let at = self.branch(true);
        self.writes.push(at);
    }

    // Keep literal bytes next to ADR, so its displacement is always eight
    // bytes even when the whole image exceeds the range of ADR.
    pub(super) fn literal(&mut self, fd: u32, data: &[u8]) -> Result<(), String> {
        let size = u32::try_from(data.len()).map_err(|_| "AArch64: literal too large")?;
        self.emit(0x10000041); // adr x1,.+8
        let skip = self.branch(false);
        for chunk in data.chunks(4) {
            let mut bytes = [0; 4];
            bytes[..chunk.len()].copy_from_slice(chunk);
            self.emit(u32::from_le_bytes(bytes));
        }
        self.here(skip)?;
        self.imm(2, size);
        self.write(fd);
        Ok(())
    }

    fn check_write(&mut self, pos: Pos) {
        // The board waits for the UART. It has no Linux errno return.
        if self.bare {
            return;
        }
        self.emit(0x3100701f); // cmn w0,28
        self.guard(NE, pos, "No space left on device (os error 28)");
        self.emit(0x7100001f);
        self.guard(GT, pos, "stdout write failed");
    }

    pub(super) fn print(&mut self, values: &[Slot], pos: Pos) -> Result<(), String> {
        for (i, &value) in values.iter().enumerate() {
            if i != 0 {
                self.literal(1, b" ")?;
                self.check_write(pos);
            }
            self.load(0, value);
            if value.1 == Kind::Bool {
                self.emit(0x7100001f); // cmp w0,0
                self.skip(EQ);
                let yes = self.branch(false);
                self.literal(1, b"false")?;
                let done = self.branch(false);
                self.here(yes)?;
                self.literal(1, b"true")?;
                self.here(done)?;
            } else {
                let at = self.branch(true);
                self.integers.push(at);
            }
            self.check_write(pos);
        }
        if self.bare {
            self.check_flash()?;
        }
        self.literal(1, b"\n")?;
        self.check_write(pos);
        Ok(())
    }

    // Convert the unsigned magnitude backwards, including abs(INT_MIN).
    pub(super) fn format_int(&mut self) -> Result<(), String> {
        for at in std::mem::take(&mut self.integers) {
            self.here(at)?;
        }
        self.emit(0xd10083ff); // sub sp,sp,32
        self.emit(0xf90003fe); // str x30,[sp]
        self.emit(0x910083e1); // add x1,sp,32
        self.emit(0x2a0003e5); // mov w5,w0
        self.emit(0x7100001f); // cmp w0,0
        self.skip(GE);
        self.emit(0x4b0003e0); // neg w0,w0
        self.imm(4, 10);
        let digit = self.words.len();
        self.emit(0x1ac40802); // udiv w2,w0,w4
        self.emit(0x1b048043); // msub w3,w2,w4,w0
        self.emit(0x1100c063); // add w3,w3,'0'
        self.emit(0x381ffc23); // strb w3,[x1,-1]!
        self.emit(0x2a0203e0); // mov w0,w2
        self.emit(0x7100001f); // cmp w0,0
        self.skip(EQ);
        let repeat = self.branch(false);
        self.patch(repeat, digit)?;
        self.imm(3, b'-' as u32);
        self.emit(0x710000bf); // cmp w5,0
        self.skip(GE);
        self.emit(0x381ffc23); // strb w3,[x1,-1]!
        self.emit(0x910083e2); // add x2,sp,32
        self.emit(0xcb010042); // sub x2,x2,x1
        self.write(1);
        self.restore(32);
        self.emit(0xd65f03c0);
        Ok(())
    }
}
