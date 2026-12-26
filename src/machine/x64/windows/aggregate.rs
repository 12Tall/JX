//! PE addresses are 64-bit even though handles are 32-bit. Always load
//! the relocated arena base before translating an offset to a pointer.
use super::Code;
use crate::lexer::Pos;
use crate::machine::aggregate::{BYTES, FULL, HEADER, Storage, Word};
use crate::machine::ir::{Op, Slot};

impl Storage for Code {
    fn allocate(&mut self, bytes: u32, pos: Pos) {
        self.data_address(6, self.array_base as u32); // rsi = base
        self.emit(&[0x8b, 0x16, 0x8d, 0x82]); // edx = cursor; lea eax,[rdx+size]
        self.emit(&bytes.to_le_bytes());
        self.commit_windows(pos);
        self.emit(&[0x48, 0x8d, 0x3c, 0x16]); // lea rdi,[rsi+rdx]
    }

    fn append(&mut self, word: Word) {
        match word {
            Word::Literal(v) => {
                self.emit(&[0xb8]);
                self.emit(&v.to_le_bytes());
            }
            Word::Local(s) => {
                self.load(0, s);
                if s.1.wide() {
                    self.emit(&[0x48]); // stosq
                }
            }
            Word::DataOffset => self.emit(&[0x8d, 0x42, HEADER as u8]),
        }
        self.emit(&[0xab]); // stosd
    }

    fn finish(&mut self, dst: Slot) {
        self.save(2, dst);
    }
}

impl Code {
    fn commit_windows(&mut self, pos: Pos) {
        self.emit(&[0x3d]);
        self.emit(&BYTES.to_le_bytes());
        self.guard(0x76, pos, FULL);
        self.emit(&[0x89, 0x06]); // [rsi] = next
    }

    fn windows_address(&mut self, base: Slot) {
        self.data_address(6, self.array_base as u32);
        self.load(7, base);
        self.emit(&[0x48, 0x01, 0xf7]); // add rdi,rsi
    }

    fn windows_element(&mut self) {
        // RDI is the array header, ECX the checked index.
        self.emit(&[0x8b, 0x57, 8, 0x48, 0x01, 0xf2]); // rdx = base + data
    }

    fn windows_push(&mut self, base: Slot, value: Slot, pos: Pos) -> Result<(), String> {
        self.windows_address(base);
        self.emit(&[0x8b, 0x0f, 0x3b, 0x4f, 4]); // len < capacity?
        let room = self.offset(&[0x0f, 0x82]);
        self.emit(&[0x8b, 0x16, 0x8d, 0x44, 0xca, 4]); // eax = cursor + 8*len + 4
        self.commit_windows(pos);
        self.emit(&[0x8d, 0x44, 0x09, 1, 0x89, 0x47, 4]); // capacity = 2*len + 1
        self.emit(&[0x87, 0x57, 8, 0x8b, 0x47, 8]); // exchange old and new offsets
        self.emit(&[0x48, 0x8d, 0x3c, 0x06, 0x48, 0x01, 0xd6, 0xf3, 0xa5]); // rep movsd
        self.windows_address(base);
        self.emit(&[0x8b, 0x0f]);
        self.here(room)?;
        self.windows_element();
        self.load(0, value);
        self.emit(&[0x89, 0x04, 0x8a, 0xff, 0xc1, 0x89, 0x0f]); // data[len] = value; ++len
        Ok(())
    }

    pub(in crate::machine::x64) fn windows_aggregate(
        &mut self,
        op: &Op,
        pos: Pos,
    ) -> Result<bool, String> {
        match op {
            Op::Pack(..) | Op::Record(..) => self.construct(op, pos)?,
            Op::Field(dst, base, word) => {
                self.windows_address(*base);
                if dst.1.wide() {
                    self.emit(&[0x48]);
                }
                self.emit(&[0x8b, 0x87]);
                self.emit(&(4 + *word as u32 * 4).to_le_bytes());
                self.save(0, *dst);
            }
            Op::SetField(base, word, value) => {
                self.windows_address(*base);
                self.load(0, *value);
                if value.1.wide() {
                    self.emit(&[0x48]);
                }
                self.emit(&[0x89, 0x87]);
                self.emit(&(4 + *word as u32 * 4).to_le_bytes());
            }
            Op::Length(dst, base) if base.1.array() => {
                self.windows_address(*base);
                self.emit(&[0x8b, 0x07]);
                self.save(0, *dst);
            }
            Op::Index(_, base, index) | Op::Store(base, index, _) => {
                self.windows_address(*base);
                self.load(1, *index);
                self.emit(&[0x3b, 0x0f]); // unsigned compare also rejects negative indices
                self.guard(0x72, pos, "index out of bounds");
                self.windows_element();
                if let Op::Index(dst, ..) = op {
                    self.emit(&[0x8b, 0x04, 0x8a]);
                    self.save(0, *dst);
                } else if let Op::Store(_, _, value) = op {
                    self.load(0, *value);
                    self.emit(&[0x89, 0x04, 0x8a]);
                }
            }
            Op::Push(dst, base, value) => {
                self.windows_push(*base, *value, pos)?;
                self.save(1, *dst);
            }
            Op::Pop(dst, base) => {
                self.windows_address(*base);
                self.emit(&[0x8b, 0x0f, 0x85, 0xc9]);
                self.guard(0x75, pos, "cannot pop an empty array");
                self.emit(&[0xff, 0xc9, 0x89, 0x0f]);
                self.windows_element();
                self.emit(&[0x8b, 0x04, 0x8a]);
                self.save(0, *dst);
            }
            Op::ConstrainArray(_) => (), // no boxed conversions on this target
            _ => return Ok(false),
        }
        Ok(true)
    }
}
