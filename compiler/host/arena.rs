// Stack record installed by array64.jx. The callback extends the mapping
// in place or exits, so pointers into an unfinished tree remain valid.
#[repr(C)]
struct Bounds {
    end: usize,
    base: usize,
    grow: unsafe extern "C" fn(*mut Bounds, usize),
}

struct Arena<'a> {
    next: usize,
    bounds: &'a mut Bounds,
}

impl Arena<'_> {
    fn alloc(&mut self, size: usize) -> usize {
        let ptr = self.next;
        // Arena addresses are below 2 GiB, input sizes bounded by service limits.
        self.next += size.next_multiple_of(8);
        if self.next > self.bounds.end {
            // SAFETY: bounds is the live runtime record. No arena reference
            // is moved or invalidated, and only its end field is updated.
            unsafe { (self.bounds.grow)(self.bounds, self.next) };
        }
        ptr
    }

    // Stable descriptors use an inline initial buffer. Array growth may
    // later redirect the data pointer without invalidating aliases.
    #[allow(dead_code)] // Text-only services never construct arrays.
    fn descriptor(&mut self, len: usize) -> (usize, *mut u64) {
        let ptr = self.alloc(24 + len * 8);
        let slot = (ptr + 24) as *mut u64;
        unsafe {
            *(ptr as *mut u64) = (len as u64) << 32 | len as u64;
            *((ptr + 16) as *mut u64) = 0; // no element check or size constraint
            *((ptr + 8) as *mut usize) = slot as usize;
        }
        (ptr, slot)
    }

    fn string(&mut self, bytes: &[u8]) -> u64 {
        let ptr = self.alloc(8 + bytes.len());
        let count = bytes.iter().filter(|&&b| b & 0xc0 != 0x80).count();
        unsafe {
            *(ptr as *mut u64) = count as u64 | (bytes.len() as u64) << 32;
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), (ptr + 8) as *mut u8, bytes.len());
        }
        3 << 32 | ptr as u64
    }

    // The same immutable eight-byte representation is used by arithmetic
    // results, constants and parsed numbers. Render text only on demand.
    #[allow(dead_code)]
    fn boxed(&mut self, tag: u64, bits: u64) -> u64 {
        let ptr = self.alloc(8);
        unsafe { *(ptr as *mut u64) = bits }
        tag << 32 | ptr as u64
    }
}
