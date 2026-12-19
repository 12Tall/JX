//! Terminal-independent widgets plus a single interactive screen per VM thread.
mod event;
mod layout;
mod plot;
mod screen;
pub(crate) use screen::close;

use super::Builtin;
use crate::lexer::{Pos, Result as VmResult};
use crate::value::{Type, Value};

type Result<T> = std::result::Result<T, &'static str>;
const MAX_COLS: usize = 240;
const MAX_ROWS: usize = 100;
const MAX_TEXT: usize = 128 * 1024;

macro_rules! registry {
    ($($op:ident => $name:literal ($($arg:ident),*) -> $result:ident),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum Op { $($op),+ }
        pub(super) const EXPORTS: &[Builtin] = &[$(Builtin::Tui(Op::$op)),+];
        impl Op {
            pub(super) fn name(self) -> &'static str {
                match self {$(Self::$op => $name),+}
            }
            pub(super) fn signature(self) -> (&'static [Type], Type) {
                match self {$(Self::$op => (&[$(Type::$arg),*], Type::$result)),+}
            }
        }
    };
}

registry! {
    Panel => "panel"(String,String,I32,I32,Bool) -> String,
    Beside => "beside"(String,String,I32) -> String,
    Menu => "menu"(Dynamic,I32,I32) -> String,
    Gauge => "gauge"(Number,I32) -> String,
    Chart => "chart"(Dynamic,String,I32,I32) -> String,
    Wire => "wireframe"(Dynamic,Dynamic,Number,Number,I32,I32) -> String,
    Info => "terminalInfo"() -> Dynamic,
    Open => "openScreen"(Bool) -> Bool,
    Draw => "drawFrame"(String) -> I32,
    Styled => "drawStyled"(String,Dynamic) -> I32,
    Read => "readEvent"(I32) -> Dynamic,
    Close => "closeScreen"() -> Bool,
}

fn number(v: &Value) -> Result<f64> {
    match v {
        Value::Int(n) => Ok(f64::from(*n)),
        Value::Number(n) if n.is_finite() => Ok(*n),
        _ => Err("expected finite i32 or f64"),
    }
}
fn text(v: &Value) -> Result<&str> {
    match v {
        Value::Text(t) if t.len() <= MAX_TEXT => Ok(t),
        _ => Err("expected text up to 128 KiB"),
    }
}
fn length(n: i32, min: usize, max: usize) -> Result<usize> {
    let n = n as usize;
    if (min..=max).contains(&n) {
        Ok(n)
    } else {
        Err("invalid size or index")
    }
}
fn dims(w: i32, h: i32) -> Result<(usize, usize)> {
    Ok((length(w, 2, MAX_COLS)?, length(h, 2, MAX_ROWS)?))
}

impl Op {
    pub(super) fn call(self, args: &[Value], pos: Pos) -> VmResult<Value> {
        self.run(args)
            .map_err(|e| pos.error(format!("{}: {e}", self.name())))
    }

    fn run(self, args: &[Value]) -> Result<Value> {
        use Value::{Bool, Int};
        let result = match (self, args) {
            (Self::Panel, [title, body, Int(w), Int(h), Bool(focus)]) => layout::panel(
                text(title)?,
                text(body)?,
                length(*w, 4, MAX_COLS)?,
                length(*h, 3, MAX_ROWS)?,
                *focus,
            ),
            (Self::Beside, [a, b, Int(gap)]) => {
                layout::beside(text(a)?, text(b)?, length(*gap, 0, MAX_COLS)?)?
            }
            (Self::Menu, [items, Int(index), Int(width)]) => {
                let items = items.array_elements().ok_or("expected menu items")?;
                length(items.len() as i32, 1, MAX_ROWS)?;
                let selected = length(*index, 0, items.len() - 1)?;
                layout::menu(&items, selected, length(*width, 3, MAX_COLS)?)?
            }
            (Self::Gauge, [v, Int(width)]) => {
                layout::gauge(number(v)?, length(*width, 8, MAX_COLS)?)?
            }
            (Self::Chart, [data, mode, Int(w), Int(h)]) => {
                plot::chart(data, text(mode)?, dims(*w, *h)?)?
            }
            (Self::Wire, [points, edges, yaw, pitch, Int(w), Int(h)]) => {
                plot::wireframe(points, edges, number(yaw)?, number(pitch)?, dims(*w, *h)?)?
            }
            (Self::Info, []) => return Ok(screen::info()),
            (Self::Open, [Bool(mouse)]) => return screen::open(*mouse).map(Bool),
            (Self::Draw, [body]) => return screen::draw(text(body)?, &[]).map(Int),
            (Self::Styled, [body, palette]) => {
                let entries = palette.array_elements().ok_or("expected row colors")?;
                if entries.len() > MAX_ROWS {
                    return Err("too many row colors");
                }
                let colors = entries
                    .iter()
                    .map(|v| match v {
                        Int(n @ 0..=16) => Ok(*n as u8),
                        _ => Err("expected row color in 0..16"),
                    })
                    .collect::<Result<Vec<_>>>()?;
                return screen::draw(text(body)?, &colors).map(Int);
            }
            (Self::Read, [Int(ms)]) if (0..=60000).contains(ms) => return screen::read(*ms),
            (Self::Read, [Int(_)]) => return Err("timeout must be 0..60000 ms"),
            (Self::Close, []) => return Ok(Bool(close())),
            _ => return Err("invalid arguments"),
        };
        Ok(Value::Text(result.into()))
    }
}
