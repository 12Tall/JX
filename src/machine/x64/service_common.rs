// SysV adapter shared by the production ELF services. Heap is the same
// transactional graph builder as JSON.parse, including failure rollback.
extern crate alloc;
use alloc::string::String;
use core::alloc::{GlobalAlloc, Layout};
include!("freestanding.rs");
include!("service_alloc.rs");
include!("service_message.rs");

type Result<T> = core::result::Result<T, &'static str>;
fn map(len: usize, low: bool) -> Result<usize> {
    map_pages(len, low).ok_or("standard library allocation failed")
}
include!("service_heap.rs");

#[repr(C)]
#[derive(Clone, Copy)]
struct Arg {
    kind: u64,
    bits: u64,
}

impl Arg {
    // See compare::descriptor and Code::emit_library_layouts. Nonzero
    // variants own a box with its concrete tag and payload at +8 and +20.
    fn resolve(self, meta: &[u32]) -> Self {
        if self.kind != 12 || self.bits == 0 {
            return self;
        }
        let b = Block((self.bits as u32).wrapping_neg());
        let kind = meta[13 + (b.get(8) - meta[12]) as usize];
        Self {
            kind: kind.into(),
            bits: b.get(20) as u64 | ((b.get(24) as u64) << 32),
        }
    }
    // SAFETY: the handle and pool must remain live for the entire borrow.
    // Nonnegative offsets are literals. Managed text has a negated address.
    #[allow(dead_code)]
    unsafe fn text<'a>(self, pool: *const u8) -> Result<&'a str> {
        debug_assert_eq!(self.kind, 2);
        let h = self.bits as i32;
        unsafe {
            let p = if h < 0 {
                (h.wrapping_neg() as usize + 4) as *const u8
            } else {
                pool.add(h as usize)
            };
            let len = p.cast::<u32>().read_unaligned() as usize;
            core::str::from_utf8(core::slice::from_raw_parts(p.add(8), len))
                .map_err(|_| "invalid UTF-8")
        }
    }

    #[allow(dead_code)]
    fn array(self, meta: &[u32]) -> Option<(usize, impl Fn(usize) -> Arg)> {
        let element = self.kind.checked_sub(256)?;
        let array = Block((self.bits as u32).wrapping_neg());
        let data = array.get(24) as usize | ((array.get(28) as usize) << 32);
        let len = array.get(32) as usize;
        Some((len, move |j| {
            assert!(j < len);
            // Only a flat i64, f64 or u64 array uses wide slots.
            let bits = unsafe {
                if matches!(element, 9 | 10 | 14) {
                    *(data as *const u64).add(j)
                } else {
                    *(data as *const u32).add(j) as u64
                }
            };
            Arg {
                kind: element,
                bits,
            }
            .resolve(meta)
        }))
    }
}

struct Output<'a> {
    heap: Heap<'a>,
    meta: &'a [u32],
}
#[allow(dead_code)] // Text-only services return the direct string handle.
impl Output<'_> {
    fn boxed(&mut self, idx: usize, bits: u64) -> Result<u32> {
        let b = self.heap.alloc(32, self.meta[idx])?;
        b.store(20, bits, true);
        Ok(b.handle())
    }
    fn record<const N: usize>(&mut self, fields: [(&str, u32); N]) -> Result<u32> {
        let obj = self.heap.alloc(32, self.meta[8])?;
        let mut last = obj;
        for (key, value) in fields {
            let prop = self.heap.alloc(32, self.meta[9])?;
            prop.put(20, self.heap.string(key.as_bytes())?);
            prop.put(28, value);
            last.put(if last.0 == obj.0 { 20 } else { 24 }, prop.handle());
            last = prop;
        }
        obj.put(24, last.handle());
        self.boxed(6, obj.handle() as u64)
    }
    fn array(&mut self, n: usize, wide: bool) -> Result<(u32, usize)> {
        // Numeric vectors hold raw f64 values. Captures own boxed values.
        let node = self
            .heap
            .alloc(40, self.meta[10] + if wide { 4 } else { 1 })?;
        let ptr = if n == 0 {
            0
        } else {
            map(n * if wide { 8 } else { 4 }, false)?
        };
        node.store(24, ptr as u64, true);
        node.put(32, n as u32);
        node.put(36, n as u32);
        Ok((self.boxed(7, node.handle() as u64)?, ptr))
    }
}

#[repr(C)]
struct Reply {
    bits: u64,
    failed: u64,
}

#[unsafe(no_mangle)]
#[unsafe(link_section = ".text.entry")]
unsafe extern "C" fn parse(
    code: usize,
    args: *const Arg,
    meta: *const u32,
    error: *mut Message,
    free: *mut u32,
    pool: *const u8,
) -> Reply {
    if args.is_null() {
        unsafe { destroy(code) };
        return Reply { bits: 0, failed: 0 };
    }
    // SAFETY: the compiler owns the constant table and passes exactly
    // arity(code) evaluated operands. All argument roots outlive this call.
    let (args, meta, error, free) = unsafe {
        (
            core::slice::from_raw_parts(args, arity(code)),
            core::slice::from_raw_parts(meta, *meta as usize),
            &mut *error,
            &mut *free,
        )
    };
    let mut out = Output {
        heap: Heap {
            free,
            head: 0,
            array_tag: meta[10],
            small: Some(0),
        },
        meta,
    };
    let result = run(code, args, pool, &mut out);
    out.heap.finish(result.is_ok());
    match result {
        Ok(bits) => Reply { bits, failed: 0 },
        Err(msg) => {
            error.len = 0;
            error.append(msg.as_bytes());
            while !msg.is_char_boundary(error.len as usize) {
                error.len -= 1;
            }
            Reply { bits: 0, failed: 1 }
        }
    }
}
