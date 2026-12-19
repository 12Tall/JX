//! PE32+ console images. The x64 emitter supplies text-relative fixups.
//! The loader resolves RIP-relative imports through the IAT and rebases
//! absolute addresses of the zero-initialized JX frame arena via DIR64.

const BASE: u64 = 0x1_4000_0000;
const PAGE: u32 = 4096;
const FILE: u32 = 512;
const PE: usize = 64;
const OPTIONAL: usize = PE + 24;
const OPTIONAL_SIZE: usize = 240;
const TOO_LARGE: &str = "JX backend: PE image exceeds the 2 GiB limit";
const BAD_SITE: &str = "JX backend: invalid PE fixup";

#[derive(Clone, Copy)]
pub(super) enum Import {
    GetStdHandle,
    WriteFile,
    ExitProcess,
    GetCurrentProcessId,
}

#[derive(Default)]
pub(super) struct Code {
    pub bytes: Vec<u8>,
    // Offset of the disp32 following CALL [RIP+disp32].
    pub imports: Vec<(usize, Import)>,
    // Offset of a MOVABS imm64 and byte distance from the arena base.
    pub pointers: Vec<(usize, u32)>,
}

fn put16(bytes: &mut [u8], at: usize, n: u16) {
    bytes[at..at + 2].copy_from_slice(&n.to_le_bytes());
}
fn put32(bytes: &mut [u8], at: usize, n: u32) {
    bytes[at..at + 4].copy_from_slice(&n.to_le_bytes());
}
fn put64(bytes: &mut [u8], at: usize, n: u64) {
    bytes[at..at + 8].copy_from_slice(&n.to_le_bytes());
}

// One import descriptor plus a null terminator. The two pointer tables
// initially contain identical hint/name RVAs and a trailing null entry.
const DESCRIPTORS: usize = 40;
const LOOKUP: usize = DESCRIPTORS;
const KERNEL32: [(Import, &str); 4] = [
    (Import::GetStdHandle, "GetStdHandle"),
    (Import::WriteFile, "WriteFile"),
    (Import::ExitProcess, "ExitProcess"),
    (Import::GetCurrentProcessId, "GetCurrentProcessId"),
];
const TABLE_SIZE: usize = (KERNEL32.len() + 1) * 8;
const IAT: usize = LOOKUP + TABLE_SIZE;
const DLL: usize = IAT + TABLE_SIZE;

fn imports(rva: u32, count: usize) -> Vec<u8> {
    let mut data = vec![0; DLL];
    put32(&mut data, 0, rva + LOOKUP as u32);
    put32(&mut data, 12, rva + DLL as u32);
    put32(&mut data, 16, rva + IAT as u32);
    data.extend(b"KERNEL32.dll\0");
    for &(import, name) in &KERNEL32[..count] {
        data.resize(data.len().next_multiple_of(2), 0);
        let hint = u64::from(rva) + data.len() as u64;
        for table in [LOOKUP, IAT] {
            put64(&mut data, table + import as usize * 8, hint);
        }
        data.extend([0, 0]); // hint
        data.extend(name.as_bytes());
        data.push(0);
    }
    data
}

impl Code {
    fn check_sites(&self) -> Result<(), &'static str> {
        let mut sites: Vec<_> = self
            .imports
            .iter()
            .map(|&(at, _)| (at, 4))
            .chain(self.pointers.iter().map(|&(at, _)| (at, 8)))
            .collect();
        sites.sort_unstable();
        let mut end = 0;
        for (at, width) in sites {
            let start = at.checked_sub(2).ok_or(BAD_SITE)?;
            end = at
                .checked_add(width)
                .filter(|&n| start >= end && n <= self.bytes.len())
                .ok_or(BAD_SITE)?;
            match (width, &self.bytes[start..at]) {
                (4, [0xff, 0x15]) | (8, [0x48 | 0x49, 0xb8..=0xbf]) => {}
                _ => return Err(BAD_SITE),
            }
        }
        Ok(())
    }

    fn patch(&mut self, rdata: u32, arena: u32, size: u32) -> Result<Vec<u8>, &'static str> {
        self.check_sites()?;
        for &(at, import) in &self.imports {
            let slot = rdata + IAT as u32 + import as u32 * 8;
            let next = PAGE + at as u32 + 4;
            put32(&mut self.bytes, at, slot - next);
        }

        // Each relocation block covers one 4 KiB page and ends at a
        // 4-byte boundary. Type zero is an ignored padding entry.
        self.pointers.sort_unstable();
        let mut reloc = Vec::new();
        for group in self
            .pointers
            .chunk_by(|a, b| a.0 / PAGE as usize == b.0 / PAGE as usize)
        {
            let page = group[0].0 as u32 / PAGE * PAGE;
            reloc.extend((PAGE + page).to_le_bytes());
            let block_size = 8 + (group.len() as u32 * 2).next_multiple_of(4);
            reloc.extend(block_size.to_le_bytes());
            for &(at, offset) in group {
                if offset > size {
                    return Err("JX backend: PE pointer outside frame arena");
                }
                put64(&mut self.bytes, at, BASE + u64::from(arena + offset));
                let entry = 0xa000 | (at as u32 - page) as u16;
                reloc.extend(entry.to_le_bytes());
            }
            reloc.resize(reloc.len().next_multiple_of(4), 0);
        }
        Ok(reloc)
    }
}

fn next_page(start: u32, len: usize) -> Result<u32, &'static str> {
    u32::try_from(len)
        .ok()
        .and_then(|n| start.checked_add(n))
        .and_then(|end| end.checked_next_multiple_of(PAGE))
        .filter(|&end| end < 1 << 31)
        .ok_or(TOO_LARGE)
}

fn section(header: &mut [u8], name: &[u8], rva: u32, size: u32, file_offset: u32, flags: u32) {
    header[..name.len()].copy_from_slice(name);
    put32(header, 8, size);
    put32(header, 12, rva);
    if file_offset != 0 {
        put32(header, 16, size.next_multiple_of(FILE));
        put32(header, 20, file_offset);
    }
    put32(header, 36, flags);
}

pub(super) fn image(mut code: Code, data_bytes: usize) -> Result<Vec<u8>, String> {
    if code.bytes.is_empty() || code.pointers.is_empty() || data_bytes == 0 {
        return Err("JX backend: missing PE code, arena or base relocations".into());
    }
    let rdata = next_page(PAGE, code.bytes.len())?;
    // Leave the last slot zero for programs without processId calls.
    let count = 3 + usize::from(
        code.imports
            .iter()
            .any(|&(_, i)| matches!(i, Import::GetCurrentProcessId)),
    );
    let imports = imports(rdata, count);
    let arena = next_page(rdata, imports.len())?;
    let reloc = next_page(arena, data_bytes)?;
    let fixups = code.patch(rdata, arena, data_bytes as u32)?;
    let image_size = next_page(reloc, fixups.len())?;

    // Raw section offsets are file-aligned. The frame arena takes no
    // file space regardless of the target's recursion budget.
    let text_size = code.bytes.len() as u32;
    let import_size = imports.len() as u32;
    let reloc_size = fixups.len() as u32;
    let import_file = FILE + text_size.next_multiple_of(FILE);
    let reloc_file = import_file + import_size.next_multiple_of(FILE);
    let file_size = reloc_file + reloc_size.next_multiple_of(FILE);
    let mut out = vec![0; FILE as usize];
    out[..2].copy_from_slice(b"MZ");
    put32(&mut out, 60, PE as u32);
    out[PE..PE + 4].copy_from_slice(b"PE\0\0");
    put16(&mut out, PE + 4, 0x8664); // AMD64
    put16(&mut out, PE + 6, 4);
    put16(&mut out, PE + 20, OPTIONAL_SIZE as u16);
    put16(&mut out, PE + 22, 0x22); // executable, large address aware

    let opt = &mut out[OPTIONAL..OPTIONAL + OPTIONAL_SIZE];
    put16(opt, 0, 0x20b);
    put32(opt, 4, import_file - FILE);
    put32(opt, 8, file_size - import_file);
    put32(opt, 12, data_bytes as u32);
    put32(opt, 16, PAGE); // address of entry point
    put32(opt, 20, PAGE); // base of code
    put64(opt, 24, BASE);
    put32(opt, 32, PAGE);
    put32(opt, 36, FILE);
    put16(opt, 40, 6); // OS and subsystem version 6.0
    put16(opt, 48, 6);
    put32(opt, 56, image_size);
    put32(opt, 60, FILE);
    put16(opt, 68, 3); // Windows console
    put16(opt, 70, 0x160); // high entropy VA, dynamic base, NX
    for offset in [72, 88] {
        put64(opt, offset, 1 << 20); // stack and heap reserve
        put64(opt, offset + 8, u64::from(PAGE));
    }
    put32(opt, 108, 16);
    for (index, address, size) in [
        (1, rdata, DESCRIPTORS as u32),
        (5, reloc, reloc_size),
        (12, rdata + IAT as u32, (count as u32 + 1) * 8),
    ] {
        put32(opt, 112 + 8 * index, address);
        put32(opt, 116 + 8 * index, size);
    }

    let sections = &mut out[OPTIONAL + OPTIONAL_SIZE..];
    section(sections, b".text", PAGE, text_size, FILE, 0x6000_0020);
    section(
        &mut sections[40..],
        b".rdata",
        rdata,
        import_size,
        import_file,
        0x4000_0040,
    );
    section(
        &mut sections[80..],
        b".bss",
        arena,
        data_bytes as u32,
        0,
        0xc000_0080,
    );
    section(
        &mut sections[120..],
        b".reloc",
        reloc,
        reloc_size,
        reloc_file,
        0x4200_0040,
    );
    out.extend(code.bytes);
    out.resize(import_file as usize, 0);
    out.extend(imports);
    out.resize(reloc_file as usize, 0);
    out.extend(fixups);
    out.resize(file_size as usize, 0);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read32(data: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
    }

    fn sample() -> Code {
        Code {
            bytes: vec![0x49, 0xb9, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0x15, 0, 0, 0, 0],
            imports: vec![(12, Import::ExitProcess)],
            pointers: vec![(2, 0)],
        }
    }

    #[test]
    fn entry_references_arena_and_named_import_through_iat() {
        let exe = image(sample(), 8193).unwrap();
        assert_eq!(exe.len(), 2048);
        let opt = &exe[OPTIONAL..];
        let sections = &opt[240..];
        let text = read32(sections, 20) as usize;
        let rdata = read32(sections, 40 + 20) as usize;
        let arena = read32(sections, 80 + 12);
        assert_eq!(read32(sections, 80 + 16), 0);
        assert_eq!(read32(opt, 56), 7 * PAGE);
        assert_eq!(read32(opt, 16), PAGE);
        let target = PAGE + 16 + read32(&exe, text + 12);
        // Follow CALL -> IAT -> hint/name, independent of the preferred base.
        let file = |rva| rdata + (rva - read32(sections, 40 + 12)) as usize;
        let hint = file(read32(&exe, file(target)));
        assert_eq!(&exe[hint..hint + 14], b"\0\0ExitProcess\0");
        let pointer = u64::from_le_bytes(exe[text + 2..text + 10].try_into().unwrap());
        assert_eq!(pointer, BASE + u64::from(arena));
    }

    #[test]
    fn dir64_groups_are_sorted_page_relative_and_padded() {
        let mut code = sample();
        code.bytes.resize(4112, 0);
        for at in [4102, 18] {
            code.bytes[at - 2..at].copy_from_slice(&[0x48, 0xb8]);
            code.pointers.push((at, 4096));
        }
        let exe = image(code, 4096).unwrap();
        let opt = &exe[OPTIONAL..];
        let reloc = read32(opt, 240 + 120 + 20) as usize;
        assert_eq!(read32(opt, 116 + 5 * 8), 24);
        // Two entries on the first page, one and a padding entry on the next.
        for (i, word) in [PAGE, 12, 0xa012_a002, 2 * PAGE, 12, 0xa006]
            .into_iter()
            .enumerate()
        {
            assert_eq!(read32(&exe, reloc + i * 4), word);
        }
    }

    #[test]
    fn invalid_sites_and_unrepresentable_images_are_rejected() {
        for at in [0, 1, 2, 11, 13, 16, usize::MAX] {
            let mut code = sample();
            code.imports[0].0 = at;
            assert!(image(code, 4096).is_err());
        }
        let mut code = sample();
        code.pointers.push((2, 0));
        assert!(image(code, 4096).is_err());
        let mut code = sample();
        code.pointers[0].1 = 4097;
        assert!(image(code, 4096).is_err());
        for size in [0, 0x7fff_d000, usize::MAX] {
            assert!(image(sample(), size).is_err());
        }
    }
}
