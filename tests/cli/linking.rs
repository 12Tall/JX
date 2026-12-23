//! Compare compiler-generated executables with an independent C client.
//! Only fixture preparation and ELF inspection may use the host toolchain.
use super::*;

fn tool(p: &Project, name: &str, args: &[&str]) -> String {
    success(
        Command::new(name)
            .current_dir(&p.0)
            .env("LC_ALL", "C")
            .args(args)
            .output()
            .unwrap(),
    )
}

fn compile(p: &Project, source: &str) {
    p.write("probe.c", source);
    p.write("probe.h", include_str!("../../tools/linux_abi/probe.h"));
    tool(
        p,
        "cc",
        &[
            "-std=c11",
            "-O2",
            "-fPIC",
            "-falign-functions=64",
            "-c",
            "probe.c",
            "-o",
            "probe.o",
        ],
    );
    tool(p, "ar", &["rcs", "probe.a", "probe.o"]);
    tool(
        p,
        "cc",
        &[
            "-shared",
            "-Wl,-soname,libdifferent.so",
            "probe.o",
            "-o",
            "probe.so",
        ],
    );
}

fn build(p: &Project, option: &str, output: &str) -> Output {
    Command::new(JX)
        .current_dir(&p.0)
        .env_clear()
        .env("PATH", "/nonexistent")
        .args([
            "build",
            "main.jx",
            "--backend=jx",
            "--target=x86_64-linux",
            "--check-safety",
            option,
            "-o",
            output,
        ])
        .output()
        .unwrap()
}

fn run(p: &Project, file: &str) -> Output {
    Command::new(p.0.join(file))
        .current_dir(&p.0)
        .env_clear()
        .output()
        .unwrap()
}

#[test]
fn object_archive_and_shared_library_match_c_without_a_build_toolchain() {
    let p = Project::new("link-compare");
    compile(&p, include_str!("../../tools/linux_abi/probe.c"));
    p.write("main.jx", include_str!("../../tools/linux_abi/client.jx"));
    p.write("client.c", include_str!("../../tools/linux_abi/client.c"));
    tool(&p, "cc", &["client.c", "probe.a", "-o", "reference"]);
    let expected = success(run(&p, "reference"));
    assert_eq!(expected.lines().count(), 12);
    for (option, name) in [
        ("--link-static=probe.o", "object"),
        ("--link-static=probe.a", "archive"),
        ("--link-shared=probe.so", "shared"),
    ] {
        success(build(&p, option, name));
        assert_eq!(success(run(&p, name)), expected);
    }
    // Neither symbol in the object has a private section. Link the entire
    // shared text once, even though byteSum has many JX call sites.
    let object = fs::read(p.0.join("object")).unwrap();
    assert_eq!(object, fs::read(p.0.join("archive")).unwrap());
    tool(
        &p,
        "objcopy",
        &["-O", "binary", "-j", ".text", "probe.o", "text.bin"],
    );
    let body = fs::read(p.0.join("text.bin")).unwrap();
    let locations: Vec<_> = object
        .windows(body.len())
        .enumerate()
        .filter_map(|(offset, window)| (window == body).then_some(offset))
        .collect();
    assert_eq!(locations.len(), 1);
    assert_eq!(locations[0] % 64, 0);
    let layout = tool(&p, "readelf", &["-lW", "-d", "archive"]);
    assert!(!layout.contains("INTERP") && !layout.contains("NEEDED"));
    let layout = tool(&p, "readelf", &["-lW", "-d", "-rD", "shared"]);
    for item in [
        "INTERP",
        "/lib64/ld-linux-x86-64.so.2",
        "GNU_RELRO",
        "GNU_STACK",
        "(NEEDED)",
        "jx_probe_mix",
        "jx_probe_sum",
    ] {
        assert!(layout.contains(item), "{layout}");
    }
    assert!(!layout.contains("RWE") && !layout.contains("TEXTREL"));
    assert_eq!(layout.matches("R_X86_64_GLOB_DAT").count(), 2);
    assert!(
        layout.contains(
            p.0.join("probe.so")
                .canonicalize()
                .unwrap()
                .to_str()
                .unwrap()
        )
    );
    for item in ["main.jx", "probe.a", "probe.o", "probe.so"] {
        fs::remove_file(p.0.join(item)).unwrap();
    }
    for name in ["object", "archive"] {
        assert_eq!(success(run(&p, name)), expected);
    }
    let missing = run(&p, "shared");
    assert!(!missing.status.success() && missing.stdout.is_empty());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("probe.so"));
}

const MIX: &str =
    "#include \"probe.h\"\nint64_t jx_probe_mix(int32_t a,int64_t b,int32_t c) {return a+b+c+42;}";

#[test]
fn static_archive_resolves_separate_members_including_long_names() {
    let p = Project::new("link-members");
    compile(&p, MIX);
    p.write(
        "sum.c",
        r#"#include "probe.h"
int32_t jx_probe_sum(const uint8_t *s, size_t n, int32_t len, int64_t *out) {
    if (len != 1 || n != 3) return -1;
    *out = s[0] + 100;
    return 0;
}"#,
    );
    let member = "a-long-archive-member-name.o";
    tool(&p, "cc", &["-O2", "-c", "sum.c", "-o", member]);
    tool(&p, "ar", &["rcs", "probe.a", member]);
    p.write(
        "main.jx",
        "import {mix,byteSum} from 'std.abiProbe'\nprint(byteSum('abc',1),mix(1,2,3))",
    );
    success(build(&p, "--link-static=probe.a", "app"));
    assert_eq!(success(run(&p, "app")), "197 48\n");
}

#[test]
fn shared_initializers_run_only_in_the_generated_program() {
    let p = Project::new("link-constructor");
    compile(
        &p,
        &format!(
            "{MIX}\n#include <unistd.h>\n__attribute__((constructor)) static void init(void) {{\n\
             if (write(1, \"loaded\\n\", 7) != 7) _exit(1);\n}}"
        ),
    );
    p.write(
        "main.jx",
        "import {mix} from 'std.abiProbe'\nprint(mix(1,2,3))",
    );
    assert!(success(build(&p, "--link-shared=probe.so", "app")).is_empty());
    assert_eq!(success(run(&p, "app")), "loaded\n48\n");
}

#[test]
fn only_referenced_symbols_bind_and_loader_observes_replacement() {
    let p = Project::new("link-rebind");
    compile(&p, MIX);
    p.write(
        "main.jx",
        r#"
import {mix as add,byteSum} from 'std.abiProbe'
fn step(n:i32):i64 { return add(n,4294967296,-3) }
print(step(9),step(12))
"#,
    );
    success(build(&p, "--link-static=probe.a", "static"));
    success(build(&p, "--link-shared=probe.so", "shared"));
    let expected = "4294967344 4294967347\n";
    assert_eq!(success(run(&p, "shared")), expected);
    let layout = tool(&p, "readelf", &["-lW", "-rD", "shared"]);
    assert!(layout.contains("0x0000000090000000"), "{layout}");
    assert_eq!(layout.matches("R_X86_64_GLOB_DAT").count(), 1);
    assert!(!layout.contains("jx_probe_sum"));
    compile(&p, &MIX.replace("+42", "+43"));
    assert_eq!(success(run(&p, "static")), expected);
    assert_eq!(success(run(&p, "shared")), "4294967345 4294967348\n");
    p.write("main.jx", "import {mix} from 'std.abiProbe'\nprint(42)");
    success(build(&p, "--link-shared=unused.so", "no-call"));
    assert!(!tool(&p, "readelf", &["-lW", "no-call"]).contains("INTERP"));
    assert_eq!(success(run(&p, "no-call")), "42\n");
}

#[test]
fn undefined_import_points_to_call_site_and_preserves_output() {
    let p = Project::new("link-missing");
    compile(&p, MIX);
    p.write(
        "lib.jx",
        "import {byteSum as total} from 'std.abiProbe'\nexport const n = total('abc',2)",
    );
    p.write("main.jx", "import {n} from './lib'\nprint(n)");
    for option in [
        "--link-static=probe.o",
        "--link-static=probe.a",
        "--link-shared=probe.so",
    ] {
        let out = build(&p, option, "app");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("lib.jx:2:18:"),
            "{out:?}"
        );
        failure(out, "undefined symbol 'jx_probe_sum'");
        assert!(!p.0.join("app").exists());
    }
    p.write("app", "keep");
    let out = p.jx(&[
        "--diagnostic=json",
        "build",
        "main.jx",
        "--link-shared=probe.so",
        "-o",
        "app",
    ]);
    let json = String::from_utf8_lossy(&out.stderr);
    for field in [
        "\"phase\":\"compile\"",
        "\"line\":2,\"column\":18",
        "jx_probe_sum",
        "--link-shared=probe.so",
    ] {
        assert!(json.contains(field), "{json}");
    }
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(fs::read(p.0.join("app")).unwrap(), b"keep");
}

#[test]
fn invalid_objects_and_incompatible_targets_fail_before_publication() {
    let p = Project::new("link-invalid");
    p.write(
        "main.jx",
        "import {mix} from 'std.abiProbe'\nprint(mix(1,2,3))",
    );
    compile(&p, MIX);
    let object = fs::read(p.0.join("probe.o")).unwrap();
    let mut foreign = object.clone();
    foreign[18..20].copy_from_slice(&183u16.to_le_bytes());
    fs::write(p.0.join("foreign.o"), foreign).unwrap();
    fs::write(p.0.join("short.o"), &object[..64]).unwrap();
    p.write("short.a", "!<arch>\ntruncated");
    fs::copy(p.0.join("probe.o"), p.0.join("second.o")).unwrap();
    tool(&p, "ar", &["rcs", "both.a", "probe.o", "second.o"]);
    tool(
        &p,
        "cc",
        &[
            "-nostdlib",
            "-pie",
            "-Wl,--no-dynamic-linker",
            "-Wl,-E",
            "-Wl,-e,jx_probe_mix",
            "probe.o",
            "-o",
            "probe.pie",
        ],
    );
    for (option, message) in [
        ("--link-static=foreign.o", "x86_64-linux ELF64"),
        ("--link-static=short.o", "truncated ELF region"),
        ("--link-static=short.a", "truncated archive"),
        ("--link-static=probe.so", "expected ET_REL"),
        ("--link-shared=probe.o", "expected ET_DYN"),
        ("--link-shared=probe.pie", "PIE executable"),
        ("--link-static=both.a", "duplicate definition"),
        ("--link-shared=absent.so", "link input 'absent.so'"),
        ("--link-static=", "requires a library path"),
    ] {
        failure(build(&p, option, "app"), message);
        assert!(!p.0.join("app").exists());
    }
    for option in [
        "--backend=rust",
        "--target=aarch64-linux",
        "--target=x86_64-windows",
        "--target=aarch64-none-virt",
        "--link-static=probe.o",
    ] {
        let mut args = vec![
            "build",
            "main.jx",
            "--link-shared=probe.so",
            option,
            "-o",
            "app",
        ];
        if option.starts_with("--target") {
            args.push("--backend=jx");
        }
        let expected = if option.starts_with("--link") {
            "only one link input"
        } else {
            "requires the JX backend and target x86_64-linux"
        };
        failure(p.jx(&args), expected);
        assert!(!p.0.join("app").exists());
    }
    compile(
        &p,
        &MIX.replace(
            "int64_t jx_probe_mix",
            "extern int extra; int64_t jx_probe_mix",
        )
        .replace("+42", "+extra"),
    );
    failure(
        build(&p, "--link-static=probe.o", "app"),
        "unsupported static relocation",
    );
    assert!(!p.0.join("app").exists());
}

// The record must say what readelf sees: members for archives, DT_NEEDED and
// the loader only for a shared library, and the C ABI call in the source.
#[test]
fn trust_report_matches_readelf_for_every_link_input() {
    let p = Project::new("link-trust");
    compile(&p, MIX);
    p.write(
        "sum.c",
        "#include \"probe.h\"\nint32_t jx_probe_sum(const uint8_t *s, size_t n, int32_t len, int64_t *out) {*out = n; return len == 1 ? 0 : -1;}",
    );
    let member = "a-long-archive-member-name.o";
    tool(&p, "cc", &["-O2", "-fPIC", "-c", "sum.c", "-o", member]);
    tool(&p, "ar", &["rcs", "probe.a", member]);
    // One object and one shared library that define both symbols.
    tool(&p, "ld", &["-r", "probe.o", member, "-o", "both.o"]);
    tool(&p, "cc", &["-shared", "both.o", "-o", "both.so"]);
    p.write(
        "main.jx",
        "import {mix,byteSum} from 'std.abiProbe'\nprint(byteSum('abc',1),mix(1,2,3))",
    );
    let explain = success(p.jx(&["check", "main.jx", "--explain"]));
    assert!(
        explain.contains("main.jx:2:7: <module>: calls byteSum from std.abiProbe (C ABI)")
            && explain.contains("main.jx: trust boundary: C ABI"),
        "{explain}"
    );
    let dir = std::fs::canonicalize(&p.0).unwrap().display().to_string();
    for (option, input, kind, mode, members) in [
        (
            "",
            "bundled probe.o".to_string(),
            "object",
            "static",
            ["null", "null"],
        ),
        (
            "--link-static=both.o",
            format!("{dir}/both.o"),
            "object",
            "static",
            ["null", "null"],
        ),
        (
            "--link-static=probe.a",
            format!("{dir}/probe.a"),
            "archive",
            "static",
            ["\"probe.o\"", "\"a-long-archive-member-name.o\""],
        ),
    ] {
        let app = format!("app{}", option.len());
        let report = format!("{app}.json");
        let mut args = vec!["build", "main.jx", "-o", &app];
        let flag = format!("--trust-report={report}");
        args.push(&flag);
        if !option.is_empty() {
            args.push(option);
        }
        success(p.jx(&args));
        let text = std::fs::read_to_string(p.0.join(&report)).unwrap();
        let expected = format!(
            "\"link\": {{\n    \"input\": \"{input}\",\n    \"kind\": \"{kind}\",\n    \"mode\": \"{mode}\",\n    \"symbols\": [{{\"name\": \"jx_probe_mix\", \"member\": {}}}, {{\"name\": \"jx_probe_sum\", \"member\": {}}}]\n  }}",
            members[0], members[1]
        );
        assert!(text.contains(&expected), "{option}\n{text}");
        assert!(
            text.contains("\"interpreter\": null,\n    \"needed\": [],"),
            "{text}"
        );
        assert!(tool(&p, "readelf", &["-d", &app]).contains("There is no dynamic section"));
        assert!(!tool(&p, "readelf", &["-lW", &app]).contains("program interpreter"));
        success(run(&p, &app));
    }
    success(p.jx(&[
        "build",
        "main.jx",
        "-o",
        "shared",
        "--link-shared=both.so",
        "--trust-report=shared.json",
    ]));
    let text = std::fs::read_to_string(p.0.join("shared.json")).unwrap();
    let dynamic = tool(&p, "readelf", &["-d", "shared"]);
    let needed: Vec<_> = dynamic
        .lines()
        .filter(|l| l.contains("(NEEDED)"))
        .filter_map(|l| l.split_once("Shared library: [")?.1.strip_suffix(']'))
        .collect();
    assert_eq!(needed, [format!("{dir}/both.so")]);
    let interp = tool(&p, "readelf", &["-lW", "shared"]);
    let loader = interp
        .split_once("program interpreter: ")
        .and_then(|(_, t)| t.split_once(']'))
        .unwrap()
        .0;
    assert!(
        text.contains("\"kind\": \"shared library\",\n    \"mode\": \"shared\"")
            && text.contains(&format!(
                "\"interpreter\": \"{loader}\",\n    \"needed\": [\"{}\"],",
                needed[0]
            )),
        "{text}"
    );
}
