//! Pure terminal widgets for the Linux x86-64 graph heap.
#![no_std]
#![no_main]
#[allow(dead_code)]
#[path = "../../stdlib/elementary.rs"]
mod elementary;
#[path = "../../stdlib/tui/render.rs"]
mod render;
include!("service_common.rs");
use render::Value;

fn arity(code: usize) -> usize {
    render::OPS[code].2
}
unsafe fn destroy(_: usize) {}

fn run(
    code: usize,
    args: &[Arg],
    pool: *const u8,
    out: &mut Output<'_>,
) -> core::result::Result<u64, String> {
    // All source objects, including strings in arrays, remain rooted until
    // the renderer has returned the owned frame.
    let scalar = |a: Arg| match a.kind {
        0 => Value::Int(a.bits as i32),
        1 => Value::Bool(a.bits != 0),
        2 => unsafe { a.text(pool) }.map_or(Value::Invalid, Value::Text),
        10 => Value::Number(f64::from_bits(a.bits)),
        _ => Value::Invalid,
    };
    let values: alloc::vec::Vec<_> = args
        .iter()
        .map(|a| {
            let a = a.resolve(out.meta);
            match a.array(out.meta) {
                Some((len, get)) => Value::array(len, |j| scalar(get(j))),
                None => scalar(a),
            }
        })
        .collect();
    let (op, name, _) = render::OPS[code];
    let frame = op.run(&values).map_err(|e| alloc::format!("{name}: {e}"))?;
    Ok(out.heap.string(frame.as_bytes())? as u64)
}
