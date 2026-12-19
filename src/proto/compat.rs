//! A conservative source and wire compatibility policy for the supported subset.
use super::{Message, schema};
use crate::lexer::{Pos, Result};
use crate::module::{FileSource, ModuleError, ModuleResult};
use std::path::Path;

fn load(path: &str) -> ModuleResult<(String, Vec<Message>)> {
    let text = FileSource::proto_text(Path::new(path))?;
    schema(&text).map_err(|e| ModuleError::new(path, e))
}

impl Message {
    fn compatible(&self, old: &Self) -> Result<()> {
        for before in &old.fields {
            if let Some(after) = self.fields.iter().find(|f| f.number == before.number) {
                if after.name != before.name
                    || after.scalar != before.scalar
                    || after.repeated != before.repeated
                {
                    return Err(after.pos.error(format!(
                        "incompatible protobuf field {}.{} at number {}",
                        old.name, before.name, before.number
                    )));
                }
            } else if self.fields.iter().any(|f| f.name == before.name) {
                return Err(self.pos.error(format!(
                    "renumbered protobuf field {}.{}",
                    old.name, before.name
                )));
            } else if !self.reserved.iter().any(|r| r.contains(&before.number)) {
                return Err(self.pos.error(format!(
                    "removed protobuf field {}.{} must reserve number {}",
                    old.name, before.name, before.number
                )));
            }
        }
        // Both lists are sorted and disjoint. Compare intervals rather than
        // enumerating field numbers, even for "reserved ... to max".
        let mut ranges = self.reserved.iter().peekable();
        for previous in &old.reserved {
            let mut next = *previous.start();
            while next <= *previous.end() {
                while ranges.peek().is_some_and(|r| *r.end() < next) {
                    ranges.next();
                }
                let Some(range) = ranges.peek().filter(|r| r.contains(&next)) else {
                    return Err(self
                        .pos
                        .error(format!("{} must keep number {next} reserved", self.name)));
                };
                next = range.end() + 1;
            }
        }
        if !old.reserved_names.is_subset(&self.reserved_names) {
            return Err(self.pos.error(format!(
                "{} must keep previously reserved field names",
                self.name
            )));
        }
        Ok(())
    }
}

pub(crate) fn check(args: &[String]) -> std::result::Result<(), crate::CliError> {
    let (path, previous) = match args {
        [file] => (file, None),
        [file, option, old] if option == "--against" => (file, Some(old)),
        _ => return Err("usage: jx check NEW.proto [--against OLD.proto]".into()),
    };
    let (package, messages) = load(path)?;
    if let Some(old) = previous {
        let (old_package, old_messages) = load(old)?;
        let start = Pos { line: 1, col: 1 };
        if package != old_package {
            return Err(ModuleError::new(path, start.error("protobuf package changed")).into());
        }
        for before in &old_messages {
            let Some(after) = messages.iter().find(|m| m.name == before.name) else {
                return Err(ModuleError::new(
                    path,
                    start.error(format!("removed protobuf message {}", before.name)),
                )
                .into());
            };
            after
                .compatible(before)
                .map_err(|e| ModuleError::new(path, e))?;
        }
    }
    println!("proto3: {} messages checked", messages.len());
    Ok(())
}
