//! Fixed-signature SysV AMD64 imports for the optional C ABI fixture.
//! The compiler inspects bytes only. It never loads a target library.
mod dynamic;
mod object;

use super::report::{LinkRecord, LinkedSymbol};
use super::{elf::MemoryMap, ir, x64::Code};
use crate::{CliError, module::ModuleError, stdlib::Builtin};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Symbol {
    Mix,
    Sum,
}

impl Symbol {
    fn name(self) -> &'static str {
        match self {
            Self::Mix => "jx_probe_mix",
            Self::Sum => "jx_probe_sum",
        }
    }

    fn missing(self, program: &ir::Program<'_>, path: &str) -> CliError {
        let message = format!(
            "JX backend: x86_64-linux: undefined symbol '{}' in {path}",
            self.name()
        );
        let builtin = match self {
            Self::Mix => Builtin::ProbeMix,
            Self::Sum => Builtin::ProbeSum,
        };
        for (id, function) in program.functions.iter().enumerate() {
            let mut source = id;
            for (pos, op) in &function.ops {
                match op {
                    ir::Op::Source(module) => source = module.unwrap_or(id),
                    ir::Op::Builtin(_, b, _) | ir::Op::DeferBuiltin(_, b, _, _)
                        if *b == builtin =>
                    {
                        return ModuleError::new(program.sources[source], pos.error(message))
                            .into();
                    }
                    _ => {}
                }
            }
        }
        message.into()
    }
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    const MAX_INPUT: u64 = 32 * 1024 * 1024;
    let file = crate::host::file::open_read(path).map_err(|e| e.to_string())?;
    let mut data = Vec::new();
    let result = crate::host::file::regular(&file).and_then(|regular| {
        if !regular {
            return Err(std::io::Error::other("expected a regular link input"));
        }
        (&file).take(MAX_INPUT + 1).read_to_end(&mut data)
    });
    result
        .and(crate::host::file::close(file))
        .map_err(|e| e.to_string())?;
    if data.len() as u64 > MAX_INPUT {
        return Err("link input exceeds 32 MiB".into());
    }
    Ok(data)
}

fn patch(bytes: &mut [u8], at: usize, target: usize) -> Result<(), String> {
    let delta = i32::try_from(target as i64 - (at + 4) as i64)
        .map_err(|_| "JX backend: external call displacement out of range")?;
    bytes[at..at + 4].copy_from_slice(&delta.to_le_bytes());
    Ok(())
}

pub(super) fn image(
    map: MemoryMap,
    mut code: Code,
    data_bytes: usize,
    option: Option<&str>,
    program: &ir::Program<'_>,
) -> Result<(Vec<u8>, LinkRecord), CliError> {
    let needed: BTreeSet<_> = code.probe_calls.iter().map(|&(_, s)| s).collect();
    // Resolve the built-in object through exactly the same ELF reader as
    // --link-static. An explicit input must supply every referenced symbol.
    let input;
    let (name, bytes, library, shown): (_, &[u8], _, _) = if let Some(option) = option {
        let (mode, name) = option.split_once('=').ok_or("invalid link option")?;
        let path = std::fs::canonicalize(name).map_err(|e| format!("link input '{name}': {e}"))?;
        input = read(&path).map_err(|e| format!("link input '{name}': {e}"))?;
        let shown = path.display().to_string();
        (
            name,
            &input,
            (mode == "--link-shared").then_some(path),
            shown,
        )
    } else {
        (
            "bundled probe.o",
            include_bytes!(concat!(env!("OUT_DIR"), "/probe.o")),
            None,
            "bundled probe.o".to_string(),
        )
    };
    let definitions = object::resolve(bytes, library.is_some(), &needed)
        .map_err(|e| format!("link input '{name}': {e}"))?;
    for symbol in &needed {
        if !definitions.contains_key(symbol) {
            return Err(symbol.missing(program, name));
        }
    }
    let record = LinkRecord {
        input: shown,
        kind: if library.is_some() {
            "shared library"
        } else if bytes.starts_with(b"!<arch>\n") {
            "archive"
        } else {
            "object"
        },
        shared: library.is_some(),
        symbols: definitions
            .iter()
            .map(|(symbol, d)| LinkedSymbol {
                name: symbol.name(),
                member: d.member.clone(),
                code: d.section.to_vec(),
            })
            .collect(),
        needed: library.as_ref().map(|p| p.display().to_string()),
    };
    if let Some(path) = library {
        return Ok((
            dynamic::image(map, code, data_bytes, &path, &needed)?,
            record,
        ));
    }

    // Keep local intra-section displacements intact. Align the actual memory
    // address, accounting for the ELF header and any zero-fill segment.
    let start = MemoryMap::code_offset(data_bytes);
    code.finish_services(map.text + start as u64)?;
    let mut sections = BTreeMap::new();
    let mut targets = BTreeMap::new();
    for (symbol, definition) in definitions {
        let base = *sections
            .entry(definition.section.as_ptr())
            .or_insert_with(|| {
                let base =
                    (start + code.bytes.len()).next_multiple_of(definition.alignment) - start;
                code.bytes.resize(base, 0x90);
                code.bytes.extend_from_slice(definition.section);
                base
            });
        targets.insert(symbol, base + definition.offset);
    }
    for (at, symbol) in code.probe_calls {
        code.bytes[at - 2..at].copy_from_slice(&[0x90, 0xe8]);
        patch(&mut code.bytes, at, targets[&symbol])?;
    }
    Ok((map.image(&code.bytes, data_bytes)?, record))
}
