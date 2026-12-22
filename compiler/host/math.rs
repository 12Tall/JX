//! Shared std.math semantics for JXB1 and the freestanding Linux service.
#[path = "../../src/stdlib/elementary.rs"]
pub(super) mod elementary;
use Op::*;
use Value::*;
use elementary::Op as E;

#[derive(Clone, Copy)]
pub enum Op {
    Min,
    Max,
    Abs,
    Clamp,
    IsEven,
    IsOdd,
    IsNaN,
    IsFinite,
    IsInfinite,
    IsNormal,
    IsSubnormal,
    IsNegativeZero,
    Floor,
    Ceil,
    Trunc,
    Round,
    Sqrt,
    Elementary(E),
}

// JXB1 uses names. Only the generated native service and its matching
// dispatch table use the indices of this list.
pub const OPS: &[Op] = &[
    Min,
    Max,
    Abs,
    Clamp,
    IsEven,
    IsOdd,
    IsNaN,
    IsFinite,
    IsInfinite,
    IsNormal,
    IsSubnormal,
    IsNegativeZero,
    Floor,
    Ceil,
    Trunc,
    Round,
    Sqrt,
    Elementary(E::Sin),
    Elementary(E::Cos),
    Elementary(E::Tan),
    Elementary(E::Asin),
    Elementary(E::Acos),
    Elementary(E::Atan),
    Elementary(E::Atan2),
    Elementary(E::Exp),
    Elementary(E::Exp2),
    Elementary(E::Expm1),
    Elementary(E::Log),
    Elementary(E::Log2),
    Elementary(E::Log10),
    Elementary(E::Log1p),
    Elementary(E::Ln),
];

#[derive(Clone, Copy)]
pub enum Value {
    Int(i32),
    Long(i64),
    Float(f64),
    Bool(bool),
    Invalid,
}

#[derive(Clone, Copy)]
pub enum Error {
    Overflow,
    LongOverflow,
    Bounds,
    Mixed,
    WrongType,
}
use Error::*;

impl Value {
    fn number(self) -> Result<f64, Error> {
        match self {
            Int(x) => Ok(x.into()),
            Float(x) => Ok(x),
            Long(_) => Err(Mixed),
            _ => Err(WrongType),
        }
    }

    fn integer(self) -> Result<i64, Error> {
        match self {
            Int(x) => Ok(x.into()),
            Long(x) => Ok(x),
            _ => Err(WrongType),
        }
    }
}

fn clamp<T: PartialOrd>(x: T, lo: T, hi: T) -> Result<T, Error> {
    if lo <= hi {
        Ok(if x < lo {
            lo
        } else if x > hi {
            hi
        } else {
            x
        })
    } else {
        Err(Bounds)
    }
}

impl Op {
    pub fn name(self) -> &'static str {
        match self {
            Min => "min",
            Max => "max",
            Abs => "abs",
            Clamp => "clamp",
            IsEven => "isEven",
            IsOdd => "isOdd",
            IsNaN => "isNaN",
            IsFinite => "isFinite",
            IsInfinite => "isInfinite",
            IsNormal => "isNormal",
            IsSubnormal => "isSubnormal",
            IsNegativeZero => "isNegativeZero",
            Floor => "floor",
            Ceil => "ceil",
            Trunc => "trunc",
            Round => "round",
            Sqrt => "sqrt",
            Elementary(e) => e.name(),
        }
    }

    pub fn arity(self) -> usize {
        match self {
            Min | Max | Elementary(E::Atan2) => 2,
            Clamp => 3,
            _ => 1,
        }
    }

    pub fn expected(self) -> &'static str {
        match self {
            Min | Max => "two numbers",
            Abs => "a number",
            Clamp => "three numbers",
            IsEven | IsOdd => "an i32",
            Elementary(E::Atan2) => "two f64 or i32 arguments",
            _ => "an f64 or i32",
        }
    }

    pub fn eval(self, [a, b, c]: [Value; 3]) -> Result<Value, Error> {
        Ok(match self {
            Abs => match a {
                Int(x) => Int(x.checked_abs().ok_or(Overflow)?),
                Long(x) => Long(x.checked_abs().ok_or(LongOverflow)?),
                Float(x) => Float(x.abs()),
                _ => return Err(WrongType),
            },
            IsEven | IsOdd => {
                let Int(x) = a else { return Err(WrongType) };
                Bool((x & 1 == 0) == matches!(self, IsEven))
            }
            Min | Max => {
                let min = matches!(self, Min);
                match (a, b) {
                    (Int(x), Int(y)) => Int(if min { x.min(y) } else { x.max(y) }),
                    (Int(_) | Long(_), Int(_) | Long(_)) => {
                        let (x, y) = (a.integer()?, b.integer()?);
                        Long(if min { x.min(y) } else { x.max(y) })
                    }
                    _ => {
                        let (x, y) = (a.number()?, b.number()?);
                        Float(if x.is_nan() || y.is_nan() {
                            f64::NAN
                        } else if x.total_cmp(&y).is_lt() == min {
                            x
                        } else {
                            y
                        })
                    }
                }
            }
            Clamp => match (a, b, c) {
                (Int(x), Int(lo), Int(hi)) => Int(clamp(x, lo, hi)?),
                (Float(_), _, _) | (_, Float(_), _) | (_, _, Float(_)) => {
                    Float(clamp(a.number()?, b.number()?, c.number()?)?)
                }
                _ => Long(clamp(a.integer()?, b.integer()?, c.integer()?)?),
            },
            IsNaN => Bool(a.number()?.is_nan()),
            IsFinite => Bool(a.number()?.is_finite()),
            IsInfinite => Bool(a.number()?.is_infinite()),
            IsNormal => Bool(a.number()?.is_normal()),
            IsSubnormal => Bool(a.number()?.is_subnormal()),
            IsNegativeZero => Bool(a.number()?.to_bits() == (-0.0f64).to_bits()),
            Elementary(e) => {
                Float(e.apply(a.number()?, if e == E::Atan2 { b.number()? } else { 0.0 }))
            }
            Sqrt => {
                let x = a.number()?;
                // SSE2 is baseline on x86-64, including machines without SSE4.1.
                use core::arch::x86_64::*;
                Float(unsafe { _mm_cvtsd_f64(_mm_sqrt_sd(_mm_setzero_pd(), _mm_set_sd(x))) })
            }
            Floor | Ceil | Trunc | Round => {
                let x = a.number()?;
                // Larger binary64 values have no fractional bits. Preserve
                // non-finites and restore the sign of zero after conversion.
                if x.abs() < (1u64 << 52) as f64 {
                    let n = x as i64;
                    let t = n as f64;
                    let d = (x - t).abs();
                    let y = match self {
                        Floor if x < t => t - 1.0,
                        Ceil if x > t => t + 1.0,
                        Round if d > 0.5 || (d == 0.5 && n & 1 != 0) => t + 1.0f64.copysign(x),
                        _ => t,
                    };
                    Float(y.copysign(x))
                } else {
                    Float(x)
                }
            }
        })
    }
}
