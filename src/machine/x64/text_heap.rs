//! Standalone ELF only. Pool offsets are nonnegative; heap handles are the
//! negated low address of [refs, byte count, metadata, payload ...]. UTF-8
//! strings use metadata for scalar count; records use a negative layout tag. Each
//! frame slot owns one reference, including snapshots and inline elements.
//! Arguments and results transfer ownership. R12D is the process-local list
//! of spare one-page mappings; larger mappings go straight back to Linux.
use super::{Code, Slot};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Heap {
    pub managed: bool,
    pub slices: Vec<usize>,
    pub resources: bool,
    pub mailboxes: bool,
    pub roots: Vec<Slot>,
    pub returns: HashSet<usize>,
    exits: Vec<usize>,
    allocations: Vec<usize>,
    pub releases: Vec<usize>,
    pub checks: Vec<usize>,
    pub children: std::collections::BTreeMap<u32, Vec<u32>>,
}

impl Code {
    pub(super) fn begin_text_frame(&mut self, params: usize, roots: Vec<Slot>) {
        if self.text.managed {
            for &slot in &roots {
                if slot.0 >= params {
                    self.emit(&[0x31, 0xc0]);
                    self.save(0, slot); // zero is never a heap handle
                }
            }
            self.text.roots = roots;
        }
    }
    // EAX -> EAX. Preserve index addressing registers for array stores.
    pub(super) fn retain_text(&mut self) {
        self.emit(&[0x85, 0xc0, 0x79, 6, 0xf7, 0xd8, 0xff, 0x00, 0xf7, 0xd8]);
    }
    pub(super) fn retain_args(&mut self, args: &[Slot]) {
        if self.text.managed {
            for &arg in args {
                if arg.1.managed() {
                    self.load(0, arg);
                    self.retain_text();
                }
            }
        }
    }
    pub(super) fn release_text(&mut self) {
        let at = self.offset(&[0xe8]);
        self.text.releases.push(at);
    }
    pub(super) fn save_borrowed(&mut self, dst: Slot) {
        if self.text.managed && dst.1.managed() {
            self.retain_text();
        }
        self.save_owned(dst);
    }
    pub(super) fn save_owned(&mut self, dst: Slot) {
        if self.text.managed && dst.1.managed() {
            self.slot(0x87, 0, dst); // xchg eax,[old slot]
            self.release_text();
        } else {
            self.save(0, dst);
        }
    }
    pub(super) fn clear_root(&mut self, s: Slot) {
        self.emit(&[0x31, 0xc0]);
        self.save_owned(s);
    }
    pub(super) fn release_frame(&mut self) {
        for i in 0..self.text.roots.len() {
            self.load(0, self.text.roots[i]);
            self.release_text();
        }
    }
    pub(super) fn frame_exit(&mut self) {
        if self.text.roots.is_empty() {
            self.ret();
        } else {
            let at = self.offset(&[0xe9]);
            self.text.exits.push(at);
        }
    }
    pub(super) fn finish_frame(&mut self) -> Result<(), String> {
        if !self.text.roots.is_empty() {
            for at in std::mem::take(&mut self.text.exits) {
                self.here(at)?;
            }
            self.emit(&[0x50]); // preserve result or first error; release preserves RDX
            self.release_frame();
            self.emit(&[0x58]);
            self.text.roots.clear();
        }
        self.ret();
        Ok(())
    }
    // Input ECX = bytes. Output EAX = untagged record base, or zero on
    // failure. Preserve RCX, RDX, RSI, RDI and the frame limit in R8.
    pub(super) fn alloc_text(&mut self) {
        let at = self.offset(&[0xe8]);
        self.text.allocations.push(at);
    }
    pub(super) fn emit_heap(&mut self) -> Result<(), String> {
        if !self.text.managed {
            return Ok(());
        }
        let cursors = self.emit_slice_bounds()?;
        self.emit_graph(cursors)?;

        for at in std::mem::take(&mut self.text.allocations) {
            self.here(at)?;
        }
        self.emit(&[0x81, 0xf9, 0xf4, 0x0f, 0, 0]); // cmp ecx,4096-12
        let large = self.offset(&[0x0f, 0x87]);
        self.emit(&[0x44, 0x89, 0xe0, 0x85, 0xc0]);
        let empty = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x44, 0x8b, 0x20]); // take a spare page
        let reused = self.offset(&[0xe9]);
        self.here(large)?;
        self.here(empty)?;
        self.emit(&[0x51, 0x52, 0x56, 0x57, 0x41, 0x50]);
        self.emit(&[0x31, 0xff, 0x8d, 0x71, 12, 0xba, 3, 0, 0, 0]);
        // mmap(NULL,bytes+12,RW,PRIVATE|ANONYMOUS|MAP_32BIT,-1,0)
        self.emit(&[
            0x41, 0xba, 0x62, 0, 0, 0, 0x49, 0xc7, 0xc0, 0xff, 0xff, 0xff, 0xff,
        ]);
        self.emit(&[0x45, 0x31, 0xc9, 0xb8, 9, 0, 0, 0, 0x0f, 0x05]);
        self.emit(&[0x41, 0x58, 0x5f, 0x5e, 0x5a, 0x59]);
        self.emit(&[0x48, 0x85, 0xc0, 0x79, 3, 0x31, 0xc0, 0xc3]); // errno -> null
        self.here(reused)?;
        self.emit(&[0xc7, 0x00, 1, 0, 0, 0, 0x89, 0x48, 4, 0xc3]); // refs=1, bytes=ecx
        Ok(())
    }
}
