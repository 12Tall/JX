//! `jx build --no-alloc`: reject a program whose code can allocate managed
//! memory. The check reads the lowered program, so it sees generic instances,
//! inherited defaults and branches that never run. Unused functions do not count.
use super::ir::{Kind, Op, Program, Slot};
use crate::CliError;
use crate::module::ModuleError;

pub(super) fn check(program: &Program<'_>, target: &str) -> Result<(), CliError> {
    for id in program.reachable(program.entry.into_iter()) {
        let mut source = id;
        for (pos, op) in &program.functions[id].ops {
            if let Op::Source(module) = op {
                source = module.unwrap_or(id);
                continue;
            }
            if let Some(what) = reason(op) {
                return Err(ModuleError::new(
                    program.sources[source],
                    pos.error(format!(
                        "JX backend: {target}: --no-alloc: {what} needs managed memory"
                    )),
                )
                .into());
            }
        }
    }
    Ok(())
}

fn container(slot: &Slot) -> &'static str {
    match slot.1 {
        Kind::Text => "this string",
        k if k.array() => "this array",
        Kind::Record(_) => "this struct or class value",
        _ => "this value",
    }
}

fn reason(op: &Op) -> Option<String> {
    Some(match op {
        Op::Builtin(_, b, _) | Op::DeferBuiltin(_, b, _, _) if op.allocates() => {
            format!("'{}'", b.name())
        }
        Op::Group(_) | Op::Kernel(..) => "a background task".into(),
        Op::Record(..) => "a struct or class value".into(),
        // Growing an array is a separate allocation from creating it.
        Op::Push(..) => "'push'".into(),
        Op::Binary(..) if op.allocates() => "string concatenation".into(),
        Op::Slice(..) => "'slice' or a string index".into(),
        Op::Stringify(..) => "converting a value to a string".into(),
        Op::JsonParse(..) | Op::JsonStringify(..) | Op::JsonSet(..) => "JSON".into(),
        Op::Object(_)
        | Op::Set(..)
        | Op::ObjectSpread(..)
        | Op::ObjectRest(..)
        | Op::BoxValue(..) => "a dynamic value".into(),
        // The handler owns the error value, whoever created it.
        Op::Caught(_) | Op::Throw(_) => "an exception value".into(),
        _ if op.allocates() => match op.effects().output {
            Some(out) => container(&out.slot()).into(),
            None => "this operation".into(),
        },
        _ => return None,
    })
}
