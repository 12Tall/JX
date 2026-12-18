//! Standalone Linux file reads return an ordinary owned pair of text handles.
use super::{Code, Pos, Runtime, Slot};
use crate::machine::ir::PackItem;
use crate::stdlib::fs;

impl Code {
    pub(super) fn read_text(&mut self, dst: Slot, args: &[Slot], pos: Pos) -> Result<(), String> {
        // Root the pair before opening the file. Both initial handles are
        // pool literals, so replacing them needs no release or allocation.
        self.array_new(
            dst,
            &[PackItem::Text("".into()), PackItem::Text("".into())],
            pos,
        )?;
        self.load(7, args[0]);
        self.text_address();
        self.load(2, args[1]);
        let at = self.offset(&[0xe8]);
        self.read_text_calls.push(at);
        self.load(7, dst);
        self.emit(&[0xf7, 0xdf, 0x48, 0x8b, 0x7f, 24]); // rdi = pair data
        self.emit(&[0x89, 0x07, 0x89, 0x57, 4]); // transfer eax, edx
        Ok(())
    }

    pub(super) fn emit_read_text(&mut self, runtime: &Runtime) -> Result<(), String> {
        if self.read_text_calls.is_empty() {
            return Ok(());
        }
        for at in std::mem::take(&mut self.read_text_calls) {
            self.here(at)?;
        }
        let table = self.offset(&[0x48, 0x8d, 0x0d]); // lea rcx,[rip+table]
        let allocate = self.offset(&[0x48, 0x8d, 0x05]); // lea rax,[rip+allocate]
        self.emit(Runtime::helper(runtime.read_text, "readText")?);
        self.here(allocate)?;
        self.alloc_text();
        self.emit(&[0xc3]);
        self.here(table)?;
        // Indexed by the status returned in EDX in read_text.S.
        for status in [
            "",
            fs::INVALID_LIMIT,
            fs::INVALID_PATH,
            fs::NOT_FOUND,
            fs::PERMISSION_DENIED,
            fs::IO_ERROR,
            fs::TOO_LARGE,
            fs::INVALID_UTF8,
        ] {
            let offset = self.pool.intern(status)?;
            self.emit(&offset.to_le_bytes());
        }
        Ok(())
    }
}
