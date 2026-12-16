//! Opt-in Linux x86-64 scalar backend. AOT and JIT share the same checked IR
//! and instruction selector; the ordinary VM and Rust AOT stay independent.
mod ir;
mod x64;

use crate::lexer::Pos;
use crate::module::{ModuleError, ModuleGraph};
use crate::syntax::{Param, Stmt};
use crate::value::{Type, Value};
use std::cell::Cell;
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

pub fn build(graph: &ModuleGraph, output: &Path) -> Result<(), String> {
    let [module] = graph.modules.as_slice() else {
        return Err("JX backend requires a single module".into());
    };
    if !module.imports.is_empty() || !module.builtins.is_empty() || !module.interfaces.is_empty() {
        return Err("JX backend does not yet support imports or interfaces".into());
    }
    crate::native::check_signatures(graph).map_err(|e| e.to_string())?;
    let functions =
        ir::program(&module.body).map_err(|e| ModuleError::new(&module.source, e).to_string())?;
    let code = x64::Code::program(&functions)?;
    publish(output, &elf(&code)).map_err(|e| format!("{}: {e}", output.display()))
}

#[derive(Default)]
pub struct Jit {
    pub compiled: Cell<usize>,
    pub calls: Cell<usize>,
}

pub struct Leaf {
    page: Page,
    errors: Vec<Pos>,
    args: Vec<Type>,
    boolean: bool,
    stats: Rc<Jit>,
}

impl Jit {
    pub fn compile(
        self: &Rc<Self>,
        params: &[Param],
        result: &Type,
        body: &[Stmt],
        pos: Pos,
    ) -> Option<Leaf> {
        if self.compiled.get() >= 256 {
            return None;
        }
        let function = ir::leaf(params, result, body, pos).ok()?;
        let code = x64::Code::leaf(&function).ok()?;
        let page = Page::new(&code.bytes)?;
        self.compiled.set(self.compiled.get() + 1);
        Some(Leaf {
            page,
            errors: code.errors,
            args: params.iter().map(|p| p.ty.clone()).collect(),
            boolean: *result == Type::Bool,
            stats: self.clone(),
        })
    }
}

impl Leaf {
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
        self.stats
            .calls
            .set(self.stats.calls.get().saturating_add(1));
        let raw = self.page.run(args);
        let error = (raw >> 32) as usize;
        Some(if error != 0 {
            Err(self.errors[error - 1].error("i32 overflow"))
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
    use std::arch::asm;

    const PAGE_SIZE: usize = 4096;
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
    pub(super) struct Page {
        ptr: *mut u8,
        len: usize,
    }
    impl Page {
        pub(super) fn new(bytes: &[u8]) -> Option<Self> {
            let len = bytes.len().checked_next_multiple_of(PAGE_SIZE)?;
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
            // SAFETY: the new mapping is unique, RW and exactly len bytes long.
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
                if mapping(MPROTECT, ptr, len, RX) != 0 {
                    return None;
                }
            }
            Some(page)
        }
        pub(super) fn run(&self, args: [i32; 4]) -> u64 {
            // SAFETY: only x64::Code::leaf supplies these RX bytes. Each entry
            // follows the scalar SysV ABI, has no calls, owns a bounded frame
            // and returns before the borrowed mapping can be unmapped.
            let entry: extern "C" fn(i32, i32, i32, i32) -> u64 =
                unsafe { std::mem::transmute(self.ptr) };
            entry(args[0], args[1], args[2], args[3])
        }
    }
    impl Drop for Page {
        fn drop(&mut self) {
            // SAFETY: Page owns the successful mmap and cannot be cloned.
            unsafe {
                mapping(MUNMAP, self.ptr, self.len, 0);
            }
        }
    }
}
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
mod memory {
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
