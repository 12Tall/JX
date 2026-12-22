//! Freestanding std.compare for the self-hosted Linux x86-64 value layout.
//! The walk follows src/stdlib/compare.rs. It never modifies a JX object.
#![no_std]
#![no_main]
include!("../../src/machine/x64/freestanding.rs");

const LIMIT: usize = 65_536;
const ARRAY: u32 = 4;
const OBJECT: u32 = 65536;
const PARSED: u32 = 65537;
const LONG: u32 = 65538;
const FLOAT: u32 = 65539;

// All values remain rooted for this call. Tagged payloads are low addresses,
// and both the arena and the embedded field-count table can be unaligned.
#[derive(Clone, Copy)]
struct Word(u64);

impl Word {
    fn tag(self) -> u32 {
        (self.0 >> 32) as u32
    }
    fn addr(self) -> u32 {
        self.0 as u32
    }
    fn bits(self) -> u64 {
        unsafe { (self.addr() as *const u64).read_unaligned() }
    }
    fn text_eq(self, other: Word) -> bool {
        let len = (self.bits() >> 32) as usize;
        len == (other.bits() >> 32) as usize
            && unsafe {
                bcmp(
                    (self.addr() + 8) as *const u8,
                    (other.addr() + 8) as *const u8,
                    len,
                ) == 0
            }
    }

    fn pair(self, rhs: Word, counts: *const u32) -> Pair {
        use Pair::Leaf;
        let a = self.tag();
        let b = rhs.tag();
        match (a, b) {
            (0, LONG) | (0, FLOAT) => rhs.pair(self, counts),
            (LONG, 0) => Leaf(self.bits() as i64 == rhs.addr() as i32 as i64),
            (FLOAT, 0) => Leaf(f64::from_bits(self.bits()) == rhs.addr() as i32 as f64),
            (LONG, LONG) => Leaf(self.bits() == rhs.bits()),
            (FLOAT, FLOAT) => Leaf(f64::from_bits(self.bits()) == f64::from_bits(rhs.bits())),
            (3, 3) => Leaf(self.text_eq(rhs)),
            (ARRAY, ARRAY) | (OBJECT | PARSED, OBJECT | PARSED) => {
                let len = self.bits() as u32;
                if len != rhs.bits() as u32 {
                    return Leaf(false);
                }
                // Object descriptors count alternating key and value slots.
                let data = |v: Word| unsafe { ((v.addr() + 8) as *const u32).read_unaligned() };
                Pair::Branch(Frame {
                    left: data(self),
                    right: data(rhs),
                    next: 0,
                    len,
                    keyed: a != ARRAY,
                })
            }
            (5..=65535, _) if a == b => {
                let len = unsafe { counts.add((a - 5) as usize).read_unaligned() };
                if len == u32::MAX {
                    return Leaf(self.addr() == rhs.addr());
                } // callback identity
                Pair::Branch(Frame {
                    left: self.addr(),
                    right: rhs.addr(),
                    next: 0,
                    len,
                    keyed: false,
                })
            }
            _ => Leaf(self.0 == rhs.0),
        }
    }
}

enum Pair {
    Leaf(bool),
    Branch(Frame),
}

struct Frame {
    left: u32,
    right: u32,
    next: u32,
    len: u32,
    keyed: bool,
}

impl Frame {
    fn child(&mut self) -> Option<(Word, Word)> {
        let read = |base: u32, i: u32| {
            Word(unsafe { (base as *const u64).add(i as usize).read_unaligned() })
        };
        let i = self.next;
        if !self.keyed {
            self.next += 1;
            return Some((read(self.left, i), read(self.right, i)));
        }
        self.next += 2;
        let name = read(self.left, i);
        let matches = |j: u32| name.text_eq(read(self.right, j));
        // Preserve left-side traversal order. The common same-order case
        // needs only a single name check, even for a large parsed object.
        let j = if matches(i) {
            i
        } else {
            (0..self.len).step_by(2).find(|&j| matches(j))?
        };
        Some((read(self.left, i + 1), read(self.right, j + 1)))
    }
}

// At most one nonempty branch per visit. Keep a half-full hash table and
// one frame per active ancestor in a private zero-filled Linux mapping.
struct Scratch {
    pairs: [u64; 2 * LIMIT],
    parents: [Frame; LIMIT],
}

impl Scratch {
    fn first(&mut self, a: Word, b: Word) -> bool {
        let key = (u64::from(a.addr()) << 32) | u64::from(b.addr());
        let shift = u64::BITS - self.pairs.len().ilog2();
        let mut i = (key.wrapping_mul(0x9e3779b97f4a7c15) >> shift) as usize;
        loop {
            let entry = &mut self.pairs[i];
            if *entry == key {
                return false;
            }
            if *entry == 0 {
                *entry = key;
                return true;
            }
            i = (i + 1) & (self.pairs.len() - 1);
        }
    }

    fn walk(&mut self, mut a: Word, mut b: Word, counts: *const u32, mut pair: Pair) -> i32 {
        let mut depth = 0;
        let mut remaining = LIMIT;
        loop {
            remaining -= 1;
            match pair {
                Pair::Leaf(false) => return 0,
                Pair::Branch(frame) if frame.len != 0 && self.first(a, b) => {
                    self.parents[depth] = frame;
                    depth += 1;
                }
                _ => {}
            }
            loop {
                if depth == 0 {
                    return 1;
                }
                let parent = &mut self.parents[depth - 1];
                if parent.next == parent.len {
                    depth -= 1;
                    continue;
                }
                let Some(values) = parent.child() else {
                    return 0;
                };
                if remaining == 0 {
                    return -1;
                }
                (a, b) = values;
                pair = a.pair(b, counts);
                break;
            }
        }
    }
}

// The shared blob linker script names the SysV entry point parse.
// Return 0/1, -1 for the comparison budget, or -2 for allocation failure.
#[unsafe(no_mangle)]
#[unsafe(link_section = ".text.entry")]
unsafe extern "C" fn parse(left: u64, right: u64, counts: *const u32) -> i32 {
    let (a, b) = (Word(left), Word(right));
    let pair = a.pair(b, counts);
    match &pair {
        Pair::Leaf(equal) => return *equal as i32,
        Pair::Branch(frame) if frame.len == 0 => return 1,
        _ => {}
    }
    let size = core::mem::size_of::<Scratch>();
    let Some(addr) = map_pages(size, false) else {
        return -2;
    };
    // SAFETY: mmap returns exclusive page-aligned zeroed storage. Every
    // field in Scratch admits zero as a valid initial representation.
    let result = unsafe { (&mut *(addr as *mut Scratch)).walk(a, b, counts, pair) };
    unmap(addr, size);
    result
}
