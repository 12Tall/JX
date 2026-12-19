//! Native JSON for dynamic JX values. Both directions bound nesting, total
//! value visits and bytes, including repeated visits to shared subtrees.
use super::{
    ArrayConstraintUndo, FieldNames, ObjectData, ObjectLayout, StructDef, StructId, Type, Value,
};
use crate::lexer::{Error, Pos, Result};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

pub(crate) const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_DEPTH: usize = 64;
const MAX_VALUES: usize = 262_144;
type Layouts = HashMap<StructId, Rc<StructDef>>;

pub(crate) fn call(
    name: &str,
    args: &[Value],
    target: Option<&Type>,
    pos: Pos,
    undo: &mut ArrayConstraintUndo,
    layouts: impl FnOnce() -> Layouts,
) -> Result<Value> {
    match (name, args) {
        ("parse", [Value::Text(input)]) => {
            let mut value = parse(input, pos, undo)?;
            if let Some(ty) = target {
                let mut leaf = ty;
                while let Type::Array(inner, _) | Type::DynArray(inner) = leaf {
                    leaf = inner;
                }
                if matches!(leaf, Type::Struct(_)) {
                    bind(&mut value, ty, &layouts(), pos, undo)?;
                }
            }
            Ok(value)
        }
        ("parse", _) => Err(pos.error("JSON.parse expects one string")),
        ("has", [Value::Object(obj), Value::Text(key)]) => {
            let data = obj.borrow();
            if let ObjectLayout::Struct(def) = &data.layout
                && (super::closure_interface(&def.name).is_some() || super::private_field(key))
            {
                return Ok(Value::Bool(false));
            }
            Ok(Value::Bool(data.fields().slot(key).is_some()))
        }
        ("has", _) => Err(pos.error("JSON.has expects an object and a string key")),
        ("stringify", [value]) => stringify(value, pos),
        ("stringify", _) => Err(pos.error("JSON.stringify expects one value")),
        _ => Err(pos.error(format!("unknown JSON method '{name}'"))),
    }
}

// Only fresh, unaliased JSON trees may acquire a nominal layout. Do not
// extend ordinary casts to convert arbitrary dynamic objects into structs.
fn bind(
    value: &mut Value,
    ty: &Type,
    layouts: &Layouts,
    pos: Pos,
    undo: &mut ArrayConstraintUndo,
) -> Result<()> {
    match (ty, &*value) {
        (Type::Struct(id), Value::Object(obj)) => {
            let def = layouts
                .get(id)
                .filter(|d| !d.is_class && !d.is_interface)
                .ok_or_else(|| pos.error("JSON.parse requires a plain struct target"))?;
            let data = obj.borrow();
            let mut fields = Vec::with_capacity(data.values.len());
            for (slot, name) in def.field_names().iter().enumerate() {
                let i = data.fields().slot(name).ok_or_else(|| {
                    pos.error(format!("JSON.parse missing field '{}.{name}'", def.name))
                })?;
                let mut field = data.values[i].clone();
                bind(&mut field, &def.field_types()[slot], layouts, pos, undo)?;
                fields.push((slot, pos, field));
            }
            if fields.len() != data.values.len() {
                return Err(pos.error(format!("JSON.parse unexpected field for '{}'", def.name)));
            }
            drop(data);
            *value = Value::structure(Rc::clone(def), fields.into_iter(), undo)?;
        }
        (Type::DynArray(inner) | Type::Array(inner, _), Value::Array(arr)) => {
            for child in &mut arr.borrow_mut().elements {
                bind(child, inner, layouts, pos, undo)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn parse(input: &str, pos: Pos, undo: &ArrayConstraintUndo) -> Result<Value> {
    if input.len() > MAX_BYTES {
        return Err(pos.error("JSON input exceeds 16 MiB"));
    }
    let mut p = Parser {
        input,
        at: 0,
        pos,
        undo,
        remaining: MAX_VALUES,
    };
    let value = p.value(0)?;
    p.space();
    if p.at != input.len() {
        return Err(p.error("trailing input"));
    }
    Ok(value)
}

struct Parser<'a> {
    input: &'a str,
    at: usize,
    pos: Pos,
    undo: &'a ArrayConstraintUndo,
    remaining: usize,
}

impl Parser<'_> {
    fn error(&self, message: &str) -> Error {
        self.pos
            .error(format!("JSON.parse at byte {}: {message}", self.at))
    }

    fn peek(&self) -> Option<u8> {
        self.input.as_bytes().get(self.at).copied()
    }

    fn take(&mut self, byte: u8) -> bool {
        if self.peek() != Some(byte) {
            return false;
        }
        self.at += 1;
        true
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value> {
        self.space();
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or_else(|| self.error("value limit exceeded"))?;
        match self.peek() {
            Some(b'{' | b'[') if depth >= MAX_DEPTH => Err(self.error("nesting limit exceeded")),
            Some(b'{') => self.object(depth + 1),
            Some(b'[') => self.array(depth + 1),
            Some(b'"') => Ok(Value::Text(self.string()?.into())),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(b't') => self.keyword("true", Value::Bool(true)),
            Some(b'f') => self.keyword("false", Value::Bool(false)),
            Some(b'n') => self.keyword("null", Value::Null),
            _ => Err(self.error("expected a JSON value")),
        }
    }

    fn keyword(&mut self, word: &str, value: Value) -> Result<Value> {
        if !self.input[self.at..].starts_with(word) {
            return Err(self.error("invalid literal"));
        }
        self.at += word.len();
        Ok(value)
    }

    fn array(&mut self, depth: usize) -> Result<Value> {
        self.at += 1;
        self.space();
        let mut items = Vec::new();
        if !self.take(b']') {
            loop {
                items.push(self.value(depth)?);
                self.space();
                if self.take(b']') {
                    break;
                }
                if !self.take(b',') {
                    return Err(self.error("expected ',' or ']'"));
                }
            }
        }
        Ok(self.undo.array(items))
    }

    fn object(&mut self, depth: usize) -> Result<Value> {
        self.at += 1;
        self.space();
        let mut fields = FieldNames::new(Vec::new());
        let mut values = Vec::new();
        if !self.take(b'}') {
            loop {
                self.space();
                if self.peek() != Some(b'"') {
                    return Err(self.error("expected a quoted object key"));
                }
                let key = self.string()?;
                if fields.slot(&key).is_some() {
                    return Err(self.error("duplicate object key"));
                }
                fields.append(&key);
                self.space();
                if !self.take(b':') {
                    return Err(self.error("expected ':'"));
                }
                values.push(self.value(depth)?);
                self.space();
                if self.take(b'}') {
                    break;
                }
                if !self.take(b',') {
                    return Err(self.error("expected ',' or '}'"));
                }
            }
        }
        Ok(Value::Object(Rc::new(RefCell::new(ObjectData {
            layout: ObjectLayout::Json(fields),
            values,
        }))))
    }

    fn digits(&mut self) -> Result<()> {
        let start = self.at;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.at += 1;
        }
        if self.at == start {
            return Err(self.error("expected digit"));
        }
        Ok(())
    }

    fn number(&mut self) -> Result<Value> {
        let start = self.at;
        self.take(b'-');
        if self.take(b'0') {
            if matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.error("leading zero"));
            }
        } else {
            self.digits()?;
        }
        let fraction = self.take(b'.');
        if fraction {
            self.digits()?
        }
        let mantissa_end = self.at;
        let exponent = self.take(b'e') || self.take(b'E');
        if exponent {
            if !self.take(b'+') {
                self.take(b'-');
            }
            self.digits()?;
        }
        let token = &self.input[start..self.at];
        if !fraction && !exponent && token != "-0" {
            let n = token
                .parse::<i64>()
                .map_err(|_| self.error("integer outside i64 range"))?;
            return Ok(i32::try_from(n).map_or(Value::Long(n), Value::Int));
        }
        let n = token
            .parse::<f64>()
            .map_err(|_| self.error("invalid number"))?;
        if !n.is_finite()
            || (n == 0.0
                && self.input.as_bytes()[start..mantissa_end]
                    .iter()
                    .any(|b| matches!(b, b'1'..=b'9')))
        {
            return Err(self.error("number outside f64 range"));
        }
        Ok(Value::Number(n))
    }

    fn string(&mut self) -> Result<String> {
        self.at += 1;
        let mut text = String::new();
        loop {
            // Only ASCII delimiters end a run, so both offsets are UTF-8 boundaries.
            let start = self.at;
            while let Some(b) = self.peek() {
                if matches!(b, 0..=31 | b'"' | b'\\') {
                    break;
                }
                self.at += 1;
            }
            text.push_str(&self.input[start..self.at]);
            if self.take(b'"') {
                return Ok(text);
            }
            if !self.take(b'\\') {
                return Err(self.error(if self.peek().is_none() {
                    "unterminated string"
                } else {
                    "unescaped control character"
                }));
            }
            let escape = self.peek().ok_or_else(|| self.error("incomplete escape"))?;
            self.at += 1;
            text.push(match escape {
                b'"' | b'\\' | b'/' => char::from(escape),
                b'b' => '\u{8}',
                b'f' => '\u{c}',
                b'n' => '\n',
                b'r' => '\r',
                b't' => '\t',
                b'u' => self.unicode()?,
                _ => return Err(self.error("invalid escape")),
            });
        }
    }

    fn hex4(&mut self) -> Result<u32> {
        let mut n = 0;
        for _ in 0..4 {
            let digit = self
                .peek()
                .and_then(|b| char::from(b).to_digit(16))
                .ok_or_else(|| self.error("expected four hexadecimal digits"))?;
            self.at += 1;
            n = n * 16 + digit;
        }
        Ok(n)
    }

    fn unicode(&mut self) -> Result<char> {
        let mut n = self.hex4()?;
        if (0xd800..=0xdbff).contains(&n) {
            if !self.take(b'\\') || !self.take(b'u') {
                return Err(self.error("missing low surrogate"));
            }
            let low = self.hex4()?;
            if !(0xdc00..=0xdfff).contains(&low) {
                return Err(self.error("invalid low surrogate"));
            }
            n = 0x10000 + ((n - 0xd800) << 10) + (low - 0xdc00);
        }
        char::from_u32(n).ok_or_else(|| self.error("unpaired low surrogate"))
    }
}

use std::fmt::{self, Write};

fn stringify(value: &Value, pos: Pos) -> Result<Value> {
    let mut writer = Writer {
        out: String::new(),
        remaining: MAX_VALUES,
        pos,
    };
    writer.value(value, 0)?;
    Ok(Value::Text(writer.out.into()))
}

struct Writer {
    out: String,
    remaining: usize,
    pos: Pos,
}

impl Write for Writer {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if s.len() > MAX_BYTES - self.out.len() {
            return Err(fmt::Error);
        }
        self.out.push_str(s);
        Ok(())
    }
}

impl Writer {
    fn value(&mut self, v: &Value, depth: usize) -> Result<()> {
        let pos = self.pos;
        let too_long = |_| pos.error("JSON output exceeds 16 MiB");
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or_else(|| pos.error("JSON.stringify value limit exceeded"))?;
        match v {
            Value::Null => self.write_str("null"),
            Value::Bool(b) => write!(self, "{b}"),
            Value::Int(n) => write!(self, "{n}"),
            Value::Long(n) => write!(self, "{n}"),
            // Debug keeps a decimal point or exponent, even for integral
            // floats outside i64, and preserves the sign of negative zero.
            Value::Number(n) if n.is_finite() => write!(self, "{n:?}"),
            Value::Number(_) => return Err(pos.error("JSON.stringify expects finite numbers")),
            Value::Text(s) => crate::diagnostic::write_quoted(self, s),
            Value::Array(_) | Value::Object(_) if depth >= MAX_DEPTH => {
                return Err(pos.error("JSON.stringify nesting limit exceeded"));
            }
            Value::Array(arr) => {
                self.write_char('[').map_err(too_long)?;
                for (i, item) in arr.borrow().elements.iter().enumerate() {
                    if i > 0 {
                        self.write_char(',').map_err(too_long)?;
                    }
                    self.value(item, depth + 1)?;
                }
                self.write_char(']')
            }
            Value::Object(obj) => {
                let data = obj.borrow();
                let names = &data.fields().names;
                if let ObjectLayout::Struct(def) = &data.layout
                    && (super::closure_interface(&def.name).is_some()
                        || names.iter().any(|name| super::private_field(name)))
                {
                    return Err(pos.error("JSON.stringify does not support private fields"));
                }
                self.write_char('{').map_err(too_long)?;
                for (i, (name, item)) in names.iter().zip(&data.values).enumerate() {
                    if i > 0 {
                        self.write_char(',').map_err(too_long)?;
                    }
                    crate::diagnostic::write_quoted(self, name).map_err(too_long)?;
                    self.write_char(':').map_err(too_long)?;
                    self.value(item, depth + 1)?;
                }
                self.write_char('}')
            }
            _ => return Err(pos.error("JSON.stringify unsupported value")),
        }
        .map_err(too_long)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const POS: Pos = Pos { line: 1, col: 1 };

    #[test]
    fn byte_budget_counts_whitespace_and_escaped_output() {
        let undo = ArrayConstraintUndo::default();
        let mut text = " ".repeat(MAX_BYTES - 1);
        text.push('0');
        assert_eq!(parse(&text, POS, &undo).unwrap(), Value::Int(0));
        text.push(' ');
        assert!(
            parse(&text, POS, &undo)
                .unwrap_err()
                .message
                .contains("input exceeds")
        );
        let escaped = Value::Text("\n".repeat(MAX_BYTES / 6 + 1).into());
        assert!(
            stringify(&escaped, POS)
                .unwrap_err()
                .message
                .contains("output exceeds")
        );
    }

    #[test]
    fn visit_budget_counts_the_container_and_every_child() {
        let undo = ArrayConstraintUndo::default();
        let text = format!("[{}0]", "0,".repeat(MAX_VALUES - 1));
        assert!(
            parse(&text, POS, &undo)
                .unwrap_err()
                .message
                .contains("value limit exceeded")
        );
    }
}
