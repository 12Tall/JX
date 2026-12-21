// Graph nodes follow text_heap.rs. During construction their reference
// count links all owned allocations. Every successful edge is unique.
struct Heap<'a> {
    free: &'a mut u32,
    head: u32,
    array_tag: u32,
    small: Option<u32>,
}
#[derive(Clone, Copy)]
struct Block(u32);
impl Block {
    fn get(self, offset: usize) -> u32 {
        unsafe { *((self.0 as usize + offset) as *const u32) }
    }
    fn put(self, offset: usize, value: u32) {
        unsafe { *((self.0 as usize + offset) as *mut u32) = value }
    }
    #[allow(dead_code)]
    fn store(self, offset: usize, bits: u64, wide: bool) {
        self.put(offset, bits as u32);
        if wide {
            self.put(offset + 4, (bits >> 32) as u32)
        }
    }
    fn handle(self) -> u32 {
        self.0.wrapping_neg()
    }
}
impl Heap<'_> {
    fn pages(&mut self, len: usize) -> Result<Block> {
        Ok(if len <= 4096 && *self.free != 0 {
            let b = Block(*self.free);
            *self.free = b.get(0);
            unsafe { core::ptr::write_bytes(b.0 as *mut u8, 0, len) }
            b
        } else {
            Block(map(len, true)? as u32)
        })
    }
    // Each shared page holds a live-node count plus 63 aligned slots.
    // Ordinary allocations are page-aligned; shared slots never are.
    fn alloc(&mut self, len: usize, tag: u32) -> Result<Block> {
        let block = if let Some(mut addr) = self.small.filter(|_| len <= 64) {
            if addr & 4095 == 0 {
                addr = self.pages(4096)?.0 + 64;
            }
            let page = Block(addr & !4095);
            page.put(0, page.get(0) + 1);
            self.small = Some(addr + 64);
            Block(addr)
        } else {
            self.pages(len)?
        };
        block.put(0, self.head);
        self.head = block.0;
        block.put(4, (len - 12) as u32);
        block.put(8, tag);
        Ok(block)
    }
    fn finish(&mut self, commit: bool) {
        while self.head != 0 {
            let b = Block(self.head);
            self.head = b.get(0);
            if commit {
                b.put(0, 1);
                continue;
            }
            let tag = b.get(8);
            if tag.wrapping_sub(self.array_tag) < 8 && b.get(36) != 0 {
                let addr = b.get(24) as usize | ((b.get(28) as usize) << 32);
                unmap(addr, b.get(36) as usize * if tag & 4 == 0 { 4 } else { 8 });
            }
            if self.small.is_some() && b.0 & 4095 != 0 {
                let page = Block(b.0 & !4095);
                let live = page.get(0) - 1;
                page.put(0, live);
                if live == 0 {
                    page.put(0, *self.free);
                    *self.free = page.0;
                }
                continue;
            }
            let len = b.get(4) as usize + 12;
            if len <= 4096 {
                b.put(0, *self.free);
                *self.free = b.0
            } else {
                unmap(b.0 as usize, len)
            }
        }
    }
    fn string(&mut self, bytes: &[u8]) -> Result<u32> {
        let chars = bytes.iter().filter(|b| **b & 0xc0 != 0x80).count();
        let b = self.alloc(12 + bytes.len(), chars as u32)?;
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), (b.0 + 12) as *mut u8, bytes.len())
        }
        Ok(b.handle())
    }
}
