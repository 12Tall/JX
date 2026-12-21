//! Compact JSON for the JXB1 value model. Visit aliases on each occurrence,
//! keeping the byte and value budgets on the whole traversal.
use super::V::{self, *};
use crate::{
    Result,
    diagnostic::write_quoted,
    json_syntax::{MAX_BYTES, MAX_DEPTH, MAX_VALUES},
};
use std::fmt::{self, Write};

struct Writer {
    output: String,
    remaining: usize,
}

impl Write for Writer {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if text.len() > MAX_BYTES - self.output.len() {
            return Err(fmt::Error);
        }
        self.output.push_str(text);
        Ok(())
    }
}

impl V {
    pub(crate) fn json(&self) -> Result<String> {
        let mut writer = Writer {
            output: String::new(),
            remaining: MAX_VALUES,
        };
        writer.value(self, 0)?;
        Ok(writer.output)
    }
}

impl Writer {
    fn value(&mut self, value: &V, depth: usize) -> Result<()> {
        let full = |_| "JSON output exceeds 16 MiB".to_owned();
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or("JSON.stringify value limit exceeded")?;
        match value {
            Omitted => return Err("missing argument".into()),
            Null => self.write_str("null"),
            Bool(b) => write!(self, "{b}"),
            Int(n) => write!(self, "{n}"),
            Long(n) => write!(self, "{n}"),
            Float(n) if n.is_finite() => write!(self, "{n:?}"),
            Float(_) => return Err("JSON.stringify expects finite numbers".into()),
            Text(text) => write_quoted(self, text),
            Regex(_) | Socket(_) => return Err("JSON.stringify unsupported value".into()),
            Array(_) | Object(_) if depth >= MAX_DEPTH => {
                return Err("JSON.stringify nesting limit exceeded".into());
            }
            Array(list) => {
                self.write_char('[').map_err(full)?;
                for (i, item) in list.items.borrow().iter().enumerate() {
                    if i != 0 {
                        self.write_char(',').map_err(full)?;
                    }
                    self.value(item, depth + 1)?;
                }
                self.write_char(']')
            }
            Object(obj) => {
                let fields = obj.fields.borrow();
                if obj.callback() || fields.iter().any(|(key, _)| !obj.visible(key)) {
                    return Err("JSON.stringify does not support private fields".into());
                }
                self.write_char('{').map_err(full)?;
                for (i, (key, item)) in fields.iter().enumerate() {
                    if i != 0 {
                        self.write_char(',').map_err(full)?;
                    }
                    write_quoted(self, key).map_err(full)?;
                    self.write_char(':').map_err(full)?;
                    self.value(item, depth + 1)?;
                }
                self.write_char('}')
            }
        }
        .map_err(full)
    }
}

use super::{Instance, array, text};
use crate::json_syntax::{self, Atom, Sink};
use std::{collections::HashSet, mem::take, rc::Rc};

enum Frame {
    List(Vec<V>),
    Map {
        names: HashSet<String>,
        fields: Vec<(String, V)>,
    },
}

#[derive(Default)]
struct Tree {
    fragment: String,
    stack: Vec<Frame>,
    root: Option<V>,
}

impl Tree {
    fn push(&mut self, value: V) {
        match self.stack.last_mut() {
            Some(Frame::List(items)) => items.push(value),
            Some(Frame::Map { fields, .. }) => fields.last_mut().unwrap().1 = value,
            None => self.root = Some(value),
        }
    }
}

impl Sink for Tree {
    fn part(&mut self, s: &str) {
        self.fragment.push_str(s)
    }
    fn key(&mut self) -> bool {
        let Some(Frame::Map { names, fields }) = self.stack.last_mut() else {
            unreachable!()
        };
        let key = take(&mut self.fragment);
        let fresh = names.insert(key.clone());
        fields.push((key, Null));
        fresh
    }
    fn atom(&mut self, atom: Atom) {
        let value = match atom {
            Atom::Null => Null,
            Atom::Bool(b) => Bool(b),
            Atom::Int(n) => Int(n),
            Atom::Long(n) => Long(n),
            Atom::Number(n) => Float(n),
            Atom::Text => text(take(&mut self.fragment)),
        };
        self.push(value)
    }
    fn open(&mut self, object: bool) {
        self.stack.push(if object {
            Frame::Map {
                names: HashSet::new(),
                fields: Vec::new(),
            }
        } else {
            Frame::List(Vec::new())
        })
    }
    fn close(&mut self) {
        let value = match self.stack.pop().unwrap() {
            Frame::List(items) => array(items),
            Frame::Map { fields, .. } => Object(Rc::new(Instance {
                lineage: String::new(),
                parsed: true,
                fields: fields.into(),
            })),
        };
        self.push(value)
    }
}

impl V {
    pub(crate) fn parse(input: &str) -> Result<V> {
        if input.len() > MAX_BYTES {
            return Err("JSON input exceeds 16 MiB".into());
        }
        let mut tree = Tree::default();
        json_syntax::read(input, &mut tree)
            .map_err(|(at, msg)| format!("JSON.parse at byte {at}: {msg}"))?;
        Ok(tree.root.unwrap())
    }
}
