//! Bounded ELF64 and regular Unix archive reader. Static definitions must
//! live in complete executable sections that need no linker relocations.
use super::{BTreeMap, BTreeSet, Symbol};

pub(super) struct Definition<'a> {
    pub section: &'a [u8],
    pub offset: usize,
    pub alignment: usize,
    // Archive member that supplied the symbol, for the trust report only.
    pub member: Option<String>,
}

type Definitions<'a> = BTreeMap<Symbol, Definition<'a>>;
type Result<T> = std::result::Result<T, String>;

// All header offsets below are relative to a previously bounded fixed-size
// record. Variable-sized file offsets are checked before creating a slice.
fn half(b: &[u8], at: usize) -> usize {
    u16::from_le_bytes(b[at..at + 2].try_into().unwrap()) as usize
}
fn word(b: &[u8], at: usize) -> usize {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize
}
fn wide(b: &[u8], at: usize) -> usize {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap()) as usize
}
fn region(b: &[u8], at: usize, size: usize) -> Result<&[u8]> {
    b.get(at..)
        .and_then(|tail| tail.get(..size))
        .ok_or_else(|| "truncated ELF region".into())
}

pub(super) fn resolve<'a>(
    input: &'a [u8],
    shared: bool,
    needed: &BTreeSet<Symbol>,
) -> Result<Definitions<'a>> {
    let mut found = BTreeMap::new();
    if let Some(mut rest) = input.strip_prefix(b"!<arch>\n") {
        if shared {
            return Err("expected an ELF shared library, got an archive".into());
        }
        // Skip GNU archive metadata. Member names are not used for binding,
        // only reported: GNU short names end in '/', long ones index '//'.
        let mut long_names: &[u8] = &[];
        while !rest.is_empty() {
            let header = rest.get(..60).ok_or("truncated archive header")?;
            if &header[58..] != b"`\n" {
                return Err("invalid archive header".into());
            }
            let size: usize = std::str::from_utf8(&header[48..58])
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .ok_or("invalid archive member size")?;
            let member = rest[60..].get(..size).ok_or("truncated archive member")?;
            if header.starts_with(b"// ") {
                long_names = member;
            } else if !header.starts_with(b"/ ") && !header.starts_with(b"/SYM64/ ") {
                let field = String::from_utf8_lossy(&header[..16]);
                let field = field.trim_end();
                let name = match field
                    .strip_prefix('/')
                    .and_then(|n| n.parse::<usize>().ok())
                {
                    Some(at) => long_names
                        .get(at..)
                        .and_then(|t| t.split(|&c| c == b'\n').next())
                        .map(|n| String::from_utf8_lossy(n).trim_end_matches('/').to_string()),
                    None => Some(field.trim_end_matches('/').to_string()),
                };
                inspect(member, false, needed, &mut found, name)?;
            }
            rest = rest
                .get(60 + size + (size & 1)..)
                .ok_or("missing archive padding")?;
        }
    } else {
        inspect(input, shared, needed, &mut found, None)?;
    }
    Ok(found)
}

fn inspect<'a>(
    file: &'a [u8],
    shared: bool,
    needed: &BTreeSet<Symbol>,
    found: &mut Definitions<'a>,
    member: Option<String>,
) -> Result<()> {
    if file.len() < 64
        || !file.starts_with(b"\x7fELF\x02\x01\x01")
        || !matches!(file[7], 0 | 3)
        || half(file, 18) != 62
        || word(file, 20) != 1
        || half(file, 52) != 64
    {
        return Err("expected a little-endian x86_64-linux ELF64 input".into());
    }
    if half(file, 16) != if shared { 3 } else { 1 } {
        return Err(if shared {
            "expected ET_DYN shared library"
        } else {
            "expected ET_REL object or archive"
        }
        .into());
    }
    let segments = if shared {
        let headers = region(file, wide(file, 32), 56 * half(file, 56))?;
        if half(file, 54) != 56
            || !headers.as_chunks::<56>().0.iter().any(|h| word(h, 0) == 2)
            || headers.as_chunks::<56>().0.iter().any(|h| word(h, 0) == 3)
        {
            return Err("expected a shared library with PT_DYNAMIC and no PT_INTERP".into());
        }
        headers
    } else {
        &[]
    };
    let count = half(file, 60);
    if half(file, 58) != 64 || count == 0 {
        return Err("missing or unsupported ELF section table".into());
    }
    let headers = region(file, wide(file, 40), 64 * count)?;
    let section = |index: usize| region(headers, index * 64, 64);
    let contents = |h: &[u8]| region(file, wide(h, 24), wide(h, 32));
    let mut tables = headers
        .as_chunks::<64>()
        .0
        .iter()
        .filter(|h| word(*h, 4) == if shared { 11 } else { 2 });
    let table = tables.next().ok_or("missing ELF symbol table")?;
    if tables.next().is_some() || wide(table, 56) != 24 || !wide(table, 32).is_multiple_of(24) {
        return Err("invalid ELF symbol table".into());
    }
    let names = section(word(table, 40))?;
    if word(names, 4) != 3 {
        return Err("expected a symbol string table".into());
    }
    let strings = contents(names)?;
    if shared {
        verify_dynamic_tables(file, segments, table, names)?;
    }
    let versions = headers
        .as_chunks::<64>()
        .0
        .iter()
        .find(|h| word(*h, 4) == 0x6fff_ffff) // SHT_GNU_versym
        .map(|h| contents(h))
        .transpose()?;
    for (number, entry) in contents(table)?.as_chunks::<24>().0.iter().enumerate() {
        // STB_GLOBAL, STT_FUNC, default or protected visibility, defined here.
        let index = half(entry, 6);
        if entry[4] != 0x12 || !matches!(entry[5] & 3, 0 | 3) || index == 0 {
            continue;
        }
        let name = strings
            .get(word(entry, 0)..)
            .ok_or("invalid ELF symbol name offset")?;
        let Some(&symbol) = needed.iter().find(|s| {
            name.strip_prefix(s.name().as_bytes())
                .is_some_and(|tail| tail.first() == Some(&0))
        }) else {
            continue;
        };
        if shared && let Some(versions) = versions {
            // The generated executable requests an unversioned default symbol.
            let version = half(region(versions, number * 2, 2)?, 0);
            if version == 0 || version & 0x8000 != 0 {
                continue;
            }
        }
        let h = section(index)?;
        if shared && !mapped(segments, h, 5) {
            return Err(format!("{} is outside executable PT_LOAD", symbol.name()));
        }
        let flags = wide(h, 8);
        if word(h, 4) != 1 || flags & 7 != 6 || flags & 0x800 != 0 {
            return Err(format!(
                "{} requires an allocated, read-only executable section",
                symbol.name()
            ));
        }
        let body = contents(h)?;
        let address = wide(entry, 8);
        let offset = if shared {
            address
                .checked_sub(wide(h, 16))
                .ok_or("invalid symbol address")?
        } else {
            address
        };
        let size = wide(entry, 16);
        if size == 0 || region(body, offset, size).is_err() {
            return Err(format!("invalid size or address for '{}'", symbol.name()));
        }
        let alignment = wide(h, 48).max(1);
        if !alignment.is_power_of_two() || (!shared && alignment > 4096) {
            return Err("unsupported ELF code alignment".into());
        }
        if !shared
            && headers.as_chunks::<64>().0.iter().any(|rel| {
                matches!(word(rel, 4), 4 | 9) && word(rel, 44) == index && wide(rel, 32) != 0
            })
        {
            return Err(format!(
                "unsupported static relocation in section for '{}'",
                symbol.name()
            ));
        }
        if found
            .insert(
                symbol,
                Definition {
                    section: body,
                    offset,
                    alignment,
                    member: member.clone(),
                },
            )
            .is_some()
        {
            return Err(format!("duplicate definition of '{}'", symbol.name()));
        }
    }
    Ok(())
}

// Section addresses used for discovery must agree with the file-backed
// PT_LOAD ranges that the runtime loader will actually map.
fn mapped(segments: &[u8], section: &[u8], flags: usize) -> bool {
    segments.as_chunks::<56>().0.iter().any(|p| {
        if word(p, 0) != 1 || word(p, 4) & flags != flags {
            return false;
        }
        let Some(start) = wide(section, 24).checked_sub(wide(p, 8)) else {
            return false;
        };
        wide(p, 16).checked_add(start) == Some(wide(section, 16))
            && start
                .checked_add(wide(section, 32))
                .is_some_and(|end| end <= wide(p, 32) && end <= wide(p, 40))
    })
}

fn verify_dynamic_tables(file: &[u8], segments: &[u8], symbols: &[u8], names: &[u8]) -> Result<()> {
    let dynamic = segments
        .as_chunks::<56>()
        .0
        .iter()
        .find(|p| word(*p, 0) == 2)
        .ok_or("missing PT_DYNAMIC")?;
    let entries = region(file, wide(dynamic, 8), wide(dynamic, 32))?;
    if !entries.len().is_multiple_of(16)
        || !entries.as_chunks::<16>().0.iter().any(|e| wide(e, 0) == 0)
    {
        return Err("invalid or unterminated ELF dynamic table".into());
    }
    let value = |tag| {
        entries
            .as_chunks::<16>()
            .0
            .iter()
            .take_while(|e| wide(*e, 0) != 0)
            .find(|e| wide(*e, 0) == tag)
            .map(|e| wide(e, 8))
    };
    // A PIE linked with --no-dynamic-linker is also ET_DYN and has no
    // PT_INTERP. The loader still rejects it as a DT_NEEDED dependency.
    const DT_FLAGS_1: usize = 0x6fff_fffb;
    const DF_1_PIE: usize = 0x0800_0000;
    if value(DT_FLAGS_1).unwrap_or(0) & DF_1_PIE != 0 {
        return Err("expected a shared library, got a PIE executable".into());
    }
    if !mapped(segments, symbols, 4)
        || !mapped(segments, names, 4)
        || value(5) != Some(wide(names, 16))
        || value(6) != Some(wide(symbols, 16))
        || value(10) != Some(wide(names, 32))
        || value(11) != Some(24)
        || (value(4).is_none() && value(0x6fff_fef5).is_none())
    {
        return Err("inconsistent ELF dynamic symbol or string table".into());
    }
    Ok(())
}
