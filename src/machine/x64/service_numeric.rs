//! Numeric calls for the Linux x86-64 graph heap.
#![no_std]
#![no_main]
#[path = "../../../compiler/host/numeric.rs"]
mod numeric;
include!("service_common.rs");
use alloc::vec::Vec;

struct Input<'a> {
    args: &'a [Arg],
    meta: &'a [u32],
}

fn number(arg: Arg) -> Result<f64> {
    match arg.kind {
        0 => return Ok(arg.bits as i32 as f64),
        9 => return Err("i64 requires explicit f64 conversion"),
        10 if f64::from_bits(arg.bits).is_finite() => return Ok(f64::from_bits(arg.bits)),
        _ => {}
    }
    Err("expected finite f64 or i32 values")
}
impl numeric::Inputs for Input<'_> {
    fn int(&self, i: usize) -> Option<i32> {
        let a = self.args[i].resolve(self.meta);
        (a.kind == 0).then_some(a.bits as i32)
    }
    fn number(&self, i: usize) -> Result<f64> {
        number(self.args[i].resolve(self.meta))
    }
    fn snapshot(&self, i: usize) -> Result<Vec<f64>> {
        let a = self.args[i].resolve(self.meta);
        let (len, get) = a.array(self.meta).ok_or("expected a flat numeric array")?;
        numeric::snapshot(len, |j| number(get(j)))
    }
}
fn vector(out: &mut Output<'_>, v: Vec<f64>) -> Result<u32> {
    let (handle, p) = out.array(v.len(), true)?;
    if !v.is_empty() {
        unsafe { core::ptr::copy_nonoverlapping(v.as_ptr(), p as *mut f64, v.len()) };
    }
    Ok(handle)
}
// The production compiler emits the shared operation discriminant.
const _: () = {
    let mut i = 0;
    while i < numeric::OPS.len() {
        assert!(numeric::OPS[i].0 as usize == i);
        i += 1;
    }
};
fn arity(code: usize) -> usize {
    numeric::OPS[code].2
}
unsafe fn destroy(_: usize) {}
fn run(
    code: usize,
    args: &[Arg],
    _: *const u8,
    out: &mut Output<'_>,
) -> core::result::Result<u64, String> {
    let (op, name, _) = numeric::OPS[code];
    let input = Input {
        args,
        meta: out.meta,
    };
    Ok(
        match op.run(&input).map_err(|e| alloc::format!("{name}: {e}"))? {
            numeric::Output::Scalar(x) => x.to_bits(),
            numeric::Output::Vector(v) => vector(out, v)? as u64,
            numeric::Output::Spectrum(re, im) => {
                let fields = [("real", vector(out, re)?), ("imag", vector(out, im)?)];
                out.record(fields)? as u64
            }
        },
    )
}
