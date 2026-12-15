//! Black-box checks of the public CLI. No interpreter internals are used.
use std::fs;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const JX: &str = env!("CARGO_BIN_EXE_jx");

fn jx(args: &[&str]) -> Output {
    Command::new(JX).args(args).output().unwrap()
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    String::from_utf8(output.stdout).unwrap()
}

fn failure(output: Output, expected: &str) {
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{err}");
    assert!(err.contains(expected), "expected {expected:?}, got {err:?}");
    assert!(!err.contains("panicked"));
}

fn workspace(name: &str) -> PathBuf {
    let path =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    path
}

// Only run self-updates against a copy. The isolated PATH has no real curl.
fn update_fixture(name: &str) -> PathBuf {
    let dir = workspace(name).canonicalize().unwrap();
    symlink("installed", dir.join("jx")).unwrap();
    symlink("/usr/bin/sha256sum", dir.join("sha256sum")).unwrap();
    let curl = dir.join("curl");
    fs::write(
        &curl,
        r#"#!/bin/sh
set -eu
for url do :; done
case "$url" in
  https://github.com/12Tall/JX/releases/latest/download/SHA256SUMS)
    exec /bin/cat SHA256SUMS ;;
  https://github.com/12Tall/JX/releases/download/v99.0.0/jx-v99.0.0-linux-x86_64-musl)
    echo fetched >> requests
    test -f payload || exit 22
    exec /bin/cat payload ;;
  *) exit 2 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(curl, fs::Permissions::from_mode(0o700)).unwrap();
    // Copy in a separate process: a parallel test's fork must not inherit a
    // writable descriptor to the executable and cause ETXTBSY at launch.
    success(
        Command::new("cp")
            .arg(JX)
            .arg(dir.join("installed"))
            .output()
            .unwrap(),
    );
    dir
}

fn update(dir: &Path, args: &[&str]) -> Output {
    Command::new(dir.join("jx"))
        .current_dir(dir)
        .env_clear()
        .env("PATH", dir)
        .arg("update")
        .args(args)
        .output()
        .unwrap()
}

fn manifest(dir: &Path, version: &str, digest: &str) {
    fs::write(
        dir.join("SHA256SUMS"),
        format!("{digest}  jx-v{version}-linux-x86_64-musl\n"),
    )
    .unwrap();
}

fn payload_digest(dir: &Path) -> String {
    let result = Command::new("sha256sum")
        .current_dir(dir)
        .arg("payload")
        .output()
        .unwrap();
    success(result)[..64].to_owned()
}

#[test]
fn update_check_is_read_only_and_never_downgrades() {
    let dir = update_fixture("update-check");
    assert!(success(update(&dir, &["--help"])).contains("--check"));
    failure(update(&dir, &["--force"]), "jx update [--check]");
    for version in ["0.0.0", env!("CARGO_PKG_VERSION")] {
        manifest(&dir, version, &"a".repeat(64));
        assert!(success(update(&dir, &[])).contains("up to date"));
    }
    manifest(&dir, "99.0.0", &"a".repeat(64));
    assert!(success(update(&dir, &["--check"])).contains("Update available"));
    assert!(!dir.join("requests").exists());
    assert!(!dir.join(".jx-update").exists());
    assert_eq!(
        fs::read(dir.join("installed")).unwrap(),
        fs::read(JX).unwrap()
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn failed_update_preserves_the_existing_installation() {
    let dir = update_fixture("update-failure");
    manifest(&dir, "99.0.0", &"0".repeat(64));
    failure(update(&dir, &[]), "download failed");
    fs::write(dir.join("payload"), b"not a binary").unwrap();
    failure(update(&dir, &[]), "SHA256 mismatch");
    manifest(&dir, "99.0.0", &payload_digest(&dir));
    failure(update(&dir, &[]), "ELF");
    fs::copy(JX, dir.join("payload")).unwrap();
    manifest(&dir, "99.0.0", &payload_digest(&dir));
    failure(update(&dir, &[]), "version check");
    assert!(!dir.join(".jx-update").exists());
    fs::create_dir(dir.join(".jx-update")).unwrap();
    failure(update(&dir, &[]), "cannot create");
    assert!(dir.join(".jx-update").is_dir());
    assert_eq!(
        fs::read(dir.join("installed")).unwrap(),
        fs::read(JX).unwrap()
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn update_replaces_the_verified_binary_behind_a_symlink() {
    let dir = update_fixture("update-install");
    fs::write(
        dir.join("fixture.rs"),
        r#"fn main() { println!("jx 99.0.0"); }"#,
    )
    .unwrap();
    success(
        Command::new("rustc")
            .current_dir(&dir)
            .args(["fixture.rs", "-o", "payload"])
            .output()
            .unwrap(),
    );
    manifest(&dir, "99.0.0", &payload_digest(&dir));
    assert!(success(update(&dir, &[])).contains("-> 99.0.0"));
    assert!(dir.join("jx").is_symlink());
    assert!(!dir.join(".jx-update").exists());
    assert_eq!(
        success(
            Command::new(dir.join("jx"))
                .arg("--version")
                .output()
                .unwrap()
        ),
        "jx 99.0.0\n"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn run_files_in_both_modes() {
    assert_eq!(success(jx(&["examples/hello.js"])), "你好，世界！\n42\n");
    assert_eq!(success(jx(&["run", "examples/answer.jx"])), "JX 42\n");
    failure(
        jx(&["run", "examples/no-such-file.jx"]),
        "examples/no-such-file.jx",
    );
}

#[test]
fn js_and_jx_do_not_share_integer_overflow_rules() {
    let dir = workspace("numbers");
    let path = dir.join("in.js");
    fs::write(&path, "console.log(2147483647 + 1, 1 / -0, 0 / 0);").unwrap();
    assert_eq!(
        success(jx(&[path.to_str().unwrap()])),
        "2147483648 -Infinity NaN\n"
    );
    fs::write(&path, "const n: i32 = 3;").unwrap();
    failure(
        jx(&[path.to_str().unwrap()]),
        "type annotations require a .jx file",
    );
    failure(jx(&["-e", "print(2147483647 + 1);"]), "overflow");
    failure(jx(&["-e", "print(-2147483648 - 1);"]), "overflow");
    failure(jx(&["-e", "print(9007199254740993);"]), "i32");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn precedence_unicode_and_lazy_branches() {
    let source = r#"
        /* Unicode */ let 数: int32 = 8
        数 = 数 - 3 - 1; // left associative
        print('结果:' + 数, (2 + 3) * 4, 3 + 2 * 4, !false);
        print(数 === 4 ? 42 : missing(), false ? 1 % 0 : 7);
        print(3.0 / 2, 1e-3, 'a\tb');
    "#;
    assert_eq!(
        success(jx(&["-e", source])),
        "结果:4 20 11 true\n42 7\n1.5 0.001 a\tb\n"
    );
}

#[test]
fn function_calls_preserve_earlier_values_and_check_returns() {
    let source = "function f(x) { return x + 1; } function g(a, b) { return a * b; } print(2 + g(f(3), f(4)));";
    assert_eq!(success(jx(&["-e", source])), "22\n");
    failure(
        jx(&["-e", "function f(x: i32) { return x; } f(2.5);"]),
        "i32",
    );
    failure(
        jx(&[
            "-e",
            "function f() {return false;} function g(): i32 {return f();} g();",
        ]),
        "i32",
    );
    failure(
        jx(&["-e", "function f(x) {return x;} f();"]),
        "expects 1 arguments",
    );
}

#[test]
fn function_bodies_support_locals_and_blocks() {
    let source = r#"
        let x: i32 = 50;
        function scale(x: i32): i32 {
            const step: i32 = 3;
            let y = x;
            { let x = step; y = y * x; }
            x = x + 1;
            return y + x;
        }
        { let x = 2; print(scale(x)); }
        print(scale(3), scale(4), x);
    "#;
    assert_eq!(success(jx(&["-e", source])), "9\n13 17 50\n");
    for (source, message) in [
        ("{let inner = 1;} print(inner);", "unknown variable"),
        ("function f(n){let n = 1; return n;}", "already defined"),
        ("{let x = 2; let x = 3;}", "already defined"),
        ("let x = 1; {let x = x;}", "before initialization"),
        (
            "let x = 1; { {print(x);} let x = 2; }",
            "before initialization",
        ),
        ("{const x = 1; x = 2;}", "cannot assign to const"),
        (
            "function f(){return 3;} {const f = 4; f();}",
            "not callable",
        ),
        ("function f(n: i32){n = false; return n;} f(1);", "i32"),
        ("{let x: bool = true; x = 1;}", "bool"),
        (
            "function outer(){function inner(){return 0;} return 0;}",
            "top level",
        ),
    ] {
        failure(jx(&["-e", source]), message);
    }
}

#[test]
fn conditionals_and_early_return() {
    let source = r#"
        let hits = 0;
        function mark(x) { hits += 1; return x; }
        function classify(x) {
            if (x < 0) return mark(-1);
            else if (x === 0) { return 0; }
            else { print("positive"); return mark(1); }
            print("unreachable");
        }
        print(classify(-8), classify(0), classify(9), hits);
        if (false) { missing(); } else { print(hits); }
        function log(x) { if (!x) return; print(x); }
        print(log(7) === undefined, log(0) === undefined);
        if (true) if (false) print(1); else print(2);
    "#;
    assert_eq!(
        success(jx(&["-e", source])),
        "positive\n-1 0 1 2\n2\n7\ntrue true\n2\n"
    );
    failure(jx(&["-e", "function f(): i32 {return;}"]), "return a value");
    failure(
        jx(&["-e", "function f(x): i32 { if(x) return 2; }"]),
        "return on all paths",
    );
    failure(
        jx(&[
            "-e",
            "function f(n): bool { if(n) return 3; return true; } f(1);",
        ]),
        "bool",
    );
    let recursive = "function f(n: i32): i32 { if(n === 0) return 8; let k = n - 1; return f(k); } print(2 + f(20000));";
    assert_eq!(success(jx(&["-e", recursive])), "10\n");
}

#[test]
fn loops_break_and_continue() {
    assert_eq!(success(jx(&["examples/node/tail.js"])), "true\n");
    let source = r#"
        let sum = 0;
        let i = 0;
        while (i < 4) {
            let j = 0;
            i += 1;
            if (i === 2) continue;
            while (j < 6) {
                let n = i * 10 + j;
                j += 1;
                if (j === 2) { let skip = 3; continue; }
                if (j === 4) { let stop = 5; break; }
                sum += n;
            }
            print(i, j);
        }
        while (false) { missing(); }
        print(sum);
        { let x = 5; x *= 3; x %= 8; x /= 2; print(x); }
    "#;
    assert_eq!(success(jx(&["-e", source])), "1 4\n3 4\n4 4\n166\n3.5\n");
    for invalid in ["break;", "continue;", "return 1;", "if(true) {break;}"] {
        let result = jx(&["-e", &format!("print(1); {invalid}")]);
        assert!(result.stdout.is_empty());
        failure(result, "outside");
    }
    failure(jx(&["-e", &"{".repeat(10000)]), "nesting limit");
}

#[test]
fn native_and_vm_agree_on_control_flow() {
    let dir = workspace("control");
    let path = dir.join("control.jx");
    let exe = dir.join("control");
    let input = path.to_str().unwrap();
    let build = ["build", input, "-o", exe.to_str().unwrap()];
    for (invalid, expected) in [
        ("if (1) {print(1);}", "expected Bool"),
        ("while (2) {break;}", "expected Bool"),
        (
            "function f(): i32 {return missing();}",
            "unknown function 'missing'",
        ),
        ("let x = 1; function f(): i32 {return x;}", "captured"),
        ("if (false) {print(undefined);}", "undefined"),
        (
            "function f(n: i32): i32 { if (n > 0) return false; return 0; }",
            "expected I32",
        ),
        ("{const n = 1; n += 1;}", "cannot assign to const"),
        ("let x = 1; {let x = x;}", "before initialization"),
        ("{let x = 1;} print(x);", "unknown"),
    ] {
        fs::write(&path, invalid).unwrap();
        failure(jx(&build), expected);
        assert!(!exe.exists());
    }
    let source = r#"
        function sum(n: i32): i32 {
            let total: i32 = 0;
            while (n > 0) {
                let v = n;
                n -= 1;
                if (v === 6) continue;
                if (v < 3) break;
                { const n = v; total += n; }
            }
            if (total === 0) { return -1; } else { return total; }
        }
        const n = 7;
        if (n > 0) {print(sum(n), sum(0), n);} else {print(2147483647 + 1);}
        print(even(0), even(1), even(17), even(100));
    "#;
    fs::write(
        &path,
        format!("{}\n{source}", include_str!("../examples/loop.jx")),
    )
    .unwrap();
    success(jx(&build));
    for result in [
        jx(&[input]),
        Command::new(&exe).env_clear().output().unwrap(),
    ] {
        assert_eq!(success(result), "true\n19 -1 7\ntrue false false true\n");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn native_and_vm_agree_on_recursive_calls() {
    let dir = workspace("recursive");
    let path = dir.join("recursive.jx");
    let exe = dir.join("recursive");
    let input = path.to_str().unwrap();
    let build = ["build", input, "-o", exe.to_str().unwrap()];
    for (invalid, expected) in [
        (
            "function f(n: i32): i32 { return f(n, 1); }",
            "wrong number of arguments for 'f'",
        ),
        (
            "function f(n: i32): i32 { return f(false); }",
            "strict AOT expected I32, got Bool",
        ),
        (
            "function f(): i32 { return missing(); }",
            "unknown function 'missing'",
        ),
        (
            "function f(): i32 { const g = 1; return g(); }",
            "'g' is not callable",
        ),
    ] {
        fs::write(&path, invalid).unwrap();
        failure(jx(&build), expected);
        assert!(!exe.exists());
    }
    let source = r#"
        function fib(n: i32): i32 {
            if (n <= 1) return n;
            return fib(n - 1) + fib(n - 2);
        }
        function gcd(a: i32, b: i32): i32 {
            if (b === 0) return a;
            return gcd(b, a % b);
        }
        function even(n: i32): bool {
            if (n === 0) return true;
            return odd(n - 1);
        }
        function odd(n: i32): bool {
            if (n === 0) return false;
            return even(n - 1);
        }
        print(fib(0), fib(1), fib(2), fib(7), fib(12));
        print(gcd(48, 18), gcd(101, 10));
        print(even(0), even(1), even(42), odd(42), even(100), odd(100));
    "#;
    fs::write(&path, source).unwrap();
    success(jx(&build));
    for result in [
        jx(&[input]),
        Command::new(&exe).env_clear().output().unwrap(),
    ] {
        assert_eq!(
            success(result),
            "0 1 1 13 144\n6 1\ntrue false true false true false\n"
        );
    }
    let overflow_source = r#"
        function boom(n: i32): i32 {
            return boom(n + 1);
        }
        print(boom(2147483647));
    "#;
    let overflow_exe = dir.join("overflow");
    fs::write(&path, overflow_source).unwrap();
    success(jx(&["build", input, "-o", overflow_exe.to_str().unwrap()]));
    for result in [
        jx(&[input]),
        Command::new(&overflow_exe).env_clear().output().unwrap(),
    ] {
        failure(result, "i32 overflow");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn tail_calls_reuse_frames_but_non_tail_calls_are_bounded() {
    assert_eq!(success(jx(&["examples/tail.jx"])), "true\n");
    let source = "function f(x) { return x > 0 ? 1 + f(x - 1) : 0; } print(f(2000));";
    failure(jx(&["-e", source]), "call depth exceeded");
}

#[test]
fn repl_keeps_bindings_across_multiline_functions_and_errors() {
    let mut child = Command::new(JX)
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let script = b"let n: i32 = 21\n\
        function twice(x: i32): i32 {\nlet result = x;\nresult += x;\nreturn result;\n}\n\
        n = 'bad'\ntwice(n)\n\
        while (n < 23) {\nlet tmp = n;\nn += 1;\nprint(tmp);\n}\n\
        tmp\n{ let n = 0; missing(); }\ntwice(n)\n.exit\n99\n";
    child.stdin.take().unwrap().write_all(script).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"42\n21\n22\n46\n");
    let errors = String::from_utf8_lossy(&out.stderr);
    assert!(errors.contains("i32"));
    assert!(errors.contains("unknown variable 'tmp'"));
    assert!(errors.contains("unknown function 'missing'"));
}

#[test]
fn syntax_errors_precede_execution_and_report_source_positions() {
    let result = jx(&["-e", "print(42);\nconst 数 = ;"]);
    assert!(result.stdout.is_empty());
    failure(result, "<eval>:2:11:");
    for duplicate in [
        "if(false){let x = 1; const x = 2;}",
        "function f(x) {let x = 2;}",
        "let x = 1; function x() {}",
    ] {
        let result = jx(&["-e", &format!("print(42); {duplicate}")]);
        assert!(result.stdout.is_empty());
        failure(result, "already defined");
    }
    for (expr, expected) in [
        ("const n = 1; n = 2", "cannot assign to const"),
        ("function f(n,n) {return n;}", "duplicate parameter"),
        ("const n: banana = 2", "unknown type"),
        ("print('abc)", "unterminated string"),
        ("/*", "unterminated block comment"),
        ("print(1 % 0)", "remainder by zero"),
        ("let x = 5 -- 2", "unsupported"),
        ("function f() { return\n1; }", "same line"),
        (
            "function f(){return 1;} function g(f){return f();} g(0);",
            "not callable",
        ),
    ] {
        failure(jx(&["-e", expr]), expected);
    }
    failure(jx(&["-e", &"(".repeat(10000)]), "nesting limit");
}

#[test]
fn strict_build_rejects_dynamic_code_without_publishing_an_output() {
    let dir = workspace("reject");
    let path = dir.join("test.jx");
    let out = dir.join("app");
    for (source, expected) in [
        ("function id(x) { return x; }", "signature"),
        ("const n: i32 = true;", "expected"),
        (
            "function id(n: i32): i32 { return n; } id(false);",
            "expected",
        ),
        ("print(2.5);", "i32 numeric literals"),
    ] {
        fs::write(&path, source).unwrap();
        failure(
            jx(&["build", path.to_str().unwrap(), "-o", out.to_str().unwrap()]),
            expected,
        );
        assert!(!out.exists());
    }
    failure(
        jx(&[
            "build",
            "examples/answer.jx",
            "--aot=hybrid",
            "-o",
            out.to_str().unwrap(),
        ]),
        "unsupported build option",
    );
    assert!(!out.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn native_and_vm_both_check_arithmetic_only_on_the_selected_branch() {
    let dir = workspace("overflow");
    let path = dir.join("test.jx");
    let out = dir.join("checked");
    let source = "function inc(n: i32, yes: bool): i32 {return yes ? n + 1 : n;}\n\
        print(inc(2147483647, false));\n\
        print(inc(2147483647, true));";
    fs::write(&path, source).unwrap();
    let input = path.to_str().unwrap();
    success(jx(&["build", input, "-o", out.to_str().unwrap()]));
    for result in [jx(&[input]), Command::new(&out).output().unwrap()] {
        assert_eq!(result.stdout, b"2147483647\n");
        failure(result, "i32 overflow");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn native_and_vm_agree_without_source_or_jx_at_runtime() {
    let dir = workspace("native");
    let path = dir.join("test.jx");
    let out = dir.join("standalone");
    let source = format!(
        "{}\n{}",
        include_str!("../examples/answer.jx"),
        r#"
        function double(x: i32): i32 {return x * 2;}
        let n = double(3);
        n = largerInt(1, n);
        print(n, false ? 0 : -2147483648, n !== 6, "{}\"\\");
    "#
    );
    fs::write(&path, source).unwrap();
    let interpreted = success(jx(&[path.to_str().unwrap()]));
    assert_eq!(interpreted, "JX 42\n6 -2147483648 false {}\"\\\n");
    let build = [
        "build",
        path.to_str().unwrap(),
        "--aot=strict",
        "-o",
        out.to_str().unwrap(),
    ];
    success(jx(&build));
    assert_eq!(&fs::read(&out).unwrap()[..4], b"\x7fELF");
    failure(jx(&build), "exists");
    fs::remove_file(path).unwrap();
    let native = Command::new(&out)
        .env_clear()
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(success(native), interpreted);
    fs::remove_dir_all(dir).unwrap();
}
