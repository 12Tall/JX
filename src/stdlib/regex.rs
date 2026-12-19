//! VM regular expressions. Programs are immutable and each call owns its
//! search state. Only the API boundary translates scalar offsets to bytes.
mod engine;
mod syntax;

use super::Builtin;
use crate::lexer::{Pos, Result as VmResult};
use crate::value::{ArrayConstraintUndo, Type, Value};
pub use engine::Program;
use engine::Search;
use std::rc::Rc;

type Result<T> = std::result::Result<T, String>;
const MAX_GROUPS: usize = 16;
const MAX_BYTES: usize = 1024 * 1024;
const MAX_MATCHES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    Compile,
    Test,
    Find,
    FindAll,
    Replace,
    ReplaceAll,
}

pub(super) const EXPORTS: &[Builtin] = &[
    Builtin::Regex(Op::Compile),
    Builtin::Regex(Op::Test),
    Builtin::Regex(Op::Find),
    Builtin::Regex(Op::FindAll),
    Builtin::Regex(Op::Replace),
    Builtin::Regex(Op::ReplaceAll),
];

impl Op {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Compile => "compile",
            Self::Test => "test",
            Self::Find => "find",
            Self::FindAll => "findAll",
            Self::Replace => "replace",
            Self::ReplaceAll => "replaceAll",
        }
    }

    pub(super) fn signature(self) -> (&'static [Type], Type) {
        use Type::{Bool, Dynamic, Regex, String};
        match self {
            Self::Compile => (&[String], Regex),
            Self::Test => (&[Dynamic, String], Bool),
            Self::Find | Self::FindAll => (&[Dynamic, String], Dynamic),
            Self::Replace | Self::ReplaceAll => (&[Dynamic, String, String], String),
        }
    }

    pub(super) fn call(
        self,
        args: &[Value],
        pos: Pos,
        undo: &ArrayConstraintUndo,
    ) -> VmResult<Value> {
        self.run(args, undo).map_err(|msg| pos.error(msg))
    }

    fn run(self, args: &[Value], undo: &ArrayConstraintUndo) -> Result<Value> {
        if self == Self::Compile {
            let Value::Text(pattern) = &args[0] else {
                return Err("compile expects a string pattern".into());
            };
            return Ok(Value::Regex(Rc::new(Program::compile(pattern)?)));
        }
        let compiled;
        let program = match &args[0] {
            Value::Regex(p) => p.as_ref(),
            Value::Text(pattern) => {
                compiled = Program::compile(pattern)?;
                &compiled
            }
            _ => return Err(format!("{} expects a regex or string pattern", self.name())),
        };
        let Value::Text(text) = &args[1] else {
            return Err(format!("{} expects a string input", self.name()));
        };
        if text.len() > MAX_BYTES {
            return Err("regex input exceeds 1048576 bytes".into());
        }
        let mut search = Search::new(program, text.chars().collect())?;
        if self == Self::Test {
            return Ok(Value::Bool(search.next()?.is_some()));
        }
        let mut offsets: Vec<_> = text.char_indices().map(|(i, _)| i).collect();
        offsets.push(text.len());
        if matches!(self, Self::Replace | Self::ReplaceAll) {
            let Value::Text(template) = &args[2] else {
                return Err(format!("{} expects a string replacement", self.name()));
            };
            let pieces = template_parts(template, program.groups)?;
            return substitute(text, &offsets, search, &pieces, self == Self::ReplaceAll);
        }
        let mut matches = Vec::new();
        let mut bytes = 0;
        while let Some(hit) = search.next()? {
            if matches.len() == MAX_MATCHES {
                return Err("regex match count exceeds 4096".into());
            }
            let mut groups = Vec::new();
            let mut spans = Vec::new();
            for i in 0..=program.groups {
                if let Some((start, end)) = hit.span(i) {
                    let part = &text[offsets[start]..offsets[end]];
                    bytes += part.len();
                    check_output(bytes)?;
                    groups.push(Value::Text(part.into()));
                    spans.push(undo.array(vec![Value::Int(start as i32), Value::Int(end as i32)]));
                } else {
                    groups.push(Value::Null);
                    spans.push(Value::Null);
                }
            }
            let result = Value::object(
                ["start", "end", "text", "groups", "spans"]
                    .map(str::to_owned)
                    .into(),
                vec![
                    Value::Int(hit.start as i32),
                    Value::Int(hit.end as i32),
                    groups[0].clone(),
                    undo.array(groups),
                    undo.array(spans),
                ],
            );
            if self == Self::Find {
                return Ok(result);
            }
            matches.push(result);
        }
        Ok(if self == Self::Find {
            Value::Null
        } else {
            undo.array(matches)
        })
    }
}

fn check_output(bytes: usize) -> Result<()> {
    if bytes > MAX_BYTES {
        return Err("regex output exceeds 1048576 bytes".into());
    }
    Ok(())
}

enum Piece<'a> {
    Literal(&'a str),
    Group(usize),
}

// Check the entire replacement before searching, even on a miss.
fn template_parts(mut text: &str, groups: usize) -> Result<Vec<Piece<'_>>> {
    if text.len() > 4096 {
        return Err("regex replacement exceeds 4096 bytes".into());
    }
    let mut pieces = Vec::new();
    while let Some((prefix, rest)) = text.split_once('$') {
        if !prefix.is_empty() {
            pieces.push(Piece::Literal(prefix));
        }
        match rest.as_bytes().first() {
            Some(b'$') => pieces.push(Piece::Literal("$")),
            Some(b'&') => pieces.push(Piece::Group(0)),
            Some(b'0'..=b'9') => {
                let n = rest.bytes().take_while(u8::is_ascii_digit).count();
                let id = rest[..n]
                    .parse::<usize>()
                    .ok()
                    .filter(|&id| id <= groups)
                    .ok_or("invalid regex replacement group")?;
                pieces.push(Piece::Group(id));
                text = &rest[n..];
                continue;
            }
            _ => return Err("invalid regex replacement, use $$ for a literal dollar".into()),
        }
        text = &rest[1..];
    }
    if !text.is_empty() {
        pieces.push(Piece::Literal(text));
    }
    Ok(pieces)
}

fn substitute(
    text: &str,
    offsets: &[usize],
    mut search: Search<'_>,
    pieces: &[Piece<'_>],
    all: bool,
) -> Result<Value> {
    let mut output = String::new();
    let mut append = |part: &str| -> Result<()> {
        check_output(output.len() + part.len())?;
        output.push_str(part);
        Ok(())
    };
    let mut last = 0;
    let mut count = 0;
    while let Some(hit) = search.next()? {
        count += 1;
        if count > MAX_MATCHES {
            return Err("regex match count exceeds 4096".into());
        }
        append(&text[last..offsets[hit.start]])?;
        for part in pieces {
            match part {
                Piece::Literal(s) => append(s)?,
                Piece::Group(id) => {
                    if let Some((start, end)) = hit.span(*id) {
                        append(&text[offsets[start]..offsets[end]])?;
                    }
                }
            }
        }
        // Empty matches advance the search, never the unconsumed input.
        last = offsets[hit.end];
        if !all {
            break;
        }
    }
    append(&text[last..])?;
    Ok(Value::Text(output.into()))
}
