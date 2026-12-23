use super::{Error, Result};
use V::*;
use std::{cell::RefCell, rc::Rc};

/// Nested containers one display may open, matching the native backend.
const DISPLAY_DEPTH: usize = 65536;

#[derive(Clone)]
pub enum V {
    // Private call slot, distinct from an explicitly supplied null.
    Omitted,
    Null,
    Bool(bool),
    Int(i32),
    Long(i64),
    Float(f64),
    Text(Rc<str>),
    Regex(Rc<super::pattern::Program>),
    Socket(super::net::Handle),
    Array(Rc<List>),
    Object(Rc<Instance>),
}

pub struct List {
    pub items: RefCell<Vec<V>>,
    constraint: std::cell::OnceCell<ArrayType>,
}

struct ArrayType {
    fixed: Option<usize>,
    element: String,
}

impl List {
    fn bind(&self, kind: &str) -> Result<()> {
        let (size, element) = kind[1..].split_once(']').ok_or("invalid array type")?;
        let fixed = if size.is_empty() {
            None
        } else {
            Some(size.parse::<usize>().map_err(|_| "invalid array length")?)
        };
        let len = self.items.borrow().len();
        if fixed.is_some_and(|n| n != len) {
            return Err(format!("expected array of length {size}, got {len}"));
        }
        if let Some(bound) = self.constraint.get() {
            if fixed != bound.fixed {
                return Err("incompatible array kind".into());
            }
            if element != bound.element {
                return Err("incompatible array element type".into());
            }
            return Ok(());
        }
        if element.is_empty() || element.matches('[').count() >= 64 {
            return Err("invalid array element type".into());
        }
        // Install before descending so aliases see the same constraint.
        // A failed check terminates the program.
        self.constraint
            .set(ArrayType {
                fixed,
                element: element.into(),
            })
            .ok();
        let len = self.items.borrow().len();
        for i in 0..len {
            let value = self.items.borrow()[i].clone().checked(element)?;
            self.items.borrow_mut()[i] = value;
        }
        Ok(())
    }

    pub fn check_item(&self, value: V) -> Result<V> {
        match self.constraint.get() {
            Some(bound) => value.checked(&bound.element),
            None => Ok(value),
        }
    }
}

pub struct Instance {
    // Concrete class, ancestors in nearest-first order, then @interface identities.
    // All entries participate in type guards. Only classes own implementations.
    pub lineage: String,
    pub parsed: bool,
    fields: RefCell<Vec<(String, V)>>,
}

impl Instance {
    pub fn class(&self) -> &str {
        self.lineage.split(':').next().unwrap()
    }

    pub fn field_count(&self) -> usize {
        self.fields.borrow().len()
    }

    fn callback(&self) -> bool {
        self.class().starts_with("#fn")
    }

    fn library_class(&self) -> Option<&str> {
        let (module, name) = self.class().split_once('.')?;
        module.starts_with('s').then_some(name)
    }

    fn handle_label(&self) -> Option<&'static str> {
        match self.library_class()? {
            "Buffer" => Some("<buffer>"),
            "Lease" => Some("<lease>"),
            "Slot" => Some("<task slot>"),
            "Ticket" => Some("<ticket>"),
            "Work" => Some("<work>"),
            _ => None,
        }
    }

    fn visible(&self, key: &str) -> bool {
        self.lineage.is_empty() || !key.starts_with('#')
    }

    pub fn spread_into(&self, dst: &Self) -> Result<()> {
        if !self.lineage.is_empty() || !dst.lineage.is_empty() || std::ptr::eq(self, dst) {
            return Err("object spread requires a dynamic object".into());
        }
        for (key, value) in self.fields.borrow().iter() {
            dst.put(key, value.clone());
        }
        Ok(())
    }

    pub fn rest(&self, excluded: &Self) -> Result<V> {
        if !self.lineage.is_empty() {
            return Err("object rest requires a dynamic object".into());
        }
        Ok(dynamic(
            self.fields
                .borrow()
                .iter()
                .filter(|(key, _)| !excluded.has(key))
                .cloned()
                .collect(),
        ))
    }

    pub fn has(&self, key: &str) -> bool {
        self.visible(key) && self.has_slot(key)
    }

    // Compiler-generated stores can update a private captured cell.
    pub fn has_slot(&self, key: &str) -> bool {
        self.fields.borrow().iter().any(|(k, _)| k == key)
    }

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
    Array(Rc::new(List {
        items: values.into(),
        constraint: Default::default(),
    }))
}
pub fn object(class: &str) -> V {
    Object(Rc::new(Instance {
        lineage: class.into(),
        parsed: false,
        fields: RefCell::default(),
    }))
}

// Class symbols are always module-qualified. Literals and JSON objects have no class.
pub fn dynamic(fields: Vec<(String, V)>) -> V {
    Object(Rc::new(Instance {
        lineage: String::new(),
        parsed: false,
        fields: RefCell::new(fields),
    }))
}

// Keep the production walk, visit budget and pair memoization. Only
// representation-specific value access belongs in this adapter.
impl super::compare::DeepValue for V {
    fn pair(&self, other: &Self) -> super::compare::Pair {
        use super::compare::Pair;
        let (left, right, len) = match (self, other) {
            (Array(a), Array(b)) => {
                let len = a.items.borrow().len();
                if len != b.items.borrow().len() {
                    return Pair::Leaf(false);
                }
                (Rc::as_ptr(a) as usize, Rc::as_ptr(b) as usize, len)
            }
            // Resource and task handles compare by identity, like the seed VM.
            (Object(a), Object(b))
                if !a.callback()
                    && !b.callback()
                    && a.handle_label().is_none()
                    && b.handle_label().is_none() =>
            {
                if a.class() != b.class() || a.field_count() != b.field_count() {
                    return Pair::Leaf(false);
                }
                (
                    Rc::as_ptr(a) as usize,
                    Rc::as_ptr(b) as usize,
                    a.field_count(),
                )
            }
            // Unlike an explicit f64 conversion, strict equality never rounds i64.
            (Long(_), Float(_)) | (Float(_), Long(_)) => return Pair::Leaf(false),
            _ => return Pair::Leaf(self.same(other)),
        };
        Pair::Branch { left, right, len }
    }

    fn child(&self, other: &Self, i: usize) -> Option<(V, V)> {
        match (self, other) {
            (Array(a), Array(b)) => {
                Some((a.items.borrow()[i].clone(), b.items.borrow()[i].clone()))
            }
            (Object(a), Object(b)) => {
                let left = a.fields.borrow();
                let right = b.fields.borrow();
                let (name, value) = &left[i];
                let rhs = if right[i].0 == *name {
                    &right[i].1
                } else {
                    &right.iter().find(|(key, _)| key == name)?.1
                };
                Some((value.clone(), rhs.clone()))
            }
            _ => unreachable!(),
        }
    }
}

#[path = "json.rs"]
mod json;

impl V {
    fn identity(&self) -> Option<usize> {
        match self {
            Array(a) => Some(Rc::as_ptr(a) as usize),
            Object(o) => Some(Rc::as_ptr(o) as usize),
            _ => None,
        }
    }

    // Only the new edge can close a cycle. Keep shared children on the
    // worklist once, without holding borrows across visits or mutations.
    pub fn check_edge(&self, destination: &V, operation: &str) -> Result<()> {
        let Some(target) = destination.identity() else {
            return Ok(());
        };
        if self.identity().is_none() {
            return Ok(());
        }
        let mut seen = std::collections::HashSet::new();
        let mut pending = Vec::new();
        let mut visit = |v: &V, pending: &mut Vec<V>| -> Result<()> {
            if let Some(id) = v.identity() {
                if id == target {
                    return Err(format!("{operation} would create a cycle"));
                }
                if seen.insert(id) {
                    pending.push(v.clone());
                }
            }
            Ok(())
        };
        visit(self, &mut pending)?;
        while let Some(value) = pending.pop() {
            match value {
                Array(a) => {
                    for child in a.items.borrow().iter() {
                        visit(child, &mut pending)?
                    }
                }
                Object(o) => {
                    for (_, child) in o.fields.borrow().iter() {
                        visit(child, &mut pending)?
                    }
                }
                _ => unreachable!(),
            }
        }
        Ok(())
    }

    pub fn checked(self, expected: &str) -> Result<Self> {
        let ok = match expected {
            "" => true,
            "string" => matches!(self, Text(_)),
            "bool" => matches!(self, Bool(_)),
            "i32" => match self {
                Float(n) if n == f64::from(n as i32) => return Ok(Int(n as i32)),
                Float(_) => return Err("expected an in-range i32 integer".into()),
                Int(_) => true,
                _ => false,
            },
            "i64" => {
                return match self {
                    Int(n) => Ok(Long(i64::from(n))),
                    Long(_) => Ok(self),
                    _ => Err("expected an in-range i64 integer".into()),
                };
            }
            "f64" => {
                return match self {
                    Int(n) => Ok(Float(f64::from(n))),
                    Float(_) => Ok(self),
                    Long(_) => Err("i64 and f64 require an explicit conversion".into()),
                    _ => Err("expected a number".into()),
                };
            }
            "#loanScalar" => match self {
                Int(_) | Long(_) | Float(_) | Bool(_) | Text(_) => true,
                _ => {
                    return Err(
                        "slot borrow requires a scalar value; use &array[index] for elements"
                            .into(),
                    );
                }
            },
            "#loanIndex" if !matches!(self, Int(_)) => return Err("loan index must be i32".into()),
            "#range" if !matches!(self, Int(_)) => return Err("range endpoints must be i32".into()),
            "#range" => true,
            "#loanIndex" => true,
            "arrayPattern" if !matches!(self, Array(_)) => {
                return Err("array destructuring requires an array".into());
            }
            "objectPattern" if !matches!(self, Object(_)) => {
                return Err("object destructuring requires an object or struct".into());
            }
            "arrayPattern" | "objectPattern" => true,
            "array" => matches!(self, Array(_)),
            kind if kind.starts_with('[') => {
                if let Array(a) = &self {
                    a.bind(kind)?;
                    true
                } else {
                    false
                }
            }
            "object" => matches!(self, Object(_)),
            class => matches!(&self, Object(o) if o.lineage.split(':').any(|name| name == class)),
        };
        if ok {
            Ok(self)
        } else {
            Err(format!("expected {expected}"))
        }
    }
    pub fn index(&self, invalid: &str) -> Result<i32> {
        match self {
            Int(i) => Ok(*i),
            Float(n) if n.is_finite() && n.fract() == 0.0 => {
                // The runner never has enough elements for i32::MAX.
                Ok(*n as i32)
            }
            _ => Err(invalid.into()),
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
        let mut out = String::new();
        // Like the seed VM, keep ancestors on the heap rather than the Rust
        // stack. The native backend shares the nesting limit.
        let mut frames: Vec<(std::vec::IntoIter<(Option<String>, V)>, &str, bool)> = Vec::new();
        let mut next = Some(self.clone());
        loop {
            if let Some(value) = next.take()
                && let Some((items, close)) = value.open(&mut out)?
            {
                if frames.len() >= DISPLAY_DEPTH {
                    return Err("display depth limit".into());
                }
                frames.push((items.into_iter(), close, true));
            }
            let Some((items, close, first)) = frames.last_mut() else {
                return Ok(out);
            };
            match items.next() {
                Some((key, item)) => {
                    if !*first {
                        out.push_str(", ");
                    }
                    *first = false;
                    if let Some(key) = key {
                        out.push_str(&key);
                        out.push_str(": ");
                    }
                    next = Some(item);
                }
                None => {
                    out.push_str(close);
                    frames.pop();
                }
            }
        }
    }
    /// Write a leaf, or open a container and return its labelled children.
    #[allow(clippy::type_complexity)]
    fn open(&self, out: &mut String) -> Result<Option<(Vec<(Option<String>, V)>, &'static str)>> {
        if let Object(o) = self
            && let Some(label) = o.handle_label()
        {
            out.push_str(label);
            return Ok(None);
        }
        let leaf = match self {
            Omitted => return Err("missing argument".into()),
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
            Float(x) if *x == 0.0 => "0".into(),
            Float(x) => x.to_string(),
            Text(s) => s.to_string(),
            Regex(_) => "<regex>".into(),
            Socket(_) => "<socket>".into(),
            Array(a) => {
                out.push('[');
                let items = a.items.borrow().iter().map(|v| (None, v.clone())).collect();
                return Ok(Some((items, "]")));
            }
            Object(o) if o.callback() => {
                format!("fn {} {{}}", o.class().rsplit('.').next().unwrap())
            }
            Object(o) => {
                out.push_str(o.class().rsplit('.').next().unwrap());
                if !o.lineage.is_empty() {
                    out.push(' ');
                }
                out.push('{');
                let fields = o
                    .fields
                    .borrow()
                    .iter()
                    .filter(|(key, _)| o.visible(key))
                    .map(|(k, v)| (Some(k.clone()), v.clone()))
                    .collect();
                return Ok(Some((fields, "}")));
            }
        };
        out.push_str(&leaf);
        Ok(None)
    }
    fn same(&self, rhs: &Self) -> bool {
        match (self, rhs) {
            (Null, Null) => true,
            (Bool(a), Bool(b)) => a == b,
            (Text(a), Text(b)) => a == b,
            (Regex(a), Regex(b)) => Rc::ptr_eq(a, b),
            (Socket(a), Socket(b)) => Rc::ptr_eq(a, b),
            (Array(a), Array(b)) => Rc::ptr_eq(a, b),
            (Object(a), Object(b)) => Rc::ptr_eq(a, b),
            (Long(a), Long(b)) => a == b,
            (Long(a), Int(b)) | (Int(b), Long(a)) => *a == i64::from(*b),
            (a, b) => matches!((a.real(),b.real()),(Ok(x),Ok(y)) if x==y),
        }
    }
    pub fn get(&self, key: &str) -> Result<V> {
        match self {
            Object(o) if key == "length" && o.library_class() == Some("Lease") => {
                Err("property 'length' not found".into())
            }
            Object(o) => o
                .fields
                .borrow()
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
                .or_else(|| o.lineage.is_empty().then_some(Null))
                .ok_or_else(|| format!("property '{key}' not found")),
            Array(a) if key == "length" => Ok(Int(a.items.borrow().len() as i32)),
            Text(s) if key == "length" => Ok(Int(s.chars().count() as i32)),
            _ => Err(format!("property '{key}' not found")),
        }
    }
    pub fn at(&self, index: i32) -> Result<V> {
        let i = index as usize;
        match self {
            Array(a) => a.items.borrow().get(i).cloned(),
            Text(s) => s.chars().nth(i).map(|ch| text(ch.to_string())),
            _ => None,
        }
        .ok_or_else(|| "index out of bounds".into())
    }
    pub fn items(&self) -> Result<V> {
        match self {
            Text(s) => Ok(array(s.chars().map(|ch| text(ch.to_string())).collect())),
            Array(_) => Ok(self.clone()),
            _ => Err("for in expects an array, string or i32 range".into()),
        }
    }
    pub fn method(&self, name: &str, args: &[V]) -> Result<V> {
        Ok(match (self, name, args) {
            (Array(a), "push" | "pop", _)
                if a.constraint.get().is_none_or(|t| t.fixed.is_some()) =>
            {
                return Err(format!("method '{name}' requires a dynamic array (T[])"));
            }
            (Array(a), "push", [item]) => {
                item.check_edge(self, "array push")?;
                let item = a.check_item(item.clone())?;
                let mut a = a.items.borrow_mut();
                a.push(item);
                Int(a.len() as i32)
            }
            (Array(a), "pop", []) => a
                .items
                .borrow_mut()
                .pop()
                .ok_or("cannot pop an empty array")?,
            (Text(s), "indexOf", [Text(part)]) => Int(s
                .find(&**part)
                .map_or(-1, |i| s[..i].chars().count() as i32)),
            (Text(s), "slice", [start, end]) => {
                let start = start.index("slice bounds must be integers")?;
                let end = end.index("slice bounds must be integers")?;
                if start < 0 || end < start || end as usize > s.chars().count() {
                    return Err("slice bounds out of range".into());
                }
                text(
                    s.chars()
                        .skip(start as usize)
                        .take((end - start) as usize)
                        .collect::<String>(),
                )
            }
            // Like the seed VM, calling a non-function value is not a missing method.
            (_, "call", _) => return Err("value is not callable".into()),
            _ => return Err(format!("invalid method {name}")),
        })
    }
    pub fn unary(&self, op: &str) -> Result<V> {
        match (op, self) {
            ("!", Bool(b)) => Ok(Bool(!b)),
            ("~", Int(n)) => Ok(Int(!n)),
            ("~", Long(n)) => Ok(Long(!n)),
            ("-", Int(n)) => n.checked_neg().map(Int).ok_or("i32 overflow".into()),
            ("-", Long(n)) => n.checked_neg().map(Long).ok_or("i64 overflow".into()),
            ("-", Float(n)) => Ok(Float(-n)),
            // The seed VM's operand diagnostics.
            ("!", _) => Err("expected bool".into()),
            ("-", _) => Err("expected a number".into()),
            ("~", _) => Err("bitwise operators require integer operands".into()),
            _ => Err(format!("invalid unary {op}")),
        }
    }
    pub fn binary(&self, op: &str, b: &V) -> Result<V> {
        let wide = matches!(self, Long(_)) || matches!(b, Long(_));
        if wide && (op == "/" || matches!(self, Float(_)) || matches!(b, Float(_))) {
            return Err("i64 and f64 require an explicit conversion".into());
        }
        if op == "==" || op == "!=" {
            return Ok(Bool(self.same(b) == (op == "==")));
        }
        let integer = |v: &V| matches!(v, Int(_) | Long(_));
        if matches!(op, "&" | "|" | "^" | "<<" | ">>" | ">>>") && !(integer(self) && integer(b)) {
            return Err("bitwise operators require integer operands".into());
        }
        if op == "+" && matches!(self, Text(_)) != matches!(b, Text(_)) {
            return Err("string concatenation requires two strings; use String(value)".into());
        }
        if let (Text(x), Text(y)) = (self, b) {
            return Ok(match op {
                "+" => text(format!("{x}{y}")),
                _ => return Err("expected a number".into()),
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
                _ => Err("expected a number".into()),
            }
        };
        let (x, y) = (integral(self)?, integral(b)?);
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
            "%" if wide && y == -1 => Some(0),
            "%" => x.checked_rem(y),
            "&" => Some(x & y),
            "|" => Some(x | y),
            "^" => Some(x ^ y),
            "<<" | ">>" | ">>>" if wide && !(0..64).contains(&y) => {
                return Err("shift count must be in 0..63".into());
            }
            "<<" if wide => Some(x << y),
            ">>" if wide => Some(x >> y),
            ">>>" if wide => Some(((x as u64) >> y) as i64),
            "<<" | ">>" | ">>>" if !(0..32).contains(&y) => {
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
