//! Pure terminal widgets for self-hosted Linux ELF.
#![no_std]
#![no_main]
#[allow(dead_code)]
#[path = "../../src/stdlib/elementary.rs"]
mod elementary;
#[path = "../../src/stdlib/tui/render.rs"]
mod render;
include!("library_native.rs");
use render::Value;

fn arity(code: usize) -> usize {
    render::OPS[code].2
}

fn run(code: usize, args: &[u64], arena: &mut Arena<'_>) -> Result<u64, String> {
    // JX stores the tag in the high word and a low arena address for
    // strings, arrays and floating-point values. Borrow for one call only.
    let scalar = |v: u64| {
        let p = v as u32 as usize;
        match v >> 32 {
            0 => Value::Int(v as i32),
            1 => Value::Bool(v as u32 != 0),
            3 => unsafe {
                let n = ((p + 4) as *const u32).read_unaligned() as usize;
                let bytes = core::slice::from_raw_parts((p + 8) as *const u8, n);
                core::str::from_utf8(bytes).map_or(Value::Invalid, Value::Text)
            },
            65539 => Value::Number(unsafe { (p as *const f64).read_unaligned() }),
            _ => Value::Invalid,
        }
    };
    let values: alloc::vec::Vec<_> = args
        .iter()
        .map(|&v| {
            if v >> 32 != 4 {
                return scalar(v);
            }
            let p = v as u32 as usize;
            unsafe {
                let n = (p as *const u32).read_unaligned() as usize;
                let items = ((p + 8) as *const *const u64).read_unaligned();
                Value::array(n, |i| scalar(items.add(i).read_unaligned()))
            }
        })
        .collect();
    let (op, name, _) = render::OPS[code];
    let frame = op.run(&values).map_err(|e| alloc::format!("{name}: {e}"))?;
    Ok(arena.string(frame.as_bytes()))
}
