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

#[test]
fn bash_completions_are_valid_and_offer_contextual_candidates() {
    let script = success(jx(&["completions", "bash"]));
    for item in [
        "_jx",
        "repl",
        "run",
        "build",
        "update",
        "completions",
        "-e",
        "--help",
        "-h",
        "--version",
        "-V",
        "--aot=strict",
        "-o",
        "--check",
        "bash",
    ] {
        assert!(script.contains(item), "missing {item:?} in {script}");
    }
    assert!(success(jx(&["--help"])).contains("jx completions bash"));
    let mut bash = Command::new("bash")
        .arg("-n")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    bash.stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    success(bash.wait_with_output().unwrap());

    let dir = workspace("bash-completions");
    for file in ["some file.js", "source.jx", "source.txt"] {
        fs::write(dir.join(file), "").unwrap();
    }
    let output = Command::new("bash")
        .args([
            "-ec",
            r#"
source <("$1" completions bash)
complete -p jx >/dev/null
check() {
    local expected=$1
    shift
    COMP_WORDS=(jx "$@")
    COMP_CWORD=$#
    _jx
    if [[ ${#COMPREPLY[@]} != 1 || ${COMPREPLY[0]} != "$expected" ]]; then
        printf 'Expected %s for %s; got: %s\n' "$expected" "$*" "${COMPREPLY[*]}" >&2
        return 1
    fi
}
check repl re
check --version --v
check source.jx sour
check 'some file.js' run some
check source.jx build s
check --aot=strict build source.jx --a
check --aot=strict build source.jx --aot=str
check strict build source.jx --aot =
check strict build source.jx --aot = str
check -o build source.jx -o
check source.txt build source.jx -o source.t
check --check update --
check bash completions b
"#,
            "bash",
            JX,
        ])
        .current_dir(&dir)
        .output()
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
    success(output);
}

#[test]
fn completions_reject_invalid_arguments() {
    failure(jx(&["completions"]), "missing shell");
    failure(
        jx(&["completions", "zsh"]),
        "unsupported completion shell 'zsh'; expected bash",
    );
    failure(
        jx(&["completions", "bash", "extra"]),
        "completions expects exactly one shell",
    );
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
fn array_and_string_lengths_follow_mode_arithmetic() {
    let dir = workspace("length-mode");
    let path = dir.join("length.js");
    fs::write(
        &path,
        r#"console.log([1].length % [].length, "a".length % "".length, "a".length + 2147483647);"#,
    )
    .unwrap();
    assert_eq!(
        success(jx(&[path.to_str().unwrap()])),
        "NaN NaN 2147483648\n"
    );
    fs::remove_dir_all(dir).unwrap();

    for (source, expected) in [
        ("print([1].length % [].length);", "remainder by zero"),
        (r#"print("a".length % "".length);"#, "remainder by zero"),
        ("print([1].length + 2147483647);", "i32 overflow"),
        (r#"print("a".length + 2147483647);"#, "i32 overflow"),
    ] {
        failure(jx(&["-e", source]), expected);
    }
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
fn native_and_vm_agree_on_for_loops() {
    let dir = workspace("for-loops");
    let path = dir.join("for.jx");
    let exe = dir.join("for");
    let input = path.to_str().unwrap();
    let build = ["build", input, "--aot=strict", "-o", exe.to_str().unwrap()];
    fs::write(
        &path,
        r#"
        function find(a: [[i32; 3]; 2], wanted: i32): i32 {
            for (let i = 0; i < a.length; i += 1) {
                for (let j = 0; j < a[i].length; j += 1) {
                    if (a[i][j] === wanted) return i * 10 + j;
                }
            }
            return -1;
        }
        function tick(a: [i32; 1], n: i32): bool {
            a[0] += n;
            return a[0] < 5;
        }

        let total = 0;
        let i = 99;
        for (let i = 0; i < 5; i += 1) total += i;
        print(total, i);

        let a = [0];
        let visits = 0;
        for (; a[0] < 10; a[0] += 1) {
            visits += 1;
            if (visits > 5) break;
            if (a[0] === 1) { let a = [42]; continue; }
            if (a[0] === 3) { let stop = 5; break; }
            total += a[0];
        }
        print(a, visits, total);

        for (i = 0; ; ) { i += 1; if (i < 3) continue; break; }
        for (; i < 5;) i += 1;
        for (;;) break;
        let skipped = 0;
        for (const dead = 1; false; i += dead) skipped += 1;
        let dead = 7;
        print(i, skipped, dead);

        let trace = [0];
        for (tick(trace, 1); tick(trace, 1); tick(trace, 2)) print(trace[0]);
        print(trace[0]);
        let matrix = [[1, 2, 3], [4, 5, 6]];
        print(find(matrix, 5), find(matrix, 0));
        "#,
    )
    .unwrap();
    success(jx(&build));
    let vm = success(jx(&[input]));
    assert_eq!(vm, "10 99\n[3] 4 12\n5 0 7\n2\n5\n11 -1\n");
    assert_eq!(success(Command::new(&exe).output().unwrap()), vm);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn for_loop_scope_and_validation() {
    let dir = workspace("for-errors");
    let path = dir.join("for.jx");
    let exe = dir.join("for");
    let input = path.to_str().unwrap();
    let build = ["build", input, "--aot=strict", "-o", exe.to_str().unwrap()];
    for (source, vm_error, native_error) in [
        (
            "for (let i = 0; i < 1; i += 1) {} print(i);",
            "unknown variable 'i'",
            "unknown or captured variable 'i'",
        ),
        (
            "let i = 3; for (let i = i; false;) {}",
            "before initialization",
            "before initialization",
        ),
        (
            "for (;; i += 1) { let i = 0; }",
            "unknown variable 'i'",
            "unknown variable 'i'",
        ),
        (
            "function f(): i32 { for (;;) return 1; }",
            "return on all paths",
            "return on all paths",
        ),
        (
            "for (let i = 0\ni < 1; i += 1) {}",
            "expected ';'",
            "expected ';'",
        ),
    ] {
        fs::write(&path, source).unwrap();
        failure(jx(&[input]), vm_error);
        failure(jx(&build), native_error);
        assert!(!exe.exists());
    }
    fs::write(&path, "for (; 1;) break;").unwrap();
    assert!(success(jx(&[input])).is_empty());
    failure(jx(&build), "expected Bool");
    assert!(!exe.exists());
    failure(
        jx(&["-e", &format!("{};", "for (;;) ".repeat(100))]),
        "statement nesting limit exceeded",
    );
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
fn repl_help_is_unpaged_and_preserves_the_session() {
    let mut child = Command::new(JX)
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let script = b"let n: i32 = 21\n?\n\
        function twice(x: i32): i32 {\nreturn x + x;\n}\n\
        twice(n)\n.help\n(true\n?\nn + 1 : 0)\n.exit\n99\n";
    child.stdin.take().unwrap().write_all(script).unwrap();
    let stdout = success(child.wait_with_output().unwrap());
    let first = stdout.strip_suffix("22\n").unwrap();
    let (first, second) = first.split_once("42\n").unwrap();
    assert_eq!(first, second, "both aliases should print the same manual");
    assert!(first.starts_with(concat!("JX ", env!("CARGO_PKG_VERSION"), " REPL help\n")));
    for expected in [
        "Syntax",
        "let n: i32",
        "Keyboard shortcuts",
        "PageUp",
        "q (or Ctrl+C)",
    ] {
        assert!(first.contains(expected), "missing {expected:?}");
    }
    assert!(!stdout.contains('\x1b'));
    assert!(
        !stdout
            .lines()
            .any(|line| line.starts_with("> ") || line.starts_with("... "))
    );
}

#[test]
fn repl_long_pipe_output_is_not_paged() {
    let mut child = Command::new(JX)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let script = b"for (let i = 0; i < 100; i += 1) { print(i); }\n.exit\n99\n";
    child.stdin.take().unwrap().write_all(script).unwrap();
    let stdout = success(child.wait_with_output().unwrap());
    let expected: Vec<_> = (0..100).map(|i| i.to_string()).collect();
    assert_eq!(stdout, expected.join("\n") + "\n");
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

#[test]
fn array_aliases_mutation_and_length_side_effects_agree() {
    let dir = workspace("array-alias");
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    fs::write(
        &path,
        r#"
        function change(a: [i32; 2]): [i32; 2] {
            a[0] = 9;
            print("changed");
            return a;
        }
        function id(a: [i32; 2]): [i32; 2] {
            return a;
        }
        const a = [1, 2];
        const b = id(a);
        a[0] = 3;
        b[1] = 7;
        print(a, a === b, a === [3, 7]);
        print(change(a).length);
        print(a);
        let matrix = [a, b];
        matrix[0][1] = 8;
        print(matrix, b);
        print(["hello", "world"]);
    "#,
    )
    .unwrap();
    success(jx(&[
        "build",
        path.to_str().unwrap(),
        "--aot=strict",
        "-o",
        exe.to_str().unwrap(),
    ]));
    for output in [
        jx(&[path.to_str().unwrap()]),
        Command::new(&exe).output().unwrap(),
    ] {
        assert_eq!(
            success(output),
            "[3, 7] true false\nchanged\n2\n[9, 7]\n[[9, 8], [9, 8]] [9, 8]\n[hello, world]\n"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dynamic_arrays_and_method_chains_agree() {
    let dir = workspace("dynamic-arrays");
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    let input = path.to_str().unwrap();
    fs::write(
        &path,
        r#"
        function empty(yes: bool): i32[] { return yes ? [] : [99]; }
        function id(a: i32[]): i32[] { return a; }
        function receiver(a: i32[]): i32[] { print("receiver", a.length); return a; }
        function argument(a: i32[]): i32 { print("argument"); return a.pop(); }
        function push(n: i32): i32 { return n + 10; }

        let a: i32[] = [1, 2];
        const alias = a;
        let grown: i32 = alias.push(3);
        print(grown, a, a === alias, a === id([1, 2, 3]));
        print(a.push(a.pop()), a);
        print(receiver(alias).push(argument(a)), a, push(3));
        a[0] += a.pop();
        print(a);

        let matrix: i32[][] = [[]];
        print(matrix[0].push(8), matrix.push([]), matrix);
        matrix[1] = [];
        print(matrix[1].push(9), matrix.pop().pop(), matrix);
        let rows: [i32; 2][] = [[3, 4]];
        print(rows.push([5, 6]), rows.pop()[1], rows);
        let cols: [i32[]; 2] = [[], [7]];
        cols[0] = [];
        cols[0].push(6);
        print(cols[0].length, cols);

        let blank: i32[] = [];
        let zero: [i32; 0] = [];
        print(blank, id([]), empty(true), empty(false), zero);
        blank = false ? [42] : [];
        print(blank.push(5), blank.pop(), blank.length);
        "#,
    )
    .unwrap();
    success(jx(&[
        "build",
        input,
        "--aot=strict",
        "-o",
        exe.to_str().unwrap(),
    ]));
    let expected = concat!(
        "3 [1, 2, 3] true false\n",
        "3 [1, 2, 3]\nreceiver 3\nargument\n3 [1, 2, 3] 13\n[4, 2]\n",
        "1 2 [[8], []]\n1 9 [[8]]\n2 6 [[3, 4]]\n1 [[6], [7]]\n",
        "[] [] [] [99] []\n1 5 0\n",
    );
    for output in [jx(&[input]), Command::new(&exe).output().unwrap()] {
        assert_eq!(success(output), expected);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dynamic_array_runtime_errors_agree() {
    let dir = workspace("dynamic-array-runtime-errors");
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    let input = path.to_str().unwrap();
    let build = ["build", input, "--aot=strict", "-o", exe.to_str().unwrap()];
    for (source, error) in [
        (
            "let a: i32[] = [];\na.pop();",
            "2:3: cannot pop an empty array",
        ),
        (
            "let a: i32[] = [1];\na[0] += a.pop();",
            "2:1: index out of bounds",
        ),
        (
            "let a: i32[] = [1];\na[0] = a.pop();",
            "2:1: index out of bounds",
        ),
    ] {
        fs::write(&path, source).unwrap();
        success(jx(&build));
        for output in [jx(&[input]), Command::new(&exe).output().unwrap()] {
            failure(output, error);
        }
        fs::remove_file(&exe).unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dynamic_array_methods_and_constraints_reject_invalid_programs() {
    let dir = workspace("dynamic-array-type-errors");
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    let input = path.to_str().unwrap();
    let build = ["build", input, "--aot=strict", "-o", exe.to_str().unwrap()];
    for (source, vm_error, aot_error) in [
        (
            "let a: [i32; 1] = [1]; let alias = a; alias.push(2);",
            "cannot call 'push' on a fixed-length array",
            "cannot call 'push' on a fixed-length array",
        ),
        (
            "let a: [i32; 1] = [1]; let alias = a; alias.pop();",
            "cannot call 'pop' on a fixed-length array",
            "cannot call 'pop' on a fixed-length array",
        ),
        (
            "let a = [1]; a.push(2);",
            "requires a dynamic array (T[])",
            "cannot call 'push' on a fixed-length array",
        ),
        (
            "let a: i32[] = [1]; let b: [i32; 1] = a;",
            "incompatible array kind",
            "expected Array",
        ),
        (
            "let a: [i32; 1] = [1]; let b: i32[] = a;",
            "incompatible array kind",
            "expected DynArray",
        ),
        (
            "let a: i32[] = []; let b: bool[] = a;",
            "incompatible array element type",
            "expected DynArray(Bool)",
        ),
        (
            "let a: i32[] = [1]; let alias = a; alias.pop(); alias.push(false);",
            "expected an in-range i32 integer",
            "expected I32, got Bool",
        ),
        (
            "let a: i32[] = [1]; let alias = a; alias[0] = false;",
            "expected an in-range i32 integer",
            "expected I32, got Bool",
        ),
        (
            "let a: [i32; 1][] = []; let row: i32[] = [1]; a.push(row);",
            "incompatible array kind",
            "expected Array",
        ),
        (
            "let a: i32[][] = []; a.push(a);",
            "array push would create a cycle",
            "expected DynArray(I32), got DynArray(DynArray(I32))",
        ),
        (
            "let a: i32[] = []; a.push();",
            "'push' expects 1 arguments, got 0",
            "'push' expects 1 arguments, got 0",
        ),
        (
            "let a: i32[] = []; a.pop(1);",
            "'pop' expects 0 arguments, got 1",
            "'pop' expects 0 arguments, got 1",
        ),
        (
            "let a: i32[] = []; a.missing();",
            "method 'missing' not found",
            "method 'missing' not found",
        ),
        (
            "'text'.pop();",
            "method 'pop' requires an array",
            "method 'pop' requires an array",
        ),
    ] {
        fs::write(&path, source).unwrap();
        failure(jx(&[input]), vm_error);
        failure(jx(&build), aot_error);
        assert!(!exe.exists());
    }
    fs::write(&path, "let a = [];").unwrap();
    failure(
        jx(&build),
        "requires an element type for an empty array literal",
    );
    assert!(!exe.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn vm_dynamic_array_kind_constraints_are_atomic() {
    let mut child = Command::new(JX)
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let script = br#"
        let row = [2147483647]
        let matrix = [row]
        function conflict(a: f64[][], b: [f64; 1]) { print("entered"); }
        conflict(matrix, row)
        print(row[0] + 1)
        let fixed: [[i32; 1]; 1] = matrix
        row[0] = 3
        print(fixed)
        let dynamic: i32[] = []
        let child = [dynamic]
        dynamic.push(child)
        print(dynamic)
        .exit
    "#;
    child.stdin.take().unwrap().write_all(script).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let errors = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.stdout, b"[[3]]\n[]\n", "{errors}");
    let errors: Vec<_> = errors.lines().collect();
    let expected = [
        "incompatible array kind",
        "i32 overflow",
        "array push would create a cycle",
    ];
    assert_eq!(errors.len(), expected.len(), "{errors:?}");
    for (err, expected) in errors.iter().zip(expected) {
        assert!(err.contains(expected), "expected {expected:?}, got {err:?}");
    }
}

#[test]
fn js_array_methods_share_aliases_and_reject_cycles() {
    let dir = workspace("js-array-methods");
    let path = dir.join("test.js");
    let input = path.to_str().unwrap();
    fs::write(
        &path,
        "let a = []; const alias = a; print(alias.push(12), a.push(a.pop()), a.length, a.pop(), a);",
    )
    .unwrap();
    assert_eq!(success(jx(&[input])), "1 1 1 12 []\n");
    for (source, error) in [
        ("let a = []; a.push(a);", "array push would create a cycle"),
        (
            "let a = []; a.push([[a]]);",
            "array push would create a cycle",
        ),
        ("let a = []; a.pop();", "cannot pop an empty array"),
    ] {
        fs::write(&path, source).unwrap();
        failure(jx(&[input]), error);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn native_and_vm_agree_on_unicode_string_operations() {
    let dir = workspace("unicode-strings");
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    let input = path.to_str().unwrap();
    fs::write(
        &path,
        r#"
        function join(parts: string[]): string { return parts[0] + parts[1]; }
        function receiver(s: string): string { print("receiver"); return s; }
        function bound(i: i32): i32 { print(i); return i; }

        let s: string = "中😀abc";
        print(s.length, s[0], s[1], s[4], s.slice(0, 2), s.slice(1, 4)[0]);
        print(s.slice(0, 0) === "", s.slice(1, 1) === "", s.slice(s.length, s.length) === "");
        print("".length, "".slice(0, 0) === "", "".indexOf(""), "".indexOf("x"));
        print(s.indexOf("a"), s.indexOf("😀a"), (s + s).indexOf("bc"), s.indexOf("x"), s.indexOf(""));
        let combined: string = join([s[0] + s[1], s.slice(2, s.length)]);
        print(combined, combined === s, combined !== s, combined !== "中😀ab");
        combined += "!";
        let parts: [string; 1] = ["中"];
        parts[0] += "😀";
        print(combined, parts, parts[0] === s.slice(0, 2));

        let decomposed = "é";
        print(decomposed.length, decomposed.indexOf("́"), decomposed === "é");
        print(receiver(s).slice(bound(1), bound(3)));
        "#,
    )
    .unwrap();
    success(jx(&[
        "build",
        input,
        "--aot=strict",
        "-o",
        exe.to_str().unwrap(),
    ]));
    let expected = concat!(
        "5 中 😀 c 中😀 😀\ntrue true true\n0 true 0 -1\n2 1 3 -1 0\n",
        "中😀abc true false true\n中😀abc! [中😀] true\n",
        "2 1 false\nreceiver\n1\n3\n😀a\n",
    );
    for output in [jx(&[input]), Command::new(&exe).output().unwrap()] {
        assert_eq!(success(output), expected);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn string_bounds_errors_agree() {
    let dir = workspace("string-bounds");
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    let input = path.to_str().unwrap();
    let build = ["build", input, "--aot=strict", "-o", exe.to_str().unwrap()];
    for (expr, error) in [
        ("s[-1]", "2:11: index out of bounds"),
        ("s[s.length]", "2:17: index out of bounds"),
        ("s.slice(-1, 2)", "2:9: slice bounds out of range"),
        ("s.slice(0, 6)", "2:9: slice bounds out of range"),
        ("s.slice(6, 6)", "2:9: slice bounds out of range"),
        ("s.slice(2, 1)", "2:9: slice bounds out of range"),
    ] {
        fs::write(&path, format!("let s = '中😀abc';\nprint({expr});")).unwrap();
        success(jx(&build));
        for output in [jx(&[input]), Command::new(&exe).output().unwrap()] {
            failure(output, error);
        }
        fs::remove_file(&exe).unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn string_operations_reject_invalid_types_arity_and_writes() {
    let dir = workspace("string-type-errors");
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    let input = path.to_str().unwrap();
    let build = ["build", input, "--aot=strict", "-o", exe.to_str().unwrap()];
    for (stmt, vm_error, aot_error) in [
        (
            "print(s[true]);",
            "string index must be an integer",
            "expected I32, got Bool",
        ),
        (
            "s.slice(false, 1);",
            "slice bounds must be integers",
            "expected I32, got Bool",
        ),
        (
            "s.slice(0, '1');",
            "slice bounds must be integers",
            "expected I32, got String",
        ),
        (
            "s.indexOf(1);",
            "indexOf expects a string",
            "expected String, got I32",
        ),
        (
            "s.slice(1);",
            "'slice' expects 2 arguments, got 1",
            "'slice' expects 2 arguments, got 1",
        ),
        (
            "s.indexOf('a', 0);",
            "'indexOf' expects 1 arguments, got 2",
            "'indexOf' expects 1 arguments, got 2",
        ),
        (
            "[1].slice(0, 1);",
            "method 'slice' requires a string",
            "method 'slice' requires a string",
        ),
        (
            "s.missing();",
            "method 'missing' not found",
            "method 'missing' not found",
        ),
        (
            "s[0] = 'x';",
            "cannot assign to string index",
            "cannot assign to string index",
        ),
        (
            "s[0] -= 1;",
            "cannot assign to string index",
            "cannot assign to string index",
        ),
    ] {
        fs::write(&path, format!("let s = '中😀abc'; {stmt}")).unwrap();
        failure(jx(&[input]), vm_error);
        failure(jx(&build), aot_error);
        assert!(!exe.exists());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn js_string_indices_and_index_of_use_number_semantics() {
    let dir = workspace("js-string-indices");
    let path = dir.join("test.js");
    let input = path.to_str().unwrap();
    fs::write(
        &path,
        r#"
        let s = "中😀abc";
        console.log(s[-0], s[2 / 2], s.slice(-0, 4 / 2), s.slice(0, -0) === "", s.indexOf("😀"));
        let big = "中";
        for (let i = 0; i < 16; i += 1) big = big + big;
        let offset = (big + "😀").indexOf("😀");
        console.log(offset, offset * offset, big.indexOf("x"), big.indexOf(""));
        "#,
    )
    .unwrap();
    assert_eq!(
        success(jx(&[input])),
        "中 😀 中😀 true 1\n65536 4294967296 -1 0\n"
    );
    for arg in ["1.5", "-0.5", "0 / 0", "1 / 0", "-1 / 0"] {
        for (expr, error) in [
            (format!("s[{arg}]"), "string index must be an integer"),
            (
                format!("s.slice({arg}, 2)"),
                "slice bounds must be integers",
            ),
            (
                format!("s.slice(0, {arg})"),
                "slice bounds must be integers",
            ),
        ] {
            fs::write(&path, format!("let s = '中😀'; console.log({expr});")).unwrap();
            failure(jx(&[input]), error);
        }
    }
    for (expr, error) in [
        ("s[1e100]", "index out of bounds"),
        ("s.slice(0, 1e100)", "slice bounds out of range"),
    ] {
        fs::write(&path, format!("let s = '中😀'; console.log({expr});")).unwrap();
        failure(jx(&[input]), error);
    }
    fs::write(&path, "let s = '中😀'; s[-0] = 'x';").unwrap();
    failure(jx(&[input]), "cannot assign to string index");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn compound_index_assignment_saves_destination_and_old_value() {
    let dir = workspace("compound-index");
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    fs::write(
        &path,
        r#"
        function target(a: [i32; 2]): [i32; 2] {
            print("target");
            return a;
        }
        function next(counter: [i32; 1]): i32 {
            print("index", counter[0]);
            let i = counter[0];
            counter[0] = i + 1;
            return i;
        }
        function change(a: [i32; 2]): i32 {
            print("rhs");
            a[0] = 99;
            return 5;
        }
        function replace(matrix: [[i32; 2]; 1]): i32 {
            print("replace");
            matrix[0] = [8, 9];
            return 3;
        }
        let a = [10, 20];
        let counter = [0];
        target(a)[next(counter)] += change(a);
        print(a, counter);
        let matrix = [a];
        matrix[0][next(counter)] -= replace(matrix);
        print(matrix, a, counter);
    "#,
    )
    .unwrap();
    let input = path.to_str().unwrap();
    success(jx(&["build", input, "-o", exe.to_str().unwrap()]));
    for output in [jx(&[input]), Command::new(&exe).output().unwrap()] {
        assert_eq!(
            success(output),
            "target\nindex 0\nrhs\n[15, 20] [1]\nindex 1\nreplace\n[[8, 9]] [15, 17] [2]\n"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn compound_index_assignment_checks_bounds_before_rhs() {
    let dir = workspace("compound-index-bounds");
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    fs::write(
        &path,
        r#"
        function index(): i32 {
            print("index");
            return 2;
        }
        function rhs(): i32 {
            print("rhs");
            return 1;
        }
        let a = [10, 20];
        a[index()] += rhs();
    "#,
    )
    .unwrap();
    let input = path.to_str().unwrap();
    success(jx(&["build", input, "-o", exe.to_str().unwrap()]));
    for output in [jx(&[input]), Command::new(&exe).output().unwrap()] {
        assert_eq!(output.stdout, b"index\n");
        failure(output, "index out of bounds");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn array_constraints_follow_aliases_parameters_and_returns() {
    for source in [
        "const a: [i32; 1] = [1]; let alias = a; alias[0] = 'bad';",
        "function write(a) { a[0] = false; } let a: [i32; 1] = [1]; write(a);",
        "function write(a: [i32; 1]) { a[0] = false; } let a = [1]; write(a);",
        "function check(a: [i32; 1]) {} let a = [1]; check(a); a[0] = false;",
        "function check(a): [i32; 1] { return a; } let a = [1]; check(a); a[0] = false;",
        "let row = [1]; let m: [[i32; 1]; 1] = [row]; row[0] = false;",
        "let row = [2]; let m: [[i32; 1]; 1] = [[1]]; m[0] = row; row[0] = false;",
    ] {
        failure(jx(&["-e", source]), "expected an in-range i32 integer");
    }
    failure(
        jx(&["-e", "let m: [[i32; 2]; 1] = [[1, 2]]; m[0] = [9];"]),
        "expected array of length 2",
    );
}

#[test]
fn array_casts_keep_identity_and_store_converted_elements() {
    let source = r#"
        let row = [2147483647];
        let raw = [row, row];
        function widen(a: [[f64; 1]; 2]): [[f64; 1]; 2] { return a; }
        let wide = widen(raw);
        print(wide === raw, wide[0] === row, wide[1] === row, row[0] + 1);
        row[0] = 2147483647;
        print(wide[1][0] + 1);
        let incoming = [2147483647];
        wide[0] = incoming;
        print(wide[0] === incoming, incoming[0] + 1);
    "#;
    assert_eq!(
        success(jx(&["-e", source])),
        "true true true 2147483648\n2147483648\ntrue 2147483648\n"
    );
    for source in [
        "let a = [2147483647.0]; let typed: [i32; 1] = a; print(a[0] + 1);",
        "let a: [i32; 1] = [0]; a[0] = 2147483647.0; print(a[0] + 1);",
    ] {
        failure(jx(&["-e", source]), "i32 overflow");
    }
    failure(
        jx(&["-e", "let a: [i32; 1] = [1]; a[0] = 2.5;"]),
        "expected an in-range i32 integer",
    );
}

#[test]
fn array_casts_reject_incompatible_constraints() {
    for source in [
        "let a: [i32; 1] = [1]; let b: [f64; 1] = a;",
        "let a: [f64; 1] = [1]; let b: [i32; 1] = a;",
        "let a: [i32; 0] = []; let b: [f64; 0] = a;",
        "let a: [i32; 1] = [1]; let m: [[f64; 1]; 1] = [a];",
    ] {
        failure(jx(&["-e", source]), "incompatible array element type");
    }
}

#[test]
fn failed_array_conversions_leave_no_changes_in_repl() {
    let mut child = Command::new(JX)
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let script = br#"
        let row = [2147483647]
        let raw = [row, row, [false]]
        let bad: [[f64; 1]; 3] = raw
        print(row[0] + 1)
        row[0] = false
        raw[0] = false
        print(raw)
        let arg = [2147483647]
        function conflict(a: [f64; 1], b: [i32; 1]) { print("entered"); }
        conflict(arg, arg)
        print(arg[0] + 1)
        arg[0] = false
        print(arg)
        let leaf = [2147483647]
        let middle = [leaf]
        let matrix = [middle]
        function nestedConflict(a: [[[f64; 1]; 1]; 1], b: [i32; 1]) { print("entered"); }
        nestedConflict(matrix, leaf)
        print(leaf[0] + 1)
        leaf[0] = false
        middle[0] = false
        matrix[0] = false
        print(leaf, middle, matrix)
        let returnRow = [2147483647]
        let returnData = [returnRow, [false]]
        function widenReturn(a): [[f64; 1]; 2] { return a; }
        widenReturn(returnData)
        print(returnRow[0] + 1)
        returnRow[0] = false
        returnData[1] = false
        print(returnData)
        let initial: [i32; 1] = [1]
        let target: [[[i32; 1]; 2]; 1] = [[initial, initial]]
        let incoming = [2147483647.0]
        target[0] = [incoming, [false]]
        print(target, incoming[0] + 1)
        incoming[0] = false
        print(incoming)
        .exit
    "#;
    child.stdin.take().unwrap().write_all(script).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let errors = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.stdout,
        b"[false, [false], [false]]\n[false]\n[false] [false] [false]\n[[false], false]\n[[[1], [1]]] 2147483648\n[false]\n",
        "{errors}"
    );
    let errors: Vec<_> = errors.lines().collect();
    let expected = [
        "expected a number",
        "i32 overflow",
        "incompatible array element type",
        "i32 overflow",
        "incompatible array element type",
        "i32 overflow",
        "expected a number",
        "i32 overflow",
        "expected an in-range i32 integer",
    ];
    assert_eq!(errors.len(), expected.len(), "{errors:?}");
    for (err, expected) in errors.iter().zip(expected) {
        assert!(err.contains(expected), "expected {expected:?}, got {err:?}");
    }
}

#[test]
fn js_array_number_indices_support_read_write_and_loops() {
    let dir = workspace("js-array-indices");
    let path = dir.join("array.js");
    let input = path.to_str().unwrap();
    fs::write(
        &path,
        r#"
        const a = [10, 20, 30];
        a[-0] = 11;
        let i = 0;
        while (i < a.length) {
            a[i] += i;
            console.log(a[i]);
            i += 1;
        }
        console.log(a[-0], a);
    "#,
    )
    .unwrap();
    let out = jx(&[input]);
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(success(out), "11\n21\n32\n11 [11, 21, 32]\n");
    assert_eq!(
        success(jx(&["-e", "let a = [10, 20]; print(a[2 / 2]);"])),
        "20\n"
    );
}

#[test]
fn js_array_number_indices_distinguish_invalid_numbers_from_bounds() {
    let dir = workspace("js-array-index-errors");
    let path = dir.join("array.js");
    let input = path.to_str().unwrap();
    for (index, expected) in [
        ("1.5", "array index must be an integer"),
        ("-0.5", "array index must be an integer"),
        ("0 / 0", "array index must be an integer"),
        ("1 / 0", "array index must be an integer"),
        ("-1 / 0", "array index must be an integer"),
        ("-1.0", "index out of bounds"),
        ("2.0", "index out of bounds"),
        ("1e100", "index out of bounds"),
    ] {
        for stmt in [
            format!("console.log(a[{index}]);"),
            format!("a[{index}] = 9;"),
        ] {
            fs::write(&path, format!("let a = [1, 2]; {stmt}")).unwrap();
            failure(jx(&[input]), expected);
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn arrays_indexing_and_bounds_checking() {
    let basic = r#"
        let a = [10, 20, 30];
        print(a[0], a[1], a[2], a.length);
        a[1] = 99;
        a[2] += 5;
        print(a[0], a[1], a[2]);
        print(a);
        const s = "hello";
        print(s.length);
    "#;
    assert_eq!(
        success(jx(&["-e", basic])),
        "10 20 30 3\n10 99 35\n[10, 99, 35]\n5\n"
    );

    for (invalid, expected) in [
        ("let a = [1, 2]; print(a[2]);", "index out of bounds"),
        ("let a = [1, 2]; print(a[-1]);", "index out of bounds"),
        ("let a = [1, 2]; a[2] = 9;", "index out of bounds"),
        ("let a = [1, 2]; a[-1] = 9;", "index out of bounds"),
        ("let a = 42; print(a[0]);", "cannot index non-array"),
        (
            "let a = [1, 2]; print(a[false]);",
            "array index must be an integer",
        ),
        ("(1 + 2) = 3;", "invalid assignment target"),
        ("let a: [i32; 3] = [1, 2];", "expected array of length 3"),
    ] {
        failure(jx(&["-e", invalid]), expected);
    }

    let dir = workspace("array");
    let path = dir.join("array.jx");
    let exe = dir.join("array_bin");
    let input = path.to_str().unwrap();
    let build = ["build", input, "-o", exe.to_str().unwrap()];

    for (invalid, expected) in [
        ("let a = [1, false];", "strict AOT expected I32, got Bool"),
        ("let a = 1; print(a[0]);", "cannot index non-array"),
    ] {
        fs::write(&path, invalid).unwrap();
        failure(jx(&build), expected);
        assert!(!exe.exists());
    }

    // Verify runtime out-of-bounds in native executable
    fs::write(&path, "let a: [i32; 2] = [1, 2]; print(a[5]);").unwrap();
    success(jx(&build));
    failure(
        Command::new(&exe).env_clear().output().unwrap(),
        "index out of bounds",
    );
    fs::remove_file(&exe).unwrap();

    let source = r#"
        function sum(arr: [i32; 4]): i32 {
            let total = 0;
            let i = 0;
            while (i < arr.length) {
                total += arr[i];
                i += 1;
            }
            return total;
        }

        function reverse(arr: [i32; 4]): [i32; 4] {
            let out: [i32; 4] = [0, 0, 0, 0];
            let i = 0;
            while (i < 4) {
                out[i] = arr[3 - i];
                i += 1;
            }
            return out;
        }

        let nums: [i32; 4] = [5, 12, 19, 26];
        print(sum(nums), nums.length);
        nums[1] += 8;
        print(nums[0], nums[1], nums[2], nums[3]);
        let rev = reverse(nums);
        print(rev);
        print(sum(rev));
    "#;
    fs::write(&path, source).unwrap();
    success(jx(&build));
    for result in [
        jx(&[input]),
        Command::new(&exe).env_clear().output().unwrap(),
    ] {
        assert_eq!(success(result), "62 4\n5 20 19 26\n[26, 19, 20, 5]\n70\n");
    }
    fs::remove_dir_all(dir).unwrap();
}
