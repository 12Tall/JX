//! Each ELF allocation owns a stable tagged handle. The descriptor starts at
//! byte 24: [pointer: u64, len: u32, capacity: u32]. Fixed arrays store their
//! elements inline; only dynamic arrays can move their element mapping.
use super::{Code, Kind, Pos, Slot, graph::CONSTRAINED};
use crate::machine::ARRAY_RECORD;
use crate::machine::ir::{BATCH, PackItem};

impl Code {
    fn batch_offset(batch: Slot, index: usize) -> [u8; 4] {
        let Kind::Batch { block, .. } = batch.1 else {
            unreachable!()
        };
        (4 * (block * BATCH as u32 + index as u32)).to_le_bytes()
    }

    pub(super) fn stage_array(&mut self, batch: Slot, values: &[Slot]) {
        self.batch_address();
        for (index, &value) in values.iter().enumerate() {
            self.load(0, value);
            if value.1.managed() {
                self.retain_text();
            }
            self.emit(&[0x41, 0x89, 0x82]); // mov [r10+offset],eax
            self.emit(&Self::batch_offset(batch, index));
        }
    }

    // Only reached if a subsequent element or the final allocation failed.
    // The landing pad protects the original error in RAX. The release helper
    // may clobber both the cursor and count, so preserve them across the call.
    pub(super) fn release_batch(&mut self, batch: Slot) -> Result<(), String> {
        self.batch_address();
        self.emit(&[0x49, 0x8d, 0xba]); // lea rdi,[r10+offset]
        self.emit(&Self::batch_offset(batch, 0));
        self.emit(&[0xb9]); // mov ecx,count
        self.emit(&(BATCH as u32).to_le_bytes());
        let next = self.bytes.len();
        self.emit(&[0x8b, 0x07, 0x57, 0x51]); // mov eax,[rdi]; push rdi; push rcx
        self.release_text();
        self.emit(&[0x59, 0x5f, 0x48, 0x83, 0xc7, 4, 0xff, 0xc9]);
        let more = self.offset(&[0x0f, 0x85]);
        self.patch(more, next)
    }

    pub(super) fn fixed(&mut self, dst: Slot, values: &[Slot]) -> Result<(), String> {
        let super::Home::Inline { first, words } = self.homes[dst.0] else {
            return Err("JX backend: missing inline storage".into());
        };
        if self.array_base != 0 {
            return Err("JX backend: inconsistent inline storage".into());
        }
        if dst.1.element() == Some(Kind::Float) {
            if values.len() > usize::from(words) / 2 || words.is_multiple_of(2) {
                return Err("JX backend: inconsistent inline float storage".into());
            }
            let header = -4 * i32::from(first);
            self.emit(&[0xb8]);
            self.emit(&(values.len() as u32).to_le_bytes());
            self.stack_word(0x89, 0, header);
            for (i, value) in values.iter().enumerate() {
                self.load(0, *value);
                self.emit(&[0x48]);
                self.stack_word(0x89, 0, header - 8 * (i as i32 + 1));
            }
            return Ok(());
        }
        if usize::from(words) != values.len().max(1) {
            return Err("JX backend: inconsistent inline storage".into());
        }
        // Execute all stores on every loop iteration. Indexing and aliases
        // use the same one-based word distance as this initializer.
        for (i, value) in values.iter().enumerate() {
            self.load(0, *value);
            self.stack_word(0x89, 0, -4 * (i32::from(first) + i as i32));
        }
        Ok(())
    }
    pub(super) fn reserve_cell(&mut self) -> Result<u32, String> {
        let address = self.array_base + (self.arrays * ARRAY_RECORD) as u64;
        if address + ARRAY_RECORD as u64 > 1 << 32 {
            return Err("JX backend: too many module data cells".into());
        }
        self.arrays += 1;
        self.addressed_arrays = self.arrays;
        Ok(address as u32)
    }
    // RDI advances through fresh, writable storage. Only immutable words
    // (including nonnegative text pool offsets) may be copied in bulk.
    fn literal_run(&mut self, words: &mut Vec<u32>) {
        if words.len() <= 4 {
            for word in words.drain(..) {
                self.emit(&[0xb8]); // mov eax,word; stosd
                self.emit(&word.to_le_bytes());
                self.emit(&[0xab]);
            }
            return;
        }
        self.emit(&[0xb9]); // mov ecx,count
        self.emit(&(words.len() as u32).to_le_bytes());
        if words.iter().all(|w| *w == words[0]) {
            self.emit(&[0xb8]);
            self.emit(&words[0].to_le_bytes());
            self.emit(&[0xf3, 0xab]); // rep stosd
            words.clear();
        } else {
            let at = self.offset(&[0x48, 0x8d, 0x35]); // lea rsi,[rip+words]
            self.array_literals.push((at, std::mem::take(words)));
            self.emit(&[0xf3, 0xa5]); // rep movsd
        }
    }
    pub(super) fn array_new(
        &mut self,
        dst: Slot,
        values: &[PackItem],
        pos: Pos,
    ) -> Result<(), String> {
        let fixed = dst.1.fixed_len().is_some();
        let element = dst.1.element().unwrap();
        let managed = element.managed();
        let wide = element.wide();
        let width = if wide { 8u32 } else { 4 };
        // The header, inline bytes and mapping sizes must each fit a u32.
        if values.len() > ((i32::MAX as u32 - 40) / width) as usize {
            return Err("JX backend: array literal exceeds layout limits".into());
        }
        let tag =
            super::graph::ARRAY + u32::from(managed) + 2 * u32::from(fixed) + 4 * u32::from(wide);
        let count = values.len() as u32;
        self.emit(&[0xb9]);
        let inline = if fixed { width * count } else { 0 };
        self.emit(&(28u32 + inline).to_le_bytes());
        self.alloc_text();
        self.emit(&[0x85, 0xc0]);
        self.guard(0x75, pos, "array allocation failed");
        self.emit(&[0xc7, 0x40, 8]);
        self.emit(&tag.to_le_bytes());
        self.emit(&[0x89, 0xc2, 0x31, 0xc0]); // edx = descriptor
        self.emit(&[0x48, 0x89, 0x42, 12, 0x48, 0x89, 0x42, 32]); // links, length and capacity
        if fixed {
            self.emit(&[0x8d, 0x42, 40]);
        }
        self.emit(&[0x48, 0x89, 0x42, 24]);
        // Root the empty descriptor before allocation can fail.
        self.emit(&[0x89, 0xd0, 0xf7, 0xd8]);
        self.save_owned(dst);
        if count == 0 {
            return Ok(());
        }
        self.descriptor(dst);
        if !fixed {
            if count <= 1024 {
                self.emit(&[0x31, 0xc0]);
                self.grow(pos, wide);
            } else {
                let cap = (count as usize).next_power_of_two() as u32;
                let bytes = cap * width;
                // mmap(NULL, bytes, PROT_READ|PROT_WRITE, MAP_PRIVATE|MAP_ANONYMOUS, -1, 0)
                // Preserve RDI (descriptor) and R8 (depth limit).
                self.emit(&[0x57, 0x41, 0x50, 0x31, 0xff, 0xbe]);
                self.emit(&bytes.to_le_bytes());
                self.emit(&[
                    0xba, 3, 0, 0, 0, 0x41, 0xba, 0x22, 0, 0, 0, 0x49, 0xc7, 0xc0, 0xff, 0xff,
                    0xff, 0xff, 0x45, 0x31, 0xc9, 0xb8, 9, 0, 0, 0, 0x0f, 0x05, 0x41, 0x58, 0x5f,
                ]);
                self.emit(&[0x48, 0x3d, 1, 0xf0, 0xff, 0xff]);
                self.guard(0x72, pos, "array allocation failed");
                self.emit(&[0x48, 0x89, 0x07, 0xc7, 0x47, 12]);
                self.emit(&cap.to_le_bytes());
            }
        }
        if values.iter().any(|v| matches!(v, PackItem::Staged(..))) {
            self.batch_address();
        }
        self.emit(&[0x48, 0x89, 0xfa, 0x48, 0x8b, 0x3a]); // rdx = descriptor, rdi = data
        let mut words = Vec::new();
        // A contiguous batch can be copied straight into the destination.
        // Local reads and literal words may interrupt the run at any index.
        for run in values.chunk_by(|a, b| {
            matches!((a, b), (PackItem::Staged(x, i), PackItem::Staged(y, j))
                if x.0 == y.0 && i.checked_add(1) == Some(*j))
        }) {
            match &run[0] {
                PackItem::Int(n) => words.push(*n as u32),
                PackItem::Bool(b) => words.push(u32::from(*b)),
                PackItem::Text(s) => words.push(self.pool.intern(s)?),
                PackItem::Staged(batch, index) => {
                    // Each staged entry appears exactly once. Copying its
                    // handle transfers the reference retained by stage_array.
                    self.literal_run(&mut words);
                    let offset = Self::batch_offset(*batch, *index as usize);
                    if run.len() == 1 {
                        self.emit(&[0x41, 0x8b, 0x82]); // mov eax,[r10+offset]
                        self.emit(&offset);
                        self.emit(&[0xab]); // stosd
                    } else {
                        self.emit(&[0x49, 0x8d, 0xb2]); // lea rsi,[r10+offset]
                        self.emit(&offset);
                        self.emit(&[0xb9]);
                        self.emit(&(run.len() as u32).to_le_bytes());
                        self.emit(&[0xf3, 0xa5]); // rep movsd
                    }
                }
                PackItem::Slot(s) => {
                    self.literal_run(&mut words);
                    self.load(0, *s);
                    if managed {
                        self.retain_text();
                    }
                    if wide {
                        self.emit(&[0x48]); // stosq
                    }
                    self.emit(&[0xab]);
                }
            }
        }
        self.literal_run(&mut words);
        self.emit(&[0xc7, 0x42, 8]); // publish length
        self.emit(&count.to_le_bytes());
        if !fixed && element.fixed_numeric_array() {
            self.constrain_array(dst)?;
        }
        Ok(())
    }
    fn descriptor(&mut self, base: Slot) {
        self.load(7, base);
        self.emit(&[0xf7, 0xdf, 0x83, 0xc7, 24]); // edi = -handle + 24
    }
    // All aliases carry a one-based word distance, never an address into
    // a previous frame. RDI points at the length. Element i lies at
    // RDI - 8*(i+1), below that header even for unaligned frame offsets.
    fn inline_float_header(&mut self, base: Slot) {
        debug_assert_eq!(base.1.element(), Some(Kind::Float));
        self.load(7, base);
        self.emit(&[0x48, 0xf7, 0xdf, 0x48, 0x8d, 0x7c, 0xbd, 0]); // neg rdi; lea rdi,[rbp+rdi*4]
    }
    pub(super) fn array_length(&mut self, dst: Slot, base: Slot) {
        if self.array_base == 0 {
            self.inline_float_header(base);
            self.emit(&[0x8b, 0x07]); // mov eax,[rdi]
        } else {
            self.descriptor(base);
            self.emit(&[0x8b, 0x47, 8]); // mov eax,[rdi+8]
        }
        self.save(0, dst);
    }
    fn bounds_message(&self) -> &'static str {
        #[cfg(debug_assertions)]
        if self.proved {
            return "internal error: a bounds check judged redundant failed";
        }
        "index out of bounds"
    }
    fn element(&mut self, base: Slot, index: Slot, pos: Pos) {
        self.load(1, index);
        if self.array_base == 0 && base.1.element() == Some(Kind::Float) {
            self.inline_float_header(base);
            self.emit(&[0x3b, 0x0f]); // cmp ecx,[rdi]
            self.check(0x72, pos, self.bounds_message());
            self.emit(&[0x48, 0xf7, 0xd9, 0x48, 0x8d, 0x57, 0xf8]); // neg rcx; lea rdx,[rdi-8]
            return;
        }
        if self.array_base == 0
            && let Kind::Fixed(n) | Kind::FixedText(n) = base.1
        {
            self.load(7, base);
            self.emit(&[0x81, 0xf9]); // cmp ecx,n
            self.emit(&(n as u32).to_le_bytes());
            self.check(0x72, pos, self.bounds_message());
            // rcx = -(first + index), rdx = frame end
            self.emit(&[0x01, 0xf9, 0x48, 0xf7, 0xd9, 0x48, 0x89, 0xea]);
            return;
        }
        self.descriptor(base);
        // The index is loaded with a zero upper half, so it needs no test here.
        if !self.proved || cfg!(debug_assertions) {
            self.emit(&[0x3b, 0x4f, 8]); // cmp ecx,[rdi+8]; unsigned rejects negatives
            self.check(0x72, pos, self.bounds_message());
        }
        self.emit(&[0x48, 0x8b, 0x17]); // mov rdx,[rdi]
    }
    pub(super) fn array_index(&mut self, base: Slot, index: Slot, pos: Pos) {
        if self.proved && !cfg!(debug_assertions) && self.array_base != 0 {
            // A read needs the length for its check alone.
            self.load(1, index);
            self.load(7, base);
            self.emit(&[0xf7, 0xdf, 0x48, 0x8b, 0x57, 24]); // neg edi; mov rdx,[rdi+24]
        } else {
            self.element(base, index, pos);
        }
        self.load_element(base);
    }
    pub(super) fn constrain_array(&mut self, base: Slot) -> Result<(), String> {
        self.load(7, base);
        self.emit(&[0xf7, 0xdf]); // edi = untagged fixed array
        self.constrain_fixed(base.1)
    }
    // Emit one loop per fixed dimension. Aliases share the descriptor, so
    // already constrained rows are skipped even in a deeply shared graph.
    fn constrain_fixed(&mut self, kind: Kind) -> Result<(), String> {
        self.emit(&[0xf6, 0x47, 8, CONSTRAINED]); // test tag
        let marked = self.offset(&[0x0f, 0x85]);
        self.emit(&[0x80, 0x4f, 8, CONSTRAINED]); // or tag
        if let Some(child) = kind.element()
            && child.fixed_len().is_some()
        {
            self.emit(&[0x8b, 0x4f, 32, 0x85, 0xc9]); // ecx = number of rows
            let empty = self.offset(&[0x0f, 0x84]);
            self.emit(&[0x48, 0x8b, 0x7f, 24]); // rdi = element cursor
            let next = self.bytes.len();
            self.emit(&[0x51, 0x57, 0x8b, 0x3f, 0xf7, 0xdf]);
            self.constrain_fixed(child)?;
            self.emit(&[0x5f, 0x59, 0x48, 0x83, 0xc7, 4, 0xff, 0xc9]);
            let more = self.offset(&[0x0f, 0x85]);
            self.patch(more, next)?;
            self.here(empty)?;
        }
        self.here(marked)
    }
    pub(super) fn check_store(
        &mut self,
        base: Slot,
        index: Slot,
        value: Slot,
        pos: Pos,
    ) -> Result<(), String> {
        self.element(base, index, pos);
        if base.1.fixed_len().is_none() {
            return Ok(());
        }
        // Only an explicit boundary permits a numeric conversion. An
        // inferred layout describes storage, not a cast on assignment.
        const MISMATCH: &str = "JX backend: cannot change the element type of an inferred fixed array; add an explicit array type";
        let element = base.1.element().unwrap();
        // A u64 mixes with no other type, so its array takes nothing else.
        let only = element == Kind::ULong;
        let mut sources = match element {
            Kind::Float | Kind::Long => vec![Kind::Int],
            Kind::Int => vec![Kind::Float],
            Kind::ULong => vec![Kind::ULong],
            _ => return Ok(()),
        };
        if self.boxed_u64 && !only {
            sources.push(Kind::ULong);
        }
        self.emit(&[0xf6, 0x47, 0xf0, CONSTRAINED]); // descriptor points at header + 24
        let constrained = self.offset(&[0x0f, 0x85]);
        self.load(0, value);
        self.emit(&[0xf7, 0xd8]);
        let null = self.offset(&[0x0f, 0x84]);
        for source in sources {
            let tag = self.box_tag(source)?;
            self.emit(&[0x81, 0x78, 8]);
            self.emit(&tag.to_le_bytes());
            self.guard(if only { 0x74 } else { 0x75 }, pos, MISMATCH);
        }
        self.here(null)?;
        self.here(constrained)
    }
    pub(super) fn constrained(&mut self, dst: Slot, base: Slot) {
        self.load(7, base);
        self.emit(&[0xf7, 0xdf, 0x31, 0xc0]); // edi = untagged fixed array
        self.emit(&[0xf6, 0x47, 8, CONSTRAINED, 0x0f, 0x95, 0xc0]); // test tag; setnz al
        self.save(0, dst);
    }
    fn load_element(&mut self, base: Slot) {
        if base.1.element().unwrap().wide() {
            self.emit(&[0x48, 0x8b, 0x04, 0xca]); // rax = [rdx+rcx*8]
        } else {
            self.emit(&[0x8b, 0x04, 0x8a]); // eax = [rdx+rcx*4]
        }
    }
    pub(super) fn array_store(
        &mut self,
        base: Slot,
        index: Slot,
        value: Slot,
        pos: Pos,
    ) -> Result<(), String> {
        self.element(base, index, pos);
        if self.check_edge(base, value, pos, "array assignment would create a cycle") {
            self.element(base, index, pos);
        }
        if value.1.fixed_numeric_array() {
            // A replacement row inherits the parent's actual constraint.
            // Every dynamic array has one, even when it began empty.
            let skip = base.1.fixed_len().map(|_| {
                self.emit(&[0xf6, 0x47, 0xf0, CONSTRAINED]);
                self.offset(&[0x0f, 0x84])
            });
            self.constrain_array(value)?;
            self.element(base, index, pos);
            if let Some(skip) = skip {
                self.here(skip)?;
            }
        }
        self.load(0, value);
        if self.text.managed && value.1.managed() {
            self.retain_text();
            self.emit(&[0x87, 0x04, 0x8a]); // swap new handle with old
            self.release_text();
        } else if value.1.wide() {
            self.emit(&[0x48, 0x89, 0x04, 0xca]);
        } else {
            self.emit(&[0x89, 0x04, 0x8a]);
        }
        Ok(())
    }
    pub(super) fn array_pop(&mut self, base: Slot, pos: Pos) {
        if self.array_base == 0 {
            self.inline_float_header(base);
            self.emit(&[0x8b, 0x0f, 0x85, 0xc9]); // mov ecx,[rdi]; test ecx,ecx
            self.guard(0x75, pos, "cannot pop an empty array");
            self.emit(&[0xff, 0x0f, 0x48, 0xf7, 0xd9]); // dec dword [rdi]; neg rcx
            self.emit(&[0x48, 0x8b, 0x04, 0xcf]); // mov rax,[rdi+rcx*8]
            return;
        }
        self.descriptor(base);
        self.emit(&[0x8b, 0x4f, 8, 0x85, 0xc9]);
        self.guard(0x75, pos, "cannot pop an empty array");
        self.emit(&[0xff, 0xc9, 0x89, 0x4f, 8]); // dec ecx; commit shorter length
        self.emit(&[0x48, 0x8b, 0x17]);
        self.load_element(base);
    }
    pub(super) fn array_push(
        &mut self,
        dst: Slot,
        base: Slot,
        value: Slot,
        pos: Pos,
    ) -> Result<(), String> {
        if self.array_base == 0 {
            // inline_prefix has already reserved space for every possible
            // push. The new length also gives the element's 1-based offset.
            self.inline_float_header(base);
            self.load(0, value);
            self.emit(&[0x8b, 0x0f, 0xff, 0xc1, 0x89, 0x0f]); // ecx = ++length
            self.save(1, dst);
            self.emit(&[0x48, 0xf7, 0xd9, 0x48, 0x89, 0x04, 0xcf]); // neg rcx; mov [rdi+rcx*8],rax
            return Ok(());
        }
        self.check_edge(base, value, pos, "array push would create a cycle");
        self.descriptor(base);
        self.emit(&[0x8b, 0x47, 8, 0x3b, 0x47, 12]); // len < capacity?
        let room = self.offset(&[0x0f, 0x82]);
        let wide = value.1.wide();
        self.emit(&[0x3d, 0, 0, 0, if wide { 0x20 } else { 0x40 }]); // 4 GiB
        self.guard(0x72, pos, "JX backend: array capacity exceeded");
        self.grow(pos, wide);
        self.emit(&[0x8b, 0x47, 8]);
        self.here(room)?;
        if value.1.fixed_numeric_array() {
            self.constrain_array(value)?;
            self.descriptor(base);
        }
        if value.1.managed() {
            // Acquire ownership only after a successful grow.
            self.emit(&[0x89, 0xc2]);
            self.load(0, value);
            self.retain_text();
            self.emit(&[0x89, 0xc1, 0x89, 0xd0]);
        } else {
            self.load(1, value);
        }
        self.emit(&[0x48, 0x8b, 0x17]);
        if wide {
            self.emit(&[0x48, 0x89, 0x0c, 0xc2]); // [data+rax*8] = rcx
        } else {
            self.emit(&[0x89, 0x0c, 0x82]);
        }
        self.emit(&[0xff, 0xc0, 0x89, 0x47, 8]); // return ++len
        self.save(0, dst);
        Ok(())
    }
    fn grow(&mut self, pos: Pos, wide: bool) {
        // ESI = initial mapping size for 1024 elements. ECX = log2(stride).
        let shift = if wide { 3 } else { 2 };
        self.emit(&[0xbe]);
        self.emit(&(1024u32 << shift).to_le_bytes());
        self.emit(&[0xb9, shift, 0, 0, 0]);
        let call = self.offset(&[0xe8]);
        self.grows.push(call);
        self.emit(&[0x85, 0xc0]);
        self.guard(0x75, pos, "array allocation failed");
    }
    // Called only on full descriptors. Preserve RDI (handle) and R8 (depth
    // limit). The layout pass spills all live homes across a possible grow.
    pub(super) fn grow_arrays(&mut self) -> Result<(), String> {
        for at in std::mem::take(&mut self.grows) {
            self.here(at)?;
        }
        self.emit(&[0x57, 0x41, 0x50, 0x85, 0xc0]);
        let resize = self.offset(&[0x0f, 0x85]);
        // mmap(NULL,initial_bytes,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANONYMOUS,-1,0)
        self.emit(&[0x31, 0xff, 0xba, 3, 0, 0, 0]);
        self.emit(&[
            0x41, 0xba, 0x22, 0, 0, 0, 0x49, 0xc7, 0xc0, 0xff, 0xff, 0xff, 0xff,
        ]);
        self.emit(&[0x45, 0x31, 0xc9, 0xb8, 9, 0, 0, 0]);
        let syscall = self.offset(&[0xe9]);
        self.here(resize)?;
        // mremap(data, old_bytes, old_bytes*2, MREMAP_MAYMOVE)
        self.emit(&[0x48, 0x8b, 0x3f, 0x48, 0x89, 0xc6, 0x48, 0xd3, 0xe6]);
        self.emit(&[
            0x48, 0x8d, 0x14, 0x36, 0x41, 0xba, 1, 0, 0, 0, 0xb8, 25, 0, 0, 0,
        ]);
        self.here(syscall)?;
        self.emit(&[0x0f, 0x05, 0x41, 0x58, 0x5f]); // syscall; pop r8; pop rdi
        self.emit(&[0x48, 0x3d, 1, 0xf0, 0xff, 0xff, 0x72, 3, 0x31, 0xc0, 0xc3]); // errno -> false
        // Only publish the new address and capacity after success.
        self.emit(&[0x48, 0x89, 0x07, 0x8b, 0x47, 8, 0x01, 0xc0]);
        self.emit(&[0x75, 5, 0xb8, 0, 4, 0, 0, 0x89, 0x47, 12, 0xc3]);
        Ok(())
    }
}
