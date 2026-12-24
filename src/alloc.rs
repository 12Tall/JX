//! Small-object cache for the static musl build (RS-3c).
//!
//! musl's allocator returns memory to the system eagerly, and the analysis
//! passes allocate and drop many short-lived objects. Requests up to 32 KiB
//! with at most 16-byte alignment are served from per-size free lists, then
//! carved on demand from 256 KiB chunks; everything else goes to the system
//! allocator.
//!
//! Each size class has one list shared by all threads, behind a short spin
//! lock, so a block freed on any thread can be reused by every thread and a
//! producer/consumer program cannot grow without bound. Chunks are never
//! returned: the process keeps its peak small-object memory.
use std::alloc::{GlobalAlloc, Layout, System};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

const CLASSES: [usize; 33] = [
    16, 32, 48, 64, 80, 96, 112, 128, 160, 208, 272, 352, 448, 560, 704, 880, 1104, 1392, 1744,
    2192, 2752, 3440, 4304, 5392, 6752, 8448, 10560, 13200, 16512, 20640, 25808, 32272, 32768,
];
const CHUNK: usize = 256 * 1024;
const ALIGN: usize = 16;

pub struct Cache;

// Freed blocks, then the unused tail of the class's latest chunk. Blocks
// are carved from the tail one at a time, so untouched pages stay unused.
struct List {
    locked: AtomicBool,
    head: AtomicPtr<u8>,
    next: AtomicPtr<u8>,
    end: AtomicPtr<u8>,
}

static LISTS: [List; CLASSES.len()] = [const {
    List {
        locked: AtomicBool::new(false),
        head: AtomicPtr::new(null_mut()),
        next: AtomicPtr::new(null_mut()),
        end: AtomicPtr::new(null_mut()),
    }
}; CLASSES.len()];

impl List {
    fn lock(&self) {
        let mut spins = 0u32;
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            spins += 1;
            if spins < 64 {
                std::hint::spin_loop();
            } else {
                // Yielding never allocates.
                std::thread::yield_now();
            }
        }
    }

    fn unlock(&self) {
        self.locked.store(false, Ordering::Release);
    }

    /// A freed block, else one carved from the chunk tail, else null.
    fn take(&self, size: usize) -> *mut u8 {
        self.lock();
        let mut block = self.head.load(Ordering::Relaxed);
        if !block.is_null() {
            // SAFETY: a listed block holds the address of the next one.
            let next = unsafe { *block.cast::<*mut u8>() };
            self.head.store(next, Ordering::Relaxed);
        } else {
            let next = self.next.load(Ordering::Relaxed);
            if !next.is_null() && next != self.end.load(Ordering::Relaxed) {
                // SAFETY: `next` and the following block lie inside the chunk.
                self.next
                    .store(unsafe { next.add(size) }, Ordering::Relaxed);
                block = next;
            }
        }
        self.unlock();
        block
    }

    /// Start a new chunk, keeping its first block.
    fn refill(&self, chunk: *mut u8, size: usize) {
        self.lock();
        // SAFETY: the chunk holds CHUNK / size >= 1 blocks.
        unsafe {
            self.next.store(chunk.add(size), Ordering::Relaxed);
            self.end
                .store(chunk.add(CHUNK / size * size), Ordering::Relaxed);
        }
        self.unlock();
    }

    fn push(&self, block: *mut u8) {
        self.lock();
        // SAFETY: a freed block of this class has room for one pointer.
        unsafe { *block.cast::<*mut u8>() = self.head.load(Ordering::Relaxed) };
        self.head.store(block, Ordering::Relaxed);
        self.unlock();
    }
}

// Class of each size up to 1 KiB in 16-byte steps, the common case.
const SMALL: [u8; 64] = {
    let mut table = [0u8; 64];
    let (mut step, mut i) = (0, 0);
    while step < 64 {
        while CLASSES[i] < (step + 1) * 16 {
            i += 1;
        }
        table[step] = i as u8;
        step += 1;
    }
    table
};

fn class(layout: Layout) -> Option<usize> {
    if layout.align() > ALIGN {
        return None;
    }
    let size = layout.size();
    if size <= 1024 {
        return Some(SMALL[size.saturating_sub(1) / 16] as usize);
    }
    let i = CLASSES.partition_point(|&c| c < size);
    (i < CLASSES.len()).then_some(i)
}

unsafe impl GlobalAlloc for Cache {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let Some(i) = class(layout) else {
            // SAFETY: forwarded unchanged.
            return unsafe { System.alloc(layout) };
        };
        let size = CLASSES[i];
        let block = LISTS[i].take(size);
        if !block.is_null() {
            return block;
        }
        // SAFETY: CHUNK is non-zero and ALIGN a power of two.
        let chunk = unsafe { System.alloc(Layout::from_size_align_unchecked(CHUNK, ALIGN)) };
        if !chunk.is_null() {
            // Its first block is ours. If another thread started a chunk
            // meanwhile, that chunk's unused tail is abandoned.
            LISTS[i].refill(chunk, size);
        }
        chunk
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        match class(layout) {
            Some(i) => LISTS[i].push(ptr),
            // SAFETY: allocated by the system allocator with this layout.
            None => unsafe { System.dealloc(ptr, layout) },
        }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller guarantees a valid size for this alignment.
        let new = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
        match (class(layout), class(new)) {
            (Some(a), Some(b)) if a == b => ptr,
            // SAFETY: both sides belong to the system allocator.
            (None, None) => unsafe { System.realloc(ptr, layout, new_size) },
            _ => {
                // SAFETY: a fresh block of the new layout, then the old one freed.
                let fresh = unsafe { self.alloc(new) };
                if !fresh.is_null() {
                    unsafe {
                        std::ptr::copy_nonoverlapping(ptr, fresh, layout.size().min(new_size));
                        self.dealloc(ptr, layout);
                    }
                }
                fresh
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_are_reused_across_threads_and_large_requests_bypass_the_cache() {
        let cache = Cache;
        let small = Layout::from_size_align(40, 8).unwrap();
        let a = unsafe { cache.alloc(small) };
        assert_eq!(a as usize % ALIGN, 0);
        let sent = a as usize;
        std::thread::spawn(move || unsafe { Cache.dealloc(sent as *mut u8, small) })
            .join()
            .unwrap();
        // The other thread's free is visible here: same class, same block.
        // As the global allocator, other allocations may take it first.
        let again = unsafe { cache.alloc(small) };
        #[cfg(not(target_env = "musl"))]
        assert_eq!(again, a);
        let a = again;
        unsafe { a.write_bytes(7, 40) };
        let grown = unsafe { cache.realloc(a, small, 48) };
        assert_eq!(grown, a);
        // Every size maps to the smallest class that holds it.
        for size in 1..=CLASSES[CLASSES.len() - 1] {
            let i = class(Layout::from_size_align(size, 8).unwrap()).unwrap();
            assert!(
                CLASSES[i] >= size && (i == 0 || CLASSES[i - 1] < size),
                "{size}"
            );
        }
        let moved = unsafe { cache.realloc(grown, Layout::from_size_align(48, 8).unwrap(), 4000) };
        assert_ne!(moved, a);
        assert!((0..40).all(|k| unsafe { *moved.add(k) } == 7));
        unsafe { cache.dealloc(moved, Layout::from_size_align(4000, 8).unwrap()) };
        let big = Layout::from_size_align(1 << 20, 8).unwrap();
        let b = unsafe { cache.alloc(big) };
        assert!(!b.is_null());
        unsafe { cache.dealloc(b, big) };
        let wide = Layout::from_size_align(64, 64).unwrap();
        let w = unsafe { cache.alloc(wide) };
        assert_eq!(w as usize % 64, 0);
        unsafe { cache.dealloc(w, wide) };
    }
}
