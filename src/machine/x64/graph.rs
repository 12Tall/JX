//! ELF-only graph operations. Both walks use intrusive worklists, never the
//! host stack. Marking borrows two reserved words on aggregate nodes; release
//! reuses the refcount of dead nodes. Neither walk allocates or calls user code.
use super::{Code, Pos, Slot};

// The low bits distinguish managed elements, inline data, 8-byte elements
// and an explicit element constraint shared by all aliases.
// Other negative tags are nominal records. Nonnegative metadata denotes text.
pub(super) const ARRAY: u32 = 1 << 31;
pub(super) const CONSTRAINED: u8 = 8;
pub(super) const LAST_ARRAY: u32 = ARRAY + 15;

impl Code {
    pub(super) fn check_edge(
        &mut self,
        base: Slot,
        value: Slot,
        pos: Pos,
        message: &'static str,
    ) -> bool {
        if !value.1.record_graph() {
            return false;
        }
        self.load(7, base);
        self.load(0, value);
        let call = self.offset(&[0xe8]);
        self.text.checks.push(call);
        self.emit(&[0x85, 0xc0]);
        self.guard(0x74, pos, message);
        true
    }

    // EAX is a tagged child; preserve EBX (parent), RSI and ECX (array cursor).
    pub(super) fn enqueue(&mut self, release: bool) -> Result<(), String> {
        self.emit(&[0x85, 0xc0]);
        let pool = self.offset(&[0x0f, 0x89]);
        self.emit(&[0xf7, 0xd8]);
        if release {
            self.emit(&[0xff, 0x08]); // dec refs
            let live = self.offset(&[0x0f, 0x85]);
            self.emit(&[0x44, 0x89, 0x28, 0x41, 0x89, 0xc5]); // [rax]=r13d; r13d=eax
            self.here(live)?;
        } else {
            self.emit(&[0x83, 0x78, 8, 0]);
            let text = self.offset(&[0x0f, 0x89]);
            // Resource handles are leaves for cycle detection. Their words
            // at offsets 12 and 16 are live state, not traversal links.
            let resource = if self.text.resources || self.text.mailboxes {
                self.emit(&[0x81, 0x78, 8]);
                self.emit(&super::resource::BUFFER.to_le_bytes());
                let array = self.offset(&[0x0f, 0x82]);
                self.emit(&[0x81, 0x78, 8]);
                self.emit(&super::worker::WORK.to_le_bytes());
                let leaf = self.offset(&[0x0f, 0x86]);
                self.here(array)?;
                Some(leaf)
            } else {
                None
            };
            self.emit(&[0x83, 0x78, 16, 0]);
            let seen = self.offset(&[0x0f, 0x85]);
            self.emit(&[0x44, 0x89, 0x68, 12, 0x41, 0x89, 0xc5]); // pending
            self.emit(&[0x44, 0x89, 0x70, 16, 0x41, 0x89, 0xc6]); // marked
            self.here(seen)?;
            if let Some(at) = resource {
                self.here(at)?;
            }
            self.here(text)?;
        }
        self.here(pool)
    }

    fn children(&mut self, release: bool) -> Result<(), String> {
        self.emit(&[0x83, 0x7b, 8, 0]);
        let text = self.offset(&[0x0f, 0x89]);
        self.emit(&[0x81, 0x7b, 8]);
        self.emit(&LAST_ARRAY.to_le_bytes());
        let other = self.offset(&[0x0f, 0x87]);
        self.emit(&[0xf6, 0x43, 8, 1]);
        let plain = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x48, 0x8b, 0x73, 24, 0x8b, 0x4b, 32]); // rsi=data; ecx=len
        let next = self.bytes.len();
        self.emit(&[0x85, 0xc9]);
        let done = self.offset(&[0x0f, 0x84]);
        self.emit(&[0xff, 0xc9, 0x8b, 0x04, 0x8e]); // eax=data[--ecx]
        self.enqueue(release)?;
        let again = self.offset(&[0xe9]);
        self.patch(again, next)?;
        self.here(done)?;
        self.here(plain)?;
        if release {
            // Fixed arrays have zero capacity: no separate mapping to unmap.
            self.emit(&[0x8b, 0x73, 36, 0x85, 0xf6]);
            let empty = self.offset(&[0x0f, 0x84]);
            self.emit(&[0xf6, 0x43, 8, 4, 0x74, 3, 0x48, 0x01, 0xf6]); // double wide capacity
            self.emit(&[0x48, 0xc1, 0xe6, 2, 0x48, 0x8b, 0x7b, 24]);
            self.emit(&[0xb8, 11, 0, 0, 0, 0x0f, 0x05]);
            self.here(empty)?;
        }
        self.here(other)?;
        if release {
            self.drop_pattern()?;
        }
        if release && (self.text.resources || self.text.mailboxes) {
            self.drop_resource()?;
        }
        if release && self.text.mailboxes {
            self.emit(&[0x81, 0x7b, 8]);
            self.emit(&super::mailbox::ENDPOINT.to_le_bytes());
            let other = self.offset(&[0x0f, 0x85]);
            self.emit(&[0x89, 0xdf]);
            self.finish_ticket("discarded", true)?;
            self.here(other)?;
        }
        for (tag, offsets) in self.text.children.clone() {
            self.emit(&[0x81, 0x7b, 8]);
            self.emit(&tag.to_le_bytes());
            let skip = self.offset(&[0x0f, 0x85]);
            for offset in offsets {
                self.emit(&[0x8b, 0x83]);
                self.emit(&offset.to_le_bytes());
                self.enqueue(release)?;
            }
            self.here(skip)?;
        }
        self.here(text)
    }

    pub(super) fn emit_graph(&mut self, cursors: Option<u32>) -> Result<(), String> {
        if !self.text.checks.is_empty() {
            for at in std::mem::take(&mut self.text.checks) {
                self.here(at)?;
            }
            // r15d=target; r13d=pending; r14d=marked (1 is a non-null sentinel).
            self.emit(&[
                0xf7, 0xdf, 0x41, 0x89, 0xff, 0x45, 0x31, 0xed, 0x41, 0xbe, 1, 0, 0, 0,
            ]);
            self.enqueue(false)?;
            let next = self.bytes.len();
            self.emit(&[0x31, 0xc0, 0x45, 0x85, 0xed]);
            let clear = self.offset(&[0x0f, 0x84]);
            self.emit(&[0x44, 0x89, 0xeb, 0x44, 0x8b, 0x6b, 12]); // pop ebx
            self.emit(&[0x44, 0x39, 0xfb]);
            let cycle = self.offset(&[0x0f, 0x84]);
            self.children(false)?;
            let more = self.offset(&[0xe9]);
            self.patch(more, next)?;
            self.here(cycle)?;
            self.emit(&[0xb8, 1, 0, 0, 0]);
            self.here(clear)?;
            let restore = self.bytes.len();
            self.emit(&[0x41, 0x83, 0xfe, 1, 0x75, 1, 0xc3]);
            self.emit(&[
                0x44, 0x89, 0xf3, 0x44, 0x8b, 0x73, 16, 0x48, 0xc7, 0x43, 12, 0, 0, 0, 0,
            ]);
            let more = self.offset(&[0xe9]);
            self.patch(more, restore)?;
        }
        for at in std::mem::take(&mut self.text.releases) {
            self.here(at)?;
        }
        self.emit(&[0x45, 0x31, 0xed]);
        self.enqueue(true)?;
        let next = self.bytes.len();
        self.emit(&[0x45, 0x85, 0xed, 0x75, 1, 0xc3]);
        self.emit(&[0x44, 0x89, 0xeb, 0x44, 0x8b, 0x2b]); // pop ebx
        if let Some(base) = cursors {
            // Invalidate before address reuse, even for children of aggregates.
            self.data_address(7, base);
            self.emit(&[0x48, 0x8d, 0x43, 12]); // rax = payload
            for offset in [0, 16] {
                self.emit(&[0x48, 0x39, 0x47, offset]); // cmp [rdi+offset],rax
                self.emit(&[0x75, 8, 0x48, 0xc7, 0x47, offset, 0, 0, 0, 0]);
            }
        }
        self.children(true)?;
        // Only embedded library services pack small graph nodes. Return
        // their page to the ordinary free list when its last slot dies.
        let shared = if self.library.used() {
            self.emit(&[0xf7, 0xc3, 0xff, 15, 0, 0]); // test ebx,4095
            let ordinary = self.offset(&[0x0f, 0x84]);
            self.emit(&[0x81, 0xe3, 0, 0xf0, 0xff, 0xff, 0xff, 0x0b]); // page base; dec [rbx]
            let live = self.offset(&[0x0f, 0x85]);
            self.patch(live, next)?;
            let recycle = self.offset(&[0xe9]);
            self.here(ordinary)?;
            Some(recycle)
        } else {
            None
        };
        self.emit(&[0x8b, 0x73, 4, 0x83, 0xc6, 12, 0x81, 0xfe, 0, 16, 0, 0]);
        let large = self.offset(&[0x0f, 0x87]);
        if let Some(at) = shared {
            self.here(at)?;
        }
        self.emit(&[0x44, 0x89, 0x23, 0x41, 0x89, 0xdc]); // [rbx]=r12d; r12d=ebx
        let more = self.offset(&[0xe9]);
        self.patch(more, next)?;
        self.here(large)?;
        self.emit(&[0x89, 0xdf, 0xb8, 11, 0, 0, 0, 0x0f, 0x05]);
        let more = self.offset(&[0xe9]);
        self.patch(more, next)
    }
}
