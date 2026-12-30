//! Public behavior of the embedded text and byte modules.
use super::*;

fn checked(p: &Project, source: &str) -> Output {
    p.write("main.jx", source);
    success(p.jx(&["check", "main.jx"]));
    p.backends()
}

#[test]
fn string_indexing_tracks_scalar_boundaries_across_seeks_and_replacements() {
    // Issue #83. Grow by doubling so that building the input is linear too.
    let source = r#"
        let s = "aé中🙂é"
        for i in 0..12 { s += s }
        let hits = 0
        for i in 0..s.length {
            if s[i] == "🙂" { hits++ }
        }
        print(s.length, hits, "e" + s[24575] == "é", s[0], s[3], s[3], s[2], s[1])

        // Alternate a forward and a backward cursor, even across an empty
        // slice at the exclusive end. Only the combining mark differs.
        let t = "!e🙂中éa"
        for i in 0..12 { t += t }
        let different = 0
        print(t.slice(t.length, t.length) == "")
        for i in 0..s.length {
            if s[i] != t[t.length - 1 - i] { different++ }
        }
        print(different, t[0], t[1], t[2], t.slice(1, 4))
        const alias = s
        s = "x" + "🙂乙"
        print(s[2], alias[2], s[1], s.slice(3, 3) == "", s[0])

        // Consecutive temporary strings can reuse the same heap address.
        fn read(text: string): string { return (text + "!")[2] }
        for i in 0..6 { print(read(i % 2 == 0 ? "🙂中A" : "xéB")) }
    "#;
    let expected = concat!(
        "24576 4096 true a 🙂 🙂 中 é\ntrue\n4096 ! e 🙂 e🙂中\n",
        "乙 中 🙂 true x\nA\nB\nA\nB\nA\nB\n"
    );
    let p = Project::new("text-index");
    assert_eq!(success(checked(&p, source)), expected);
    #[cfg(unix)]
    assert_eq!(
        success(c_export::matches_vm("c-text-index", source)),
        expected
    );
}

#[test]
fn scalar_search_split_and_replacement_preserve_empty_fields() {
    let p = Project::new("text-scalars");
    let source = r#"
        import {find, split, replaceAll} from "std.string"
        const text = "中🙂乙🙂乙"
        print(find(text,"乙🙂"), find(text,"丙"), find(text,""), find("",""))
        print(split("🙂甲🙂甲🙂甲中🙂甲","🙂甲"))
        print(split(text,""), split("","").length, split("",":").length)
        print(split("aaaaa","aa"), split("中文","长分隔符"))
        print(split("ababaababacXababac","ababac"))
        print(replaceAll(text,"🙂乙","甲"), replaceAll("aaaaa","aa","b"))
        print(replaceAll("中🙂","","|"), replaceAll("","","|"))
        print(replaceAll("abab","ab","abab"), replaceAll("中文中","中",""))

        let pad = "甲"
        for i in 0..11 { pad += pad }
        const side = pad.slice(0,2047)
        const long = side + "🙂🧭" + side
        const parts = split(long,"🙂🧭")
        const replaced = replaceAll(long,"🙂🧭","/")
        print(parts.length, parts[0].length, parts[1].length, replaced.length, replaced.slice(2046,2049))
        const chars = split(long,"")
        const joined = replaceAll(long,"","|")
        print(chars.length, chars[2047], chars[2048], joined.length, joined.slice(4094,4101))
        const sep = "左" + pad.slice(0,600) + "右"
        print(split("前" + sep + sep + "后",sep))
    "#;
    assert_eq!(
        success(checked(&p, source)),
        concat!(
            "2 -1 0 0\n[, , , 中, ]\n[中, 🙂, 乙, 🙂, 乙] 0 1\n",
            "[, , a] [中文]\n[ababa, X, ]\n中甲甲 bba\n|中|🙂| |\nabababab 文\n",
            "2 2047 2047 4095 甲/甲\n4096 🙂 🧭 8193 |🙂|🧭|甲|\n[前, , 后]\n"
        )
    );
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn repeated_ascii_scalars_fit_in_bounded_elf_memory() {
    let p = Project::new("text-scalar-memory");
    p.write(
        "main.jx",
        r#"
        import {split} from "std.string"
        let pad = "aA09"
        for i in 0..13 { pad += pad }
        const chars = split(pad, "")
        print(chars.length, chars[0], chars[255], chars[16385], chars[32766], chars[32767])
        chars[0] = "!"
        print(chars[0], chars[4], pad[0])
    "#,
    );
    success(machine::compile(&p));
    // A separate page per scalar would need at least 128 MiB. Limit only
    // the generated program, leaving compilation and other tests unaffected.
    let out = Command::new("bash")
        .current_dir(&p.0)
        .env_clear()
        .args(["-c", "ulimit -v 65536 && exec ./app"])
        .output()
        .unwrap();
    assert_eq!(success(out), "32768 a 9 A 0 9\n! a a\n");
}

#[test]
fn utf8_validation_matches_scalar_boundaries_and_rejects_bad_bytes() {
    let p = Project::new("text-utf8");
    let mut source = String::from("import {isValidUtf8 as valid} from 'std.bytes'\n");
    let mut expected = String::new();
    // Use the host decoder as the oracle, including partial code points.
    let limits = "\0\u{7f}\u{80}\u{7ff}\u{800}\u{d7ff}\u{e000}\u{ffff}\u{10000}\u{10ffff}";
    for bytes in [
        limits.as_bytes(),
        "甲🙂乙".as_bytes(),
        b"\x80",
        b"\xc0\x80",
        b"\xc1\xbf",
        b"\xe0\x9f\xbf",
        b"\xed\xa0\x80",
        b"\xf0\x8f\xbf\xbf",
        b"\xf4\x90\x80\x80",
        b"\xf5\x80\x80\x80",
        b"a\xff",
        b"\xe4\xb8X",
        b"\xf0\x90X\x80",
        b"\xc2",
        b"\xe4\xb8",
        b"\xf0\x90\x80",
        b"",
    ] {
        source.push_str(&format!("print(valid({bytes:?}))\n"));
        expected.push_str(&format!("{}\n", std::str::from_utf8(bytes).is_ok()));
    }
    source.push_str("print(valid([-1]), valid([256]), valid([194,384]))");
    expected.push_str("false false false\n");
    assert_eq!(success(checked(&p, &source)), expected);
}

#[test]
fn endian_conversions_preserve_width_order_and_offsets() {
    let p = Project::new("text-endian");
    let source = r#"
        import {readU16BE, readU16LE, toU16BE, toU16LE} from "std.bytes"
        import {readU32BE, readU32LE, toU32BE, toU32LE} from "std.bytes"
        const frame: i32[] = [0,137,171,205,239]
        print(readU16BE(frame,1), readU16LE(frame,3))
        print(readU32BE(frame,1), readU32LE(frame,1), frame)
        print(toU16BE(35243), toU16LE(35243))
        print(toU32BE(2309737967), toU32LE(2309737967))
        print(readU16LE(toU16LE(65535),0), readU16BE(toU16BE(0),0))
        print(readU32BE(toU32BE(4294967295),0), readU32LE(toU32LE(2147483648),0))
        print(toU32BE(0), readU32BE(toU32BE(42),0))
    "#;
    assert_eq!(
        success(checked(&p, source)),
        concat!(
            "35243 61389\n2309737967 4023233417 [0, 137, 171, 205, 239]\n",
            "[137, 171] [171, 137]\n[137, 171, 205, 239] [239, 205, 171, 137]\n",
            "65535 0\n4294967295 2147483648\n[0, 0, 0, 0] 42\n"
        )
    );
}

#[test]
fn invalid_words_bytes_and_offsets_fail_without_truncation() {
    let p = Project::new("text-invalid");
    for (call, message) in [
        ("toU16BE(65536)", "expected an in-range u16 integer"),
        ("toU32LE(4294967296)", "expected an in-range u32 integer"),
        ("readU16LE([0,256],0)", "expected an in-range u8 integer"),
        ("readU32BE([0,0,0,-1],0)", "expected an in-range u8 integer"),
        ("readU16LE([0,1],-1)", "index out of bounds"),
        ("readU32BE([0,1,2,3],1)", "index out of bounds"),
    ] {
        let source = format!(
            "import {{toU16BE,toU32LE,readU16LE,readU32BE}} from 'std.bytes'\nprint({call})"
        );
        let output = checked(&p, &source);
        assert!(output.stdout.is_empty(), "{call}");
        failure(output, message);
    }
}

#[test]
fn embedded_modules_are_distinct_from_files_and_keep_aliases() {
    let p = Project::new("text-imports");
    p.write("std.string.jx", "export fn find(): i32 => 42");
    p.write("std.bytes.jx", "export fn isValidUtf8(): bool => false");
    p.write(
        "dep.jx",
        "import {find as locate} from 'std.string'\nexport fn first(): i32 => locate('🙂甲','甲')",
    );
    let source = r#"
        import {first} from "./dep"
        import {find} from "./std.string.jx"
        import {find as locate} from "std.string"
        import {isValidUtf8 as valid} from "std.bytes"
        print(find(), first(), locate("乙甲","乙"), valid([0]))
    "#;
    assert_eq!(success(checked(&p, source)), "42 1 0 true\n");
    failure(
        p.run("import {find} from 'std.bytes'"),
        "module 'std.bytes' does not export 'find'",
    );
}
