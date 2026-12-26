//! QEMU virt firmware layout. The ELF retains symbols and run addresses for
//! inspection. Only the two PT_LOAD file ranges go into flash, at p_paddr.
pub(super) const UART: u32 = 0x0900_0000;
pub(super) const RESULT: u32 = 0x4010_0000;
pub(super) const DATA: u32 = 0x4010_1000;
pub(super) const BSS: u32 = DATA + 16;
pub(super) const STACK_BASE: u32 = 0x4020_0000;
pub(super) const STACK_TOP: u32 = 0x4021_0000;
pub(super) const INITIAL: u32 = 40;

const UART_BYTES: u32 = 4096;
const FLASH_BYTES: u32 = 1 << 20;
const RAM_START: u32 = 0x4000_0000;
const RAM_END: u32 = RAM_START + (128 << 20);
const RESERVED: u32 = 1 << 20;
const DATA_BYTES: u32 = 16;
pub(super) const BSS_BYTES: u32 = 16 + 4096;
const RESULT_BYTES: u32 = 64;
const STACK_BYTES: u32 = STACK_TOP - STACK_BASE;
pub(super) const VECTORS: u32 = 0x800;
const TEXT_OFFSET: u64 = 0x800;
const OVERFLOW: &str = "virt: image address overflow";

pub(super) fn data_load(word_count: usize) -> Result<u32, String> {
    u32::try_from(word_count)
        .ok()
        .and_then(|n| n.checked_mul(4))
        .and_then(|n| n.checked_next_multiple_of(16))
        .ok_or_else(|| OVERFLOW.to_owned())
}

fn budget(name: &str, required: u32, capacity: u32) -> Result<(), String> {
    if required > capacity {
        return Err(format!(
            "virt: {name} requires at least {required} bytes, available {capacity} bytes"
        ));
    }
    Ok(())
}

// Ascending, half-open intervals. The first MiB belongs to the board.
fn validate_ram(regions: &[(u32, u32)]) -> Result<(), String> {
    let mut end = RAM_START + RESERVED;
    for &(base, size) in regions {
        if !base.is_multiple_of(16) || !size.is_multiple_of(16) || base < end {
            return Err("virt: misaligned or overlapping RAM regions".into());
        }
        end = base.checked_add(size).ok_or(OVERFLOW)?;
        budget("RAM", end - RAM_START, RAM_END - RAM_START)?;
    }
    Ok(())
}

// Flash, devices and RAM are separate address ranges with different access
// rules. (name, base, size, alignment)
type Region = (&'static str, u32, u32, u32);
const BOARD: [Region; 3] = [
    ("flash", 0, FLASH_BYTES, 4096),
    ("UART", UART, UART_BYTES, 4096),
    ("RAM", RAM_START, RAM_END - RAM_START, 4096),
];

fn validate_board(regions: &[Region]) -> Result<(), String> {
    for (i, &(name, base, size, align)) in regions.iter().enumerate() {
        if size == 0 || !base.is_multiple_of(align) || !size.is_multiple_of(align) {
            return Err(format!("virt: {name} region is empty or misaligned"));
        }
        let end = base.checked_add(size).ok_or(OVERFLOW)?;
        for &(other, start, length, _) in &regions[..i] {
            if base < start.checked_add(length).ok_or(OVERFLOW)? && start < end {
                return Err(format!("virt: {name} region overlaps {other}"));
            }
        }
    }
    Ok(())
}

fn put(out: &mut Vec<u8>, words: &[u64]) {
    out.extend(words.iter().flat_map(|w| w.to_le_bytes()));
}

fn string(table: &mut Vec<u8>, name: &str) -> u64 {
    let offset = table.len();
    table.extend(name.as_bytes());
    table.push(0);
    offset as u64
}

pub(super) fn check_flash(words: usize) -> Result<(), String> {
    budget(
        "flash",
        data_load(words)?.checked_add(DATA_BYTES).ok_or(OVERFLOW)?,
        FLASH_BYTES,
    )
}

pub(super) fn build(
    words: &[u32],
    entries: &[usize],
    stack_bytes: usize,
) -> Result<Vec<u8>, String> {
    let load = data_load(words.len())?;
    check_flash(words.len())?;
    let stack = u32::try_from(stack_bytes)
        .ok()
        .and_then(|n| n.checked_next_multiple_of(16))
        .ok_or(OVERFLOW)?;
    budget("stack", stack, STACK_BYTES)?;
    validate_board(&BOARD)?;
    validate_ram(&[
        (RESULT, RESULT_BYTES),
        (DATA, DATA_BYTES),
        (BSS, BSS_BYTES),
        (STACK_BASE, STACK_BYTES),
    ])?;
    if words.len() <= VECTORS as usize / 4
        || entries.len() > words.len()
        || entries.iter().any(|&at| at >= words.len())
    {
        return Err("virt: missing vectors or invalid function address".into());
    }

    let text_size = words.len() as u64 * 4;
    let data_offset = TEXT_OFFSET + u64::from(load);
    let mut elf = Vec::new();
    elf.extend_from_slice(b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0");
    elf.extend_from_slice(&[2, 0, 183, 0, 1, 0, 0, 0]); // ET_EXEC, EM_AARCH64
    put(&mut elf, &[0, 64, 0]); // entry, e_phoff, e_shoff (patched below)
    elf.extend_from_slice(&[0, 0, 0, 0, 64, 0, 56, 0, 2, 0, 64, 0, 9, 0, 8, 0]);
    // PT_LOAD, flags, file offset, run address, load address, sizes, alignment.
    put(
        &mut elf,
        &[
            (5 << 32) | 1,
            TEXT_OFFSET,
            0,
            0,
            text_size,
            text_size,
            TEXT_OFFSET,
        ],
    );
    put(
        &mut elf,
        &[
            (6 << 32) | 1,
            data_offset,
            DATA.into(),
            load.into(),
            DATA_BYTES.into(),
            (DATA_BYTES + BSS_BYTES).into(),
            16,
        ],
    );
    elf.resize(TEXT_OFFSET as usize, 0);
    elf.extend(words.iter().flat_map(|w| w.to_le_bytes()));
    elf.resize(data_offset as usize, 0);
    elf.extend(INITIAL.to_le_bytes());
    elf.resize(data_offset as usize + DATA_BYTES as usize, 0);

    // Null symbol, then global names. All values are target addresses.
    let symtab = elf.len() as u64;
    let mut names = vec![0];
    put(&mut elf, &[0; 3]);
    let mut symbol = |name: &str, section: u16, value: u32| {
        let info = if section == 1 { 0x12 } else { 0x10 }; // FUNC or NOTYPE
        let head = string(&mut names, name) | (info << 32) | (u64::from(section) << 48);
        put(&mut elf, &[head, value.into(), 0]);
    };
    symbol("_start", 1, 0);
    symbol("vectors", 1, VECTORS);
    for (id, &at) in entries.iter().enumerate() {
        symbol(&format!("jx_fn_{id}"), 1, at as u32 * 4);
    }
    symbol("__data_start", 2, DATA);
    symbol("__bss_start", 3, BSS);
    symbol("__bss_end", 3, BSS + BSS_BYTES);
    symbol("__result", 4, RESULT);
    symbol("__stack_base", 5, STACK_BASE);
    symbol("__stack_top", 5, STACK_TOP);
    symbol("__data_load", 0xfff1, load); // SHN_ABS
    symbol("__stack_required", 0xfff1, stack);
    let strtab = elf.len() as u64;
    elf.extend_from_slice(&names);

    // Section headers in index order. NOBITS regions consume no file space.
    let shstrtab = elf.len() as u64;
    let mut sections = vec![0];
    let mut header = |name: &str, kind: u64| string(&mut sections, name) | (kind << 32);
    let mut headers = vec![0; 64];
    put(
        &mut headers,
        &[
            header(".text", 1),
            6,
            0,
            TEXT_OFFSET,
            text_size,
            0,
            TEXT_OFFSET,
            0,
        ],
    );
    put(
        &mut headers,
        &[
            header(".data", 1),
            3,
            DATA.into(),
            data_offset,
            DATA_BYTES.into(),
            0,
            16,
            0,
        ],
    );
    for (name, base, size) in [
        (".bss", BSS, BSS_BYTES),
        (".result", RESULT, RESULT_BYTES),
        (".stack", STACK_BASE, STACK_BYTES),
    ] {
        put(
            &mut headers,
            &[
                header(name, 8),
                3,
                base.into(),
                symtab,
                size.into(),
                0,
                16,
                0,
            ],
        );
    }
    // sh_link references .strtab (7), sh_info is the first global symbol (1).
    put(
        &mut headers,
        &[
            header(".symtab", 2),
            0,
            0,
            symtab,
            strtab - symtab,
            (1 << 32) | 7,
            8,
            24,
        ],
    );
    put(
        &mut headers,
        &[
            header(".strtab", 3),
            0,
            0,
            strtab,
            shstrtab - strtab,
            0,
            1,
            0,
        ],
    );
    put(
        &mut headers,
        &[
            header(".shstrtab", 3),
            0,
            0,
            shstrtab,
            sections.len() as u64,
            0,
            1,
            0,
        ],
    );
    elf.extend(sections);
    let shoff = elf.len().next_multiple_of(8);
    elf.resize(shoff, 0);
    elf[40..48].copy_from_slice(&(shoff as u64).to_le_bytes());
    elf.extend(headers);
    Ok(elf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flash_and_stack_budgets_include_alignment_and_load_data() {
        assert_eq!(data_load(513).unwrap(), 2064);
        assert!(data_load(usize::MAX).is_err());
        let n = ((FLASH_BYTES - DATA_BYTES) / 4) as usize;
        let words = vec![0; n + 1];
        assert!(build(&words[..n], &[512], STACK_BYTES as usize).is_ok());
        assert!(build(&words, &[], 0).unwrap_err().contains("flash"));
        let error = build(&words[..n], &[], STACK_BYTES as usize + 1).unwrap_err();
        assert!(error.contains("65552") && error.contains("65536"));
        assert!(budget("flash", FLASH_BYTES, FLASH_BYTES - 1).is_err());
        assert!(budget("stack", STACK_BYTES, STACK_BYTES - 1).is_err());
    }

    #[test]
    fn board_regions_are_aligned_and_disjoint() {
        validate_board(&BOARD).unwrap();
        for (region, expected) in [
            (
                ("UART", FLASH_BYTES - 4096, 4096, 4096),
                "UART region overlaps flash",
            ),
            (
                ("UART", RAM_END - 4096, 4096, 4096),
                "UART region overlaps RAM",
            ),
            (("UART", UART + 4, 4096, 4096), "misaligned"),
            (("UART", UART, 64, 4096), "misaligned"),
            (("UART", UART, 0, 4096), "empty"),
            (("UART", 0u32.wrapping_sub(4096), 4096, 4096), "overflow"),
        ] {
            let error = validate_board(&[BOARD[0], BOARD[2], region]).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn ram_regions_reject_overlap_wrap_and_reserved_storage() {
        assert!(validate_ram(&[(RAM_END - 16, 16)]).is_ok());
        assert!(validate_ram(&[(RAM_END - 16, 32)]).is_err());
        assert!(validate_ram(&[(RESULT - 16, 32)]).is_err());
        assert!(validate_ram(&[(DATA, 32), (BSS, 16)]).is_err());
        assert!(validate_ram(&[(STACK_BASE + 1, 16)]).is_err());
        assert!(validate_ram(&[(u32::MAX - 15, 16)]).is_err());
        assert!(build(&[0; 513], &[513], 0).is_err());
    }
}
