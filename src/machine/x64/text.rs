//! Literal offsets are canonical across modules. Both pool and dynamic text
//! resolve to [byte count, Unicode scalar count, UTF-8 ...] for all readers.
use super::{Code, Kind, Pos, Slot};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Pool {
    offsets: HashMap<String, u32>,
    bytes: Vec<u8>,
    pub(super) references: Vec<usize>,
}

impl Pool {
    pub(super) fn intern(&mut self, text: &str) -> Result<u32, String> {
        if let Some(&offset) = self.offsets.get(text) {
            return Ok(offset);
        }
        let offset = self.bytes.len();
        if offset.saturating_add(8).saturating_add(text.len()) > i32::MAX as usize {
            return Err("JX backend: string pool too large".into());
        }
        self.bytes.extend((text.len() as u32).to_le_bytes());
        self.bytes
            .extend((text.chars().count() as u32).to_le_bytes());
        self.bytes.extend(text.as_bytes());
        self.offsets.insert(text.into(), offset as u32);
        Ok(offset as u32)
    }
}

impl Code {
    // EDI contains a verified handle. No integers can be cast to text.
    pub(super) fn text_address(&mut self) {
        if self.text.managed {
            // Negative handle: skip the reference count and the pool lookup.
            self.emit(&[
                0x85, 0xff, 0x79, 8, 0xf7, 0xdf, 0x48, 0x8d, 0x77, 4, 0xeb, 10,
            ]);
        }
        let at = self.offset(&[0x48, 0x8d, 0x35]); // lea rsi,[rip+pool]
        self.pool.references.push(at);
        self.emit(&[0x48, 0x01, 0xfe]); // add rsi,rdi
    }
    pub(super) fn finish_pool(&mut self) -> Result<(), String> {
        for at in std::mem::take(&mut self.pool.references) {
            self.here(at)?;
        }
        self.bytes.append(&mut self.pool.bytes);
        Ok(())
    }
    pub(super) fn length(&mut self, dst: Slot, src: Slot) {
        self.load(7, src);
        self.text_address();
        self.emit(&[0x8b, 0x46, 4]); // mov eax,[rsi+4] (Unicode scalar count)
        self.save(0, dst);
    }
    pub(super) fn print_values(
        &mut self,
        pos: Pos,
        values: &[Slot],
        failing: bool,
    ) -> Result<(), String> {
        let mut failed = Vec::new();
        // The IR has already evaluated every argument. Never expose a partial
        // line when evaluating a later argument would fail.
        if values.is_empty() {
            let empty = self.pool.intern("")?;
            self.emit(&[0xbf]);
            self.emit(&empty.to_le_bytes());
            self.print_call(Kind::Text, true);
        }
        for (i, value) in values.iter().enumerate() {
            let last = i + 1 == values.len();
            self.load(7, *value);
            if value.1 == Kind::Float {
                self.format_float();
                self.emit(&[0xc6, 0x04, 0x16, if last { b'\n' } else { b' ' }]); // [rsi+rdx]
                self.emit(&[0x48, 0xff, 0xc2]); // inc rdx
                self.call_stdout_write();
                self.finish_float();
            } else if value.1.record_graph() {
                self.emit(&[0xbe, if last { b'\n' } else { b' ' }, 0, 0, 0]);
                let at = self.offset(&[0xe8]);
                self.record_prints.push(at);
            } else if value.1.array() {
                self.print_array(value.1, if last { b'\n' } else { b' ' })?;
            } else {
                if let Some(name) = value.1.opaque() {
                    let offset = self.pool.intern(name)?;
                    self.emit(&[0xbf]);
                    self.emit(&offset.to_le_bytes());
                } else if value.1 == Kind::Bool {
                    self.bool_text()?;
                    self.emit(&[0x89, 0xc7]); // mov edi,eax
                }
                self.print_call(value.1, last);
            }
            if !last {
                self.emit(&[0x85, 0xc0]);
                failed.push(self.offset(&[0x0f, 0x8e]));
            }
        }
        for at in failed {
            self.here(at)?;
        }
        if !failing {
            self.emit(&[0x85, 0xc0]);
            if self.windows.is_some() {
                // The Win64 adapter reports success or failure, never errno.
                self.guard(0x7f, pos, "stdout write failed");
                return Ok(());
            }
            let ok = self.offset(&[0x0f, 0x8f]);
            self.emit(&[0x83, 0xf8, (-28i8) as u8]); // ENOSPC
            self.guard(0x75, pos, "No space left on device (os error 28)");
            self.emit(&[0x85, 0xc0]);
            self.guard(0x7f, pos, "stdout write failed");
            self.here(ok)?;
        }
        Ok(())
    }
    pub(super) fn bool_text(&mut self) -> Result<(), String> {
        let no = self.pool.intern("false")?;
        let yes = self.pool.intern("true")?;
        self.emit(&[0xb8]);
        self.emit(&no.to_le_bytes());
        self.emit(&[0xba]);
        self.emit(&yes.to_le_bytes());
        self.emit(&[0x85, 0xff, 0x0f, 0x45, 0xc2]); // test edi,edi; cmovne eax,edx
        Ok(())
    }
    fn print_call(&mut self, kind: Kind, last: bool) {
        self.emit(&[0xbe, if last { b'\n' } else { b' ' }, 0, 0, 0]);
        self.print_with_separator(kind);
    }
    pub(super) fn print_byte(&mut self, byte: u8) -> Result<(), String> {
        let empty = self.pool.intern("")?;
        self.emit(&[0xbf]);
        self.emit(&empty.to_le_bytes());
        self.emit(&[0xbe, byte, 0, 0, 0]);
        self.print_with_separator(Kind::Text);
        Ok(())
    }
    // RDI holds numeric bits or an already formatted text handle.
    // ESI holds the separator, including zero for a string sink.
    pub(super) fn print_with_separator(&mut self, kind: Kind) {
        if kind == Kind::Float {
            self.print_float_element();
            return;
        }
        if kind == Kind::Int {
            self.emit(&[0x48, 0x63, 0xff]); // movsxd rdi,edi
        }
        let at = self.offset(&[0xe8]);
        if matches!(kind, Kind::Int | Kind::Long) {
            self.prints.push(at);
        } else if kind == Kind::ULong {
            self.unsigned_prints.push(at);
        } else {
            self.text_prints.push(at);
        }
    }
    // All expressions have finished. No user code runs between the length
    // read and the last write, so this cursor cannot outlive a relocation.
    pub(super) fn print_array(&mut self, kind: Kind, separator: u8) -> Result<(), String> {
        self.emit(&[0xbe, separator, 0, 0, 0]);
        self.print_array_value(kind)
    }
    // Inline one cursor per static array dimension. ESI is the parent's
    // separator (comma or closing bracket for a row); all write failures
    // unwind the same three saved words at each level, preserving EAX.
    fn print_array_value(&mut self, kind: Kind) -> Result<(), String> {
        self.emit(&[0x56]);
        self.emit(&[0xf7, 0xdf, 0x8b, 0x4f, 32, 0x48, 0x8b, 0x7f, 24]); // untag; length and data
        self.emit(&[0x51, 0x57]); // [rsp]=cursor, [rsp+8]=remaining
        let mut failed = Vec::new();
        let check = |c: &mut Self, failed: &mut Vec<usize>| {
            c.emit(&[0x85, 0xc0]);
            failed.push(c.offset(&[0x0f, 0x8e]));
        };
        self.print_byte(b'[')?;
        check(self, &mut failed);
        self.emit(&[0x83, 0x7c, 0x24, 8, 0]);
        let empty = self.offset(&[0x0f, 0x84]);
        let next = self.bytes.len();
        let element = kind.element().unwrap();
        self.emit(&[0x48, 0x8b, 0x04, 0x24]); // rax = cursor
        if element.wide() {
            self.emit(&[0x48]);
        }
        self.emit(&[0x8b, 0x38]); // edi/rdi = *cursor
        self.emit(&[
            0xff, 0x4c, 0x24, 8, 0xbe, b']', 0, 0, 0, 0x74, 5, 0xbe, b',', 0, 0, 0,
        ]);
        if element.array() {
            self.print_array_value(element)?;
        } else {
            if element == Kind::Bool {
                self.bool_text()?;
                self.emit(&[0x89, 0xc7]); // preserve the selected separator in ESI
            } else if let Some(name) = element.opaque() {
                let offset = self.pool.intern(name)?;
                self.emit(&[0xbf]);
                self.emit(&offset.to_le_bytes());
            }
            self.print_with_separator(element);
        }
        check(self, &mut failed);
        self.emit(&[0x83, 0x7c, 0x24, 8, 0]);
        let closed = self.offset(&[0x0f, 0x84]);
        self.print_byte(b' ')?;
        check(self, &mut failed);
        self.emit(&[0x48, 0x83, 0x04, 0x24, if element.wide() { 8 } else { 4 }]);
        let again = self.offset(&[0xe9]);
        self.patch(again, next)?;
        self.here(empty)?;
        self.print_byte(b']')?;
        check(self, &mut failed);
        self.here(closed)?;
        self.emit(&[0x8b, 0x74, 0x24, 16, 0xbf]); // mov esi,[rsp+16]; mov edi,empty
        let blank = self.pool.intern("")?;
        self.emit(&blank.to_le_bytes());
        self.print_with_separator(Kind::Text);
        for at in failed {
            self.here(at)?;
        }
        self.emit(&[0x48, 0x83, 0xc4, 24]); // restore stack, preserve write result
        Ok(())
    }
    pub(super) fn print_text(&mut self) -> Result<(), String> {
        self.emit(&[0x56]); // preserve separator at [rsp]
        self.text_address();
        self.emit(&[0x8b, 0x16, 0x48, 0x83, 0xc6, 8]); // byte length and payload
        self.emit(&[0x85, 0xd2]);
        let empty = self.offset(&[0x0f, 0x84]);
        self.call_stdout_write();
        self.emit(&[0x85, 0xc0]);
        let failed = self.offset(&[0x0f, 0x8e]);
        self.here(empty)?;
        self.emit(&[0x80, 0x3c, 0x24, 0]); // omit NUL separator for String(...)
        let no_sep = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x48, 0x89, 0xe6, 0xba, 1, 0, 0, 0]); // separator at rsp
        self.call_stdout_write();
        let done = self.offset(&[0xe9]);
        self.here(no_sep)?;
        self.emit(&[0xb8, 1, 0, 0, 0]);
        self.here(failed)?;
        self.here(done)?;
        self.emit(&[0x5e, 0xc3]);
        Ok(())
    }
}
