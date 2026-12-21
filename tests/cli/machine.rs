//! Black-box checks: no toolchain on PATH and no reliance on compiler internals.
use super::*;

#[path = "machine_data.rs"]
mod data;
#[path = "machine_jit_imports.rs"]
mod jit_imports;
#[path = "machine_objects.rs"]
mod objects;
#[path = "machine_windows.rs"]
mod windows;

fn isolated(project: &Project, args: &[&str]) -> Output {
    Command::new(JX)
        .current_dir(&project.0)
        .env_clear()
        .env("PATH", "/nonexistent")
        .args(args)
        .output()
        .unwrap()
}
pub(super) fn compile(p: &Project) -> Output {
    isolated(p, &["build", "main.jx", "--backend=jx", "-o", "app"])
}
fn jit(p: &Project) -> Output {
    isolated(p, &["run", "main.jx", "--jit", "--jit-stats"])
}

const LINUX: &str = "--target=x86_64-linux";
const AARCH64: &str = "--target=aarch64-linux";
const VIRT: &str = "--target=aarch64-none-virt";

#[test]
fn scalar_elf_needs_neither_toolchain_nor_source() {
    let p = Project::new("jx-standalone");
    p.write("main.jx", include_str!("../../examples/scalar.jx"));
    success(compile(&p));
    let bytes = fs::read(p.0.join("app")).unwrap();
    assert_eq!(&bytes[..4], b"\x7fELF");
    let headers = Command::new("readelf")
        .args(["-lWd", "app"])
        .current_dir(&p.0)
        .output()
        .unwrap();
    let text = success(headers);
    assert!(!text.contains("NEEDED") && !text.contains("INTERP") && !text.contains("RWE"));
    assert!(text.contains("GNU_STACK"));
    success(isolated(
        &p,
        &["build", "main.jx", LINUX, "--backend=jx", "-o", "explicit"],
    ));
    assert_eq!(fs::read(p.0.join("explicit")).unwrap(), bytes);
    fs::remove_file(p.0.join("main.jx")).unwrap();
    assert_eq!(success(p.app()), "42\n");
    assert_eq!(
        success(
            Command::new(p.0.join("explicit"))
                .env_clear()
                .output()
                .unwrap()
        ),
        "42\n"
    );
}

#[test]
fn aarch64_scalar_cross_build_needs_no_toolchain() {
    let p = Project::new("jx-arm-scalar");
    p.write("main.jx", include_str!("../../examples/scalar.jx"));
    success(isolated(
        &p,
        &["build", "main.jx", "--backend=jx", AARCH64, "-o", "app"],
    ));
    let bytes = fs::read(p.0.join("app")).unwrap();
    assert_eq!(&bytes[..7], b"\x7fELF\x02\x01\x01"); // ELF64, little endian
    assert_eq!(&bytes[16..20], &[2, 0, 183, 0]); // ET_EXEC, EM_AARCH64
    let headers = success(
        Command::new("readelf")
            .args(["-lWd", "app"])
            .env("LC_ALL", "C")
            .current_dir(&p.0)
            .output()
            .unwrap(),
    );
    assert!(headers.contains("LOAD") && headers.contains("GNU_STACK"));
    for forbidden in ["INTERP", "DYNAMIC", "NEEDED", "RWE"] {
        assert!(!headers.contains(forbidden), "{headers}");
    }
}

#[test]
fn aarch64_unsupported_types_fail_before_publication() {
    let p = Project::new("jx-arm-unsupported");
    for source in [r#"print("text")"#, "print(1.25)"] {
        p.write("main.jx", source);
        let out = isolated(
            &p,
            &["build", "main.jx", "--backend=jx", AARCH64, "-o", "app"],
        );
        assert!(out.stdout.is_empty());
        failure(out, "aarch64-linux");
        assert!(!p.0.join("app").exists());
        assert_eq!(fs::read_dir(&p.0).unwrap().count(), 1);
    }
}

#[test]
fn virt_reset_elf_has_symbols_and_static_storage_without_a_toolchain() {
    let p = Project::new("jx-virt-elf");
    p.write(
        "boot.jx",
        "fn main(input:i32,initial:i32,zero:i32):i32 {return input+initial+zero}",
    );
    success(isolated(
        &p,
        &["build", "boot.jx", "--backend=jx", VIRT, "-o", "firmware"],
    ));
    let bytes = fs::read(p.0.join("firmware")).unwrap();
    assert_eq!(&bytes[..7], b"\x7fELF\x02\x01\x01");
    assert_eq!(&bytes[16..20], &[2, 0, 183, 0]); // ET_EXEC, EM_AARCH64
    assert_eq!(&bytes[24..32], &[0; 8]); // reset vector in flash
    let report = success(
        Command::new("readelf")
            .args(["-SlrsWd", "firmware"])
            .env("LC_ALL", "C")
            .current_dir(&p.0)
            .output()
            .unwrap(),
    );
    assert!(report.contains("LOAD") && report.contains("There are no relocations"));
    for forbidden in ["INTERP", "DYNAMIC", "NEEDED", "RWE"] {
        assert!(!report.contains(forbidden), "{report}");
    }
    for (name, kind) in [
        (".text", "PROGBITS"),
        (".data", "PROGBITS"),
        (".bss", "NOBITS"),
        (".result", "NOBITS"),
        (".stack", "NOBITS"),
    ] {
        assert!(
            report
                .lines()
                .any(|line| line.split_whitespace().any(|s| s == name) && line.contains(kind)),
            "{report}"
        );
    }
    let symbol = |name: &str| {
        let line = report
            .lines()
            .find(|s| s.split_whitespace().last() == Some(name))
            .unwrap_or_else(|| panic!("missing {name} in {report}"));
        assert!(!line.contains("UND"), "{line}");
        u64::from_str_radix(line.split_whitespace().nth(1).unwrap(), 16).unwrap()
    };
    assert_eq!(symbol("_start"), 0);
    assert_eq!(symbol("vectors"), 0x800);
    assert!(symbol("__data_load") >= 0x1000);
    assert_eq!(symbol("__stack_top"), 0x40210000);
    assert!((1..=65536).contains(&symbol("__stack_required")));
}

#[test]
fn virt_integer_math_links_without_host_services_or_a_heap() {
    let p = Project::new("jx-virt-math");
    p.write(
        "boot.jx",
        &format!(
            "import {{readText}} from 'std.fs'\nimport {{argCount}} from 'std.process'\n{}",
            include_str!("../../examples/virt_math.jx")
        ),
    );
    success(isolated(
        &p,
        &["build", "boot.jx", "--backend=jx", VIRT, "-o", "app"],
    ));
    let elf = fs::read(p.0.join("app")).unwrap();
    // The two PT_LOAD segments contain only firmware and fixed data/BSS.
    let word = |at| u64::from_le_bytes(elf[at..at + 8].try_into().unwrap()) as usize;
    assert_eq!(&elf[56..58], &[2, 0]);
    assert_eq!(word(120 + 40), 16 + 4112);
    let text = &elf[word(64 + 8)..][..word(64 + 32)];
    for instruction in text.chunks_exact(4) {
        let opcode = u32::from_le_bytes(instruction.try_into().unwrap());
        assert_ne!(opcode & 0xffe0001f, 0xd4000001, "unexpected SVC");
    }
}

#[test]
fn virt_names_missing_services_in_dead_and_deferred_calls() {
    let p = Project::new("jx-virt-services");
    p.write("existing", "keep");
    for (module, name, body, service) in [
        (
            "fs",
            "readText",
            "const _, e = call('unused', 8)",
            "file system",
        ),
        (
            "fs",
            "writeTextNew",
            "const _, e = call('unused', 'x')",
            "file system",
        ),
        (
            "io",
            "readStdin",
            "const _, e = call(8)",
            "standard streams",
        ),
        (
            "io",
            "writeStdout",
            "const _, e = call('x')",
            "standard streams",
        ),
        (
            "io",
            "writeStderr",
            "const _, e = call('x')",
            "standard streams",
        ),
        ("process", "argCount", "call()", "process"),
        ("process", "arg", "const _, e = call(0)", "process"),
        ("process", "setExitCode", "defer call(a)", "process"),
    ] {
        p.write("boot.jx", &format!(
            "import {{{name} as call}} from 'std.{module}'\nfn main(a:i32,b:i32,c:i32):i32 {{\nif false {{ {body} }}\nreturn b}}"
        ));
        for path in ["new", "existing"] {
            let output = isolated(&p, &["build", "boot.jx", "--backend=jx", VIRT, "-o", path]);
            let error = String::from_utf8_lossy(&output.stderr);
            assert!(error.contains("boot.jx:3:"), "{error}");
            failure(
                output,
                &format!("aarch64-none-virt: runtime service unavailable: {service}"),
            );
            assert!(!p.0.join("new").exists());
            assert_eq!(fs::read(p.0.join("existing")).unwrap(), b"keep");
            assert!(!p.0.join("unused").exists());
        }
    }
}

#[test]
fn virt_rejects_bad_entries_unbounded_stack_and_missing_services_before_publication() {
    let p = Project::new("jx-virt-rejections");
    p.write("existing", "keep");
    for (source, message) in [
        ("print(42)", "main"),
        ("fn main(a:i32,b:i32):i32 => a+b", ""),
        ("fn main(a:bool,b:i32,c:i32):i32 => b+c", ""),
        ("fn main(a:i32,b:i32,c:i32):bool => a==b", ""),
        (
            "fn f(n:i32):i32 => n==0 ? 0 : 1+f(n-1)\nfn main(a:i32,b:i32,c:i32):i32 => f(a)",
            "stack",
        ),
        (
            "const xs:i32[]=[1];fn main(a:i32,b:i32,c:i32):i32 => xs[0]",
            "no heap allocator",
        ),
        (
            "fn main(a:i32,b:i32,c:i32):i32 {if a==0 {errdefer print(String(b))} return c}",
            "",
        ),
        (
            "import {setDeadline} from 'std.task'\nfn main(a:i32,b:i32,c:i32):i32 {parallel all {setDeadline(500)} return c}",
            "no thread runtime",
        ),
    ] {
        p.write("boot.jx", source);
        for name in ["firmware", "existing"] {
            let out = isolated(&p, &["build", "boot.jx", "--backend=jx", VIRT, "-o", name]);
            assert!(out.stdout.is_empty() && !out.stderr.is_empty(), "{source}");
            failure(out, message);
            assert!(!p.0.join("firmware").exists(), "{source}");
            assert_eq!(fs::read(p.0.join("existing")).unwrap(), b"keep");
            assert_eq!(fs::read_dir(&p.0).unwrap().count(), 2);
        }
    }
}

#[test]
fn invalid_targets_never_publish_or_replace_an_output() {
    let p = Project::new("jx-target-errors");
    p.write("main.jx", "print(42)");
    p.write("existing", "keep");
    for flags in [
        &["--backend=jx", "--target=unknown"][..],
        &["--backend=jx", "--target"],
        &["--backend=jx", "--target="],
        &[LINUX, "--backend=jx", LINUX],
        &[LINUX],
    ] {
        for name in ["new", "existing"] {
            let mut args = vec!["build", "main.jx", "-o", name];
            args.extend_from_slice(flags);
            let out = isolated(&p, &args);
            assert!(out.stdout.is_empty() && !out.stderr.is_empty());
            // In particular, a missing backend must fail before trying rustc.
            assert!(!String::from_utf8_lossy(&out.stderr).contains("cannot launch rustc"));
            failure(out, "");
            assert!(!p.0.join("new").exists());
            assert_eq!(fs::read(p.0.join("existing")).unwrap(), b"keep");
            assert_eq!(fs::read_dir(&p.0).unwrap().count(), 2);
        }
    }
}

#[test]
fn explicit_target_survives_in_runtime_repro_after_relocation() {
    let p = Project::new("jx-target-repro");
    p.write("main.jx", "print(42)\nprint(1%0)");
    success(isolated(
        &p,
        &[
            "--diagnostic=json",
            "build",
            "main.jx",
            "--backend=jx",
            LINUX,
            "-o",
            "original",
        ],
    ));
    fs::rename(p.0.join("original"), p.0.join("app")).unwrap();
    fs::remove_file(p.0.join("main.jx")).unwrap();
    let out = p.app();
    assert_eq!(out.stdout, b"42\n");
    let report = String::from_utf8_lossy(&out.stderr);
    assert_eq!(report.lines().count(), 1);
    assert!(report.contains(r#""mode":"jx-aot","phase":"runtime""#));
    assert!(report.contains(r#""repro":[["jx","--diagnostic=json","build","main.jx","--backend=jx","--target=x86_64-linux","-o","./jx-repro"],["./jx-repro"]]"#), "{report}");
    failure(out, r#""code":"JX1002""#);
}

#[test]
fn jit_calls_are_counted_and_other_functions_stay_in_vm() {
    let p = Project::new("jit-counter");
    let vm=success(p.run("fn twice(a:i32):i32 {return a*2}\nfn outer(a:i32):i32 {print(a);return twice(a)}\nprint(outer(6))\nprint(twice(-2))"));
    let out = jit(&p);
    assert!(out.status.success());
    assert_eq!(out.stdout, vm.as_bytes());
    assert_eq!(out.stderr, b"jit: compiled=1 calls=2\n");
}

#[test]
fn shared_backend_checks_forward_calls_merges_and_signed_boundaries() {
    let p = Project::new("jx-scalar-branches");
    let source = r#"
fn first(x:i32): i32 {return pick(x, 3, 4, true)}
fn pick(a:i32,b:i32,c:i32,d:bool):i32 {
    const v = b * c
    if d { if a < 0 {const v = a; return v} }
    return a >= 5 ? a : (a == 0 ? a : v - a)
}
print(first(-2147483648))
print(first(2147483647))
print(first(0))
print(first(3))
print(pick(-1, 2, 3, false))
"#;
    let vm = success(p.run(source));
    assert_eq!(vm, "-2147483648\n2147483647\n0\n9\n7\n");
    assert_eq!(success(isolated(&p, &["run", "main.jx", "--jit"])), vm);
    success(compile(&p));
    assert_eq!(success(p.app()), vm);
}

#[test]
fn checked_math_fails_only_on_selected_path_without_replaying_effects() {
    for (tag, expr) in [
        ("add", "2147483647+x"),
        ("sub", "-2147483648-x"),
        ("mul", "1073741824*x"),
    ] {
        let p = Project::new(&format!("jx-error-{tag}"));
        let src = format!(
            "fn f(x:i32):i32 {{return x==0 ? 17 : {expr}}}\nfn g(x:i32):i32 {{return f(x)}}\nprint(g(0))\nprint(g(2))"
        );
        let vm = p.run(&src);
        let location = String::from_utf8_lossy(&vm.stderr)
            .split("main.jx:")
            .last()
            .unwrap()
            .trim()
            .to_string();
        failure(vm, "i32 overflow");
        success(compile(&p));
        for out in [jit(&p), p.app()] {
            assert_eq!(out.stdout, b"17\n");
            failure(out, &location);
        }
    }
}

fn compare_scalar(case: &str, source: &str, expected: &str, calls: usize) {
    let p = Project::new(case);
    assert_eq!(success(p.run(source)), expected);
    let out = jit(&p);
    assert_eq!(
        out.stderr,
        format!("jit: compiled=1 calls={calls}\n").as_bytes()
    );
    assert!(out.status.success());
    assert_eq!(out.stdout, expected.as_bytes());
    success(compile(&p));
    fs::remove_file(p.0.join("main.jx")).unwrap();
    assert_eq!(success(p.app()), expected);
}

#[test]
fn mutable_scalars_snapshot_aliases_and_respect_shadowing() {
    compare_scalar(
        "scalar-snapshot",
        r#"
fn f(x:i32, flag:bool):i32 {
    let a = x
    const original = a
    let b = a
    if flag { a = a + 1 } else { b = b - 1 }
    { let a = 5; a = a * 2; b = b + a }
    return original * 100 + a * 10 + b
}
print(f(2,true))
print(f(2,false))
"#,
        "242\n231\n",
        2,
    );
    let p = Project::new("scalar-reassigned");
    let vm = success(p.run("fn f() {let a=1;const before=a;a=true;print(a,before)}\nf()"));
    assert_eq!(vm, "true 1\n");
    success(compile(&p));
    assert_eq!(success(p.app()), vm);

    let p = Project::new("scalar-readonly");
    for code in [
        "const a=1; a=2",
        "let a:i32=1; a=true",
        "a=1; let a=2",
        "let a=a",
    ] {
        p.write(
            "main.jx",
            &format!("fn f():i32 {{ {code}; return 0 }}\nprint(f())"),
        );
        failure(compile(&p), "");
        assert!(!p.0.join("app").exists());
    }
}

#[test]
fn scalar_range_freezes_bounds_and_preserves_nested_cursors() {
    compare_scalar(
        "scalar-range",
        include_str!("../../examples/scalar_loop.jx"),
        "45\n0\n0\n",
        3,
    );
    compare_scalar(
        "scalar-nested",
        r#"
fn f(lo:i32, hi:i32):i32 {
    let n = 0
    for i in lo..hi {
        hi = 0
        for j in 0..2 { n = n + 1; j = 99 }
        if i == -2 {return n}
        i = 99
    }
    return n
}
print(f(1,5))
print(f(-3,0))
print(f(2147483645,2147483647))
print(f(2147483647,-2147483648))
"#,
        "8\n4\n4\n0\n",
        4,
    );
}

#[test]
fn standalone_range_evaluates_endpoint_calls_left_to_right() {
    let p = Project::new("jx-range-calls");
    let source = "fn start(x:i32):i32 {return 1+x}\nfn end(x:i32):i32 {return 2*x}\nlet n=3\nfor i in start(2)..end(n) {print(i); n=0}\nfor j in start(2147483647)..end(2147483647) {print(99)}";
    let vm = p.run(source);
    success(compile(&p));
    for out in [vm, p.app()] {
        assert_eq!(out.stdout, b"3\n4\n5\n");
        failure(out, "1:30: i32 overflow");
    }
}

#[test]
fn scalar_range_reports_the_first_overflow_without_replay() {
    let p = Project::new("scalar-overflow");
    let src = format!(
        "{}print(total(65536))\nprint(total(65537))",
        include_str!("../../examples/scalar_loop.jx")
    );
    let vm = p.run(&src);
    success(compile(&p));
    let native = jit(&p);
    assert!(native.stderr.starts_with(b"jit: compiled=1 calls=5\n"));
    for out in [vm, native, p.app()] {
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(out.stdout, b"45\n0\n0\n2147450880\n");
        failure(out, "5:33: i32 overflow");
    }
}

#[test]
fn loop_jumps_target_the_innermost_step_or_condition() {
    compare_scalar(
        "loop-jumps",
        r#"
fn loops(n:i32):i32 {
    let i = 20
    let value = 0
    for (let i=0; i<n; i+=1) {
        if i == 1 {continue}
        if i == 4 {break}
        for j in 0..5 {
            if j == 1 {continue}
            if j == 3 {break}
            value += j
        }
    }
    while n > 0 {
        n -= 1
        if n > 2 {continue}
        if n == 0 {break}
        value += 1
    }
    do { value += 1; continue } while (false);
    for (;;) { break }
    return i + value
}
print(loops(0))
print(loops(6))
"#,
        "21\n29\n",
        2,
    );
}

#[test]
fn continue_checks_step_overflow_but_break_skips_it() {
    let p = Project::new("loop-step-error");
    let vm = p.run("fn f(stop:bool):i32 {\nfor (let i=2147483647; true; i=i+1) {\nif stop {break}\ncontinue\n}\nreturn 42\n}\nprint(f(true))\nprint(f(false))");
    success(compile(&p));
    let native = jit(&p);
    assert!(native.stderr.starts_with(b"jit: compiled=1 calls=2\n"));
    for out in [vm, native, p.app()] {
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(out.stdout, b"42\n");
        failure(out, "2:33: i32 overflow");
    }
}

#[test]
fn self_tail_calls_reuse_the_frame_and_swap_old_parameters() {
    let p = Project::new("tail-swap");
    let src = include_str!("../../examples/control_flow.jx");
    let expected = "13\n42\n";
    assert_eq!(success(p.run(src)), expected);
    let out = jit(&p);
    assert!(out.status.success());
    assert_eq!(out.stdout, expected.as_bytes());
    assert_eq!(out.stderr, b"jit: compiled=2 calls=2\n");
    success(compile(&p));
    fs::remove_file(p.0.join("main.jx")).unwrap();
    assert_eq!(success(p.app()), expected);
}

#[test]
fn tail_arguments_use_old_locals_and_fail_in_source_order() {
    let p = Project::new("tail-errors");
    let src = "fn f(n:i32, a:i32, b:i32):i32 {\nlet v = a+1\nif n==0 {return v}\nreturn f(n-1, b+1, b*2)\n}\nprint(f(2,1,2))\nprint(f(1,2,2147483647))";
    let vm = p.run(src);
    success(compile(&p));
    let native = jit(&p);
    assert!(native.stderr.starts_with(b"jit: compiled=1 calls=2\n"));
    for out in [vm, native, p.app()] {
        assert_eq!(out.stdout, b"6\n");
        failure(out, "4:16: i32 overflow");
    }
}

#[test]
fn hot_jit_counts_each_definition_and_reuses_only_its_own_code() {
    let p = Project::new("jit-hot");
    p.write("dep.jx", "export fn f(x:i32):i32 {return x+10}");
    p.write("main.jx", "import {f as other} from './dep'\nfn f(x:i32):i32 {return x+1}\nprint(f(1))\nprint(other(1))\nprint(f(3))\nprint(f(4))");
    for (flag, stats) in [
        (
            "--jit-hot=5",
            "compiled=0 calls=0 cold=4 declined=0 bytes=0",
        ),
        (
            "--jit-hot=2",
            "compiled=1 calls=2 cold=2 declined=0 bytes=4096",
        ),
        (
            "--jit-hot=1",
            "compiled=2 calls=4 cold=0 declined=0 bytes=8192",
        ),
    ] {
        let out = isolated(&p, &["run", "main.jx", flag, "--jit-stats"]);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, b"2\n11\n4\n5\n");
        assert_eq!(out.stderr, format!("jit: {stats}\n").as_bytes());
    }
    for flag in ["--jit-hot=0", "--jit-hot=-1", "--jit-hot=", "--jit-hot=x"] {
        failure(
            isolated(&p, &["run", "main.jx", flag]),
            "positive call count",
        );
    }
}

#[test]
fn hot_jit_does_not_retry_a_compiled_error() {
    let p = Project::new("jit-hot-error");
    let vm = p.run("fn add(x:i32):i32 {return x+1}\nprint(add(1))\nprint(add(2147483647))");
    let hot = isolated(&p, &["run", "main.jx", "--jit-hot=2", "--jit-stats"]);
    assert_eq!(hot.status.code(), Some(1));
    assert_eq!(hot.stdout, b"2\n");
    let error = hot
        .stderr
        .strip_prefix(b"jit: compiled=1 calls=1 cold=1 declined=0 bytes=4096\n")
        .unwrap();
    assert_eq!(error, vm.stderr);
    failure(vm, "i32 overflow");
}

#[test]
fn hot_jit_limits_executable_bytes_and_remembers_declined_definitions() {
    let p = Project::new("jit-hot-cap");
    let mut source = String::new();
    // Keep each function on two pages even with register forwarding. Doubling
    // zero uses one new slot per addition, staying below the 256-slot limit.
    let body = "x=x+x;".repeat(220);
    for i in 0..129 {
        source.push_str(&format!(
            "fn f{i}(x:i32):i32 {{{body}return x}}\nprint(f{i}(0))\n"
        ));
    }
    source.push_str("print(f128(0))\nprint(f0(0))");
    p.write("main.jx", &source);
    let out = isolated(&p, &["run", "main.jx", "--jit-hot=1", "--jit-stats"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, "0\n".repeat(131).as_bytes());
    assert_eq!(
        out.stderr,
        b"jit: compiled=128 calls=129 cold=0 declined=1 bytes=1048576\n"
    );
}

#[test]
fn bitwise_shifts_and_remainders_use_signed_i32_semantics() {
    compare_scalar(
        "scalar-bits",
        include_str!("../../examples/scalar_bits.jx"),
        "81\n37\n0\n",
        3,
    );
    compare_scalar(
        "scalar-shift",
        r#"
fn f(x:i32,n:i32,op:i32):i32 {
    if op==0 {return x << n}
    if op==1 {return x >> n}
    if op==2 {return x >>> n}
    return x % n
}
print(f(1,31,0))
print(f(-2147483648,31,1))
print(f(-2147483648,31,2))
print(f(-1,0,2))
print(f(-17,5,3))
print(f(17,-5,3))
print(f(-2147483648,-3,3))
print(f(2147483647,-1,3))
"#,
        "-2147483648\n-1\n1\n-1\n-2\n2\n-2\n0\n",
        8,
    );
}

#[test]
fn scalar_faults_propagate_without_hardware_traps_or_replay() {
    for (i, (op, left, right, error)) in [
        ("%", 17, 0, "remainder by zero"),
        ("%", i32::MIN, -1, "i32 overflow"),
        ("<<", 1, -1, "shift count must be in 0..31"),
        (">>", -2, 32, "shift count must be in 0..31"),
        (">>>", -1, i32::MIN, "shift count must be in 0..31"),
    ]
    .into_iter()
    .enumerate()
    {
        let p = Project::new(&format!("jx-trap-{i}"));
        let vm = p.run(&format!("fn f(a:i32,b:i32):i32 {{return a==42 ? a : a {op} b}}\nfn g(x:i32):i32 {{return f(x,{right})}}\nprint(g(42))\nprint(g({left}))"));
        let diagnostic = format!("1:45: {error}");
        success(compile(&p));
        let eager = jit(&p);
        let hot = isolated(&p, &["run", "main.jx", "--jit-hot=2", "--jit-stats"]);
        assert!(eager.stderr.starts_with(b"jit: compiled=2 calls=2\n"));
        assert!(
            hot.stderr
                .starts_with(b"jit: compiled=1 calls=1 cold=2 declined=0 bytes=4096\n")
        );
        for out in [vm, eager, hot, p.app()] {
            assert_eq!(out.status.code(), Some(1));
            assert_eq!(out.stdout, b"42\n");
            failure(out, &diagnostic);
        }
    }
}

#[test]
fn register_slots_survive_joins_backedges_and_distant_spills() {
    let mut src = String::from("fn f(x:i32,y:i32,z:i32,w:i32):i32 {\n");
    for i in 0..48 {
        src.push_str(&format!("let v{i} = x+{i}\n"));
    }
    src.push_str("let flag = y<z\nlet result = 0\nwhile flag { result += w; y+=1; flag = y<z }\n");
    for i in 0..48 {
        src.push_str(&format!("result+=v{i}\n"));
    }
    src.push_str("return result}\nprint(f(1,2,5,10))\nprint(f(-1,8,4,7))");
    compare_scalar("scalar-spills", &src, "1206\n1080\n", 2);
}

#[test]
fn nested_calls_do_not_clobber_live_arguments_or_saved_comparisons() {
    let p = Project::new("scalar-call-live");
    let src = r#"
fn inner(a:i32,b:i32,c:i32,d:i32):i32 {return (a%b)+(c<<d)}
fn outer(a:i32,b:i32,c:i32,d:i32):i32 {
    let saved = a < b
    let x = inner(d,c,b,a)
    if saved {x += inner(a,b,c,d)}
    return saved ? x+a+b+c+d : x-d
}
print(outer(1,2,3,4))
print(outer(3,2,5,6))
"#;
    let expected = "64\n11\n";
    assert_eq!(success(p.run(src)), expected);
    let out = jit(&p);
    assert!(out.status.success());
    assert_eq!(out.stdout, expected.as_bytes());
    // Two entries into outer, not three VM calls to inner.
    assert_eq!(out.stderr, b"jit: compiled=2 calls=2\n");
    success(compile(&p));
    assert_eq!(success(p.app()), expected);
}

#[test]
fn annotated_tail_cycles_preserve_overflow_sites_without_jit_compilation() {
    let p = Project::new("jx-total-tail-cycles");
    // Both bodies always transfer control. Only the checked increment can
    // terminate the program, either immediately or after many frame reuses.
    for (n, line) in [(i32::MAX, 1), (i32::MAX - 20001, 2)] {
        let source = format!(
            "fn left(n:i32):i32 => right(n+1)\nfn right(n:i32):i32 => left(n+1)\n\
             print(12)\nprint(left({n}))"
        );
        p.write("main.jx", &source);
        let reference = p.backends();
        assert_eq!(reference.status.code(), Some(1));
        assert_eq!(reference.stdout, b"12\n");
        assert_eq!(
            reference.stderr,
            format!("main.jx:{line}:30: i32 overflow\n").as_bytes()
        );
        for (flag, stats) in [
            ("--jit", "jit: compiled=0 calls=0\n"),
            (
                "--jit-hot=2",
                "jit: compiled=0 calls=0 cold=0 declined=0 bytes=0\n",
            ),
        ] {
            let out = isolated(&p, &["run", "main.jx", flag, "--jit-stats"]);
            assert_eq!(out.status, reference.status);
            assert_eq!(out.stdout, reference.stdout);
            assert_eq!(
                out.stderr.strip_prefix(stats.as_bytes()),
                Some(reference.stderr.as_slice()),
                "{flag}: {out:?}"
            );
        }
    }
}

#[test]
fn linked_groups_support_general_recursion_and_mutual_tail_jumps() {
    let p = Project::new("scalar-call-groups");
    let source = include_str!("../../examples/recursion.jx");
    assert_eq!(success(p.run(source)), "144\n89\n");
    assert_eq!(success(p.native()), "144\n89\n");
    let out = jit(&p);
    assert!(out.status.success());
    assert_eq!(out.stdout, b"144\n89\n");
    assert_eq!(out.stderr, b"jit: compiled=4 calls=2\n");
    success(compile(&p));
    let headers = success(
        Command::new("readelf")
            .args(["-lW", "app"])
            .current_dir(&p.0)
            .output()
            .unwrap(),
    );
    assert_eq!(
        headers.lines().filter(|line| line.contains("LOAD")).count(),
        2
    );
    assert!(!headers.contains("RWE"));
    assert_eq!(success(p.app()), "144\n89\n");
}

#[test]
fn recursive_limits_include_vm_frames_and_do_not_replay() {
    let p = Project::new("scalar-depth");
    let sum = "fn sum(n:i32):i32 => n==0 ? 0 : n + sum(n-1)\n";
    let vm = p.run(&format!("{sum}print(sum(1023))\nprint(sum(1024))"));
    let rust = p.native();
    success(compile(&p));
    for out in [
        vm,
        rust,
        jit(&p),
        isolated(&p, &["run", "main.jx", "--jit-hot=2"]),
        p.app(),
    ] {
        assert_eq!(out.stdout, b"523776\n");
        failure(out, "1:37: call depth exceeded");
    }
    let p = Project::new("scalar-depth-outer");
    let vm = p.run(&format!(
        "{sum}fn outer(n:i32):i32 {{print(7);return sum(n)+1}}\nprint(outer(1023))"
    ));
    for out in [vm, jit(&p), p.native()] {
        assert_eq!(out.stdout, b"7\n");
        failure(out, "1:37: call depth exceeded");
    }
}

#[test]
fn jit_rejects_transitive_effects_without_losing_unrelated_entries() {
    let p = Project::new("scalar-effect-closure");
    let src = "fn top(n:i32):i32 => middle(n)+2\nfn middle(n:i32):i32 => effect(n)\nfn effect(n:i32):i32 {print(9);return pure(n)}\nfn pure(n:i32):i32 => n*2\nprint(top(20))";
    assert_eq!(success(p.run(src)), "9\n42\n");
    let out = jit(&p);
    assert!(out.status.success());
    assert_eq!(out.stdout, b"9\n42\n");
    assert_eq!(out.stderr, b"jit: compiled=1 calls=1\n");
    success(compile(&p));
    assert_eq!(success(p.app()), "9\n42\n");
}

#[test]
fn strict_backend_refuses_unsupported_sources_and_never_replaces_output() {
    let p = Project::new("jx-scalar-refusal");
    for source in [
        "fn f(n:i32):i32 {return n & true}\nprint(f(5))",
        "print(unknown)",
        "fn f(x:i32):i32 {return f(x)}\nprint(f(1))",
        "fn f(x:i32):i32 {return g(x)}\nfn g(x:i32):i32 {return f(x)}\nprint(f(1))",
        "fn f(x:i32):i32 {let f=1;return x==0 ? 0 : f(x-1)}\nprint(f(1))",
        "fn f(x:i32):i32 {for(let i=0;i<x;i+=1){};return i}\nprint(f(2))",
        "fn f(x:i32):i32 {return x}\nprint(f(true))",
        "fn f(x:i32):i32 {if x>0 {return x}}\nprint(f(0))",
    ] {
        p.write("main.jx", source);
        failure(compile(&p), "");
        assert!(!p.0.join("app").exists());
    }
    p.write("main.jx", "print(42)");
    p.write("app", "keep me");
    failure(compile(&p), "app:");
    assert_eq!(fs::read_to_string(p.0.join("app")).unwrap(), "keep me");
}

#[test]
fn cross_targets_allocate_only_for_aggregates_and_import_pid_on_demand() {
    let p = Project::new("jx-cross-aggregate");
    let sample = include_str!("../../examples/cross_target.jx");
    assert_eq!(
        success(p.run(sample)),
        "784 false 41 4 5 39\n39 40 true false 8\n4 2 -5 9 9 true true\ntrue true\n"
    );
    for (target, name) in [(AARCH64, "arm"), ("--target=x86_64-windows", "win")] {
        let compile = |output: &str| successful_image(&p, target, output);
        p.write("main.jx", "print(42)");
        let tiny = compile(&format!("scalar-{name}"));
        p.write("main.jx", sample);
        let image = compile(name);
        assert_eq!(image, compile(&format!("again-{name}")));
        assert!(image.len() < 64 * 1024);
        if target == AARCH64 {
            assert_eq!(tiny[56], 2);
            assert_eq!(image[56], 3);
            let segment = &image[64 + 2 * 56..];
            assert_eq!(&segment[..8], &[1, 0, 0, 0, 6, 0, 0, 0]);
            assert_eq!(&segment[32..40], &[0; 8]);
            assert_eq!(&segment[40..48], &(8u64 << 20).to_le_bytes());
        } else {
            let pid = b"GetCurrentProcessId\0";
            assert!(!tiny.windows(pid.len()).any(|w| w == pid));
            assert!(image.windows(pid.len()).any(|w| w == pid));
        }
    }
}

fn successful_image(p: &Project, target: &str, output: &str) -> Vec<u8> {
    success(isolated(
        p,
        &["build", "main.jx", "--backend=jx", target, "-o", output],
    ));
    fs::read(p.0.join(output)).unwrap()
}

#[test]
fn cross_targets_reject_unsupported_layouts_without_publication() {
    let p = Project::new("jx-cross-layout");
    p.write("existing", "keep");
    for source in [
        "const xs:f64[]=[1.5]; print(xs[0])",
        "const xs:i32[][]=[[4]]; print(xs[0][0])",
        "const xs:i32[]=[1]; print(xs)",
        "const obj={n:42}; print(obj.n)",
    ] {
        p.write("main.jx", source);
        success(p.jx(&["run", "main.jx"]));
        for target in [AARCH64, "--target=x86_64-windows"] {
            for output in ["existing", "new"] {
                let out = isolated(
                    &p,
                    &["build", "main.jx", "--backend=jx", target, "-o", output],
                );
                failure(out, target.strip_prefix("--target=").unwrap());
                assert!(!p.0.join("new").exists());
                assert_eq!(fs::read(p.0.join("existing")).unwrap(), b"keep");
            }
        }
    }
}
