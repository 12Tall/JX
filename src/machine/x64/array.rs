//! Each ELF allocation owns a stable tagged handle. The descriptor starts at
//! byte 24: [pointer: u64, len: u32, capacity: u32]. Fixed arrays store their
//! elements inline; only dynamic arrays can move their element mapping.
use super::{Code, Kind, Pos, Slot};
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
        if self.array_base != 0 || usize::from(words) != values.len().max(1) {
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
        let managed = dst.1.element().unwrap().managed();
        let tag = super::graph::ARRAY + u32::from(managed) + 2 * u32::from(fixed);
        let count = values.len() as u32;
        self.emit(&[0xb9]);
        let inline = if fixed { 4 * count } else { 0 };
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
                self.grow(pos);
            } else {
                let cap = (count as usize).next_power_of_two() as u32;
                let bytes = cap * 4;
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
                    self.emit(&[0xab]); // stosd
                }
            }
        }
        self.literal_run(&mut words);
        self.emit(&[0xc7, 0x42, 8]); // publish length
        self.emit(&count.to_le_bytes());
        Ok(())
    }
    fn descriptor(&mut self, base: Slot) {
        self.load(7, base);
        self.emit(&[0xf7, 0xdf, 0x83, 0xc7, 24]); // edi = -handle + 24
    }
    pub(super) fn array_length(&mut self, dst: Slot, base: Slot) {
        self.descriptor(base);
        self.emit(&[0x8b, 0x47, 8]); // mov eax,[rdi+8]
        self.save(0, dst);
    }
    fn element(&mut self, base: Slot, index: Slot, pos: Pos) {
        self.load(1, index);
        if self.array_base == 0
            && let Kind::Fixed(n) | Kind::FixedText(n) = base.1
        {
            self.load(7, base);
            self.emit(&[0x81, 0xf9]); // cmp ecx,n
            self.emit(&(n as u32).to_le_bytes());
            self.guard(0x72, pos, "index out of bounds");
            // rcx = -(first + index), rdx = frame end
            self.emit(&[0x01, 0xf9, 0x48, 0xf7, 0xd9, 0x48, 0x89, 0xea]);
            return;
        }
        self.descriptor(base);
        self.emit(&[0x3b, 0x4f, 8]); // cmp ecx,[rdi+8]; unsigned rejects negatives
        self.guard(0x72, pos, "index out of bounds");
        self.emit(&[0x48, 0x8b, 0x17]); // mov rdx,[rdi]
    }
    pub(super) fn array_index(&mut self, base: Slot, index: Slot, pos: Pos) {
        self.element(base, index, pos);
        self.emit(&[0x8b, 0x04, 0x8a]); // mov eax,[rdx+rcx*4]
    }
    pub(super) fn array_store(&mut self, base: Slot, index: Slot, value: Slot, pos: Pos) {
        self.element(base, index, pos);
        if self.check_edge(base, value, pos, "array assignment would create a cycle") {
            self.element(base, index, pos);
        }
        self.load(0, value);
        if self.text.managed && value.1.managed() {
            self.retain_text();
            self.emit(&[0x87, 0x04, 0x8a]); // swap new handle with old
            self.release_text();
        } else {
            self.emit(&[0x89, 0x04, 0x8a]);
        }
    }
    pub(super) fn array_pop(&mut self, base: Slot, pos: Pos) {
        self.descriptor(base);
        self.emit(&[0x8b, 0x4f, 8, 0x85, 0xc9]);
        self.guard(0x75, pos, "cannot pop an empty array");
        self.emit(&[0xff, 0xc9, 0x89, 0x4f, 8]); // dec ecx; commit shorter length
        self.emit(&[0x48, 0x8b, 0x17, 0x8b, 0x04, 0x8a]);
    }
    pub(super) fn array_push(
        &mut self,
        dst: Slot,
        base: Slot,
        value: Slot,
        pos: Pos,
    ) -> Result<(), String> {
        self.check_edge(base, value, pos, "array push would create a cycle");
        self.descriptor(base);
        self.emit(&[0x8b, 0x47, 8, 0x3b, 0x47, 12]); // len < capacity?
        let room = self.offset(&[0x0f, 0x82]);
        self.emit(&[0x3d, 0, 0, 0, 0x40]); // 2^30 elements, 4 GiB
        self.guard(0x72, pos, "JX backend: array capacity exceeded");
        self.grow(pos);
        self.emit(&[0x8b, 0x47, 8]);
        self.here(room)?;
        if value.1.managed() {
            // Acquire ownership only after a successful grow.
            self.emit(&[0x89, 0xc2]);
            self.load(0, value);
            self.retain_text();
            self.emit(&[0x89, 0xc1, 0x89, 0xd0]);
        } else {
            self.load(1, value);
        }
        self.emit(&[0x48, 0x8b, 0x17, 0x89, 0x0c, 0x82]); // [data+rax*4] = ecx
        self.emit(&[0xff, 0xc0, 0x89, 0x47, 8]); // return ++len
        self.save(0, dst);
        Ok(())
    }
    fn grow(&mut self, pos: Pos) {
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
        // mmap(NULL,4096,PROT_READ|PROT_WRITE,MAP_PRIVATE|MAP_ANONYMOUS,-1,0)
        self.emit(&[0x31, 0xff, 0xbe, 0, 16, 0, 0, 0xba, 3, 0, 0, 0]);
        self.emit(&[
            0x41, 0xba, 0x22, 0, 0, 0, 0x49, 0xc7, 0xc0, 0xff, 0xff, 0xff, 0xff,
        ]);
        self.emit(&[0x45, 0x31, 0xc9, 0xb8, 9, 0, 0, 0]);
        let syscall = self.offset(&[0xe9]);
        self.here(resize)?;
        // mremap(data, len*4, len*8, MREMAP_MAYMOVE)
        self.emit(&[0x48, 0x8b, 0x3f, 0x48, 0x89, 0xc6, 0x48, 0xc1, 0xe6, 2]);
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
