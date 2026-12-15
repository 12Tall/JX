use crate::lexer::{Pos, Result};
use crate::syntax::Mode;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fmt,
    rc::Rc,
};

#[derive(Clone, Debug, PartialEq)]
pub enum Type {
    Dynamic,
    I32,
    Number,
    Bool,
    String,
    Array(Box<Type>, usize),
}

#[derive(Clone, Debug)]
pub enum Value {
    Undefined,
    Int(i32),
    Number(f64),
    Bool(bool),
    Text(Rc<str>),
    Array(ArrayRef),
}

type ArrayRef = Rc<RefCell<ArrayData>>;

#[derive(Debug)]
pub struct ArrayData {
    elements: Vec<Value>,
    // Once set, the constraint belongs to this object, not to a binding.
    element_type: Option<Type>,
}

impl Drop for ArrayData {
    fn drop(&mut self) {
        fn enqueue(elements: Vec<Value>, pending: &mut Vec<ArrayRef>) {
            pending.extend(elements.into_iter().filter_map(|value| match value {
                Value::Array(child) => Some(child),
                _ => None,
            }));
        }

        let mut pending = Vec::new();
        enqueue(std::mem::take(&mut self.elements), &mut pending);
        while let Some(child) = pending.pop() {
            // Release this edge, but don't drain a node that still has owners.
            if let Some(child) = Rc::into_inner(child) {
                let mut data = child.into_inner();
                // Leave the child empty before its own Drop runs.
                enqueue(std::mem::take(&mut data.elements), &mut pending);
            }
        }
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Undefined, Self::Undefined) => true,
            (Self::Int(a), Self::Int(b)) => a == b,
            (Self::Number(a), Self::Number(b)) => a == b,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::Array(a), Self::Array(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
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
            Self::Array(arr) => fmt_array(arr, f),
        }
    }
}

fn fmt_array(root: &ArrayRef, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str("[")?;
    // Each frame remembers the next element to visit after a nested array closes.
    let mut frames = vec![(Rc::clone(root), 0)];
    while let Some((array, index)) = frames.last_mut() {
        let data = array.borrow();
        let Some(item) = data.elements.get(*index) else {
            drop(data);
            frames.pop();
            f.write_str("]")?;
            continue;
        };
        if *index != 0 {
            f.write_str(", ")?;
        }
        *index += 1;
        if let Value::Array(child) = item {
            let child = Rc::clone(child);
            drop(data);
            f.write_str("[")?;
            frames.push((child, 0));
        } else {
            fmt::Display::fmt(item, f)?;
        }
    }
    Ok(())
}

/// Stage casts for one type boundary. Drop the plan on error; no shared array
/// changes until every conversion at the boundary has been checked.
#[derive(Default)]
struct CastPlan {
    arrays: HashMap<*const RefCell<ArrayData>, (ArrayRef, ArrayData)>,
}

impl CastPlan {
    fn convert(&mut self, value: Value, ty: &Type, pos: Pos) -> Result<Value> {
        match (ty, value) {
            (Type::Dynamic, v)
            | (Type::I32, v @ Value::Int(_))
            | (Type::Bool, v @ Value::Bool(_))
            | (Type::String, v @ Value::Text(_)) => Ok(v),
            (Type::Number, v) => Ok(Value::Number(v.number(pos)?)),
            (Type::I32, Value::Number(n)) if n == f64::from(n as i32) => Ok(Value::Int(n as i32)),
            (Type::Array(elem_ty, len), Value::Array(arr)) => {
                self.plan_array(&arr, elem_ty, *len, pos)?;
                Ok(Value::Array(arr))
            }
            (Type::Array(..), _) => Err(pos.error("expected array")),
            (Type::I32, _) => Err(pos.error("expected an in-range i32 integer")),
            (Type::Bool, _) => Err(pos.error("expected bool")),
            (Type::String, _) => Err(pos.error("expected string")),
        }
    }

    fn plan_array(&mut self, arr: &ArrayRef, elem_ty: &Type, len: usize, pos: Pos) -> Result<()> {
        let data = arr.borrow();
        if data.elements.len() != len {
            return Err(pos.error(format!(
                "expected array of length {len}, got {}",
                data.elements.len()
            )));
        }
        let id = Rc::as_ptr(arr);
        let constraint = data.element_type.as_ref().or_else(|| {
            self.arrays
                .get(&id)
                .and_then(|(_, staged)| staged.element_type.as_ref())
        });
        if let Some(existing) = constraint {
            return if existing == elem_ty {
                // Existing writes (or the staged conversion) already validated these elements.
                Ok(())
            } else {
                Err(pos.error(format!(
                    "incompatible array element type: already {existing:?}, requested {elem_ty:?}"
                )))
            };
        }
        // Array graphs are acyclic, so no descendant can revisit this node
        // before it is staged. Later visits through aliases use the same plan.
        let elements = data
            .elements
            .iter()
            .map(|item| self.convert(item.clone(), elem_ty, pos))
            .collect::<Result<Vec<_>>>()?;
        self.arrays.insert(
            id,
            (
                Rc::clone(arr),
                ArrayData {
                    elements,
                    element_type: Some(elem_ty.clone()),
                },
            ),
        );
        Ok(())
    }

    fn commit(self) {
        for (arr, data) in self.arrays.into_values() {
            *arr.borrow_mut() = data;
        }
    }
}

fn checked_index(idx: &Value, len: usize, pos: Pos) -> Result<usize> {
    let i = match idx {
        Value::Int(i) => usize::try_from(*i).ok(),
        Value::Number(n) if n.is_finite() && n.fract() == 0.0 => {
            // Check the exclusive usize limit before converting; compare the
            // converted index to len exactly. -0.0 maps to zero.
            if *n >= 0.0 && *n < (usize::MAX as f64 + 1.0) {
                Some(*n as usize)
            } else {
                None
            }
        }
        _ => return Err(pos.error("array index must be an integer")),
    };
    i.filter(|i| *i < len)
        .ok_or_else(|| pos.error("index out of bounds"))
}

impl Value {
    pub fn array(elements: Vec<Self>) -> Self {
        Self::Array(Rc::new(RefCell::new(ArrayData {
            elements,
            element_type: None,
        })))
    }

    pub fn cast(self, ty: &Type, pos: Pos) -> Result<Self> {
        let mut plan = CastPlan::default();
        let value = plan.convert(self, ty, pos)?;
        plan.commit();
        Ok(value)
    }

    /// Convert all arguments as one boundary, including constraints on shared arrays.
    pub fn cast_many<'a>(
        values: &mut [Self],
        types: impl ExactSizeIterator<Item = &'a Type>,
        pos: Pos,
    ) -> Result<()> {
        assert_eq!(values.len(), types.len());
        let mut plan = CastPlan::default();
        let converted = values
            .iter()
            .cloned()
            .zip(types)
            .map(|(value, ty)| plan.convert(value, ty, pos))
            .collect::<Result<Vec<_>>>()?;
        plan.commit();
        for (slot, value) in values.iter_mut().zip(converted) {
            *slot = value;
        }
        Ok(())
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
            Self::Array(_) => true,
        }
    }

    pub fn index(&self, idx: &Self, pos: Pos) -> Result<Self> {
        let Self::Array(arr) = self else {
            return Err(pos.error("cannot index non-array"));
        };
        let data = arr.borrow();
        let i = checked_index(idx, data.elements.len(), pos)?;
        Ok(data.elements[i].clone())
    }

    pub fn set_index(&self, idx: &Self, val: Self, pos: Pos) -> Result<()> {
        let Self::Array(arr) = self else {
            return Err(pos.error("cannot index non-array"));
        };
        let i = checked_index(idx, arr.borrow().elements.len(), pos)?;
        if val.reaches_array(arr) {
            return Err(pos.error("array assignment would create a cycle"));
        }
        // Cycle checking above ensures the cast cannot touch the destination.
        let val = match &arr.borrow().element_type {
            Some(ty) => val.cast(ty, pos)?,
            None => val,
        };
        arr.borrow_mut().elements[i] = val;
        Ok(())
    }

    fn reaches_array(&self, target: &ArrayRef) -> bool {
        let Self::Array(root) = self else {
            return false;
        };
        let mut visited = HashSet::from([Rc::as_ptr(root)]);
        let mut pending = vec![Rc::clone(root)];
        while let Some(array) = pending.pop() {
            if Rc::ptr_eq(&array, target) {
                return true;
            }
            for item in &array.borrow().elements {
                if let Self::Array(child) = item
                    && visited.insert(Rc::as_ptr(child))
                {
                    pending.push(Rc::clone(child));
                }
            }
        }
        false
    }

    pub fn property(&self, prop: &str, mode: Mode, pos: Pos) -> Result<Self> {
        let len = match (self, prop) {
            (Self::Array(arr), "length") => arr.borrow().elements.len(),
            (Self::Text(s), "length") => s.chars().count(),
            _ => return Err(pos.error(format!("property '{prop}' not found"))),
        };
        Ok(match mode {
            Mode::Js => Self::Number(len as f64),
            Mode::Jx => Self::Int(len as i32),
        })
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

#[cfg(test)]
mod tests {
    use super::*;

    const POS: Pos = Pos { line: 1, col: 1 };
    const ZERO: Value = Value::Int(0);

    #[test]
    fn deep_array_formats_and_drops_iteratively() {
        const DEPTH: usize = 100_000;
        let leaf = Rc::<str>::from("7");
        let weak_leaf = Rc::downgrade(&leaf);
        let mut value = Value::Text(leaf);
        for _ in 0..DEPTH {
            value = Value::array(vec![value]);
        }

        let output = value.to_string();
        let bytes = output.as_bytes();
        assert_eq!(bytes.len(), 2 * DEPTH + 1);
        assert!(bytes[..DEPTH].iter().all(|&byte| byte == b'['));
        assert_eq!(bytes[DEPTH], b'7');
        assert!(bytes[DEPTH + 1..].iter().all(|&byte| byte == b']'));

        drop(value);
        assert!(weak_leaf.upgrade().is_none());
    }

    #[test]
    fn array_format_and_drop_preserve_shared_children() {
        let leaf = Value::array(vec![Value::Int(2), Value::Int(3)]);
        let Value::Array(array_ref) = &leaf else {
            unreachable!();
        };
        let weak_leaf = Rc::downgrade(array_ref);
        let normal = Value::array(vec![Value::Int(1), leaf.clone(), Value::Int(4)]);
        assert_eq!(normal.to_string(), "[1, [2, 3], 4]");
        drop(normal);
        assert_eq!(leaf.to_string(), "[2, 3]");

        let shared = Value::array(vec![leaf.clone(), leaf]);
        assert_eq!(shared.to_string(), "[[2, 3], [2, 3]]");
        drop(shared);
        assert!(weak_leaf.upgrade().is_none());
    }

    #[test]
    fn set_index_rejects_direct_cycle_without_mutation() {
        let target = Value::array(vec![Value::Int(7)]);
        let err = target.set_index(&ZERO, target.clone(), POS).unwrap_err();
        assert_eq!(err.message, "array assignment would create a cycle");
        assert_eq!(target.index(&ZERO, POS).unwrap(), Value::Int(7));
    }

    #[test]
    fn set_index_rejects_indirect_cycle_without_mutation() {
        let target = Value::array(vec![Value::Int(7)]);
        let inner = Value::array(vec![target.clone()]);
        let outer = Value::array(vec![inner]);
        let err = target.set_index(&ZERO, outer, POS).unwrap_err();
        assert_eq!(err.message, "array assignment would create a cycle");
        assert_eq!(target.index(&ZERO, POS).unwrap(), Value::Int(7));
    }

    #[test]
    fn set_index_accepts_shared_acyclic_arrays() {
        let leaf = Value::array(vec![Value::Int(7)]);
        let target = Value::array(vec![Value::Undefined, leaf.clone()]);
        let shared = Value::array(vec![leaf.clone(), leaf.clone()]);
        target.set_index(&ZERO, shared.clone(), POS).unwrap();
        assert_eq!(target.index(&ZERO, POS).unwrap(), shared);
        leaf.set_index(&ZERO, Value::Int(8), POS).unwrap();
        for index in [ZERO, Value::Int(1)] {
            let alias = shared.index(&index, POS).unwrap();
            assert_eq!(alias.index(&ZERO, POS).unwrap(), Value::Int(8));
        }
    }
}
