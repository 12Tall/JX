//! x21 is the Linux arena base. x3 is a transient full-width pointer.
//! No helper here calls out or consumes the link register.
use super::{Code, EQ, LO, NE, Pos, Slot};
use crate::machine::aggregate::{BYTES, FULL, HEADER, Storage, Word};

impl Storage for Code {
    fn allocate(&mut self, bytes: u32, pos: Pos) {
        self.emit(0xb94002a2); // ldr w2,[x21] (handle)
        self.imm(4, bytes);
        self.emit(0x0b040044); // add w4,w2,w4
        self.commit(4, pos);
        self.emit(0x8b0202a3); // add x3,x21,x2
    }

    fn append(&mut self, word: Word) {
        match word {
            Word::Local(s) => self.load(0, s),
            Word::Literal(v) => self.imm(0, v),
            Word::DataOffset => self.emit(0x11000040 | (HEADER << 10)), // add w0,w2,header
        }
        self.emit(0xb8004460); // str w0,[x3],4
    }

    fn finish(&mut self, dst: Slot) {
        self.save(2, dst.0);
    }
}

impl Code {
    fn commit(&mut self, next: u32, pos: Pos) {
        self.imm(7, BYTES + 1);
        self.emit(0x6b07001f | (next << 5)); // cmp wNext,w7
        self.guard(LO, pos, FULL);
        self.emit(0xb90002a0 | next); // str wNext,[x21]
    }

    pub(super) fn address(&mut self, base: Slot) {
        self.load(2, base);
        self.emit(0x8b0202a3); // add x3,x21,x2
    }

    pub(super) fn field(&mut self, base: Slot, word: usize) {
        self.address(base);
        self.imm(1, word as u32 + 1);
        self.emit(0x8b010863); // add x3,x3,x1,lsl 2
    }

    // Return the element address in x3. An unsigned compare rejects
    // negative indices as well as one-past-the-end.
    pub(super) fn element(&mut self, base: Slot, index: Slot, pos: Pos) {
        self.address(base);
        self.load(1, index);
        self.emit(0xb9400060); // ldr w0,[x3]
        self.emit(0x6b00003f); // cmp w1,w0
        self.guard(LO, pos, "index out of bounds");
        self.data_pointer();
        self.emit(0x8b0108a3); // add x3,x5,x1,lsl 2
    }

    fn data_pointer(&mut self) {
        self.emit(0xb9400865); // ldr w5,[x3,8]
        self.emit(0x8b0502a5); // add x5,x21,x5
    }

    pub(super) fn pop_element(&mut self, base: Slot, pos: Pos) {
        self.address(base);
        self.emit(0xb9400061); // ldr w1,[x3]
        self.emit(0x7100003f); // cmp w1,0
        self.guard(NE, pos, "cannot pop an empty array");
        self.emit(0x51000421); // sub w1,w1,1
        self.emit(0xb9000061); // str w1,[x3]
        self.data_pointer();
        self.emit(0xb86178a0); // ldr w0,[x5,x1,lsl 2]
    }

    pub(super) fn push_element(&mut self, base: Slot, value: Slot, pos: Pos) -> Result<(), String> {
        self.address(base);
        self.emit(0xb9400061); // w1 = len
        self.emit(0xb9400464); // w4 = capacity
        self.emit(0x6b04003f); // cmp w1,w4
        self.skip(EQ);
        let room = self.branch(false);
        // Grow to 2 * len + 1. Even a full arena fits the intermediate
        // byte calculation in 32 bits. Publish nothing until the guard passes.
        self.emit(0x0b010024); // add w4,w1,w1
        self.emit(0x11000484); // add w4,w4,1
        self.emit(0xb94002a5); // ldr w5,[x21]
        self.emit(0x0b0408a6); // add w6,w5,w4,lsl 2
        self.commit(6, pos);
        self.emit(0xb9000464); // str w4,[x3,4]
        self.emit(0xb9400866); // ldr w6,[x3,8]
        self.emit(0xb9000865); // str w5,[x3,8]
        self.emit(0x8b0602a6); // add x6,x21,x6
        self.emit(0x8b0502a7); // add x7,x21,x5
        self.emit(0x2a0103e4); // mov w4,w1
        self.emit(0x7100009f);
        self.skip(NE);
        let empty = self.branch(false);
        let copy = self.words.len();
        self.emit(0xb84044c0); // ldr w0,[x6],4
        self.emit(0xb80044e0); // str w0,[x7],4
        self.emit(0x71000484); // subs w4,w4,1
        self.skip(EQ);
        let more = self.branch(false);
        self.patch(more, copy)?;
        self.here(empty)?;
        self.here(room)?;
        self.data_pointer();
        self.load(0, value);
        self.emit(0xb82178a0); // str w0,[x5,x1,lsl 2]
        self.emit(0x11000420); // add w0,w1,1
        self.emit(0xb9000060); // str w0,[x3]
        Ok(())
    }
}
