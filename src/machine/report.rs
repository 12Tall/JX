//! Build half of the trust boundary (`jx build --trust-report=FILE`). The
//! dynamic dependencies are read back from the finished image and must agree
//! with what the link step says it did, or nothing is published.
use super::ir;
use crate::diagnostic::write_quoted;
use crate::stdlib::Builtin;
use std::collections::BTreeMap;
use std::fmt::Write;

/// What the static or dynamic link step actually used for the C ABI fixture.
pub(super) struct LinkRecord {
    pub input: String,
    pub kind: &'static str, // "object", "archive" or "shared library"
    pub shared: bool,
    pub symbols: Vec<LinkedSymbol>,
    pub needed: Option<String>,
}

pub(super) struct LinkedSymbol {
    pub name: &'static str,
    pub member: Option<String>,
    // The copied code section, to confirm a static definition is in the image.
    pub code: Vec<u8>,
}

#[derive(Default)]
struct Dynamic {
    interpreter: Option<String>,
    needed: Vec<String>,
    imports: Vec<(String, Vec<String>)>,
}

/// Builtins that leave the runtime, as lowered for this target.
pub(super) fn services(program: &ir::Program<'_>) -> BTreeMap<&'static str, &'static str> {
    let mut out = BTreeMap::new();
    for f in &program.functions {
        for (_, op) in &f.ops {
            if let ir::Op::Builtin(_, b, _) | ir::Op::DeferBuiltin(_, b, _, _) = op
                && let Some(kind) = b.trust()
            {
                out.insert(Builtin::name(*b), kind);
            }
        }
    }
    out
}

fn get(b: &[u8], at: usize, n: usize) -> Result<&[u8], String> {
    b.get(at..)
        .and_then(|t| t.get(..n))
        .ok_or_else(|| "truncated image".into())
}
fn u16_at(b: &[u8], at: usize) -> Result<usize, String> {
    Ok(u16::from_le_bytes(get(b, at, 2)?.try_into().unwrap()) as usize)
}
fn u32_at(b: &[u8], at: usize) -> Result<usize, String> {
    Ok(u32::from_le_bytes(get(b, at, 4)?.try_into().unwrap()) as usize)
}
fn u64_at(b: &[u8], at: usize) -> Result<usize, String> {
    usize::try_from(u64::from_le_bytes(get(b, at, 8)?.try_into().unwrap()))
        .map_err(|_| "image offset out of range".into())
}
fn c_string(b: &[u8], at: usize) -> Result<String, String> {
    let tail = b.get(at..).ok_or("truncated image string")?;
    let end = tail
        .iter()
        .position(|&c| c == 0)
        .ok_or("unterminated image string")?;
    String::from_utf8(tail[..end].to_vec()).map_err(|_| "invalid image string".into())
}

fn elf(image: &[u8]) -> Result<Dynamic, String> {
    let (phoff, phsize, phnum) = (
        u64_at(image, 0x20)?,
        u16_at(image, 0x36)?,
        u16_at(image, 0x38)?,
    );
    let mut loads = vec![];
    let mut dynamic = None;
    let mut out = Dynamic::default();
    for i in 0..phnum {
        let h = get(image, phoff + i * phsize, 56)?;
        let (offset, vaddr, size) = (u64_at(h, 8)?, u64_at(h, 16)?, u64_at(h, 32)?);
        match u32_at(h, 0)? {
            1 => loads.push((vaddr, offset, size)),
            2 => dynamic = Some((offset, size)),
            3 => out.interpreter = Some(c_string(get(image, offset, size)?, 0)?),
            _ => {}
        }
    }
    let Some((offset, size)) = dynamic else {
        return Ok(out);
    };
    let file = |addr: usize| {
        loads
            .iter()
            .find(|&&(v, _, n)| addr >= v && addr - v < n)
            .map(|&(v, o, _)| o + addr - v)
            .ok_or_else(|| "dynamic address outside PT_LOAD".to_string())
    };
    let mut needed = vec![];
    let mut strings = None;
    for entry in get(image, offset, size)?.as_chunks::<16>().0 {
        match (u64_at(entry, 0)?, u64_at(entry, 8)?) {
            (0, _) => break,
            (1, name) => needed.push(name),
            (5, addr) => strings = Some(file(addr)?),
            _ => {}
        }
    }
    let strings = strings.ok_or("PT_DYNAMIC without DT_STRTAB")?;
    for name in needed {
        out.needed.push(c_string(image, strings + name)?);
    }
    Ok(out)
}

fn pe(image: &[u8]) -> Result<Dynamic, String> {
    let header = u32_at(image, 0x3c)?;
    let coff = header + 4;
    let sections = u16_at(image, coff + 2)?;
    let optional = coff + 20;
    let table = optional + u16_at(image, coff + 16)?;
    let file = |rva: usize| -> Result<usize, String> {
        for i in 0..sections {
            let s = table + i * 40;
            let (size, start, raw) = (
                u32_at(image, s + 8)?,
                u32_at(image, s + 12)?,
                u32_at(image, s + 20)?,
            );
            if rva >= start && rva - start < size {
                return Ok(raw + rva - start);
            }
        }
        Err("import address outside every section".into())
    };
    let mut out = Dynamic::default();
    let imports = u32_at(image, optional + 120)?;
    if imports == 0 {
        return Ok(out);
    }
    let mut at = file(imports)?;
    loop {
        let (lookup, name, first) = (
            u32_at(image, at)?,
            u32_at(image, at + 12)?,
            u32_at(image, at + 16)?,
        );
        if lookup == 0 && name == 0 {
            break;
        }
        // Without a separate lookup table, the unbound IAT names the imports.
        let lookup = if lookup == 0 { first } else { lookup };
        let mut functions = vec![];
        let mut thunk = file(lookup)?;
        loop {
            let entry = u64_at(image, thunk)?;
            if entry == 0 {
                break;
            }
            if entry >> 63 != 0 {
                return Err("ordinal imports are not expected".into());
            }
            functions.push(c_string(image, file(entry)? + 2)?);
            thunk += 8;
        }
        out.imports.push((c_string(image, file(name)?)?, functions));
        at += 20;
    }
    Ok(out)
}

fn read(image: &[u8]) -> Result<Dynamic, String> {
    if image.starts_with(b"\x7fELF\x02\x01") {
        elf(image)
    } else if image.starts_with(b"MZ") {
        pe(image)
    } else {
        Err("unrecognized image format".into())
    }
}

// The record states only what the image shows. A disagreement means the
// link step and the writer diverged, so the build fails instead.
fn verify(seen: &Dynamic, link: Option<&LinkRecord>, image: &[u8]) -> Result<(), String> {
    let shared = link.filter(|l| l.shared);
    let expected: Vec<_> = shared.and_then(|l| l.needed.clone()).into_iter().collect();
    if seen.needed != expected || seen.interpreter.is_some() != shared.is_some() {
        return Err("dynamic dependencies in the image differ from the link record".into());
    }
    for symbol in link.filter(|l| !l.shared).iter().flat_map(|l| &l.symbols) {
        if !image.windows(symbol.code.len()).any(|w| w == symbol.code) {
            return Err(format!(
                "code for '{}' is missing from the image",
                symbol.name
            ));
        }
    }
    Ok(())
}

fn quoted(out: &mut String, s: &str) {
    write_quoted(out, s).unwrap();
}

fn list(out: &mut String, items: &[String]) {
    out.push('[');
    for (i, s) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        quoted(out, s);
    }
    out.push(']');
}

pub(super) fn render(
    source: &str,
    platform: &str,
    services: &BTreeMap<&'static str, &'static str>,
    link: Option<&LinkRecord>,
    image: &[u8],
) -> Result<String, String> {
    let seen = read(image).map_err(|e| format!("trust report: {e}"))?;
    verify(&seen, link, image).map_err(|e| format!("trust report: {e}"))?;
    let mut out = String::from("{\n  \"version\": 1,\n  \"source\": ");
    quoted(&mut out, source);
    out.push_str(",\n  \"platform\": ");
    quoted(&mut out, platform);
    out.push_str(",\n  \"backend\": \"jx\",\n  \"services\": [");
    for (i, (name, kind)) in services.iter().enumerate() {
        out.push_str(if i > 0 { ",\n    " } else { "\n    " });
        out.push_str("{\"name\": ");
        quoted(&mut out, name);
        out.push_str(", \"boundary\": ");
        quoted(&mut out, kind);
        out.push('}');
    }
    out.push_str(if services.is_empty() {
        "],\n"
    } else {
        "\n  ],\n"
    });
    out.push_str("  \"link\": ");
    match link {
        None => out.push_str("null"),
        Some(l) => {
            out.push_str("{\n    \"input\": ");
            quoted(&mut out, &l.input);
            write!(
                out,
                ",\n    \"kind\": \"{}\",\n    \"mode\": \"{}\",\n    \"symbols\": [",
                l.kind,
                if l.shared { "shared" } else { "static" }
            )
            .unwrap();
            for (i, s) in l.symbols.iter().enumerate() {
                out.push_str(if i > 0 { ", " } else { "" });
                out.push_str("{\"name\": ");
                quoted(&mut out, s.name);
                out.push_str(", \"member\": ");
                match &s.member {
                    Some(m) => quoted(&mut out, m),
                    None => out.push_str("null"),
                }
                out.push('}');
            }
            out.push_str("]\n  }");
        }
    }
    out.push_str(",\n  \"dynamic\": {\n    \"interpreter\": ");
    match &seen.interpreter {
        Some(i) => quoted(&mut out, i),
        None => out.push_str("null"),
    }
    out.push_str(",\n    \"needed\": ");
    list(&mut out, &seen.needed);
    out.push_str(",\n    \"imports\": [");
    for (i, (library, functions)) in seen.imports.iter().enumerate() {
        out.push_str(if i > 0 { ", " } else { "" });
        out.push_str("{\"library\": ");
        quoted(&mut out, library);
        out.push_str(", \"functions\": ");
        list(&mut out, functions);
        out.push('}');
    }
    out.push_str("]\n  }\n}\n");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(shared: bool, code: &[u8]) -> LinkRecord {
        LinkRecord {
            input: "probe".into(),
            kind: if shared { "shared library" } else { "object" },
            shared,
            symbols: vec![LinkedSymbol {
                name: "jx_probe_mix",
                member: None,
                code: code.to_vec(),
            }],
            needed: shared.then(|| "/lib/probe.so".into()),
        }
    }

    #[test]
    fn a_record_that_disagrees_with_the_image_is_rejected() {
        let image = b"....\x90\x91\x92....";
        let none = Dynamic::default();
        assert!(verify(&none, None, image).is_ok());
        assert!(verify(&none, Some(&record(false, b"\x90\x91\x92")), image).is_ok());
        let missing = verify(&none, Some(&record(false, b"\x90\x93")), image).unwrap_err();
        assert!(
            missing.contains("code for 'jx_probe_mix' is missing"),
            "{missing}"
        );
        // A shared record needs exactly its DT_NEEDED entry and a loader.
        let shared = record(true, b"");
        let loaded = Dynamic {
            interpreter: Some("/lib64/ld-linux-x86-64.so.2".into()),
            needed: vec!["/lib/probe.so".into()],
            imports: vec![],
        };
        assert!(verify(&loaded, Some(&shared), image).is_ok());
        for seen in [
            Dynamic {
                interpreter: loaded.interpreter.clone(),
                ..Dynamic::default()
            },
            Dynamic {
                needed: loaded.needed.clone(),
                ..Dynamic::default()
            },
        ] {
            assert!(verify(&seen, Some(&shared), image).is_err());
        }
        assert!(verify(&loaded, None, image).is_err());
    }

    #[test]
    fn unknown_image_formats_are_not_described() {
        assert!(read(b"\0asm").is_err_and(|e| e.contains("unrecognized")));
    }
}
