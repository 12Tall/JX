//! AOT backends share checked IR. Only x86-64 also offers a host JIT.
//! The ordinary VM and Rust AOT stay independent.
mod aarch64;
mod abi;
mod aggregate;
pub(crate) mod c;
mod checks;
mod elf;
mod host;
mod ir;
#[cfg(feature = "c-abi-probe")]
mod link;
pub(crate) mod llvm;
mod no_alloc;
mod pe;
mod report;
mod target;
pub use target::Target;
mod x64;

use crate::lexer::Pos;
use crate::module::ModuleGraph;
use crate::syntax::Stmt;
use crate::value::Value;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::{Rc, Weak};

// One initializer plus the VM's maximum of 1024 non-tail frames. JIT keeps a
// fixed 1024-byte frame stride. Standalone x64 frames advance by their own
// aligned size inside a program-sized demand-zero arena.
const STRIDE: i32 = 256 * 4;
const ARENA_BYTES: usize = (MAX_DEPTH + 1) * STRIDE as usize;
const STANDALONE_FRAME_LIMIT: u32 = i32::MAX as u32 - 15;
const CLEANUP_LIMIT: usize = 16;
const ARRAY_RECORD: usize = 16;
pub(crate) const MAX_DEPTH: usize = 1024;

pub fn build(
    graph: &ModuleGraph,
    output: &Path,
    header: Option<&str>,
    target: Target,
    link: Option<&str>,
    keep_checks: bool,
    reports: Reports<'_>,
) -> Result<(), crate::CliError> {
    #[cfg(not(feature = "c-abi-probe"))]
    if link.is_some() {
        return Err("external linking requires the c-abi-probe feature".into());
    }
    if reports.trust.is_none() && reports.checks.is_none() {
        let image = match link {
            None => target.image(graph, header, keep_checks)?,
            #[cfg(feature = "c-abi-probe")]
            Some(option) => target.linked_image(graph, header, option, keep_checks)?,
            #[cfg(not(feature = "c-abi-probe"))]
            Some(_) => unreachable!(),
        };
        host::publish(output, &image).map_err(|e| format!("{}: {e}", output.display()))?;
        return Ok(());
    }
    let built =
        target.recorded_image(graph, header, link, keep_checks, reports.checks.is_some())?;
    let mut texts = Vec::new();
    if let Some(path) = reports.trust {
        let text = report::render(
            reports.source,
            built.platform,
            &built.services,
            built.link.as_ref(),
            &built.image,
        )?;
        texts.push((path, text));
    }
    if let Some(path) = reports.checks {
        let text = checks::render(reports.source, built.platform, &built.checks);
        texts.push((path, text));
    }
    // Keep an existing report and publish nothing when one cannot be written.
    let mut written = Vec::new();
    let undo = |written: &[&Path]| {
        for path in written {
            let _ = std::fs::remove_file(path);
        }
    };
    for (path, text) in texts {
        let shown = path.display().to_string();
        let [_, error] = crate::stdlib::fs::write_text_new(&shown, &text.into());
        if !error.is_empty() {
            undo(&written);
            return Err(format!("{shown}: {error}").into());
        }
        written.push(path);
    }
    if let Err(e) = host::publish(output, &built.image) {
        undo(&written);
        return Err(format!("{}: {e}", output.display()).into());
    }
    Ok(())
}

/// Files to write next to the program, and the entry name they show.
#[derive(Clone, Copy, Default)]
pub struct Reports<'a> {
    pub source: &'a str,
    pub trust: Option<&'a Path>,
    pub checks: Option<&'a Path>,
}

/// A finished image with what the build record states about it.
pub(crate) struct Recorded {
    image: Vec<u8>,
    platform: &'static str,
    services: std::collections::BTreeMap<&'static str, &'static str>,
    link: Option<report::LinkRecord>,
    checks: Vec<checks::Check>,
}

const PAGE_SIZE: usize = 4096;
const MAX_SCRATCH: usize = 8 * 1024 * 1024;
const MAX_COMPILED: usize = 256;
const HOT_CODE_BYTES: usize = 1024 * 1024;

#[derive(Default)]
pub struct Jit {
    threshold: usize,
    next_definition: Cell<usize>,
    frames: RefCell<Weak<memory::Arena>>,
    live_entries: Cell<usize>,
    resident: Cell<usize>,
    pub compiled: Cell<usize>,
    pub calls: Cell<usize>,
    pub cold: Cell<usize>,
    pub declined: Cell<usize>,
    pub bytes: Cell<usize>, // peak resident RX bytes, retained for CLI statistics
}

// SysV returns this pair in RAX:RDX. The second word is interpreted only
// for a successful f64 or i64 return. No NaN payload is reserved as an error tag.
#[repr(C)]
struct MachineResult {
    word: u64,
    bits: u64,
}

struct Native {
    page: Page,
    size: usize,
    arena: Option<Rc<memory::Arena>>,
    errors: Vec<(usize, Pos, std::borrow::Cow<'static, str>)>,
}

pub struct Entry {
    // Per definition, not per spelling. Cache a failed attempt as well, so a
    // rejected mapping or a full cache never triggers a retry on each call.
    native: OnceCell<Option<Native>>,
    pending: Cell<Option<Rc<ir::Definition>>>,
    export: Option<Rc<ir::Definition>>,
    remaining: Cell<usize>,
    args: Vec<ir::Kind>,
    result: ir::Kind,
    stats: Rc<Jit>,
}

impl Jit {
    pub fn new(threshold: usize) -> Self {
        Self {
            threshold,
            ..Self::default()
        }
    }

    fn install(&self, definition: &ir::Definition) -> Option<Native> {
        if self.live_entries.get() >= MAX_COMPILED {
            return None;
        }
        let function = &definition.candidate;
        let code = x64::Code::jit(function).ok()?;
        if code.errors.len() != code.error_functions.len() {
            return None;
        }
        let errors = code
            .error_functions
            .into_iter()
            .zip(code.errors)
            .map(|(id, (pos, message))| Some((*definition.modules.get(&id)?, pos, message)))
            .collect::<Option<Vec<_>>>()?;
        let size = code.bytes.len().checked_next_multiple_of(PAGE_SIZE)?;
        let total = self.resident.get().checked_add(size)?;
        if self.threshold != 0 && total > HOT_CODE_BYTES {
            return None;
        }
        let arena = if function.group[0].1.has_calls() {
            let mut frames = self.frames.borrow_mut();
            if let Some(arena) = frames.upgrade() {
                Some(arena)
            } else {
                let arena = Rc::new(memory::Arena::new()?);
                *frames = Rc::downgrade(&arena);
                Some(arena)
            }
        } else {
            None
        };
        let page = Page::new(&code.bytes)?;
        self.live_entries.set(self.live_entries.get() + 1);
        self.resident.set(total);
        self.bytes.set(self.bytes.get().max(total));
        self.compiled.set(self.compiled.get().saturating_add(1));
        Some(Native {
            page,
            size,
            arena,
            errors,
        })
    }

    #[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
    fn prepare(
        self: &Rc<Self>,
        body: &[Stmt],
        shadows: impl Fn(&str) -> bool,
    ) -> HashMap<String, Box<Entry>> {
        self.prepare_module(body, 0, shadows, std::iter::empty(), |_| false)
    }

    pub fn prepare_module<'a>(
        self: &Rc<Self>,
        body: &[Stmt],
        module: usize,
        shadows: impl Fn(&str) -> bool,
        imports: impl Iterator<Item = (&'a str, &'a Entry)>,
        exported: impl Fn(&str) -> bool,
    ) -> HashMap<String, Box<Entry>> {
        // Reserve a distinct ID range for each compilation, including REPL
        // submissions and modules whose VM indices may later be recycled.
        let first = self.next_definition.get();
        let Some(end) = first.checked_add(body.len()) else {
            return HashMap::new();
        };
        self.next_definition.set(end);
        let imports = imports
            .filter_map(|(alias, entry)| Some((alias, entry.export.as_deref()?)))
            .collect();
        ir::jit_definitions(body, x64::JIT_ENTRY, module, first, shadows, imports)
            .into_iter()
            .filter_map(|(name, definition)| {
                let entry = self.prepare_entry(definition, exported(&name))?;
                Some((name, entry))
            })
            .collect()
    }

    fn prepare_entry(
        self: &Rc<Self>,
        definition: ir::Definition,
        exported: bool,
    ) -> Option<Box<Entry>> {
        let definition = Rc::new(definition);
        let args = definition.candidate.args.clone();
        let result = definition.candidate.result;
        let export = exported.then(|| Rc::clone(&definition));
        let (native, pending) = if self.threshold == 0 {
            (OnceCell::from(Some(self.install(&definition)?)), None)
        } else {
            (OnceCell::new(), Some(definition))
        };
        Some(Box::new(Entry {
            native,
            pending: Cell::new(pending),
            export,
            remaining: Cell::new(self.threshold.saturating_sub(1)),
            args,
            result,
            stats: self.clone(),
        }))
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        // The defining VM owns the entry. A call borrows it for the entire
        // native activation, so this is also the first safe reclamation point.
        if let Some(Some(native)) = self.native.take() {
            let size = native.size;
            drop(native);
            self.stats.resident.set(self.stats.resident.get() - size);
            self.stats
                .live_entries
                .set(self.stats.live_entries.get() - 1);
        }
    }
}

impl Entry {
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
    pub fn call(
        &self,
        values: &[Value],
        depth: usize,
    ) -> Option<Result<Value, (usize, crate::lexer::Error)>> {
        if values.len() != self.args.len() || depth > MAX_DEPTH {
            return None;
        }
        let mut args = [0; 4];
        for ((dest, ty), v) in args.iter_mut().zip(&self.args).zip(values) {
            *dest = match (ty, v) {
                (ir::Kind::Int, Value::Int(n)) => *n as u32 as u64,
                (ir::Kind::Long, Value::Long(n)) => *n as u64,
                (ir::Kind::Long, Value::Int(n)) => i64::from(*n) as u64,
                (ir::Kind::Bool, Value::Bool(b)) => u64::from(*b),
                (ir::Kind::Float, Value::Number(n)) => n.to_bits(),
                _ => return None,
            };
        }
        let native = self.entry()?;
        let base = native.arena.as_deref().map_or(0, memory::Arena::base);
        self.stats
            .calls
            .set(self.stats.calls.get().saturating_add(1));
        let raw = native
            .page
            .run(args, base + (MAX_DEPTH + 1 - depth) * STRIDE as usize, base);
        let error = (raw.word >> 32) as usize;
        Some(if error != 0 {
            let (module, pos, message) = &native.errors[error - 1];
            Err((*module, pos.error(message.as_ref())))
        } else if self.result == ir::Kind::Bool {
            Ok(Value::Bool(raw.word != 0))
        } else if self.result == ir::Kind::Long {
            Ok(Value::Long(raw.bits as i64))
        } else if self.result == ir::Kind::Float {
            Ok(Value::Number(f64::from_bits(raw.bits)))
        } else {
            Ok(Value::Int(raw.word as i32))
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

    // One per single-threaded JIT. Generated code cannot call back into the
    // VM, yield or reenter the arena. There is no Rust slice aliasing it.
    pub(super) struct Arena(Mapping);
    impl Arena {
        pub(super) fn new() -> Option<Self> {
            Mapping::allocate(super::ARENA_BYTES).map(Self)
        }
        pub(super) fn base(&self) -> usize {
            self.0.ptr as usize
        }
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
        pub(super) fn run(
            &self,
            args: [u64; 4],
            limit: usize,
            base: usize,
        ) -> super::MachineResult {
            // SAFETY: Code::jit links only verified, closed scalar functions.
            // SysV arguments 5/6 carry the data limit and base. Each nested
            // call checks capacity; tail transfers reuse the live frame.
            // Both mappings stay owned by the entry/JIT until it returns.
            let entry: extern "C" fn(u64, u64, u64, u64, usize, usize) -> super::MachineResult =
                unsafe { std::mem::transmute(self.0.ptr) };
            entry(args[0], args[1], args[2], args[3], limit, base)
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
    pub(super) struct Arena;
    impl Arena {
        pub(super) fn new() -> Option<Self> {
            None
        }
        pub(super) fn base(&self) -> usize {
            unreachable!()
        }
    }
    pub(super) struct Page;
    impl Page {
        pub(super) fn new(_: &[u8]) -> Option<Self> {
            None
        }
        pub(super) fn run(&self, _: [u64; 4], _: usize, _: usize) -> super::MachineResult {
            unreachable!()
        }
    }
}
use memory::Page;

#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod memory_tests {
    use super::{MAX_SCRATCH, PAGE_SIZE, memory::with_scratch};

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn dropped_definitions_release_capacity_and_never_redirect_live_calls() {
        use super::{Jit, MAX_COMPILED, PAGE_SIZE, Rc, Value};
        let jit = Rc::new(Jit::new(1));
        let first = crate::syntax::parse("fn f():i32 => g()\nfn g():i32 => 41").unwrap();
        let second = crate::syntax::parse("fn f():i32 => g()\nfn g():i32 => 42").unwrap();
        let old = jit.prepare(&first.body, |_| false);
        assert_eq!(old["f"].call(&[], 1).unwrap().unwrap(), Value::Int(41));
        for _ in 0..MAX_COMPILED {
            let new = jit.prepare(&second.body, |_| false);
            assert_eq!(new["f"].call(&[], 1).unwrap().unwrap(), Value::Int(42));
            assert_eq!(jit.resident.get(), 2 * PAGE_SIZE);
        }
        assert_eq!(old["f"].call(&[], 1).unwrap().unwrap(), Value::Int(41));
        assert_eq!(jit.live_entries.get(), 1);
        drop(old);
        assert_eq!(jit.resident.get(), 0);
        assert_eq!(jit.live_entries.get(), 0);
        assert!(jit.frames.borrow().upgrade().is_none());
        assert_eq!(jit.bytes.get(), 2 * PAGE_SIZE);
        assert_eq!(jit.compiled.get(), MAX_COMPILED + 1);
    }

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
