"""Check a JX aarch64-none-virt ELF and extract the flash bytes for QEMU -bios."""
import argparse
import hashlib
import json
from pathlib import Path
import struct


FLASH_LIMIT = 1 << 20
# Even one debug symbol per instruction fits within this file budget.
ELF_LIMIT = 16 << 20
RESULT, DATA, BSS = 0x40100000, 0x40101000, 0x40101010
BSS_BYTES = 16 + 512 * 8
STACK_BASE, STACK_TOP = 0x40200000, 0x40210000
STACK_BYTES = STACK_TOP - STACK_BASE
SECTION_NAMES = (".text", ".data", ".bss", ".result", ".stack", ".symtab", ".strtab", ".shstrtab")


def check(condition, message):
    if not condition:
        raise ValueError(message)


def read_symbols(table, names, text_bytes, load):
    check(table[:24] == bytes(24) and names[:1] == b"\0", "invalid null symbol or string")
    symbols = {}
    cursor = 1
    function = 0
    for offset, info, other, index, value, size in struct.iter_unpack("<IBBHQQ", table[24:]):
        end = names.find(b"\0", cursor, cursor + 32)
        check(offset == cursor and end > cursor, "invalid symbol name")
        name = names[cursor:end].decode("ascii")
        cursor = end + 1
        check(name not in symbols and index and not other and not size,
              f"duplicate, undefined or malformed symbol {name}")
        if name.startswith("jx_fn_"):
            check(name == f"jx_fn_{function}" and index == 1 and value % 4 == 0 and value < text_bytes,
                  f"invalid function {name}")
            function += 1
        check(info == (0x12 if index == 1 else 0x10), f"unexpected binding or type for {name}")
        symbols[name] = (index, value)
    check(cursor == len(names) and function > 0, "missing JX functions or trailing symbol names")
    required = symbols.get("__stack_required", (0, 0))[1]
    check(0 < required <= STACK_BYTES and required % 16 == 0, "invalid stack budget")
    fixed = {
        "_start": (1, 0), "vectors": (1, 0x800), "__data_start": (2, DATA),
        "__bss_start": (3, BSS), "__bss_end": (3, BSS + BSS_BYTES), "__result": (4, RESULT),
        "__stack_base": (5, STACK_BASE), "__stack_top": (5, STACK_TOP),
        "__data_load": (0xfff1, load), "__stack_required": (0xfff1, required),
    }
    check(len(symbols) == function + len(fixed), "unexpected symbol count")
    for name, expected in fixed.items():
        check(symbols.get(name) == expected, f"missing or inconsistent symbol {name}")
    return {name: value for name, (_, value) in symbols.items()}


def firmware(elf: bytes) -> tuple[bytes, dict]:
    """Validate the fixed virt board ABI before allocating the raw image."""
    check(176 <= len(elf) <= ELF_LIMIT, "invalid ELF size")
    ident, kind, cpu, version, entry, ph, sh, flags, *sizes = struct.unpack_from("<16sHHIQQQI6H", elf)
    check(ident == b"\x7fELF\x02\x01\x01" + bytes(9) and (kind, cpu, version, entry, flags) == (2, 183, 1, 0, 0),
          "expected AArch64 little-endian executable with reset at zero")
    check(ph == 64 and sizes == [64, 56, 2, 64, 9, 8] and sh % 8 == 0 and sh + 9 * 64 == len(elf),
          "invalid program or section tables")
    rx = struct.unpack_from("<II6Q", elf, ph)
    rw = struct.unpack_from("<II6Q", elf, ph + 56)
    text = rx[5]
    load = (text + 15) & ~15
    check(rx == (1, 5, 0x800, 0, 0, text, text, 0x800) and text > 0x800 and text % 4 == 0,
          "unexpected reset code segment")
    check(load + 16 <= FLASH_LIMIT, "flash budget exceeded")
    check(rw == (1, 6, 0x800 + load, DATA, load, 16, 16 + BSS_BYTES, 16),
          "unexpected initialized data segment")
    symoff = rw[2] + rw[5]
    check(symoff <= sh and elf[rw[2]:symoff] == struct.pack("<I", 40) + bytes(12),
          "invalid initial data")
    check(not any(elf[rx[2] + text:rw[2]]), "unexpected bytes between load images")

    # The closed set of section types excludes dynamic imports and relocations.
    sections = list(struct.iter_unpack("<II4QII2Q", elf[sh:]))
    check(sections[0] == (0,) * 10, "bad null section")
    symsize, strsize = sections[6][5], sections[7][5]
    check(symsize % 24 == 0 and symsize <= (text // 4 + 11) * 24, "invalid symbol table size")
    stroff = symoff + symsize
    namesoff = stroff + strsize
    names = bytearray(b"\0")
    offsets = []
    for name in SECTION_NAMES:
        offsets.append(len(names))
        names.extend(name.encode("ascii") + b"\0")
    end = namesoff + len(names)
    check((end + 7) & ~7 == sh and elf[namesoff:end] == names and not any(elf[end:sh]),
          "invalid section name table")
    expected = [
        (1, 6, 0, rx[2], text, 0, 0, 0x800, 0),
        (1, 3, DATA, rw[2], 16, 0, 0, 16, 0),
        (8, 3, BSS, symoff, BSS_BYTES, 0, 0, 16, 0),
        (8, 3, RESULT, symoff, 64, 0, 0, 16, 0),
        (8, 3, STACK_BASE, symoff, STACK_BYTES, 0, 0, 16, 0),
        (2, 0, 0, symoff, symsize, 7, 1, 8, 24),
        (3, 0, 0, stroff, strsize, 0, 0, 1, 0),
        (3, 0, 0, namesoff, len(names), 0, 0, 1, 0),
    ]
    for i, row in enumerate(expected):
        check(sections[i + 1] == (offsets[i], *row), f"invalid {SECTION_NAMES[i]} section")
    symbols = read_symbols(elf[symoff:stroff], elf[stroff:namesoff], text, load)

    flash = bytearray(load + 16)
    for segment in (rx, rw):
        offset, address, size = segment[2], segment[4], segment[5]
        flash[address:address + size] = elf[offset:offset + size]
    report = dict(machine="AArch64", entry=entry, flash_base=0, flash_bytes=len(flash),
                  flash_limit=FLASH_LIMIT, text_bytes=text, data_load=load, data_base=DATA,
                  data_bytes=16, bss_base=BSS, bss_bytes=BSS_BYTES, result_base=RESULT, result_bytes=64,
                  stack_base=STACK_BASE, stack_top=STACK_TOP, stack_bytes=STACK_BYTES,
                  stack_required=symbols["__stack_required"], symbols=symbols, relocations=0,
                  elf_sha256=hashlib.sha256(elf).hexdigest(), bios_sha256=hashlib.sha256(flash).hexdigest())
    return bytes(flash), report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("elf", type=Path)
    parser.add_argument("-o", "--out", type=Path, required=True, help="new raw flash image")
    args = parser.parse_args()
    try:
        with args.elf.open("rb") as source:
            flash, report = firmware(source.read(ELF_LIMIT + 1))
        with args.out.open("xb") as out:
            out.write(flash)
    except (OSError, ValueError) as error:
        parser.exit(1, f"virt image failed: {error}\n")
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
