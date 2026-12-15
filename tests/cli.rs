//! Black-box checks of the public CLI. No interpreter internals are used.
use std::fs;
use std::io::Write;
use std::path::PathBuf;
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
    child.stdin.take().unwrap().write_all(b"let n: i32 = 21\nfunction twice(x: i32): i32 {\nreturn x*2;\n}\nn = 'bad'\ntwice(n)\n.exit\n99\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"42\n");
    assert!(String::from_utf8_lossy(&out.stderr).contains("i32"));
}

#[test]
fn syntax_errors_precede_execution_and_report_source_positions() {
    let result = jx(&["-e", "print(42);\nconst 数 = ;"]);
    assert!(result.stdout.is_empty());
    failure(result, "<eval>:2:11:");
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
