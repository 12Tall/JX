// Standalone Linux service ABI. Only JX values survive a call. Scratch
// allocations are ordinary Rust containers backed by anonymous mappings.
extern crate alloc;

use core::alloc::{GlobalAlloc, Layout};
include!("../../src/machine/x64/freestanding.rs");
include!("arena.rs");

include!("../../src/machine/x64/service_alloc.rs");

#[allow(dead_code)] // Only services with composite results need these helpers.
impl Arena<'_> {
    // Dynamic objects use the array layout with alternating key/value slots.
    fn list(&mut self, n: usize, object: bool, values: impl Iterator<Item = u64>) -> u64 {
        let (p, slots) = self.descriptor(n);
        for (i, v) in values.take(n).enumerate() {
            // SAFETY: descriptor reserves exactly n slots at this address.
            unsafe { slots.add(i).write(v) };
        }
        (if object { 65536 } else { 4 }) << 32 | p as u64
    }

    fn object<const N: usize>(&mut self, fields: [(&str, u64); N]) -> u64 {
        let pairs = fields.map(|(k, v)| [self.string(k.as_bytes()), v]);
        self.list(2 * N, true, pairs.into_iter().flatten())
    }
}

#[repr(C)]
struct Reply {
    value: u64,
    error: u64,
}
