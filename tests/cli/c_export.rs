use super::{Project, failure, success};
use std::fs;
use std::process::{Command, Output};

const EXPORT: [&str; 5] = ["build", "main.jx", "--backend=c", "-o", "out.c"];

// Strict warnings, and sanitizers for memory errors, leaks and overflow.
fn cc(p: &Project, args: &[&str]) {
    let output = Command::new(std::env::var_os("CC").unwrap_or("cc".into()))
        .args(["-std=c11", "-O1", "-Wall", "-Wextra", "-Wpedantic"])
        .args(["-Werror", "-Wno-overlength-strings"])
        .args(["-fsanitize=address,undefined", "-fno-sanitize-recover=all"])
        .args(args)
        .arg("-lm")
        .current_dir(&p.0)
        .output()
        .expect("a C compiler (set CC)");
    assert!(success(output).is_empty());
}

fn app(p: &Project) -> Output {
    Command::new(p.0.join("app"))
        .current_dir(&p.0)
        .output()
        .unwrap()
}

/// Export, compile and compare the whole outcome with the VM and, where it
/// runs, the default backend.
fn matches_vm(name: &str, source: &str) -> Output {
    let p = Project::new(name);
    let vm = p.run(source);
    success(p.jx(&EXPORT));
    cc(&p, &["out.c", "-o", "app"]);
    let c = app(&p);
    assert_eq!(c, vm, "C export of {source}");
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        success(p.jx(&["build", "main.jx", "-o", "native"]));
        let native = Command::new(p.0.join("native")).output().unwrap();
        assert_eq!(c, native, "default backend for {source}");
    }
    vm
}

const VALUES: &str = r#"import { floor, ceil, trunc, round, sqrt, clamp } from "std.math"
const low: i32 = -2147483648
print(low, 9223372036854775807, u64(18446744073709551615), true)
print(7 % -3, i64(-9223372036854775807) - 1, low >> 31, low >>> 31, i64(-8) >> i64(1))
print(-0.0, 1.0 / 0.0, -1.0 / 0.0, 0.0 / 0.0, 1e21, 5e-324, 0.1 + 0.2, 1e300 % 7.0)
let ties: f64[] = [900719925474097.25, 1501199875790164.25, 2.5, 5.684341886080802e-14]
print(ties, floor(-0.5), ceil(1.2), trunc(-7.9), round(2.5), sqrt(2.0), clamp(9, 1, 5))
print(u64(2.0), i64(u64(7)), f64(u64(18446744073709551615)), u64(1) << 63)
let s = "héllo甲?" + "?/\"\\\n"
print(s, s.length, s.slice(1, 3), s[5], s.indexOf("llo"), s.indexOf("z"), s == "h", `${s}`)
let rows: i32[][] = [[1], [2, 3], []]
let alias = rows[1]
alias.push(4)
rows[0] = alias
rows[2].push(rows.length)
print(rows, rows[0] == rows[1], [1] == [1], alias.pop(), rows)
const fixed: [f64; 3] = [0.5, 1.0, 2.0]
fixed[1] = 9.0
let names: string[] = []
for i in 0..40 { names.push(String(i) + "x") }
print(fixed, names, names.pop())
"#;

const CALLS: &str = r#"fn even(n: i32, s: string): bool { if (n == 0) { return s == "ab" }; return odd(n - 1, s) }
fn odd(n: i32, s: string): bool { if (n == 0) { return false }; return even(n - 1, s) }
fn swap(a: i32, b: i32, n: i32): i32 { if (n == 0) { return a - b }; return swap(b, a, n - 1) }
fn deep(n: i32): i32 { if (n == 0) { return 0 }; return 1 + deep(n - 1) }
let total: i64 = 0
fn add(n: i32) { total += i64(n) }
for i in 0..5 { add(i) }
print(add(0), even(100000, "a" + "b"), swap(1, 5, 100001), deep(1000), total)
"#;

#[test]
fn c_export_matches_the_vm() {
    for (name, source) in [("c-values", VALUES), ("c-calls", CALLS)] {
        success(matches_vm(name, source));
    }
}

#[test]
fn c_export_reports_errors_like_the_vm() {
    for (i, (source, expected)) in [
        (
            "let n = 2147483647\nprint(1)\nprint(n + 1)",
            "main.jx:3:9: i32 overflow",
        ),
        ("let n: i32 = -2147483648\nprint(n % -1)", "i32 overflow"),
        (
            "let n: i64 = 9223372036854775807\nprint(n * i64(2))",
            "i64 overflow",
        ),
        ("let n = u64(0)\nprint(n - 1)", "u64 underflow"),
        ("let n = 0\nprint(5 % n)", "remainder by zero"),
        ("let n = 32\nprint(1 << n)", "shift count must be in 0..31"),
        ("print(i32(2.5))", "expected an in-range i32 integer"),
        ("print(u64(0.0 / 0.0))", "expected an in-range u64 integer"),
        (
            "let a: i32[] = [1]\nlet i = -1\nprint(a[i])",
            "index out of bounds",
        ),
        ("let a: i32[] = []\na.pop()", "cannot pop an empty array"),
        (
            "let s = \"甲\"\nprint(s.slice(0, 2))",
            "slice bounds out of range",
        ),
        (
            "fn f(n: i32): i32 { if (n < 0) { return 0 }; return 1 + f(n + 1) }\nprint(f(0))",
            "call depth exceeded",
        ),
        (
            "fn f(): i32 => late\nprint(f())\nlet late = 1",
            "before initialization",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        failure(matches_vm(&format!("c-error-{i}"), source), expected);
    }
}

#[test]
fn c_export_keeps_json_diagnostics_exit_codes_and_write_errors() {
    let p = Project::new("c-status");
    p.write("main.jx", "let a: i32[] = []\nprint(\"?\")\na.pop()\n");
    let mut args = vec!["--diagnostic=json"];
    args.extend(EXPORT);
    success(p.jx(&args));
    cc(&p, &["out.c", "-o", "app"]);
    let out = app(&p);
    assert_eq!(
        (out.status.code(), out.stdout.as_slice()),
        (Some(1), &b"?\n"[..])
    );
    let line = String::from_utf8(out.stderr).unwrap();
    for part in [
        r#""mode":"c-export","phase":"runtime""#,
        r#""--backend=c""#,
        r#""line":3,"column":3"#,
        r#""message":"cannot pop an empty array""#,
    ] {
        assert!(line.contains(part), "{line}");
    }
    let source = "import { setExitCode } from \"std.process\"\nsetExitCode(7)\nprint(1)";
    assert_eq!(matches_vm("c-exit", source).status.code(), Some(7));
    #[cfg(target_os = "linux")]
    {
        let p = Project::new("c-full");
        p.write("main.jx", "print(1)");
        success(p.jx(&EXPORT));
        cc(&p, &["out.c", "-o", "app"]);
        let full = fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap();
        let out = Command::new(p.0.join("app")).stdout(full).output().unwrap();
        failure(out, "main.jx:1:1: No space left on device (os error 28)");
    }
}

const LIBRARY: &str = r#"let calls = 0
export fn affine(x: f64): f64 { calls += 1; return 2.0 * x + 1.0 }
export fn count(): i32 => calls
export fn mix(a: u64, b: bool, n: i64): i64 => b ? n : i64(a % 10)
export fn label(n: i32): string => String(n)
export fn plus(n: i32, by: i32 = 2): i32 => n + by
export fn reset() { calls = 0 }
export const limit = 3
print("ready")
"#;

// The acceptance lengths of the design: a caller applies one scalar function
// to buffers of its own, and must see exactly what a JX loop prints.
#[test]
fn c_programs_call_exported_functions_through_the_header() {
    let p = Project::new("c-library");
    p.write("lib.jx", LIBRARY);
    p.write(
        "main.jx",
        "import { affine } from \"./lib\"\nfor n in [0, 1, 1023, 1024, 1025] {\n  \
         let sum = 0.0\n  for i in 0..n { sum = sum * 0.5 + affine(f64(i - 511) / 7.0) }\n  \
         print(n, sum)\n}\nprint(9)\n",
    );
    let vm = success(p.jx(&["run", "main.jx"]));
    success(p.jx(&[
        "build",
        "lib.jx",
        "--backend=c",
        "--header=lib.h",
        "-o",
        "lib.c",
    ]));
    let header = fs::read_to_string(p.0.join("lib.h")).unwrap();
    for part in [
        "double jx_affine(double a0);",
        "int32_t jx_count(void);",
        "void jx_reset(void);",
        "int64_t jx_mix(uint64_t a0, bool a1, int64_t a2);",
        "label: only numbers and booleans can cross the C boundary",
        "plus: not a function with fixed argument types",
        "limit: not a function",
    ] {
        assert!(header.contains(part), "missing {part} in {header}");
    }
    p.write(
        "host.c",
        r#"#include "lib.h"
#include <stdio.h>
#include <stdlib.h>
int main(void) {
    const int sizes[] = {0, 1, 1023, 1024, 1025};
    int total = 0;
    for (int k = 0; k < 5; k++) {
        int n = sizes[k];
        double *in = malloc(sizeof(double) * (size_t)(n + 1)), sum = 0.0;
        for (int i = 0; i < n; i++) in[i] = (double)(i - 511) / 7.0;
        for (int i = 0; i < n; i++) sum = sum * 0.5 + jx_affine(in[i]);
        free(in);
        total += n;
        printf("%d %.17g\n", n, sum);
    }
    if (jx_count() != total) return 2;
    jx_reset();
    if (jx_count() != 0) return 3;
    printf("%d\n", (int)(jx_mix(UINT64_C(18446744073709551615), false, 1) + jx_mix(0, true, 4)));
    return 0;
}
"#,
    );
    cc(&p, &["-DJX_NO_MAIN", "lib.c", "host.c", "-o", "app"]);
    let c = success(app(&p));
    // The module body runs once, before the first call.
    assert_eq!(c.matches("ready\n").count(), 1);
    let numbers = |s: &str| -> Vec<f64> {
        s.split_whitespace()
            .filter_map(|w| w.parse().ok())
            .collect()
    };
    assert_eq!(numbers(&c), numbers(&vm));
}

#[test]
fn c_export_rejects_what_it_cannot_translate_and_never_overwrites() {
    let p = Project::new("c-reject");
    for (source, expected) in [
        (
            "struct P { x: i32 }\nprint(P { x: 1 })",
            "main.jx:2:7: C backend: no support for struct",
        ),
        (
            "let o = {a: 1}\nprint(o)",
            "C backend: no support for dynamic objects",
        ),
        (
            "try { throw \"x\" } catch (e) { print(e) }",
            "C backend: no support for exceptions",
        ),
        (
            "fn f(): i32 { defer print(1); return 2 }\nprint(f())",
            "C backend: no support for defer",
        ),
        (
            "import { sin } from \"std.math\"\nprint(sin(1.0))",
            "the built-in function 'sin'",
        ),
    ] {
        p.write("main.jx", source);
        failure(p.jx(&EXPORT), expected);
        assert!(!p.0.join("out.c").exists());
    }
    // Unused functions do not matter.
    p.write(
        "main.jx",
        "fn unused(): i32 { let o = {a: 1}; print(o); return 1 }\nprint(2)",
    );
    success(p.jx(&EXPORT));
    let first = fs::read(p.0.join("out.c")).unwrap();
    let with_header = [
        "build",
        "main.jx",
        "--backend=c",
        "--header=out.h",
        "-o",
        "out.c",
    ];
    failure(p.jx(&with_header), "out.c");
    assert!(!p.0.join("out.h").exists());
    assert_eq!(first, fs::read(p.0.join("out.c")).unwrap());
    for (options, expected) in [
        (&["--header=out.h"][..], "--header requires --backend=c"),
        (
            &["--backend=c", "--header="],
            "--header requires a file path",
        ),
        (
            &["--backend=c", "--target=x86_64-linux"],
            "--target requires --backend=jx",
        ),
        (
            &["--backend=c", "--keep-checks"],
            "--keep-checks requires the JX backend",
        ),
        (
            &["--backend=c", "--backend=jx"],
            "conflicting --backend options",
        ),
    ] {
        let mut args = vec!["build", "main.jx", "-o", "other"];
        args.extend(options);
        failure(p.jx(&args), expected);
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn shared_libraries_export_only_jx_functions_and_keep_separate_state() {
    let p = Project::new("c-shared");
    for (name, op, header) in [("one", "a + b", "--header=one.h"), ("two", "a * b", "")] {
        p.write(
            "main.jx",
            &format!(
                "let calls: i32 = 0\nprint(\"start {name}\")\n\
                 export fn join(a: i32, b: i32): i32 {{ calls += 1; return {op} }}\n\
                 export fn calls_so_far(): i32 => calls\n\
                 export fn scale(x: f64, n: i64, up: bool): f64 => up ? x * f64(n) : -x\n\
                 export fn label(s: string): string => s\n"
            ),
        );
        let output = format!("lib{name}.so");
        let mut args = vec!["build", "main.jx", "--emit=shared", "-o", &output];
        args.extend((!header.is_empty()).then_some(header));
        assert!(success(p.jx(&args)).is_empty());
    }
    let header = fs::read_to_string(p.0.join("one.h")).unwrap();
    assert!(header.contains("int32_t jx_join(int32_t a0, int32_t a1);"));
    assert!(header.contains("label: only numbers and booleans"));
    // Every library has its own initializer, so none is declared or exported.
    assert!(!header.contains("jxrt_"));
    p.write(
        "host.c",
        r#"#define _GNU_SOURCE
#include "one.h"
#include <dlfcn.h>
#include <stdio.h>
int main(void) {
    int sum = jx_join(2, 5);
    void *two = dlopen("./libtwo.so", RTLD_NOW | RTLD_GLOBAL);
    if (!two) return 2;
    int32_t (*join)(int32_t, int32_t) = 0, (*calls)(void) = 0;
    *(void **)&join = dlsym(two, "jx_join");
    *(void **)&calls = dlsym(two, "jx_calls_so_far");
    if (!join || !calls || dlsym(two, "jxrt_init") || dlsym(two, "main")) return 3;
    int product = join(2, 5) + join(1, 1);
    printf("%d %d %d %d %g %g\n", sum, product, jx_calls_so_far(), calls(),
           jx_scale(1.5, INT64_C(4), true), jx_scale(1.5, 4, false));
    fflush(stdout);
    jx_join(INT32_MAX, 1);
    return 4;
}
"#,
    );
    let output = Command::new(std::env::var_os("CC").unwrap_or("cc".into()))
        .args([
            "-std=c11", "-Wall", "-Wextra", "-Werror", "host.c", "-o", "app",
        ])
        .args(["-L.", "-lone", "-ldl", "-Wl,-rpath,$ORIGIN"])
        .current_dir(&p.0)
        .output()
        .unwrap();
    assert!(success(output).is_empty());
    let host = app(&p);
    assert_eq!(host.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&host.stdout),
        "start one\nstart two\n7 11 1 2 6 -1.5\n"
    );
    let error = String::from_utf8_lossy(&host.stderr).into_owned();
    assert_eq!(error, "main.jx:3:60: i32 overflow\n");
}

#[test]
fn shared_library_errors_leave_no_output() {
    let p = Project::new("c-shared-reject");
    p.write("main.jx", "export fn twice(n: i32): i32 => n * 2\n");
    for (options, expected) in [
        (&["--backend=jx"][..], "--emit=shared requires --backend=c"),
        (&["--aot=strict"], "--emit=shared requires --backend=c"),
        (&["-O3"], "-O3 require --backend=llvm"),
        (
            &["--target=aarch64-linux"],
            "unsupported shared library target 'aarch64-linux'",
        ),
    ] {
        let mut args = vec![
            "build",
            "main.jx",
            "--emit=shared",
            "--header=x.h",
            "-o",
            "x.so",
        ];
        args.extend(options);
        failure(p.jx(&args), expected);
    }
    // No compiler on this path.
    let missing = Command::new(env!("CARGO_BIN_EXE_jx"))
        .args([
            "build",
            "main.jx",
            "--emit=shared",
            "--header=x.h",
            "-o",
            "x.so",
        ])
        .env("PATH", p.0.join("empty"))
        .current_dir(&p.0)
        .output()
        .unwrap();
    failure(missing, "shared library: cc: cannot launch the C compiler");
    p.write(
        "main.jx",
        "export fn name(s: string): string => s\nprint(1)\n",
    );
    let args = [
        "build",
        "main.jx",
        "--emit=shared",
        "--header=x.h",
        "-o",
        "x.so",
    ];
    failure(
        p.jx(&args),
        "name: only numbers and booleans can cross the C boundary",
    );
    assert!(!p.0.join("x.h").exists() && !p.0.join("x.so").exists());
    p.write("main.jx", "export fn twice(n: i32): i32 => n * 2\n");
    p.write("x.so", "keep");
    failure(p.jx(&args), "x.so: File exists");
    assert!(!p.0.join("x.h").exists());
    assert_eq!(fs::read(p.0.join("x.so")).unwrap(), b"keep");
}
