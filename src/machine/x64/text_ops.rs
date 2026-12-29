//! UTF-8 operations for verified text handles. All byte traversal stops at
//! an explicit end address, including a final scalar at a page boundary.
use super::{Code, INTEGER_BUFFER, Kind, Pos, Slot};

impl Code {
    fn text_pair(&mut self, a: Slot, b: Slot) {
        self.load(7, a);
        self.text_address();
        self.emit(&[0x48, 0x89, 0xf2]); // rdx = first record
        self.load(7, b);
        self.text_address(); // rsi = second record
    }
    pub(super) fn check_text(&mut self, pos: Pos) {
        self.emit(&[0x85, 0xc0]);
        self.guard(0x75, pos, "string allocation failed");
    }
    pub(super) fn finish_text(&mut self, dst: Slot) {
        self.emit(&[0xf7, 0xd8]); // tag address in eax
        self.save_owned(dst);
    }
    pub(super) fn text_binary(
        &mut self,
        dst: Slot,
        op: &str,
        a: Slot,
        b: Slot,
        pos: Pos,
    ) -> Result<(), String> {
        self.text_pair(a, b);
        self.emit(&[0x8b, 0x0a]); // ecx = first byte count
        if op != "+" {
            self.emit(&[0x48, 0x8d, 0x7a, 8, 0x48, 0x83, 0xc6, 8]); // payloads
            self.emit(&[0x3b, 0x4e, 0xf8]); // cmp ecx,[rsi-8]
            self.emit(&[0x75, 2, 0xf3, 0xa6]); // unequal lengths or repe cmpsb
            self.emit(&[
                0x0f,
                if op == "==" { 0x94 } else { 0x95 },
                0xc0,
                0x0f,
                0xb6,
                0xc0,
            ]);
            self.save(0, dst);
            return Ok(());
        }
        // Both lengths are nonnegative i32; their sum also bounds the
        // scalar count. Refuse overflow before allocation or copying.
        self.emit(&[0x03, 0x0e]);
        self.guard(0x71, pos, "string length out of range");
        self.alloc_text();
        self.check_text(pos);
        self.emit(&[0x8b, 0x4a, 4, 0x03, 0x4e, 4, 0x89, 0x48, 8]); // scalar counts
        self.emit(&[0x48, 0x8d, 0x78, 12, 0x48, 0x87, 0xd6]); // dest; xchg rsi,rdx
        self.emit(&[0x8b, 0x0e, 0x48, 0x83, 0xc6, 8, 0xf3, 0xa4]); // first
        self.emit(&[0x8b, 0x0a, 0x48, 0x8d, 0x72, 8, 0xf3, 0xa4]); // second
        self.finish_text(dst);
        Ok(())
    }
    // Format any array or nominal record through the shared print path into a
    // single exact allocation. Pass 1 measures UTF-8 bytes and Unicode scalars;
    // pass 2 copies the exact bytes. No JX code runs between the two passes.
    fn format_to_sink(&mut self, src: Slot) -> Result<(), String> {
        self.load(7, src);
        if src.1.record_graph() {
            self.emit(&[0x31, 0xf6]); // xor esi,esi (no trailing separator)
            let at = self.offset(&[0xe8]);
            self.record_prints.push(at);
            Ok(())
        } else {
            self.print_array(src.1, 0)
        }
    }
    fn stringify_formatted(&mut self, dst: Slot, src: Slot, pos: Pos) -> Result<(), String> {
        let sink = self
            .string_sink
            .ok_or("string conversion requires standalone storage")?;
        self.emit(&[0x41, 0xba]);
        self.emit(&sink.to_le_bytes());
        self.emit(&[0x49, 0xc7, 0x42, 8, 0, 0, 0, 0]); // byte_len = 0, scalar_len = 0
        self.emit(&[0x41, 0xc7, 0x42, 16, 1, 0, 0, 0]); // mode = 1 (measure)
        self.format_to_sink(src)?;
        self.emit(&[0x41, 0xba]);
        self.emit(&sink.to_le_bytes());
        self.emit(&[0x41, 0xc7, 0x42, 16, 0, 0, 0, 0]); // restore mode = 0 before guard
        self.emit(&[0x85, 0xc0]);
        self.guard(0x7f, pos, "string length out of range");
        self.emit(&[0x41, 0x8b, 0x4a, 8]); // ecx = byte_len
        self.alloc_text();
        self.check_text(pos);
        self.emit(&[0x41, 0xba]);
        self.emit(&sink.to_le_bytes());
        self.emit(&[0x41, 0x8b, 0x52, 12, 0x89, 0x50, 8]); // header.scalar_count = scalar_len
        self.emit(&[0x48, 0x8d, 0x50, 12, 0x49, 0x89, 0x12]); // sink.buf_ptr = rax + 12
        self.emit(&[0x41, 0xc7, 0x42, 16, 2, 0, 0, 0]); // mode = 2 (copy)
        self.emit(&[0x50]); // preserve allocated string address
        self.format_to_sink(src)?;
        self.emit(&[0x58, 0x41, 0xba]);
        self.emit(&sink.to_le_bytes());
        self.emit(&[0x41, 0xc7, 0x42, 16, 0, 0, 0, 0]); // restore mode = 0
        self.finish_text(dst);
        Ok(())
    }
    pub(super) fn stringify(&mut self, dst: Slot, src: Slot, pos: Pos) -> Result<(), String> {
        if src.1.array() || src.1.record_graph() {
            return self.stringify_formatted(dst, src, pos);
        }
        self.load(7, src);
        if src.1 == Kind::Bool {
            self.bool_text()?;
            self.save_owned(dst);
            return Ok(());
        }
        // Keep the digits above RSP until the copy finishes. The float
        // buffer is larger than the red zone. Restore RSP before a fault
        // can transfer control to a cleanup pad.
        if src.1 == Kind::Float {
            self.format_float();
            self.emit(&[0x89, 0xd1]); // ecx = byte and scalar count
        } else {
            if src.1 == Kind::Int {
                self.emit(&[0x48, 0x63, 0xff]); // movsxd rdi,edi
            }
            self.emit(&[0x48, 0x89, 0xe6, 0x48, 0x83, 0xec, INTEGER_BUFFER]);
            self.decimal_digits(src.1 == Kind::ULong)?;
            self.emit(&[0x48, 0x8d, 0x4c, 0x24, INTEGER_BUFFER, 0x48, 0x29, 0xf1]);
        }
        self.alloc_text();
        self.emit(&[0x85, 0xc0]);
        let failed = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x89, 0x48, 8, 0x48, 0x8d, 0x78, 12, 0xf3, 0xa4]);
        self.here(failed)?;
        if src.1 == Kind::Float {
            self.finish_float();
        } else {
            self.emit(&[0x48, 0x83, 0xc4, INTEGER_BUFFER]);
        }
        self.check_text(pos);
        self.finish_text(dst);
        Ok(())
    }
    // Advance RSI by ECX Unicode scalars. RDI is the exclusive byte end.
    // Input is valid UTF-8 and counts have already been range checked.
    fn skip_scalars(&mut self) -> Result<(), String> {
        self.emit(&[0x85, 0xc9]);
        let none = self.offset(&[0x0f, 0x84]);
        let next = self.bytes.len();
        self.emit(&[0x48, 0xff, 0xc6, 0x48, 0x39, 0xfe]); // ++rsi; cmp rsi,rdi
        let end = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x8a, 0x06, 0x24, 0xc0, 0x3c, 0x80]); // continuation byte?
        let more = self.offset(&[0x0f, 0x84]);
        self.patch(more, next)?;
        self.emit(&[0xff, 0xc9]);
        let more = self.offset(&[0x0f, 0x85]);
        self.patch(more, next)?;
        self.here(none)?;
        self.here(end)
    }
    // Shared by all indexing and slicing sites. RSI points to a text header,
    // ECX is the checked start and EDX the scalar count. Return the source
    // in RSI and its byte count in ECX, keeping EDX for the result header.
    pub(super) fn emit_slice_bounds(&mut self) -> Result<Option<u32>, String> {
        if self.text.slices.is_empty() {
            return Ok(None);
        }
        for at in std::mem::take(&mut self.text.slices) {
            self.here(at)?;
        }
        self.emit(&[0x8b, 0x3e, 0x48, 0x83, 0xc6, 8]); // edi = bytes; rsi = payload
        self.emit(&[0x3b, 0x7e, 0xfc]); // bytes == scalars implies ASCII
        let unicode = self.offset(&[0x0f, 0x85]);
        self.emit(&[0x48, 0x01, 0xce, 0x89, 0xd1, 0xc3]); // source += start; bytes = count
        self.here(unicode)?;
        self.emit(&[0x48, 0x01, 0xf7]); // rdi = end

        // Two cells allow alternating reads from a pair of strings. Each
        // stores a payload pointer, a scalar index and a byte offset.
        let base = self.reserve_cell()?;
        self.reserve_cell()?;
        self.data_address(10, base);
        self.emit(&[0x49, 0x39, 0x32]); // cmp [r10],rsi
        let first = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x49, 0x39, 0x72, 16]); // cmp [r10+16],rsi
        let miss = self.offset(&[0x0f, 0x85]);
        self.emit(&[0x49, 0x83, 0xc2, 16]); // select second cursor
        self.here(first)?;
        self.emit(&[0x41, 0x8b, 0x42, 8, 0x41, 0x89, 0x4a, 8]); // load old index; save new
        self.emit(&[0x29, 0xc8, 0x39, 0xc8]); // eax = old - start; cmp eax,start
        let restart = self.offset(&[0x0f, 0x8f]); // shorter walk from zero
        self.emit(&[0x89, 0xc1, 0x41, 0x8b, 0x42, 12, 0x48, 0x01, 0xc6]); // resume at offset
        self.emit(&[0xf7, 0xd9]); // neg ecx: signed distance to start
        let forward = self.offset(&[0x0f, 0x89]);
        let back = self.bytes.len();
        self.emit(&[0x48, 0xff, 0xce, 0x8a, 0x06, 0x24, 0xc0, 0x3c, 0x80]); // --rsi; continuation?
        let more = self.offset(&[0x0f, 0x84]);
        self.patch(more, back)?;
        self.emit(&[0xff, 0xc1]); // one scalar closer
        let more = self.offset(&[0x0f, 0x85]);
        self.patch(more, back)?;
        let found = self.offset(&[0xe9]);

        self.here(miss)?;
        // Move the previous entry to the second cell before replacing it.
        self.emit(&[0x49, 0x8b, 0x02, 0x49, 0x89, 0x42, 16]);
        self.emit(&[0x49, 0x8b, 0x42, 8, 0x49, 0x89, 0x42, 24]);
        self.emit(&[0x49, 0x89, 0x32, 0x41, 0x89, 0x4a, 8]);
        self.here(restart)?;
        self.here(forward)?;
        self.skip_scalars()?;
        self.here(found)?;
        self.emit(&[0x48, 0x89, 0xf0, 0x49, 0x2b, 0x02, 0x41, 0x89, 0x42, 12]); // save offset
        self.emit(&[0x49, 0x89, 0xf2, 0x89, 0xd1]); // r10 = first; ecx = count
        self.skip_scalars()?;
        self.emit(&[0x48, 0x89, 0xf1, 0x4c, 0x29, 0xd1, 0x4c, 0x89, 0xd6, 0xc3]);
        Ok(Some(base))
    }
    pub(super) fn slice(
        &mut self,
        dst: Slot,
        src: Slot,
        start: Slot,
        end: Option<Slot>,
        pos: Pos,
    ) -> Result<(), String> {
        self.load(7, src);
        self.text_address();
        self.load(1, start);
        if let Some(end) = end {
            self.load(2, end);
            self.emit(&[0x39, 0xd1]); // unsigned start <= end <= count rejects negatives
            self.guard(0x76, pos, "slice bounds out of range");
            self.emit(&[0x3b, 0x56, 4]);
            self.guard(0x76, pos, "slice bounds out of range");
            self.emit(&[0x29, 0xca]); // edx = end-start
        } else {
            self.emit(&[0x3b, 0x4e, 4]);
            self.guard(0x72, pos, "index out of bounds");
            self.emit(&[0xba, 1, 0, 0, 0]);
        }
        let at = self.offset(&[0xe8]);
        self.text.slices.push(at);
        self.alloc_text();
        self.check_text(pos);
        self.emit(&[0x89, 0x50, 8, 0x48, 0x8d, 0x78, 12, 0xf3, 0xa4]);
        self.finish_text(dst);
        Ok(())
    }
    pub(super) fn find_text(&mut self, dst: Slot, src: Slot, needle: Slot) -> Result<(), String> {
        self.text_pair(src, needle);
        // RDI = needle payload, RSI = current scalar, EDX = remaining
        // candidate byte offsets. No trailing NUL or padding is required.
        self.emit(&[0x48, 0x8d, 0x7e, 8, 0x48, 0x8d, 0x72, 8]);
        self.emit(&[0x31, 0xc0, 0x8b, 0x12, 0x2b, 0x57, 0xf8]);
        let short = self.offset(&[0x0f, 0x82]);
        let attempt = self.bytes.len();
        self.emit(&[
            0x8b, 0x4f, 0xf8, 0x56, 0x57, 0x39, 0xc9, 0xf3, 0xa6, 0x5f, 0x5e,
        ]);
        let found = self.offset(&[0x0f, 0x84]); // includes empty needle
        self.emit(&[0xff, 0xc0]); // ++scalar position
        let advance = self.bytes.len();
        self.emit(&[0xff, 0xca]);
        let exhausted = self.offset(&[0x0f, 0x88]);
        self.emit(&[
            0x48, 0xff, 0xc6, 0x8a, 0x0e, 0x80, 0xe1, 0xc0, 0x80, 0xf9, 0x80,
        ]);
        let continuation = self.offset(&[0x0f, 0x84]);
        self.patch(continuation, advance)?;
        let again = self.offset(&[0xe9]);
        self.patch(again, attempt)?;
        self.here(short)?;
        self.here(exhausted)?;
        self.emit(&[0xb8, 0xff, 0xff, 0xff, 0xff]);
        self.here(found)?;
        self.save(0, dst);
        Ok(())
    }
}
