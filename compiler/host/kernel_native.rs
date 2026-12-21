//! Native entry for worker.S. The high word carries a worker failure.
#![no_std]
#![no_main]
include!("../../src/machine/x64/freestanding.rs");
mod kernel;

#[unsafe(no_mangle)]
#[unsafe(link_section = ".text.entry")]
unsafe extern "C" fn parse(input: i32, data: *const i32, len: usize) -> u64 {
    // SAFETY: scan64.S bounds the length to 256 and supplies the worker's
    // aligned private copy, live until the parent confirms thread exit.
    let code = unsafe { core::slice::from_raw_parts(data, len) };
    match kernel::eval(input, code) {
        Ok(value) => value as u32 as u64,
        Err(error) => (error as u64) << 32,
    }
}
