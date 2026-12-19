use super::ops;
use super::{
    Result, fs, save,
    value::{
        V::{self, *},
        array, text,
    },
};
use std::{path::Path, rc::Rc};

fn pair([data, err]: [Rc<str>; 2], length: bool) -> V {
    if !err.is_empty() {
        return array(vec![Null, Text(err)]);
    }
    let value = if length {
        Int(data.len() as i32)
    } else {
        Text(data)
    };
    array(vec![value, Null])
}

pub fn call(name: &str, args: &[V]) -> Result<V> {
    Ok(match (name, args) {
        ("@argCount", []) => Int(fs::arg_count()),
        ("@arg", [Int(i)]) => pair(fs::arg(*i), false),
        ("@setExitCode", [Int(n)]) => Int(fs::set_exit_code(*n)?),
        ("@writeStdout", [Text(t)]) => pair(fs::write_stdout(t), true),
        ("@writeStderr", [Text(t)]) => pair(fs::write_stderr(t), true),
        ("@readStdin", [Int(n)]) => pair(fs::read_stdin(*n), false),
        ("@readText", [Text(path), Int(n)]) => pair(fs::read_text(path, *n), false),
        ("@writeTextNew", [Text(path), Text(t)]) => pair(fs::write_text_new(path, t), true),
        ("@replaceTextIfUnchanged", [Text(path), Text(old), Text(t)]) => {
            let r = if path.is_empty() || path.len() > fs::MAX_PATH_BYTES || path.contains('\0') {
                ["".into(), fs::INVALID_PATH.into()]
            } else if old.len().max(t.len()) > fs::MAX_LIMIT as usize {
                ["".into(), fs::TOO_LARGE.into()]
            } else {
                match save::replace(Path::new(&**path), old, t) {
                    Ok(()) => [t.clone(), "".into()],
                    Err(e) => ["".into(), e.to_string().into()],
                }
            };
            pair(r, true)
        }
        ("@isAlphabetic", [Text(s)]) => Bool(ops::is_alphabetic(s)),
        ("@isAlphanumeric", [Text(s)]) => Bool(ops::is_alphanumeric(s)),
        ("@isWhitespace", [Text(s)]) => Bool(ops::is_whitespace(s)),
        ("@isAscii", [Text(s)]) => Bool(ops::is_ascii(s)),
        ("@codeAt", [Text(s), Int(i)]) => Int(ops::code_at(s, *i)?),
        ("@fromCode", [Int(n)]) => text(ops::from_code(*n)?),
        ("@toLower", [Text(s)]) => text(ops::to_lower(s)?),
        ("@toUpper", [Text(s)]) => text(ops::to_upper(s)?),
        ("@quoteChar", [Text(s)]) => text(ops::quote_char(s)?),
        ("@utf8Length", [Text(s)]) => Int(s.len() as i32),
        ("@utf8ByteAt", [Text(s), Int(i)]) => Int(ops::byte_at(s, *i)?),
        ("@split", [v @ Text(s), Text(sep)]) => {
            if sep.is_empty() {
                v.items()?
            } else {
                array(s.split(&**sep).map(text).collect())
            }
        }
        ("@replaceAll", [Text(s), Text(needle), Text(replacement)]) => {
            text(s.replace(&**needle, replacement))
        }
        ("@String", [v]) => text(v.show()?),
        ("@i64", [Int(x)]) => Long(*x as i64),
        ("@i64", [Long(x)]) => Long(*x),
        ("@i32", [Long(x)]) => Int(i32::try_from(*x).map_err(|_| "i32 overflow")?),
        ("@i32", [Int(x)]) => Int(*x),
        ("@f64", [v]) => Float(v.real()?),
        _ => return Err(format!("invalid host call {name}")),
    })
}
