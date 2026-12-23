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

fn math_call(name: &str, args: &[V]) -> Result<V> {
    use super::math::{self, Error, Value};
    let op = math::OPS
        .iter()
        .copied()
        .find(|op| op.name() == name && op.arity() == args.len())
        .ok_or("invalid std.math call")?;
    let mut inputs = [Value::Invalid; 3];
    for (out, arg) in inputs.iter_mut().zip(args) {
        *out = match arg {
            Int(i) => Value::Int(*i),
            Long(i) => Value::Long(*i),
            Float(x) => Value::Float(*x),
            _ => Value::Invalid,
        };
    }
    match op.eval(inputs) {
        Ok(Value::Int(i)) => Ok(Int(i)),
        Ok(Value::Long(i)) => Ok(Long(i)),
        Ok(Value::Float(x)) => Ok(Float(x)),
        Ok(Value::Bool(b)) => Ok(Bool(b)),
        Ok(Value::Invalid) => unreachable!(),
        Err(Error::Overflow) => Err("i32 overflow".into()),
        Err(Error::LongOverflow) => Err("i64 overflow".into()),
        Err(Error::Mixed) => Err("i64 and f64 require an explicit conversion".into()),
        Err(Error::Bounds) => Err("invalid clamp bounds".into()),
        Err(Error::WrongType) => Err(format!("{name} expects {}", op.expected())),
    }
}

// Checked conversions retain the JX carrier width, including for zero.
fn unsigned(name: &str, value: &V, limit: u32) -> Result<V> {
    let error = || format!("expected an in-range {name} integer");
    let n = match value {
        Int(i) => i64::from(*i),
        Long(i) => *i,
        Float(x) if *x == f64::from(*x as u32) => *x as i64,
        _ => return Err(error()),
    };
    if !(0..=i64::from(limit)).contains(&n) {
        return Err(error());
    }
    Ok(if limit == u32::MAX {
        Long(n)
    } else {
        Int(n as i32)
    })
}

pub fn call(name: &str, args: &[V]) -> Result<V> {
    if let Some(op) = name.strip_prefix("@net.") {
        return super::net::call(op, args);
    }
    if let Some(op) = name.strip_prefix("@tui.") {
        return super::library::tui(op, args);
    }
    if let Some(op) = name.strip_prefix("@regex.") {
        return super::library::regex(op, args);
    }
    if let Some(op) = name.strip_prefix("@numeric.") {
        return super::library::numeric(op, args);
    }
    if let Some(op) = name.strip_prefix("@math.") {
        return math_call(op, args);
    }
    Ok(match (name, args) {
        ("@parse", [Text(input)]) => V::parse(input)?,
        ("@parse", _) => return Err("JSON.parse expects one string".into()),
        ("@stringify", [value]) => text(value.json()?),
        ("@appendItem", [dst @ Array(arr), item]) => {
            item.check_edge(dst, "array push")?;
            arr.items.borrow_mut().push(item.clone());
            dst.clone()
        }
        ("@spreadArray", [dst @ Array(arr), src @ Array(items)]) if !Rc::ptr_eq(arr, items) => {
            src.check_edge(dst, "array spread")?;
            arr.items
                .borrow_mut()
                .extend_from_slice(&items.items.borrow());
            dst.clone()
        }
        ("@spreadArray", _) => return Err("array spread requires an array".into()),
        ("@spreadObject", [dst @ Object(obj), src @ Object(items)]) => {
            src.check_edge(dst, "object spread")?;
            items.spread_into(obj)?;
            dst.clone()
        }
        ("@spreadObject", _) => return Err("object spread requires a dynamic object".into()),
        ("@arrayRest", [Array(arr), Int(start)]) => array(
            arr.items
                .borrow()
                .get(*start as usize..)
                .unwrap_or_default()
                .to_vec(),
        ),
        ("@objectRest", [Object(obj), Object(excluded)]) => obj.rest(excluded)?,
        ("@has", [Object(obj), Text(key)]) => Bool(obj.has(key)),
        ("@has", _) => return Err("JSON.has expects an object and a string key".into()),
        // Before map support a scan used an integer zero in the program slot.
        ("@scan", [Int(3), Int(0), Int(0), Array(cells)]) => {
            Int(super::scan::launch(None, cells, false))
        }
        ("@scan", [Int(3), Array(code), Int(mode), Array(cells)]) => {
            Int(super::scan::launch(Some(code), cells, *mode == 1))
        }
        ("@edge", [Int(op), Int(id), Int(pair), Text(site)]) => {
            super::scan::edge(*op, *id, *pair, site)?
        }
        ("@scan", [Int(op), Int(id), Int(ms), Array(cells)]) => {
            Int(super::scan::call(*op, *id, *ms, cells))
        }
        ("@unixMillis", []) => Long(super::system::unix_millis()?),
        ("@monotonicNanos", []) => Long(super::system::monotonic_nanos()?),
        ("@secureI32", []) => Int(super::system::secure_i32()?),
        ("@deepEqual", [a, b]) => Bool(super::compare::deep_equal(a.clone(), b.clone())?),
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
        ("@utf8Char", [Int(word), Int(size)]) => {
            if !(1..=4).contains(size) {
                return Err("utf8Char expects size in 1..4".into());
            }
            let bytes = word.to_le_bytes();
            let s = std::str::from_utf8(&bytes[..*size as usize])
                .map_err(|_| "invalid UTF-8 scalar")?;
            text(s)
        }
        ("@find", [v @ Text(_), Text(_)]) => v.method("indexOf", &args[1..])?,
        ("@find", _) => return Err("expected string".into()),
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
        ("@u8", [v]) => unsigned("u8", v, u8::MAX.into())?,
        ("@u16", [v]) => unsigned("u16", v, u16::MAX.into())?,
        ("@u32", [v]) => unsigned("u32", v, u32::MAX)?,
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
        _ => return Err(wrong_type(name)),
    })
}

// Like the seed VM, name the function and the arguments it accepts.
fn wrong_type(name: &str) -> String {
    let short = name.trim_start_matches('@');
    let expected = match short {
        "isAlphabetic" | "isAlphanumeric" | "isWhitespace" | "isAscii" | "quoteChar"
        | "toUpper" | "toLower" | "utf8Length" | "writeStdout" | "writeStderr" => "a string",
        "codeAt" | "utf8ByteAt" => "a string and an i32 index",
        "fromCode" | "readStdin" | "arg" | "setExitCode" => "an i32",
        "utf8Char" => "a UTF-8 word and its size",
        "readText" => "a string path and an i32 limit",
        "writeTextNew" => "two strings",
        "replaceTextIfUnchanged" => "a path, expected text and replacement text",
        "argCount" => "no arguments",
        "deepEqual" => "two values",
        _ => return format!("invalid host call {name}"),
    };
    format!("{short} expects {expected}")
}
