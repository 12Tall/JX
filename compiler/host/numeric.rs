//! Production numeric kernels shared by JXB1 and the freestanding service.
extern crate alloc;
use self::alloc::vec::Vec;
#[path = "../../src/stdlib/numeric/matrix.rs"]
mod matrix;
#[path = "../../src/stdlib/numeric/statistics.rs"]
mod statistics;
#[path = "../../src/stdlib/numeric/transform.rs"]
mod transform;

type Result<T> = core::result::Result<T, &'static str>;
macro_rules! registry {
    ($($op:ident => $name:literal ($($arg:ident),*) -> $result:ident),+ $(,)?) => {
        #[derive(Clone, Copy, PartialEq)]
        pub enum Op { $($op),+ }
        pub const OPS: &[(Op,&str,usize)] = &[$((Op::$op,$name,[$(stringify!($arg)),*].len())),+];
    }
}
include!("../../src/stdlib/numeric/registry.rs");
include!("../../src/stdlib/numeric/run.rs");

pub fn snapshot(len: usize, get: impl Fn(usize) -> Result<f64>) -> Result<Vec<f64>> {
    if len > matrix::MAX_ELEMENTS {
        return Err("numeric array exceeds 1048576 elements");
    }
    (0..len).map(get).collect()
}

fn sqrt(x: f64) -> f64 {
    use core::arch::x86_64::*;
    unsafe { _mm_cvtsd_f64(_mm_sqrt_sd(_mm_setzero_pd(), _mm_set_sd(x))) }
}

// The transform reduces all phases to [-pi, pi] before this call.
fn sin_cos(x: f64) -> (f64, f64) {
    let mut sc = [0.0; 2];
    unsafe {
        core::arch::asm!("fld qword ptr [{x}]", "fsincos", "fstp qword ptr [{out}+8]", "fstp qword ptr [{out}]",
            x=in(reg)&x, out=in(reg)sc.as_mut_ptr(),options(nostack));
    }
    (sc[0], sc[1])
}

#[allow(unused_unsafe)] // CPUID intrinsics are unsafe on the seed toolchain.
fn avx2() -> bool {
    use core::arch::x86_64::*;
    // Both CPU support and OS preservation of YMM state are required.
    unsafe {
        let caps = __cpuid(1).ecx;
        caps & (3 << 27) == 3 << 27
            && _xgetbv(0) & 6 == 6
            && __cpuid(0).eax >= 7
            && __cpuid_count(7, 0).ebx & (1 << 5) != 0
    }
}
