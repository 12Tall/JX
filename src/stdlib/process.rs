//! Ordinary VM calls. Only the four paired operations return recoverable
//! errors. Reusing a closed handle is always a programming error.
use super::Builtin;
use crate::lexer::{Pos, Result as VmResult};
use crate::value::{ArrayConstraintUndo, Value};

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[path = "process/linux.rs"]
mod platform;
#[cfg(not(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
)))]
mod platform {
    #[derive(Clone, Debug, PartialEq)]
    pub enum Process {}
    pub(crate) fn close_all() {}
    pub(super) fn run(
        op: super::Builtin,
        _: &[super::Value],
        pos: super::Pos,
    ) -> super::VmResult<Result<super::Value, &'static str>> {
        if op.pair().is_some() {
            Ok(Err("Unsupported"))
        } else {
            Err(pos.error(format!("{}: Unsupported", op.name())))
        }
    }
}
pub(crate) use platform::{Process, close_all};

pub(crate) fn poll_timeout(args: &[Value], pos: Pos) -> VmResult<u32> {
    let [Value::Int(ms)] = args else {
        return Err(Builtin::PollStdinByte.wrong_type(pos));
    };
    if !(0..=60000).contains(ms) {
        return Err(pos.error("pollStdinByte: timeout must be 0..60000 ms"));
    }
    if super::tui::is_open() {
        return Err(pos.error("pollStdinByte: screen is open; use readEvent"));
    }
    Ok(*ms as u32)
}

pub(super) fn call(
    op: Builtin,
    args: &[Value],
    pos: Pos,
    undo: &ArrayConstraintUndo,
) -> VmResult<Value> {
    let result = platform::run(op, args, pos)?;
    if op.pair().is_none() {
        return result.map_err(|e| pos.error(format!("{}: {e}", op.name())));
    }
    let (data, error) = match result {
        Ok(value) => (value, ""),
        Err(e) => (Value::Null, e),
    };
    Ok(undo.array(vec![data, Value::Text(error.into())]))
}
