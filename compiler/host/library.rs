//! Marshal values between JXB1 and the shared standard-library services.
use super::{
    Result, numeric, pattern,
    value::{
        V::{self, *},
        array, dynamic, text,
    },
};
use std::rc::Rc;

struct Matches;
impl pattern::Sink for Matches {
    type Value = V;
    fn text(v: &V) -> Option<&str> {
        if let Text(s) = v { Some(s) } else { None }
    }
    fn pattern(v: &V) -> Option<&pattern::Program> {
        if let Regex(p) = v { Some(p) } else { None }
    }
    fn compiled(&mut self, p: pattern::Program) -> V {
        Regex(Rc::new(p))
    }
    fn int(n: i32) -> V {
        Int(n)
    }
    fn null() -> V {
        Null
    }
    fn boolean(&mut self, b: bool) -> V {
        Bool(b)
    }
    fn string(&mut self, s: &str) -> V {
        text(s)
    }
    fn array(&mut self, values: impl IntoIterator<Item = V, IntoIter: ExactSizeIterator>) -> V {
        array(values.into_iter().collect())
    }
    fn record(&mut self, fields: [(&str, V); 5]) -> V {
        dynamic(fields.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }
}
pub fn regex(name: &str, args: &[V]) -> Result<V> {
    let (op, _) = pattern::OPS
        .iter()
        .find(|(op, n)| op.name() == name && *n == args.len())
        .ok_or("invalid std.regex call")?;
    op.run(args, &mut Matches)
}

fn number(v: &V) -> std::result::Result<f64, &'static str> {
    match v {
        Int(x) => Ok((*x).into()),
        Float(x) if x.is_finite() => Ok(*x),
        Long(_) => Err("i64 requires explicit f64 conversion"),
        _ => Err("expected finite f64 or i32 values"),
    }
}
impl numeric::Inputs for &[V] {
    fn snapshot(&self, i: usize) -> std::result::Result<Vec<f64>, &'static str> {
        let Array(a) = &self[i] else {
            return Err("expected a flat numeric array");
        };
        let items = a.items.borrow();
        numeric::snapshot(items.len(), |j| number(&items[j]))
    }
    fn int(&self, i: usize) -> Option<i32> {
        if let Int(n) = self[i] { Some(n) } else { None }
    }
    fn number(&self, i: usize) -> std::result::Result<f64, &'static str> {
        number(&self[i])
    }
}
pub fn numeric(name: &str, args: &[V]) -> Result<V> {
    let (op, _, _) = numeric::OPS
        .iter()
        .find(|(_, s, n)| *s == name && *n == args.len())
        .ok_or("invalid std.numeric call")?;
    let values = |xs: Vec<f64>| array(xs.into_iter().map(Float).collect());
    Ok(match op.run(&args).map_err(|e| format!("{name}: {e}"))? {
        numeric::Output::Scalar(n) => Float(n),
        numeric::Output::Vector(xs) => values(xs),
        numeric::Output::Spectrum(re, im) => dynamic(vec![
            ("real".into(), values(re)),
            ("imag".into(), values(im)),
        ]),
    })
}

pub fn tui(name: &str, args: &[V]) -> Result<V> {
    use super::render::{OPS, Value};
    if let Some(&(op, _, _)) = super::driver::OPS
        .iter()
        .find(|(_, s, n)| *s == name && *n == args.len())
    {
        return interactive(op, name, args);
    }
    fn scalar(v: &V) -> Value<'_> {
        match v {
            Int(x) => Value::Int(*x),
            Bool(b) => Value::Bool(*b),
            Float(x) => Value::Number(*x),
            Text(s) => Value::Text(s),
            _ => Value::Invalid,
        }
    }
    let (op, _, _) = OPS
        .iter()
        .find(|(_, s, n)| *s == name && *n == args.len())
        .ok_or("invalid std.tui call")?;
    let arrays: Vec<_> = args
        .iter()
        .map(|v| match v {
            Array(a) => Some(a.items.borrow()),
            _ => None,
        })
        .collect();
    let values: Vec<_> = args
        .iter()
        .zip(&arrays)
        .map(|(arg, items)| match items {
            Some(a) => Value::array(a.len(), |i| scalar(&a[i])),
            None => scalar(arg),
        })
        .collect();
    let frame = op.run(&values).map_err(|e| format!("{name}: {e}"))?;
    Ok(text(frame))
}

use super::driver;
#[derive(Default)]
struct Environment;
impl driver::Environment for Environment {
    fn dumb(&self) -> bool {
        std::env::var_os("TERM").is_some_and(|s| s == "dumb")
    }
    fn color(&self) -> bool {
        std::env::var_os("NO_COLOR").is_none_or(|s| s.is_empty())
    }
}
thread_local! {
    static SCREEN: std::cell::RefCell<driver::State<Environment>>=Default::default();
}
pub fn close_screen() {
    SCREEN.with_borrow_mut(|term| term.close());
}
fn interactive(op: driver::Op, name: &str, args: &[V]) -> Result<V> {
    use driver::{Input, Response};
    let input = match args.first() {
        Some(Int(n)) => Input::Int(*n),
        Some(Bool(b)) => Input::Bool(*b),
        Some(Text(s)) => Input::Text(s),
        _ => Input::Invalid,
    };
    let response = SCREEN
        .with_borrow_mut(|term| {
            term.call(op, input, || {
                let Array(a) = &args[1] else {
                    return Err("expected row colors");
                };
                let items = a.items.borrow();
                driver::palette(items.len(), |i| match items[i] {
                    Int(n) => Some(n),
                    _ => None,
                })
            })
        })
        .map_err(|e| format!("{name}: {e}"))?;
    let object =
        |fields: Vec<(&str, V)>| dynamic(fields.into_iter().map(|(k, v)| (k.into(), v)).collect());
    Ok(match response {
        Response::Flag(b) => Bool(b),
        Response::Count(n) => Int(n),
        Response::Info(active, w, h, color) => object(vec![
            ("interactive", Bool(active)),
            ("cols", Int(w as i32)),
            ("rows", Int(h as i32)),
            ("color", Bool(color)),
        ]),
        Response::Event(e, (w, h)) => object(vec![
            ("kind", text(e.kind)),
            ("key", text(e.key)),
            ("x", Int(e.x)),
            ("y", Int(e.y)),
            ("button", Int(e.button)),
            ("cols", Int(w as i32)),
            ("rows", Int(h as i32)),
        ]),
    })
}
