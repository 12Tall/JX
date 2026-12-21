//! Freestanding x86-64 adapter. The generator embeds this in tables.jx.
#![no_std]
#![no_main]
#[allow(dead_code)]
mod math;
use math::{Error, Value::*};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}

// SysV returns the payload in RAX and the action for x64.jx in RDX.
#[repr(C)]
struct Reply {
    bits: u64,
    action: u64,
}

// The shared blob linker script calls its entry point parse.
#[unsafe(no_mangle)]
#[unsafe(link_section = ".text.entry")]
unsafe extern "C" fn parse(code: usize, stack: *const u64) -> Reply {
    let op = math::OPS[code];
    let mut args = [Invalid; 3];
    for (i, arg) in args[..op.arity()].iter_mut().rev().enumerate() {
        // JX pushes left to right. Boxed values use a low arena address
        // and may follow unaligned string data.
        let word = unsafe { stack.add(i).read() };
        let low = word as u32;
        *arg = match word >> 32 {
            0 => Int(low as i32),
            65538 => Long(unsafe { (low as *const i64).read_unaligned() }),
            65539 => Float(unsafe { (low as *const f64).read_unaligned() }),
            _ => Invalid,
        };
    }
    let (bits, action) = match op.eval(args) {
        Ok(Int(x)) => (x as u32 as u64, 0),
        Ok(Bool(x)) => ((1 << 32) | x as u64, 0),
        Ok(Long(x)) => (x as u64, 1),
        Ok(Float(x)) => (x.to_bits(), 2),
        Err(Error::Overflow) => (0, 3),
        Err(Error::LongOverflow) => (0, 4),
        Err(Error::Mixed) => (0, 5),
        Err(Error::Bounds) => (0, 6),
        Err(Error::WrongType) => (0, 7 + code as u64),
        Ok(Invalid) => unreachable!(),
    };
    Reply { bits, action }
}
