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
        ("@parse", [Text(input)]) => V::parse(input)?,
        ("@parse", _) => return Err("JSON.parse expects one string".into()),
        ("@stringify", [value]) => text(value.json()?),
        ("@has", [Object(obj), Text(key)]) => Bool(obj.has(key)),
        ("@has", _) => return Err("JSON.has expects an object and a string key".into()),
        ("@processId", []) => Int(std::process::id() as i32),
        ("@currentDir", []) => pair(fs::current_dir(), false),
        ("@getEnv", [Text(name)]) => pair(fs::get_env(name), false),
        ("@joinPath", [Text(base), Text(part)]) => pair(fs::join_path(base, part), false),
        ("@makeDir", [Text(path)]) => pair(fs::edit_dir(path, true), false),
        ("@removeDir", [Text(path)]) => pair(fs::edit_dir(path, false), false),
        ("@readDir", [Text(path), Int(limit)]) => pair(fs::read_dir(path, *limit), false),
        ("@runProcess", [Text(path), Array(args)]) => {
            // Keep one extra element for the shared argument limit check.
            let args = args
                .items
                .borrow()
                .iter()
                .take(fs::MAX_ARGS + 1)
                .map(|v| match v {
                    Text(s) => Ok(s.clone()),
                    _ => Err("runProcess expects a string path and a string[] argument list"),
                })
                .collect::<std::result::Result<Vec<_>, _>>()?;
            pair(fs::run_process(path, &args), true)
        }
        ("@runProcess", _) => {
            return Err("runProcess expects a string path and a string[] argument list".into());
        }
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
        ("@hashKey", [Text(s)]) => Int(ops::hash_string(s)),
        ("@utf8Length", [Text(s)]) => Int(s.len() as i32),
        ("@utf8ByteAt", [Text(s), Int(i)]) => Int(ops::byte_at(s, *i)?),
        ("@split", [v @ Text(s), Text(sep)]) => {
            let parts = if sep.is_empty() {
                v.items()?
            } else {
                array(s.split(&**sep).map(text).collect())
            };
            parts.checked("[]string")?
        }
        ("@replaceAll", [Text(s), Text(needle), Text(replacement)]) => {
            text(s.replace(&**needle, replacement))
        }
        ("@String", [v]) => text(v.show()?),
        ("@i64", [Int(x)]) => Long(*x as i64),
        ("@i64", [Long(x)]) => Long(*x),
        ("@i64", [Float(x)])
            if *x >= i64::MIN as f64 && *x < -(i64::MIN as f64) && x.fract() == 0.0 =>
        {
            Long(*x as i64)
        }
        ("@i64", _) => return Err("expected an in-range i64 integer".into()),
        ("@i32", [Long(x)]) => {
            Int(i32::try_from(*x).map_err(|_| "expected an in-range i32 integer")?)
        }
        ("@i32", [Int(x)]) => Int(*x),
        ("@i32", [Float(x)]) if *x == f64::from(*x as i32) => Int(*x as i32),
        ("@i32", _) => return Err("expected an in-range i32 integer".into()),
        ("@f64", [v]) => Float(v.real()?),
        _ => return Err(format!("invalid host call {name}")),
    })
}
