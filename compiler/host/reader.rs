//! Freestanding adapter for the self-hosted Linux x86-64 value layout.
//! Included in compiler/tables.jx offline, never compiled at program startup.
#![no_std]
#![no_main]
include!("../../src/machine/x64/reader_common.rs");
use core::fmt::{self, Write};

// A handle holds the kind in the high half and a low arena address or
// immediate payload in the low half. Ordinary class tags stop below 65536.
const PARSED: u64 = 65537;
const I64: u64 = 65538;
const F64: u64 = 65539;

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
        // Arena addresses are below 2 GiB, sizes bounded by JSON limits.
        self.next += size.next_multiple_of(8);
        if self.next > self.bounds.end {
            // SAFETY: bounds is the live runtime record. No arena reference
            // is moved or invalidated, and only its end field is updated.
            unsafe { (self.bounds.grow)(self.bounds, self.next) };
        }
        ptr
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
    fn boxed(&mut self, tag: u64, bits: u64) -> u64 {
        let ptr = self.alloc(8);
        unsafe { *(ptr as *mut u64) = bits }
        tag << 32 | ptr as u64
    }

    fn display(&mut self, n: f64) -> Result<u64> {
        let mut buf = Decimal::new();
        if n.is_infinite() {
            buf.write_str(if n.is_sign_negative() {
                "-Infinity"
            } else {
                "Infinity"
            })
        } else if n == 0.0 {
            buf.write_str("0")
        } else {
            write!(buf, "{n}")
        }
        .map_err(|_| OOM)?;
        Ok(self.string(&buf.data[..buf.len]))
    }

    fn value(&mut self, tree: &Tree<'_>, i: usize) -> u64 {
        let n = tree.nodes[i];
        match n.kind {
            0 => return 2 << 32,
            BOOL => return 1 << 32 | n.bits,
            INT => return n.bits as u32 as u64,
            LONG => return self.boxed(I64, n.bits),
            FLOAT => return self.boxed(F64, n.bits),
            TEXT => return self.string(tree.bytes(n.text)),
            ARRAY | OBJECT => {}
            _ => unreachable!(),
        }
        // Same stable descriptor as array64.jx. Object entries occupy
        // two consecutive slots. After growth the data can move separately.
        let object = n.kind == OBJECT;
        let len = if object { n.count * 2 } else { n.count };
        let ptr = self.alloc(24 + len * 8);
        let mut slot = (ptr + 24) as *mut u64;
        unsafe {
            *(ptr as *mut u64) = (len as u64) << 32 | len as u64;
            *((ptr + 16) as *mut u64) = 0; // no element check or size constraint
            *((ptr + 8) as *mut usize) = slot as usize;
        }
        let mut j = i + 1;
        while j < n.end {
            let child = tree.nodes[j];
            if object {
                let key = self.string(tree.bytes(child.key));
                unsafe {
                    *slot = key;
                    slot = slot.add(1);
                }
            }
            let value = self.value(tree, j);
            unsafe {
                *slot = value;
                slot = slot.add(1);
            }
            j = child.end;
        }
        let tag = if object { PARSED } else { 4 };
        tag << 32 | ptr as u64
    }
}

struct Decimal {
    data: [u8; 352],
    len: usize,
}
impl Decimal {
    fn new() -> Self {
        Self {
            data: [0; 352],
            len: 0,
        }
    }
}
impl Write for Decimal {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let end = self.len + s.len();
        self.data
            .get_mut(self.len..end)
            .ok_or(fmt::Error)?
            .copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

// SysV service shared by the JSON reader and floating-point backend.
// Mode 3 is used while the JSON writer owns the arena tail. Write into
// its 32-byte stack buffer instead. A zero length rejects non-finite data.
#[unsafe(no_mangle)]
#[unsafe(link_section = ".text.entry")]
unsafe extern "C" fn parse(
    value: *const u8,
    output: *mut usize,
    bounds: *mut Bounds,
    message: *mut Message,
    mode: u32,
) -> u64 {
    if mode == 3 {
        let n = unsafe { *value.cast::<f64>() };
        let mut buf = Decimal::new();
        if !n.is_finite() || write!(buf, "{n:?}").is_err() || buf.len > 32 {
            return 0;
        }
        unsafe { core::ptr::copy_nonoverlapping(buf.data.as_ptr(), output.cast(), buf.len) };
        return buf.len as u64;
    }

    // For the other modes output points to the saved allocation cursor.
    // Only commit it after constructing the complete value.
    let cursor = unsafe { &mut *output };
    let error = unsafe { &mut *message };
    let mut arena = Arena {
        next: *cursor,
        bounds: unsafe { &mut *bounds },
    };
    error.len = 0;
    let result = if mode == 2 {
        arena.display(unsafe { *value.cast::<f64>() })
    } else {
        // String pool entries can start at arbitrary byte offsets.
        let len = unsafe { value.add(4).cast::<u32>().read_unaligned() };
        let bytes = unsafe { slice::from_raw_parts(value.add(8), len as usize) };
        let input = unsafe { core::str::from_utf8_unchecked(bytes) };
        if mode == 1 {
            input
                .parse::<f64>()
                .map_err(|_| "invalid number")
                .map(|n| arena.boxed(F64, n.to_bits()))
        } else {
            read_tree(input, error, |tree, _| Ok(arena.value(tree, 1)))
        }
    };
    match result {
        Ok(value) => {
            *cursor = arena.next;
            value
        }
        Err(reason) => {
            error.append(if mode != 0 && reason == OOM {
                b"native arena exhausted"
            } else {
                reason.as_bytes()
            });
            u64::MAX
        }
    }
}
