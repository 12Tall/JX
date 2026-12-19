//! Offline input for the JX native backend. Regenerate with the seed toolchain.
//! The checked-in JX source lets every generation emit the same constant data.
mod linux_json;
use std::{fmt::Write, fs, process::Command};

fn emit(name: &str, bytes: &[u8]) {
    println!("export fn {name}(a: Image) {{");
    hex_lines(bytes, 48);
    println!("}}");
}

fn hex_lines(bytes: &[u8], width: usize) {
    for part in bytes.chunks(width) {
        let mut hex = String::new();
        for b in part {
            write!(hex, "{b:02x}").unwrap();
        }
        println!("    a.bytes(\"{hex}\")");
    }
}

fn unicode() {
    let (major, minor, patch) = char::UNICODE_VERSION;
    println!("// Unicode {major}.{minor}.{patch}. Each little-endian word starts a run.");
    println!(
        "// High bits = first scalar, low bits = alphabetic, alphanumeric, whitespace, hex escape."
    );
    let mut table = Vec::new();
    let mut last = None;
    for c in (0..=0x10ffff).filter_map(char::from_u32) {
        let quote = format!("{c:?}");
        let hex = quote.starts_with("'\\u{");
        if hex {
            assert_eq!(quote, format!("'\\u{{{:x}}}'", c as u32));
        } else if !matches!(c, '\0' | '\n' | '\r' | '\t' | '\\' | '\'') {
            assert_eq!(quote, format!("'{c}'"));
        }
        let flags = c.is_alphabetic() as u32
            | (c.is_alphanumeric() as u32) << 1
            | (c.is_whitespace() as u32) << 2
            | (hex as u32) << 3;
        if last != Some(flags) {
            table.extend(((c as u32) << 4 | flags).to_le_bytes());
            last = Some(flags);
        }
    }
    println!("export const unicodeRuns = {}", table.len() / 4);
    emit("unicodeTable", &table);
}

// Bind the same position-independent implementation used by the production
// backend. No assembler, runtime or host libraries are needed by jxc.
core::arch::global_asm!(
    include_str!("../compiler/host/replace64.S"),
    include_str!("../compiler/host/services64.S"),
    include_str!("../src/machine/x64/read_text.S"),
    include_str!("../src/machine/x64/platform.S"),
    jxc = const 1,
    max_args = const 128,
    max_arg_bytes = const 65536,
    max_limit = const 16 * 1024 * 1024,
    max_path = const 4095,
);

fn file_services() {
    unsafe extern "C" {
        static jxc_services: [u8; 4096];
        static jxc_replace: [u8; 4096];
    }
    // SAFETY: each assembly section reserves 4096 immutable bytes.
    let services = unsafe {
        [
            ("fileServices", &jxc_services),
            ("replaceService", &jxc_replace),
        ]
    };
    for (name, data) in services {
        let size = u32::from_le_bytes(data[..4].try_into().unwrap()) as usize;
        println!("\n// Linux x86-64 file service.");
        emit(name, &data[4..4 + size]);
    }
}

#[allow(dead_code)]
#[path = "../src/value/json_syntax.rs"]
mod json_syntax;

core::arch::global_asm!(
    include_str!("../compiler/host/json64.S"),
    include_str!("../src/machine/x64/json_scalar.S"),
    ".Ljs_end: .org jxc_json + 2048",
    ".popsection",
    jxc = const 1,
    max_bytes = const json_syntax::MAX_BYTES,
    max_values = const json_syntax::MAX_VALUES,
    max_depth = const json_syntax::MAX_DEPTH,
);

fn json_writer() {
    unsafe extern "C" {
        static jxc_json: [u8; 2048];
    }
    // SAFETY: the immutable section is padded to exactly 2048 bytes.
    let data = unsafe { &jxc_json };
    let size = u32::from_le_bytes(data[..4].try_into().unwrap()) as usize;
    println!("\n// Linux x86-64 JSON writer.");
    emit("jsonWriter", &data[4..4 + size]);
}

core::arch::global_asm!(include_str!("../compiler/host/equal64.S"));

fn json_reader() {
    unsafe extern "C" {
        static jxc_equal: [u8; 256];
    }
    // SAFETY: equal64.S reserves exactly 256 bytes for this table.
    let eq = unsafe { &jxc_equal };
    emit(
        "numericEqual",
        &eq[4..4 + u32::from_le_bytes(eq[..4].try_into().unwrap()) as usize],
    );

    let dir = std::env::temp_dir().join(format!("jx-reader-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("reader.bin");
    linux_json::compile(Command::new("rustc"), "compiler/host/reader.rs", &path);
    let blob = fs::read(&path).unwrap();
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();

    // The final ELF is ET_EXEC at 0x400000. Resolve only relative pointers
    // within this blob. Each high half stays zero in the low-address image.
    let word = |i| u32::from_le_bytes(blob[i..i + 4].try_into().unwrap()) as usize;
    let entry = word(0);
    let len = word(4);
    assert!(entry < len && len + word(8) == blob.len() && word(8).is_multiple_of(24));
    println!("\n// Linux x86-64 decimal and JSON service with relative fixups.");
    println!("export fn valueService(a: Image) {{");
    println!("    while (a.offset() & 15) != 0 {{ a.bytes(\"90\") }}");
    println!("    const base = a.offset()");
    hex_lines(&blob[..entry], 512);
    println!("    a.label(\"!valueService\")");
    // Emit each pointer in place. No generated code should treat a byte
    // offset within a literal as an index into the writer's fragments.
    let mut pointers = Vec::new();
    for record in blob[len..].chunks_exact(24) {
        let read = |i| u64::from_le_bytes(record[i..i + 8].try_into().unwrap()) as usize;
        let addr = read(0);
        let value = read(16);
        assert!(read(8) == 8 && addr + 8 <= len && value < len);
        assert_eq!(word(addr + 4), 0);
        pointers.push((addr, value));
    }
    pointers.sort_unstable();
    let mut cursor = entry;
    for (addr, value) in pointers {
        assert!(addr >= cursor);
        hex_lines(&blob[cursor..addr], 512);
        println!("    a.quad(0x400000 + base + {value})");
        cursor = addr + 8;
    }
    hex_lines(&blob[cursor..len], 512);
    println!("}}");
}

core::arch::global_asm!(include_str!("../compiler/host/graph64.S"));

fn graph_check() {
    unsafe extern "C" {
        static jxc_edge: [u8; 512];
    }
    // SAFETY: graph64.S pads the immutable section to exactly 512 bytes.
    let data = unsafe { &jxc_edge };
    let size = u32::from_le_bytes(data[..4].try_into().unwrap()) as usize;
    emit("checkEdge", &data[4..4 + size]);
}

// Package the production templates into the compiler so a standalone
// jxc never has to locate or read a standard library from the user's cwd.
fn collections() {
    println!("export fn collectionTemplate(family: string): string {{");
    for (name, source) in [
        ("Map", include_str!("../src/stdlib/collections/map.jx")),
        ("Set", include_str!("../src/stdlib/collections/set.jx")),
        ("Queue", include_str!("../src/stdlib/collections/queue.jx")),
        ("Stack", include_str!("../src/stdlib/collections/stack.jx")),
        (
            "Vector",
            include_str!("../src/stdlib/collections/vector.jx"),
        ),
    ] {
        println!("    if family == {name:?} {{ return {source:?} }}");
    }
    println!("    return \"\"\n}}");
}

fn main() {
    println!("// Generated by tools/selfhost_tables.rs. Do not edit by hand.");
    println!("import {{ Image }} from \"./elf\"\n");
    unicode();
    file_services();
    json_writer();
    json_reader();
    graph_check();
    collections();
}
