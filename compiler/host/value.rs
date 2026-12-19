use super::{Error, Result};
use V::*;
use std::{cell::RefCell, rc::Rc};

#[derive(Clone)]
pub enum V {
    Null,
    Bool(bool),
    Int(i32),
    Long(i64),
    Float(f64),
    Text(Rc<str>),
    Array(Rc<RefCell<Vec<V>>>),
    Object(Rc<Instance>),
}

pub struct Instance {
    pub class: String,
    fields: RefCell<Vec<(String, V)>>,
}

impl Instance {
    pub fn put(&self, key: &str, value: V) {
        let mut fields = self.fields.borrow_mut();
        if let Some((_, slot)) = fields.iter_mut().find(|(k, _)| k == key) {
            *slot = value;
        } else {
            fields.push((key.to_owned(), value));
        }
    }
}

pub fn text(s: impl Into<Rc<str>>) -> V {
    Text(s.into())
}
pub fn array(values: Vec<V>) -> V {
    Array(Rc::new(RefCell::new(values)))
}
pub fn object(class: &str) -> V {
    Object(Rc::new(Instance {
        class: class.into(),
        fields: RefCell::default(),
    }))
}

impl V {
    pub fn checked(self, expected: &str) -> Result<Self> {
        let ok = match expected {
            "" => true,
            "string" => matches!(self, Text(_)),
            "bool" => matches!(self, Bool(_)),
            "i32" => matches!(self, Int(_)),
            "i64" => matches!(self, Long(_)),
            "f64" => matches!(self, Float(_)),
            "array" => matches!(self, Array(_)),
            class => matches!(&self, Object(o) if o.class==class),
        };
        if ok {
            Ok(self)
        } else {
            Err(format!("expected {expected}"))
        }
    }
    pub fn integer(&self) -> Result<i32> {
        match self {
            Int(i) => Ok(*i),
            _ => Err("expected i32".into()),
        }
    }
    pub fn real(&self) -> Result<f64> {
        match self {
            Float(x) => Ok(*x),
            Int(i) => Ok(*i as f64),
            Long(i) => Ok(*i as f64),
            _ => Err("expected a number".into()),
        }
    }
    pub fn truth(&self) -> Result<bool> {
        match self {
            Bool(b) => Ok(*b),
            _ => Err("expected bool".into()),
        }
    }
    pub fn show(&self) -> Result<String> {
        self.display(0)
    }
    fn display(&self, depth: usize) -> Result<String> {
        if depth > 64 {
            return Err("display depth limit".into());
        }
        Ok(match self {
            Null => "null".into(),
            Bool(b) => b.to_string(),
            Int(n) => n.to_string(),
            Long(n) => n.to_string(),
            Float(x) if x.is_infinite() => {
                if x.is_sign_negative() {
                    "-Infinity".into()
                } else {
                    "Infinity".into()
                }
            }
            Float(x) => x.to_string(),
            Text(s) => s.to_string(),
            Array(a) => format!(
                "[{}]",
                a.borrow()
                    .iter()
                    .map(|v| v.display(depth + 1))
                    .collect::<Result<Vec<_>>>()?
                    .join(", ")
            ),
            Object(o) => format!(
                "{} {{{}}}",
                o.class.rsplit('.').next().unwrap(),
                o.fields
                    .borrow()
                    .iter()
                    .map(|(k, v)| Ok(format!("{k}: {}", v.display(depth + 1)?)))
                    .collect::<Result<Vec<_>>>()?
                    .join(", ")
            ),
        })
    }
    fn same(&self, rhs: &Self) -> bool {
        match (self, rhs) {
            (Null, Null) => true,
            (Bool(a), Bool(b)) => a == b,
            (Text(a), Text(b)) => a == b,
            (Array(a), Array(b)) => Rc::ptr_eq(a, b),
            (Object(a), Object(b)) => Rc::ptr_eq(a, b),
            (Long(a), Long(b)) => a == b,
            (a, b) => matches!((a.real(),b.real()),(Ok(x),Ok(y)) if x==y),
        }
    }
    pub fn get(&self, key: &str) -> Result<V> {
        match self {
            Object(o) => o
                .fields
                .borrow()
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
                .ok_or_else(|| format!("missing field '{key}'")),
            Array(a) if key == "length" => Ok(Int(a.borrow().len() as i32)),
            Text(s) if key == "length" => Ok(Int(s.chars().count() as i32)),
            _ => Err(format!("invalid field '{key}'")),
        }
    }
    pub fn at(&self, index: i32) -> Result<V> {
        let i = index as usize;
        match self {
            Array(a) => a.borrow().get(i).cloned(),
            Text(s) => s.chars().nth(i).map(|ch| text(ch.to_string())),
            _ => None,
        }
        .ok_or_else(|| format!("invalid index {index}"))
    }
    pub fn items(&self) -> Result<V> {
        match self {
            Text(s) => Ok(array(s.chars().map(|ch| text(ch.to_string())).collect())),
            Array(a) => Ok(array(a.borrow().clone())),
            _ => Err("expected array or string".into()),
        }
    }
    pub fn method(&self, name: &str, args: &[V]) -> Result<V> {
        Ok(match (self, name, args) {
            (Array(a), "push", [item]) => {
                let mut a = a.borrow_mut();
                a.push(item.clone());
                Int(a.len() as i32)
            }
            (Array(a), "pop", []) => a.borrow_mut().pop().ok_or("pop from empty array")?,
            (Text(s), "indexOf", [Text(part)]) => Int(s
                .find(&**part)
                .map_or(-1, |i| s[..i].chars().count() as i32)),
            (Text(s), "slice", [Int(start), Int(end)])
                if *start >= 0 && start <= end && (*end as usize) <= s.chars().count() =>
            {
                text(
                    s.chars()
                        .skip(*start as usize)
                        .take((end - start) as usize)
                        .collect::<String>(),
                )
            }
            _ => return Err(format!("invalid method {name}")),
        })
    }
    pub fn unary(&self, op: &str) -> Result<V> {
        match (op, self) {
            ("!", Bool(b)) => Ok(Bool(!b)),
            ("~", Int(n)) => Ok(Int(!n)),
            ("-", Int(n)) => n.checked_neg().map(Int).ok_or("i32 overflow".into()),
            ("-", Long(n)) => n.checked_neg().map(Long).ok_or("i64 overflow".into()),
            ("-", Float(n)) => Ok(Float(-n)),
            _ => Err(format!("invalid unary {op}")),
        }
    }
    pub fn binary(&self, op: &str, b: &V) -> Result<V> {
        if op == "==" || op == "!=" {
            return Ok(Bool(self.same(b) == (op == "==")));
        }
        if let (Text(x), Text(y)) = (self, b) {
            return Ok(match op {
                "+" => text(format!("{x}{y}")),
                "<" | ">" | "<=" | ">=" => return Err("expected a number".into()),
                _ => return Err(format!("invalid string operator {op}")),
            });
        }
        if op == "/" || matches!(self, Float(_)) || matches!(b, Float(_)) {
            let (x, y) = (self.real()?, b.real()?);
            return Ok(match op {
                "+" => Float(x + y),
                "-" => Float(x - y),
                "*" => Float(x * y),
                "/" => Float(x / y),
                "%" => Float(x % y),
                "<" => Bool(x < y),
                ">" => Bool(x > y),
                "<=" => Bool(x <= y),
                ">=" => Bool(x >= y),
                _ => return Err(format!("invalid floating operator {op}")),
            });
        }
        let integral = |v: &V| -> Result<i64> {
            match v {
                Int(n) => Ok(*n as i64),
                Long(n) => Ok(*n),
                _ => Err("expected integer".into()),
            }
        };
        let (x, y) = (integral(self)?, integral(b)?);
        let wide = matches!(self, Long(_)) || matches!(b, Long(_));
        let n = match op {
            "<" => return Ok(Bool(x < y)),
            ">" => return Ok(Bool(x > y)),
            "<=" => return Ok(Bool(x <= y)),
            ">=" => return Ok(Bool(x >= y)),
            "+" => x.checked_add(y),
            "-" => x.checked_sub(y),
            "*" => x.checked_mul(y),
            "%" if y == 0 => return Err("remainder by zero".into()),
            "%" if !wide && x == i64::from(i32::MIN) && y == -1 => {
                return Err("i32 overflow".into());
            }
            "%" => x.checked_rem(y),
            "&" => Some(x & y),
            "|" => Some(x | y),
            "^" => Some(x ^ y),
            "<<" | ">>" | ">>>" if !wide && !(0..32).contains(&y) => {
                return Err("shift count must be in 0..31".into());
            }
            "<<" if !wide => return Ok(Int((x as i32).wrapping_shl(y as u32))),
            ">>" if !wide => return Ok(Int((x as i32).wrapping_shr(y as u32))),
            ">>>" if !wide => return Ok(Int((x as u32).wrapping_shr(y as u32) as i32)),
            _ => return Err(format!("invalid integer operator {op}")),
        }
        .ok_or("i64 overflow")?;
        if wide {
            Ok(Long(n))
        } else {
            i32::try_from(n)
                .map(Int)
                .map_err(|_| Error::from("i32 overflow"))
        }
    }
}
