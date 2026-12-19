//! Inspect the published image without relying on a cross toolchain or Wine.
use super::*;

fn build(p: &Project, name: &str) -> Output {
    isolated(
        p,
        &[
            "build",
            "main.jx",
            "-o",
            name,
            "--backend=jx",
            "--target=x86_64-windows",
        ],
    )
}

fn word(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}

fn dword(bytes: &[u8], at: usize) -> usize {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
}

fn qword(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

#[test]
fn cross_build_has_relocatable_pe_imports_and_separate_permissions() {
    let p = Project::new("jx-win-pe");
    p.write(
        "main.jx",
        r#"
        fn sum(n:i32):i32 => n==0 ? 0 : n+sum(n-1)
        fn check(x:i32):i32 {
            errdefer print(99)
            for i in 0..3 { print(i, sum(i)==i) }
            return sum(4)%x
        }
        print(check(3))
        print(check(0))
    "#,
    );
    for name in ["app.exe", "again.exe"] {
        assert!(success(build(&p, name)).is_empty());
    }
    let b = fs::read(p.0.join("app.exe")).unwrap();
    assert_eq!(b, fs::read(p.0.join("again.exe")).unwrap());
    assert_eq!(&b[..2], b"MZ");
    let pe = &b[dword(&b, 0x3c)..];
    assert_eq!(&pe[..6], b"PE\0\0\x64\x86");
    let optional = &pe[24..24 + usize::from(word(pe, 20))];
    assert_eq!(word(optional, 0), 0x20b); // PE32+
    assert_eq!(word(optional, 68), 3); // console subsystem
    assert_eq!(word(optional, 70) & 0x140, 0x140); // dynamic base and NX
    assert!(dword(optional, 108) >= 6);
    let table = &pe[24 + optional.len()..];
    let (sections, _) = table[..40 * usize::from(word(pe, 6))].as_chunks::<40>();
    let permissions = |s: &[u8]| dword(s, 36) >> 29; // execute, read, write
    assert!(sections.iter().all(|s| matches!(permissions(s), 2 | 3 | 6)));
    let section = |rva: usize| {
        sections
            .iter()
            .find(|&s| (dword(s, 12)..dword(s, 12) + dword(s, 8)).contains(&rva))
            .unwrap()
    };
    // Follow the data directories into the sections a loader would use.
    let data = |rva: usize| {
        let s = section(rva);
        let raw = dword(s, 20);
        &b[raw + (rva - dword(s, 12))..raw + dword(s, 16)]
    };
    let name = |rva| {
        std::ffi::CStr::from_bytes_until_nul(data(rva))
            .unwrap()
            .to_str()
            .unwrap()
    };
    assert_eq!(permissions(section(dword(optional, 16))), 3);
    let imports = data(dword(optional, 112 + 8));
    assert!(name(dword(imports, 12)).eq_ignore_ascii_case("kernel32.dll"));
    assert_eq!(&imports[20..40], &[0; 20]);
    let iat = data(dword(imports, 16));
    assert_eq!(&iat[..32], &data(dword(imports, 0))[..32]);
    let mut symbols = Vec::new();
    for &thunk in iat.as_chunks::<8>().0 {
        let rva = u64::from_le_bytes(thunk);
        if rva == 0 {
            break;
        }
        symbols.push(name(rva as usize + 2)); // skip hint
    }
    symbols.sort_unstable();
    assert_eq!(symbols, ["ExitProcess", "GetStdHandle", "WriteFile"]);
    assert_eq!(qword(iat, 8 * symbols.len()), 0);

    let reloc = dword(optional, 112 + 5 * 8);
    assert_eq!(permissions(section(reloc)), 2);
    let block = data(reloc);
    let size = dword(block, 4);
    assert!(size <= dword(optional, 116 + 5 * 8));
    let fixup = block[8..size]
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_le_bytes)
        .find(|e| e >> 12 == 10)
        .expect("missing DIR64 relocation");
    let site = dword(block, 0) + usize::from(fixup & 0xfff);
    assert_eq!(permissions(section(site)), 3);
    let target = qword(data(site), 0) - qword(optional, 24);
    assert!(sections.iter().any(|s| {
        let start = dword(s, 12) as u64;
        permissions(s) == 6 && (start..=start + dword(s, 8) as u64).contains(&target)
    }));
}

#[test]
fn variable_frames_cross_the_old_64_kib_pe_limit() {
    let p = Project::new("jx-win-variable-frame");
    let params = (0..16385)
        .map(|i| format!("a{i}:i32"))
        .collect::<Vec<_>>()
        .join(",");
    let mut values = vec!["0"; 16385];
    values[16384] = "42";
    p.write(
        "main.jx",
        &format!(
            "fn wide({params}):i32 => a16384\nprint(wide({}))",
            values.join(",")
        ),
    );
    success(build(&p, "app.exe"));
    let image = fs::read(p.0.join("app.exe")).unwrap();
    assert_eq!(&image[..2], b"MZ");
}

#[test]
fn unsupported_services_fail_before_pe_publication() {
    let p = Project::new("jx-win-errors");
    p.write("existing.exe", "keep");
    for source in [
        "fn join(x:string):string => x+x; print(join('a'))",
        "fn first():f64 {const xs:f64[]=[1.5,2.5]; return xs[0]} print(first())",
        "import {setDeadline} from 'std.task'; parallel all {setDeadline(500)}",
    ] {
        p.write("main.jx", source);
        for name in ["new.exe", "existing.exe"] {
            let out = build(&p, name);
            assert!(out.stdout.is_empty(), "{source}");
            failure(out, "x86_64-windows");
            assert!(!p.0.join("new.exe").exists());
            assert_eq!(fs::read(p.0.join("existing.exe")).unwrap(), b"keep");
            assert_eq!(fs::read_dir(&p.0).unwrap().count(), 2);
        }
    }
}
