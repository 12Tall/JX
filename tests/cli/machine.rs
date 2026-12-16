//! Black-box checks: no toolchain on PATH and no reliance on compiler internals.
use super::*;

fn isolated(project: &Project, args: &[&str]) -> Output {
    Command::new(JX)
        .current_dir(&project.0)
        .env_clear()
        .env("PATH", "/nonexistent")
        .args(args)
        .output()
        .unwrap()
}
fn compile(p: &Project) -> Output {
    isolated(p, &["build", "main.jx", "--backend=jx", "-o", "app"])
}
fn jit(p: &Project) -> Output {
    isolated(p, &["run", "main.jx", "--jit", "--jit-stats"])
}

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
    fs::remove_file(p.0.join("main.jx")).unwrap();
    assert_eq!(success(p.app()), "42\n");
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
    let p = Project::new("scalar-readonly");
    for code in [
        "const a=1; a=2",
        "let a=1; a=true",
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
fn strict_backend_refuses_unsupported_sources_and_never_replaces_output() {
    let p = Project::new("jx-scalar-refusal");
    for source in [
        "print(1.25)",
        "print(unknown)",
        "fn f(x:i32):i32 {return f(x)}\nprint(f(1))",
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
