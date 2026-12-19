//! VM numerical routines consume finite scalar arrays. Nothing borrows VM
//! storage while a kernel runs or publishes partially computed results.
mod matrix;
mod statistics;
mod transform;

use super::Builtin;
use crate::lexer::{Pos, Result as VmResult};
use crate::value::{ArrayConstraintUndo, Type, Value};

type Result<T> = std::result::Result<T, &'static str>;

macro_rules! registry {
    ($($op:ident => $name:literal ($($arg:ident),*) -> $result:ident),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum Op { $($op),+ }
        pub(super) const EXPORTS: &[Builtin] = &[$(Builtin::Numeric(Op::$op)),+];
        impl Op {
            pub(super) fn name(self) -> &'static str {
                match self {$(Self::$op => $name),+}
            }
            pub(super) fn signature(self) -> (&'static [Type], Type) {
                match self {$(Self::$op => (&[$(Type::$arg),*], Type::$result)),+}
            }
        }
    };
}

registry! {
    Sum => "sum"(Dynamic) -> Number,
    Dot => "dot"(Dynamic, Dynamic) -> Number,
    Mean => "mean"(Dynamic) -> Number,
    Variance => "variance"(Dynamic, I32) -> Number,
    Stddev => "stddev"(Dynamic, I32) -> Number,
    Matmul => "matmul"(Dynamic, Dynamic, I32, I32, I32) -> Dynamic,
    Solve => "solve"(Dynamic, Dynamic) -> Dynamic,
    Fft => "fft"(Dynamic, Dynamic) -> Dynamic,
    Ifft => "ifft"(Dynamic, Dynamic) -> Dynamic,
    Trapezoid => "trapezoid"(Dynamic, Dynamic) -> Number,
    Interpolate => "interpolate"(Dynamic, Dynamic, Number) -> Number,
}

fn number(value: &Value) -> Result<f64> {
    match value {
        Value::Number(x) if x.is_finite() => Ok(*x),
        Value::Int(i) => Ok(f64::from(*i)),
        Value::Long(_) => Err("i64 requires explicit f64 conversion"),
        _ => Err("expected finite f64 or i32 values"),
    }
}

fn snapshot(value: &Value) -> Result<Vec<f64>> {
    let values = value
        .array_elements()
        .ok_or("expected a flat numeric array")?;
    if values.len() > matrix::MAX_ELEMENTS {
        return Err("numeric array exceeds 1048576 elements");
    }
    values.iter().map(number).collect()
}

fn dimension(value: &Value) -> Result<usize> {
    match value {
        Value::Int(i) if *i > 0 => Ok(*i as usize),
        _ => Err("matrix dimensions must be positive i32 values"),
    }
}

fn finite(x: f64) -> Result<Value> {
    if x.is_finite() {
        Ok(Value::Number(x))
    } else {
        Err("non-finite numeric result")
    }
}

impl Op {
    pub(super) fn call(
        self,
        args: &[Value],
        pos: Pos,
        undo: &ArrayConstraintUndo,
    ) -> VmResult<Value> {
        self.run(args, undo)
            .map_err(|reason| pos.error(format!("{}: {reason}", self.name())))
    }

    fn run(self, args: &[Value], undo: &ArrayConstraintUndo) -> Result<Value> {
        let array = |v: Vec<f64>| -> Result<Value> {
            Ok(undo.array(v.into_iter().map(finite).collect::<Result<_>>()?))
        };
        let x = snapshot(&args[0])?;
        let y = || snapshot(&args[1]);
        match self {
            Self::Sum => finite(statistics::sum(x.into_iter())),
            Self::Dot => finite(statistics::dot(&x, &y()?)?),
            Self::Mean => finite(statistics::mean(&x)?),
            Self::Variance | Self::Stddev => {
                let Value::Int(ddof) = args[1] else {
                    return Err("ddof must be an i32");
                };
                let ddof =
                    usize::try_from(ddof).map_err(|_| "expected 0 <= ddof < sample length")?;
                finite(statistics::dispersion(&x, ddof, self == Self::Stddev)?)
            }
            Self::Trapezoid => finite(statistics::trapezoid(&x, &y()?)?),
            Self::Interpolate => finite(statistics::interpolate(&x, &y()?, number(&args[2])?)?),
            Self::Matmul => array(matrix::multiply(
                &x,
                &y()?,
                dimension(&args[2])?,
                dimension(&args[3])?,
                dimension(&args[4])?,
            )?),
            Self::Solve => array(matrix::solve(x, y()?)?),
            Self::Fft | Self::Ifft => {
                let (real, imag) = transform::transform(&x, &y()?, self == Self::Ifft)?;
                Ok(Value::object(
                    vec!["real".into(), "imag".into()],
                    vec![array(real)?, array(imag)?],
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests;
