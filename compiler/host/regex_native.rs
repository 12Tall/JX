//! Freestanding regex adapter for self-hosted ELF.
#![no_std]
#![no_main]
mod pattern;
include!("library_native.rs");

const REGEX: u64 = 65540;

impl pattern::Sink for Arena<'_> {
    type Value = u64;
    fn text(v: &u64) -> Option<&str> {
        if v >> 32 != 3 {
            return None;
        }
        let p = *v as u32 as usize;
        unsafe {
            let n = ((p + 4) as *const u32).read_unaligned() as usize;
            core::str::from_utf8(core::slice::from_raw_parts((p + 8) as *const u8, n)).ok()
        }
    }
    fn pattern(v: &u64) -> Option<&pattern::Program> {
        if v >> 32 != REGEX {
            return None;
        }
        // Compiled programs and their owned buffers live as long as the arena.
        Some(unsafe { &*(*v as u32 as *const pattern::Program) })
    }
    fn compiled(&mut self, p: pattern::Program) -> u64 {
        let addr = self.alloc(size_of::<pattern::Program>());
        unsafe { (addr as *mut pattern::Program).write(p) };
        REGEX << 32 | addr as u64
    }
    fn int(n: i32) -> u64 {
        n as u32 as u64
    }
    fn null() -> u64 {
        2 << 32
    }
    fn boolean(&mut self, b: bool) -> u64 {
        1 << 32 | b as u64
    }
    fn string(&mut self, s: &str) -> u64 {
        self.string(s.as_bytes())
    }
    fn array(&mut self, values: impl IntoIterator<Item = u64, IntoIter: ExactSizeIterator>) -> u64 {
        let it = values.into_iter();
        self.list(it.len(), false, it)
    }
    fn record(&mut self, fields: [(&str, u64); 5]) -> u64 {
        self.object(fields)
    }
}

fn arity(code: usize) -> usize {
    pattern::OPS[code].1
}
fn run(code: usize, args: &[u64], arena: &mut Arena<'_>) -> Result<u64, String> {
    pattern::OPS[code].0.run(args, arena)
}
