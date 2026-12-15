use crate::lexer::{Pos, Result};
use std::{fmt, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Type {
    Dynamic,
    I32,
    Number,
    Bool,
    String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Undefined,
    Int(i32),
    Number(f64),
    Bool(bool),
    Text(Rc<str>),
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Undefined => f.write_str("undefined"),
            Self::Int(n) => write!(f, "{n}"),
            Self::Number(n) if n.is_infinite() => {
                f.write_str(if *n > 0.0 { "Infinity" } else { "-Infinity" })
            }
            Self::Number(n) if *n == 0.0 => f.write_str("0"),
            Self::Number(n) => write!(f, "{n}"),
            Self::Bool(b) => write!(f, "{b}"),
            Self::Text(s) => f.write_str(s),
        }
    }
}

impl Value {
    pub fn cast(self, ty: Type, pos: Pos) -> Result<Self> {
        match (ty, self) {
            (Type::Dynamic, v)
            | (Type::I32, v @ Self::Int(_))
            | (Type::Bool, v @ Self::Bool(_))
            | (Type::String, v @ Self::Text(_)) => Ok(v),
            (Type::Number, v) => Ok(Self::Number(v.number(pos)?)),
            (Type::I32, Self::Number(n)) if n == f64::from(n as i32) => Ok(Self::Int(n as i32)),
            (Type::I32, _) => Err(pos.error("expected an in-range i32 integer")),
            (Type::Bool, _) => Err(pos.error("expected bool")),
            (Type::String, _) => Err(pos.error("expected string")),
        }
    }

    fn number(&self, pos: Pos) -> Result<f64> {
        match self {
            Self::Int(n) => Ok(f64::from(*n)),
            Self::Number(n) => Ok(*n),
            _ => Err(pos.error("expected a number")),
        }
    }

    pub fn truthy(&self) -> bool {
        match self {
            Self::Undefined => false,
            Self::Bool(b) => *b,
            Self::Int(n) => *n != 0,
            Self::Number(n) => *n != 0.0 && !n.is_nan(),
            Self::Text(s) => !s.is_empty(),
        }
    }

    pub fn unary(&self, op: &str, pos: Pos) -> Result<Self> {
        match (op, self) {
            ("!", v) => Ok(Self::Bool(!v.truthy())),
            ("-", Self::Int(n)) => n
                .checked_neg()
                .map(Self::Int)
                .ok_or_else(|| pos.error("i32 overflow")),
            ("-", v) => Ok(Self::Number(-v.number(pos)?)),
            _ => Err(pos.error("unsupported unary operation")),
        }
    }

    pub fn binary(&self, op: &str, rhs: &Self, pos: Pos) -> Result<Self> {
        use Value::*;
        if matches!(op, "===" | "!==") {
            let equal = match (self, rhs) {
                (Int(i), Number(n)) | (Number(n), Int(i)) => f64::from(*i) == *n,
                _ => self == rhs,
            };
            return Ok(Bool(equal == (op == "===")));
        }
        if op == "+" && (matches!(self, Text(_)) || matches!(rhs, Text(_))) {
            return Ok(Text(format!("{self}{rhs}").into()));
        }
        if let (Int(x), Int(y)) = (self, rhs) {
            let checked = match op {
                "+" => Some(x.checked_add(*y)),
                "-" => Some(x.checked_sub(*y)),
                "*" => Some(x.checked_mul(*y)),
                "%" if *y == 0 => return Err(pos.error("remainder by zero")),
                "%" => Some(x.checked_rem(*y)),
                _ => None,
            };
            if let Some(r) = checked {
                return r.map(Int).ok_or_else(|| pos.error("i32 overflow"));
            }
        }
        let (x, y) = (self.number(pos)?, rhs.number(pos)?);
        Ok(match op {
            "+" => Number(x + y),
            "-" => Number(x - y),
            "*" => Number(x * y),
            "/" => Number(x / y),
            "%" => Number(x % y),
            "<" => Bool(x < y),
            "<=" => Bool(x <= y),
            ">" => Bool(x > y),
            ">=" => Bool(x >= y),
            _ => return Err(pos.error("unsupported binary operation")),
        })
    }
}
