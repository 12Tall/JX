//! Opt-in Linux x86-64 scalar backend. AOT and JIT share the same checked IR
//! and instruction selector; the ordinary VM and Rust AOT stay independent.
mod ir;
mod x64;

use crate::lexer::Pos;
use crate::module::{ModuleError, ModuleGraph};
use crate::syntax::{Param, Stmt};
use crate::value::{Type, Value};
use std::cell::{Cell, OnceCell};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::rc::Rc;

fn elf(code: &[u8]) -> Vec<u8> {
    const BASE: u64 = 0x400000;
    const START: usize = 64 + 2 * 56;
    let size = (START + code.len()) as u64;
    let mut image = Vec::with_capacity(size as usize);
    image.extend_from_slice(b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0");
    // ET_EXEC, EM_X86_64, version, entry, program headers, no section table.
    image.extend_from_slice(&[2, 0, 62, 0, 1, 0, 0, 0]);
    for word in [BASE + START as u64, 64, 0] {
        image.extend(word.to_le_bytes());
    }
    image.extend_from_slice(&[0, 0, 0, 0, 64, 0, 56, 0, 2, 0, 0, 0, 0, 0, 0, 0]);
    // One RX PT_LOAD, plus an explicitly non-executable PT_GNU_STACK.
    for word in [
        (5u64 << 32) | 1,
        0,
        BASE,
        BASE,
        size,
        size,
        4096,
        (6u64 << 32) | 0x6474e551,
        0,
        0,
        0,
        0,
        0,
        16,
    ] {
        image.extend(word.to_le_bytes());
    }
    debug_assert_eq!(image.len(), START);
    image.extend_from_slice(code);
    image
}

fn publish(output: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = output.with_file_name(format!(".jx-elf-{}", std::process::id()));
    if output.file_name() == temp.file_name() {
        return Err(io::Error::other("reserved output path"));
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o755)
        .open(&temp)?;
    let result = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| {
            drop(file);
            fs::hard_link(&temp, output)
        });
    let removed = fs::remove_file(temp);
    result.and(removed)
}

pub fn build(
    graph: &ModuleGraph,
    output: &Path,
    header: Option<&str>,
) -> Result<(), crate::CliError> {
    let [module] = graph.modules.as_slice() else {
        return Err(ModuleError::at_start(
            &graph.modules.last().expect("entry module").source,
            "JX backend requires a single module",
        )
        .into());
    };
    if !module.imports.is_empty() || !module.builtins.is_empty() || !module.interfaces.is_empty() {
        return Err(ModuleError::at_start(
            &module.source,
            "JX backend does not yet support imports or interfaces",
        )
        .into());
    }
    crate::native::check_signatures(graph)?;
    let functions = ir::program(&module.body).map_err(|e| ModuleError::new(&module.source, e))?;
    let code = x64::Code::program(&functions, &module.source, header)?;
    publish(output, &elf(&code)).map_err(|e| format!("{}: {e}", output.display()))?;
    Ok(())
}

const PAGE_SIZE: usize = 4096;
const MAX_SCRATCH: usize = 8 * 1024 * 1024;
const MAX_COMPILED: usize = 256;
const HOT_CODE_BYTES: usize = 1024 * 1024;

#[derive(Default)]
pub struct Jit {
    threshold: usize,
    pub compiled: Cell<usize>,
    pub calls: Cell<usize>,
    pub cold: Cell<usize>,
    pub declined: Cell<usize>,
    pub bytes: Cell<usize>,
}

struct Native {
    page: Page,
    errors: Vec<(Pos, &'static str)>,
}

pub struct Leaf {
    // Per definition, not per spelling. Cache a failed attempt as well, so a
    // rejected mapping or a full cache never triggers a retry on each call.
    native: OnceCell<Option<Native>>,
    pending: Cell<Option<Box<ir::Function>>>,
    remaining: Cell<usize>,
    args: Vec<Type>,
    boolean: bool,
    stats: Rc<Jit>,
}

impl Jit {
    pub fn new(threshold: usize) -> Self {
        Self {
            threshold,
            ..Self::default()
        }
    }

    fn install(&self, function: &ir::Function) -> Option<Native> {
        if self.compiled.get() >= MAX_COMPILED {
            return None;
        }
        let code = x64::Code::leaf(function).ok()?;
        let size = code.bytes.len().checked_next_multiple_of(PAGE_SIZE)?;
        let total = self.bytes.get().checked_add(size)?;
        if self.threshold != 0 && total > HOT_CODE_BYTES {
            return None;
        }
        let page = Page::new(&code.bytes)?;
        self.bytes.set(total);
        self.compiled.set(self.compiled.get() + 1);
        Some(Native {
            page,
            errors: code.errors,
        })
    }

    pub fn prepare(
        self: &Rc<Self>,
        name: &str,
        params: &[Param],
        result: &Type,
        body: &[Stmt],
        pos: Pos,
    ) -> Option<Box<Leaf>> {
        if self.threshold == 0 && self.compiled.get() >= MAX_COMPILED {
            return None;
        }
        let function = ir::leaf(name, params, result, body, pos).ok()?;
        let (native, pending) = if self.threshold == 0 {
            (OnceCell::from(Some(self.install(&function)?)), None)
        } else {
            (OnceCell::new(), Some(Box::new(function)))
        };
        Some(Box::new(Leaf {
            native,
            pending: Cell::new(pending),
            remaining: Cell::new(self.threshold.saturating_sub(1)),
            args: params.iter().map(|p| p.ty.clone()).collect(),
            boolean: *result == Type::Bool,
            stats: self.clone(),
        }))
    }
}

impl Leaf {
    fn entry(&self) -> Option<&Native> {
        if let Some(code) = self.native.get() {
            return code.as_ref();
        }
        let left = self.remaining.get();
        if left != 0 {
            self.remaining.set(left - 1);
            self.stats.cold.set(self.stats.cold.get().saturating_add(1));
            return None;
        }
        self.native
            .get_or_init(|| {
                let ir = self.pending.take()?;
                let code = self.stats.install(&ir);
                if code.is_none() {
                    self.stats
                        .declined
                        .set(self.stats.declined.get().saturating_add(1));
                }
                code
            })
            .as_ref()
    }

    // Only unconverted entry failures may fall back. A compiled overflow is a
    // language error at its original source position, never a request to replay.
    pub fn call(&self, values: &[Value]) -> Option<crate::lexer::Result<Value>> {
        if values.len() != self.args.len() {
            return None;
        }
        let mut args = [0; 4];
        for ((dest, ty), v) in args.iter_mut().zip(&self.args).zip(values) {
            *dest = match (ty, v) {
                (Type::I32, Value::Int(n)) => *n,
                (Type::Bool, Value::Bool(b)) => i32::from(*b),
                _ => return None,
            };
        }
        let native = self.entry()?;
        self.stats
            .calls
            .set(self.stats.calls.get().saturating_add(1));
        let raw = native.page.run(args);
        let error = (raw >> 32) as usize;
        Some(if error != 0 {
            let (pos, message) = native.errors[error - 1];
            Err(pos.error(message))
        } else if self.boolean {
            Ok(Value::Bool(raw != 0))
        } else {
            Ok(Value::Int(raw as i32))
        })
    }
}

// This is a host service, never copied into the standalone ELF. No external
// compiler or linker is involved. The mapping is never writable and executable.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod memory {
    use super::PAGE_SIZE;
    use std::arch::asm;

    const MMAP: usize = 9;
    const MPROTECT: usize = 10;
    const MUNMAP: usize = 11;
    const RW: usize = 1 | 2;
    const RX: usize = 1 | 4;
    const PRIVATE_ANON: usize = 2 | 0x20;

    // Linux x86-64 only. Arguments 4..6 are fixed for anonymous mmap and
    // ignored by mprotect/munmap. Do not mark this asm nomem or readonly:
    // writes to the code buffer must finish before its permissions change.
    unsafe fn mapping(op: usize, ptr: *mut u8, len: usize, prot: usize) -> usize {
        let result;
        // SAFETY: the caller supplies an owned mapping or requests a new one.
        unsafe {
            asm!("syscall", inlateout("rax") op => result,
                in("rdi") ptr, in("rsi") len, in("rdx") prot,
                in("r10") PRIVATE_ANON, in("r8") usize::MAX, in("r9") 0usize,
                lateout("rcx") _, lateout("r11") _, options(nostack));
        }
        result
    }
    struct Mapping {
        ptr: *mut u8,
        len: usize,
    }
    impl Mapping {
        fn allocate(size: usize) -> Option<Self> {
            let len = size.checked_next_multiple_of(PAGE_SIZE)?;
            if len == 0 || len > isize::MAX as usize {
                return None;
            }
            // SAFETY: no fixed address. Raw Linux errors are -4095..=-1,
            // not just the MAP_FAILED sentinel returned by a libc wrapper.
            let addr = unsafe { mapping(MMAP, std::ptr::null_mut(), len, RW) };
            if addr >= (-4095isize) as usize {
                return None;
            }
            let ptr = addr as *mut u8;
            let page = Self { ptr, len };
            if ptr.is_null() {
                return None;
            }
            Some(page)
        }
    }

    // One bounded region per verifier invocation. Only an initialized slice
    // can escape to the callback; it cannot outlive the mapping or become RX.
    pub(super) fn with_scratch<T: Copy, R>(
        count: usize,
        value: T,
        use_slice: impl FnOnce(&mut [T]) -> R,
    ) -> Option<R> {
        let layout = std::alloc::Layout::array::<T>(count).ok()?;
        if layout.align() > PAGE_SIZE || layout.size() > super::MAX_SCRATCH {
            return None;
        }
        let data = Mapping::allocate(layout.size())?;
        let ptr = data.ptr.cast::<T>();
        // SAFETY: the anonymous mapping is page-aligned, private and RW.
        // Layout checked count * size and alignment. Write before taking a
        // reference; the empty/zero-sized case was rejected by allocate.
        let items = unsafe {
            for i in 0..count {
                ptr.add(i).write(value);
            }
            std::slice::from_raw_parts_mut(ptr, count)
        };
        Some(use_slice(items))
    }

    pub(super) struct Page(Mapping);
    impl Page {
        pub(super) fn new(bytes: &[u8]) -> Option<Self> {
            let data = Mapping::allocate(bytes.len())?;
            // SAFETY: this unique mapping remains RW until the copy completes.
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.ptr, bytes.len());
                if mapping(MPROTECT, data.ptr, data.len, RX) != 0 {
                    return None;
                }
            }
            Some(Self(data))
        }
        pub(super) fn run(&self, args: [i32; 4]) -> u64 {
            // SAFETY: only x64::Code::leaf supplies these RX bytes. Each entry
            // follows the scalar SysV ABI, has no calls, owns a bounded frame
            // and returns before the borrowed mapping can be unmapped.
            let entry: extern "C" fn(i32, i32, i32, i32) -> u64 =
                unsafe { std::mem::transmute(self.0.ptr) };
            entry(args[0], args[1], args[2], args[3])
        }
    }
    impl Drop for Mapping {
        fn drop(&mut self) {
            // SAFETY: Mapping owns the successful mmap and cannot be cloned.
            unsafe {
                mapping(MUNMAP, self.ptr, self.len, 0);
            }
        }
    }
}
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
mod memory {
    pub(super) fn with_scratch<T: Copy, R>(
        count: usize,
        value: T,
        use_slice: impl FnOnce(&mut [T]) -> R,
    ) -> Option<R> {
        let size = std::alloc::Layout::array::<T>(count).ok()?.size();
        if size == 0 || size > super::MAX_SCRATCH {
            return None;
        }
        let mut values = Vec::new();
        values.try_reserve_exact(count).ok()?;
        values.resize(count, value);
        Some(use_slice(&mut values))
    }
    pub(super) struct Page;
    impl Page {
        pub(super) fn new(_: &[u8]) -> Option<Self> {
            None
        }
        pub(super) fn run(&self, _: [i32; 4]) -> u64 {
            unreachable!()
        }
    }
}
use memory::Page;

#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod memory_tests {
    use super::{MAX_SCRATCH, PAGE_SIZE, memory::with_scratch};

    #[test]
    fn data_scratch_is_aligned_initialized_and_bounded() {
        #[derive(Clone, Copy)]
        #[repr(align(64))]
        struct Line(u64);
        let sum = with_scratch(130, Line(7), |items| {
            assert_eq!(items.as_ptr() as usize % PAGE_SIZE, 0);
            assert_eq!(items.len(), 130);
            items[129].0 = 9;
            items.iter().map(|v| v.0).sum::<u64>()
        });
        assert_eq!(sum, Some(129 * 7 + 9));
        assert!(with_scratch(0, 1u8, |_| ()).is_none());
        assert!(with_scratch(1, (), |_| ()).is_none());
        assert!(with_scratch(usize::MAX, 1u64, |_| ()).is_none());
        assert!(with_scratch(MAX_SCRATCH + 1, 1u8, |_| ()).is_none());
        #[derive(Clone, Copy)]
        #[repr(align(8192))]
        struct OverAligned(u8);
        assert!(with_scratch(1, OverAligned(1), |items| items[0].0).is_none());
    }
}
