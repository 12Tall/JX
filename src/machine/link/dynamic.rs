//! Linux x86-64 ET_EXEC with one explicit DT_NEEDED dependency. The loader
//! fills a separate GOT before entry. No lazy PLT, text relocation or RPATH.
use super::{BTreeSet, Code, MemoryMap, Path, Symbol, patch};
use std::os::unix::ffi::OsStrExt;

const PAGE: usize = 4096;
const INTERP: &[u8] = b"/lib64/ld-linux-x86-64.so.2\0";

fn words(out: &mut Vec<u8>, values: &[u64]) {
    for value in values {
        out.extend(value.to_le_bytes());
    }
}

fn align(out: &mut Vec<u8>, boundary: usize) -> usize {
    out.resize(out.len().next_multiple_of(boundary), 0);
    out.len()
}

pub(super) fn image(
    map: MemoryMap,
    mut code: Code,
    data_bytes: usize,
    library: &Path,
    needed: &BTreeSet<Symbol>,
) -> Result<Vec<u8>, String> {
    let path = library.as_os_str().as_bytes();
    if !library.is_absolute() || path.contains(&b'$') {
        return Err("DT_NEEDED requires an absolute path without loader tokens".into());
    }
    let headers = 7 + u16::from(data_bytes != 0);
    let interp = 64 + usize::from(headers) * 56;
    let mut file = vec![0; interp];
    file.extend(INTERP);
    let addr = |offset: usize| map.text + offset as u64;

    let strings = file.len();
    file.push(0);
    file.extend(path);
    file.push(0);
    let mut names = Vec::new();
    for symbol in needed {
        names.push((file.len() - strings) as u32);
        file.extend(symbol.name().as_bytes());
        file.push(0);
    }
    let strsz = file.len() - strings;

    let symbols = align(&mut file, 8);
    file.extend([0; 24]); // STN_UNDEF
    for name in names {
        file.extend(name.to_le_bytes());
        file.extend([0x12, 0, 0, 0]); // STB_GLOBAL | STT_FUNC, SHN_UNDEF
        file.extend([0; 16]);
    }
    // SysV hash table with a single bucket and at most two symbols.
    let hash = file.len();
    let count = needed.len() as u32;
    for value in [1, count + 1, 1, 0].into_iter().chain(2..=count).chain([0]) {
        file.extend(value.to_le_bytes());
    }
    let rela = align(&mut file, 8);
    let relasz = needed.len() * 24;
    file.resize(rela + relasz, 0);
    let entry = align(&mut file, 16);
    code.finish_json_reader(addr(entry))?;
    file.extend(code.bytes);
    let text_end = file.len();

    // The GOT and dynamic table share one writable page which becomes
    // read-only after relocation. JX arena pages remain writable separately.
    let got = align(&mut file, PAGE);
    file.resize(got + needed.len() * 8, 0);
    for (index, _) in needed.iter().enumerate() {
        let at = rela + index * 24;
        file[at..at + 8].copy_from_slice(&addr(got + index * 8).to_le_bytes());
        let info = (((index + 1) as u64) << 32) | 6; // R_X86_64_GLOB_DAT
        file[at + 8..at + 16].copy_from_slice(&info.to_le_bytes());
    }
    for (at, symbol) in code.probe_calls {
        let index = needed
            .iter()
            .position(|s| *s == symbol)
            .expect("collected symbol");
        patch(&mut file, entry + at, got + index * 8)?;
    }
    let dynamic = file.len();
    for (tag, value) in [
        (1, 1), // DT_NEEDED at string offset one
        (4, addr(hash)),
        (5, addr(strings)),
        (6, addr(symbols)),
        (7, addr(rela)),
        (8, relasz as u64),
        (9, 24),
        (10, strsz as u64),
        (11, 24),
        (0, 0),
    ] {
        words(&mut file, &[tag, value]);
    }
    let dynsz = file.len() - dynamic;
    let writable = file.len() - got;
    map.validate((got + PAGE) as u64, data_bytes, PAGE as u64)?;

    let mut h = Vec::with_capacity(interp);
    h.extend(b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0");
    h.extend([2, 0, 62, 0, 1, 0, 0, 0]); // ET_EXEC, EM_X86_64
    words(&mut h, &[addr(entry), 64, 0]);
    h.extend([0, 0, 0, 0, 64, 0, 56, 0]);
    h.extend(headers.to_le_bytes());
    h.extend([0; 6]);
    let mut segment = |kind: u32,
                       flags: u32,
                       offset: usize,
                       va: u64,
                       size: usize,
                       memory: usize,
                       alignment: u64| {
        h.extend(kind.to_le_bytes());
        h.extend(flags.to_le_bytes());
        words(
            &mut h,
            &[offset as u64, va, va, size as u64, memory as u64, alignment],
        );
    };
    segment(6, 4, 64, addr(64), interp - 64, interp - 64, 8); // PHDR
    segment(3, 4, interp, addr(interp), INTERP.len(), INTERP.len(), 1);
    segment(1, 5, 0, map.text, text_end, text_end, PAGE as u64);
    segment(1, 6, got, addr(got), writable, PAGE, PAGE as u64);
    if data_bytes != 0 {
        segment(1, 6, 0, map.data, 0, data_bytes, PAGE as u64);
    }
    segment(2, 6, dynamic, addr(dynamic), dynsz, dynsz, 8);
    segment(0x6474e552, 4, got, addr(got), writable, PAGE, 1); // GNU_RELRO
    segment(0x6474e551, 6, 0, 0, 0, 0, 16); // GNU_STACK
    file[..interp].copy_from_slice(&h);
    Ok(file)
}
