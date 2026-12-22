//! Interactive adapter for self-hosted Linux x86-64. The stack slot holds
//! one terminal per process. Only published JX values go into the arena.
#![no_std]
#![no_main]
include!("library_abi.rs");
#[path = "../../src/stdlib/tui/driver.rs"]
mod driver;
use driver::{Input, Native, OPS, Response};

fn int(n: i32) -> u64 {
    n as u32 as u64
}
fn boolean(b: bool) -> u64 {
    1 << 32 | b as u64
}

#[unsafe(no_mangle)]
#[unsafe(link_section = ".text.entry")]
unsafe extern "C" fn parse(
    code: usize,
    stack: *const u64,
    cursor: *mut usize,
    bounds: *mut Bounds,
    state: &mut Native,
) -> Reply {
    if stack.is_null() {
        state.close();
        return Reply { value: 0, error: 0 };
    }
    let (op, name, n) = OPS[code];
    let first = if n == 0 {
        u64::MAX
    } else {
        unsafe { stack.add(n - 1).read() }
    };
    let input = match first >> 32 {
        0 => Input::Int(first as i32),
        1 => Input::Bool(first as u32 != 0),
        3 => unsafe {
            let p = first as u32 as usize;
            let len = ((p + 4) as *const u32).read_unaligned() as usize;
            let text = core::slice::from_raw_parts((p + 8) as *const u8, len);
            core::str::from_utf8(text).map_or(Input::Invalid, Input::Text)
        },
        _ => Input::Invalid,
    };
    let result = state.call(op, input, || {
        // Only drawStyled has a palette. The final operand is at rsp.
        let v = unsafe { stack.read() };
        if v >> 32 != 4 {
            return Err("expected row colors");
        }
        let p = v as u32 as usize;
        unsafe {
            let len = (p as *const u32).read_unaligned() as usize;
            let data = ((p + 8) as *const *const u64).read_unaligned();
            driver::palette(len, |i| {
                let x = data.add(i).read_unaligned();
                (x >> 32 == 0).then_some(x as i32)
            })
        }
    });
    let mut arena = Arena {
        next: unsafe { *cursor }.next_multiple_of(8),
        bounds: unsafe { &mut *bounds },
    };
    let (value, error) = match result {
        Ok(Response::Flag(b)) => (boolean(b), 0),
        Ok(Response::Count(n)) => (int(n), 0),
        Ok(Response::Info(active, w, h, color)) => (
            arena.object([
                ("interactive", boolean(active)),
                ("cols", w as u64),
                ("rows", h as u64),
                ("color", boolean(color)),
            ]),
            0,
        ),
        Ok(Response::Event(e, (w, h))) => {
            let kind = arena.string(e.kind.as_bytes());
            let key = arena.string(e.key.as_bytes());
            (
                arena.object([
                    ("kind", kind),
                    ("key", key),
                    ("x", int(e.x)),
                    ("y", int(e.y)),
                    ("button", int(e.button)),
                    ("cols", w as u64),
                    ("rows", h as u64),
                ]),
                0,
            )
        }
        Err(message) => (
            arena.string(alloc::format!("{name}: {message}").as_bytes()) as u32 as u64,
            1,
        ),
    };
    unsafe { *cursor = arena.next };
    Reply { value, error }
}
