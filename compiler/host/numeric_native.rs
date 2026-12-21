//! Freestanding numeric adapter for self-hosted ELF.
#![no_std]
#![no_main]
mod numeric;
include!("library_native.rs");
use alloc::vec::Vec;
const FLOAT: u64 = 65539;

fn number(v: u64) -> Result<f64, &'static str> {
    match v >> 32 {
        0 => return Ok(v as i32 as f64),
        65538 => return Err("i64 requires explicit f64 conversion"),
        FLOAT => {
            let x = unsafe { (v as u32 as *const f64).read_unaligned() };
            if x.is_finite() {
                return Ok(x);
            }
        }
        _ => {}
    }
    Err("expected finite f64 or i32 values")
}

impl numeric::Inputs for &[u64] {
    fn snapshot(&self, i: usize) -> Result<Vec<f64>, &'static str> {
        let v = self[i];
        if v >> 32 != 4 {
            return Err("expected a flat numeric array");
        }
        let p = v as u32 as usize;
        unsafe {
            let n = (p as *const u32).read_unaligned() as usize;
            let items = ((p + 8) as *const *const u64).read_unaligned();
            numeric::snapshot(n, |j| number(items.add(j).read_unaligned()))
        }
    }
    fn int(&self, i: usize) -> Option<i32> {
        (self[i] >> 32 == 0).then_some(self[i] as i32)
    }
    fn number(&self, i: usize) -> Result<f64, &'static str> {
        number(self[i])
    }
}

fn arity(code: usize) -> usize {
    numeric::OPS[code].2
}
fn run(code: usize, args: &[u64], arena: &mut Arena<'_>) -> Result<u64, String> {
    let (op, name, _) = numeric::OPS[code];
    let mut values = |xs: Vec<f64>| {
        let p = arena.alloc(xs.len() * 8);
        for (i, x) in xs.iter().enumerate() {
            unsafe {
                *(p as *mut f64).add(i) = *x;
            }
        }
        arena.list(
            xs.len(),
            false,
            (0..xs.len()).map(|i| FLOAT << 32 | (p + 8 * i) as u64),
        )
    };
    Ok(
        match op.run(&args).map_err(|e| alloc::format!("{name}: {e}"))? {
            numeric::Output::Scalar(n) => arena.boxed(FLOAT, n.to_bits()),
            numeric::Output::Vector(xs) => values(xs),
            numeric::Output::Spectrum(re, im) => {
                let fields = [("real", values(re)), ("imag", values(im))];
                arena.object(fields)
            }
        },
    )
}
