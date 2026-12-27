use super::{Project, failure, success};
use std::fs;
use std::process::{Command, Output};

pub(super) const EXPORT: [&str; 5] = ["build", "main.jx", "--backend=c", "-o", "out.c"];

// Strict warnings, and sanitizers for memory errors, leaks and overflow.
pub(super) fn cc(p: &Project, args: &[&str]) {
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

pub(super) fn app(p: &Project) -> Output {
    Command::new(p.0.join("app"))
        .current_dir(&p.0)
        .output()
        .unwrap()
}

/// Export, compile and compare the whole outcome with the VM and, where it
/// runs, the default backend.
pub(super) fn matches_vm(name: &str, source: &str) -> Output {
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
export fn labels(n: i32): string[][] => [[String(n)]]
export fn plus(n: i32, ...by: i32[]): i32 => n + by.length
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
        "labels: only numbers, booleans, strings and flat arrays of them can cross",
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

const VALUES_LIBRARY: &str = r#"let kept: f64[] = []
export fn greet(name: string, times: i32): string {
  let out = ""
  for i in 0..times { out = out + "你好 " + name }
  return out
}
export fn chars(s: string): i32 => s.length
export fn fixed_text(): string => "constant"
export fn keep(xs: f64[]) { kept = xs; xs.push(0.5) }
export fn restore(): f64[] => kept
export fn sorted(xs: i32[]): i32[] {
  for i in 1..xs.length {
    let j = i
    while (j > 0 && xs[j - 1] > xs[j]) { let t = xs[j]; xs[j] = xs[j - 1]; xs[j - 1] = t; j -= 1 }
  }
  return xs
}
export fn longs(xs: i64[]): i64[] { xs.push(i64(xs.length)); return xs }
export fn ulongs(xs: u64[], by: u64): u64[] { for i in 0..xs.length { xs[i] = xs[i] - by }; return xs }
export fn flip(xs: bool[]): bool[] { for i in 0..xs.length { xs[i] = !xs[i] }; return xs }
export fn dot(a: [f64; 3], b: [f64; 3]): f64 => a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
export fn axis(): [f64; 3] => [0.0, 1.5, 0.0]
fn even(n: i32, s: string): string { if (n == 0) { return s }; return odd(n - 1, s) }
fn odd(n: i32, s: string): string { if (n == 0) { return "odd" }; return even(n - 1, s) }
export fn parity(n: i32, s: string): string => even(n, s)
"#;

#[test]
fn c_programs_exchange_strings_and_arrays() {
    let p = Project::new("c-values-abi");
    p.write("main.jx", VALUES_LIBRARY);
    let mut args = EXPORT.to_vec();
    args.push("--header=lib.h");
    success(p.jx(&args));
    let header = fs::read_to_string(p.0.join("lib.h")).unwrap();
    for part in [
        "char *jx_greet(const char *a0, size_t a0_len, int32_t a1, size_t *result_len);",
        "void jx_keep(const double *a0, size_t a0_len);",
        "uint64_t *jx_ulongs(const uint64_t *a0, size_t a0_len, uint64_t a1, size_t *result_len);",
        "void jxrt_free(void *result);",
    ] {
        assert!(header.contains(part), "missing {part} in {header}");
    }
    p.write(
        "host.c",
        r#"#include "lib.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define CHECK(x) do { if (!(x)) { printf("line %d: %s\n", __LINE__, #x); return 2; } } while (0)
int main(void) {
    size_t n = 99;
    char *s = jx_greet("a\0b", 3, 2, &n);
    CHECK(n == 20 && !memcmp(s, "你好 a\0b你好 a\0b", 21));
    jxrt_free(s);
    s = jx_greet(NULL, 0, 0, &n);
    CHECK(n == 0 && s && !*s);
    jxrt_free(s);
    CHECK(jx_chars("héllo甲😀", 13) == 7);
    /* A changed result must not change the constant behind it. */
    for (int i = 0; i < 2; i++) {
        s = jx_fixed_text(NULL);
        CHECK(!strcmp(s, "constant"));
        s[0] = 'X';
        jxrt_free(s);
    }
    double *mine = malloc(2 * sizeof *mine);
    mine[0] = -0.25; mine[1] = 1e300;
    jx_keep(mine, 2);
    CHECK(mine[0] == -0.25 && mine[1] == 1e300);
    free(mine);
    double *back = jx_restore(&n);
    CHECK(n == 3 && back[0] == -0.25 && back[1] == 1e300 && back[2] == 0.5);
    jxrt_free(back);
    jx_keep(NULL, 0);
    back = jx_restore(&n);
    CHECK(n == 1 && back[0] == 0.5);
    jxrt_free(back);
    const int sizes[] = {0, 1, 2, 1023, 1024, 1025};
    for (int k = 0; k < 6; k++) {
        int count = sizes[k];
        int32_t *in = malloc(sizeof *in * (size_t)(count + 1));
        for (int i = 0; i < count; i++) in[i] = count - i;
        int32_t *out = jx_sorted(in, (size_t)count, &n);
        CHECK(out && n == (size_t)count);
        for (int i = 0; i < count; i++) CHECK(out[i] == i + 1 && in[i] == count - i);
        jxrt_free(out);
        free(in);
    }
    int64_t low = INT64_MIN, *l = jx_longs(&low, 1, &n);
    CHECK(n == 2 && l[0] == INT64_MIN && l[1] == 1);
    jxrt_free(l);
    uint64_t big[] = {UINT64_MAX, 7}, *u = jx_ulongs(big, 2, 1, &n);
    CHECK(n == 2 && u[0] == UINT64_MAX - 1 && u[1] == 6);
    jxrt_free(u);
    /* Other languages may store any nonzero byte. */
    unsigned char raw[] = {0, 1, 2, 255};
    bool *b = jx_flip((const bool *)raw, 4, &n);
    CHECK(n == 4 && b[0] && !b[1] && !b[2] && !b[3]);
    jxrt_free(b);
    double x[] = {1, 2, 3}, *axis = jx_axis(&n);
    CHECK(n == 3 && jx_dot(x, 3, axis, 3) == 3.0);
    jxrt_free(axis);
    s = jx_parity(100000, "even", 4, &n);
    CHECK(n == 4 && !strcmp(s, "even"));
    jxrt_free(s);
    return 0;
}
"#,
    );
    cc(&p, &["-DJX_NO_MAIN", "out.c", "host.c", "-o", "app"]);
    let host = app(&p);
    assert!(
        host.status.success(),
        "{}{}",
        String::from_utf8_lossy(&host.stdout),
        String::from_utf8_lossy(&host.stderr)
    );
}

#[test]
fn invalid_strings_and_arrays_from_c_stop_before_the_function_runs() {
    let p = Project::new("c-values-errors");
    p.write(
        "main.jx",
        "print(\"start\")\nexport fn text(n: i32, s: string) { print(s) }\n\
         export fn sum(a: [f64; 3]): f64 { print(\"sum\"); return a[0] }\n",
    );
    p.write(
        "host.c",
        r#"#include "out.h"
#include <stdlib.h>
int main(int argc, char **argv) {
    const double x[2] = {0};
    (void)argc;
    switch (atoi(argv[1])) {
        case 0: jx_text(1, "\xC0\x80", 2); break;
        case 1: jx_text(1, "\xED\xA0\x80", 3); break;
        case 2: jx_text(1, "甲", 2); break;
        case 3: jx_text(1, NULL, 1); break;
        case 4: jx_text(1, "", (size_t)-1); break;
        case 5: jx_sum(x, 2); break;
        case 6: jx_sum(NULL, 3); break;
    }
    return 0;
}
"#,
    );
    for json in [false, true] {
        let mut args = if json {
            vec!["--diagnostic=json"]
        } else {
            vec![]
        };
        args.extend(EXPORT);
        args.push("--header=out.h");
        for name in ["out.c", "out.h"] {
            let _ = fs::remove_file(p.0.join(name));
        }
        success(p.jx(&args));
        cc(&p, &["-DJX_NO_MAIN", "out.c", "host.c", "-o", "app"]);
        for (i, message) in [
            "text: argument 2 is not valid UTF-8",
            "text: argument 2 is not valid UTF-8",
            "text: argument 2 is not valid UTF-8",
            "text: argument 2 is NULL",
            "text: argument 2 is too long",
            "sum: argument 1 must have 3 elements",
            "sum: argument 1 is NULL",
        ]
        .into_iter()
        .enumerate()
        {
            let host = Command::new(p.0.join("app"))
                .arg(i.to_string())
                .output()
                .unwrap();
            let error = String::from_utf8(host.stderr).unwrap();
            assert_eq!(host.status.code(), Some(1), "case {i}: {error}");
            assert_eq!(host.stdout, b"start\n");
            if json {
                assert!(
                    error.contains(&format!(r#""message":"{message}""#)),
                    "{error}"
                );
                assert!(error.contains(r#""line":null,"column":null"#), "{error}");
            } else {
                assert_eq!(error, format!("main.jx: {message}\n"));
            }
        }
    }
}

#[test]
fn c_export_rejects_what_it_cannot_translate_and_never_overwrites() {
    let p = Project::new("c-reject");
    for (source, expected) in [
        (
            "class A(x: i32) { get(): i32 => x }\nclass B() : A { override get(): i32 => 2 }\n\
             fn f(a: A[]): i32 => a[0].get()\nprint(f([A(1), B(1)]))",
            "C backend: no support for inherited classes",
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
                 export fn label(s: string): string => s + \" {name}\"\n\
                 export fn rows(s: i32[][]): i32 => s.length\n"
            ),
        );
        let output = format!("lib{name}.so");
        let mut args = vec!["build", "main.jx", "--emit=shared", "-o", &output];
        args.extend((!header.is_empty()).then_some(header));
        assert!(success(p.jx(&args)).is_empty());
    }
    let header = fs::read_to_string(p.0.join("one.h")).unwrap();
    assert!(header.contains("int32_t jx_join(int32_t a0, int32_t a1);"));
    assert!(header.contains("rows: only numbers, booleans, strings and flat arrays"));
    // Every library has its own initializer, so none is declared or exported.
    assert!(!header.contains("jxrt_init"));
    p.write(
        "host.c",
        r#"#define _GNU_SOURCE
#include "one.h"
#include <dlfcn.h>
#include <stdio.h>
#include <string.h>
int main(void) {
    int sum = jx_join(2, 5);
    void *two = dlopen("./libtwo.so", RTLD_NOW | RTLD_GLOBAL);
    if (!two) return 2;
    int32_t (*join)(int32_t, int32_t) = 0, (*calls)(void) = 0;
    *(void **)&join = dlsym(two, "jx_join");
    *(void **)&calls = dlsym(two, "jx_calls_so_far");
    if (!join || !calls || dlsym(two, "jxrt_init") || dlsym(two, "main")) return 3;
    char *(*label)(const char *, size_t, size_t *) = 0;
    *(void **)&label = dlsym(two, "jx_label");
    size_t n = 0;
    char *first = jx_label("lib", 3, &n), *second = label("lib", 3, 0);
    if (n != 7 || strcmp(first, "lib one") || strcmp(second, "lib two")) return 5;
    jxrt_free(first);
    jxrt_free(second);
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
        "export fn name(s: string[][]): string => s[0][0]\nprint(1)\n",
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
        "name: only numbers, booleans, strings and flat arrays of them can cross the C boundary",
    );
    assert!(!p.0.join("x.h").exists() && !p.0.join("x.so").exists());
    p.write("main.jx", "export fn twice(n: i32): i32 => n * 2\n");
    p.write("x.so", "keep");
    failure(p.jx(&args), "x.so: File exists");
    assert!(!p.0.join("x.h").exists());
    assert_eq!(fs::read(p.0.join("x.so")).unwrap(), b"keep");
}

const FAILING_LIBRARY: &str = r#"let rows: i32[][] = [[1, 2]]
let names: string[] = ["a" + String(1)]
let shared: i32[] = rows[0]
let calls = 0
print("start")
fn deep(n: i32, s: string): i32 { if (n == 0) { return 0 }; return 1 + deep(n - 1, s + ".") }
fn even(n: i32, s: string): string { if (n == 0) { return s[99] }; return odd(n - 1, s + "") }
fn odd(n: i32, s: string): string { if (n == 0) { return s }; return even(n - 1, s + "") }
export fn at(xs: f64[], i: i32): f64 { calls += 1; return xs[i] }
export fn add(a: i32, b: i32): i32 => a + b
export fn positive(n: i32): bool => [true][n]
export fn check(n: i32) { let held = [String(n)]; print(5 % n, held.length) }
export fn repeat(s: string, n: i32): string { let all: string[] = []; for i in 0..n { all.push(s + String(i)) }; return all[n] }
export fn first(xs: i32[], i: i32): i32[] { xs.push(1); let t: i32[][] = [xs, [xs[i]]]; return t[1] }
export fn dive(s: string, n: i32): i32 => deep(n, s)
export fn bounce(n: i32, s: string): string => even(n, s)
export fn grow(n: i32, bad: i32): i32 {
  shared.push(n)
  rows.push([n])
  names[0] = names[0] + String(n)
  let last = rows[rows.length - 1]
  last.push(n)
  rows[bad].pop()
  return rows.length
}
export fn state(): string => String(rows) + names[0] + String(shared == rows[0]) + String(calls)
export fn clear() { rows = [[7]]; names = ["z"]; shared = [0] }
"#;

#[test]
fn libraries_return_errors_and_stay_usable_when_asked() {
    let p = Project::new("c-return-errors");
    p.write("main.jx", FAILING_LIBRARY);
    let mut args = EXPORT.to_vec();
    args.push("--header=out.h");
    success(p.jx(&args));
    // The messages below are the VM's.
    for (call, expected) in [
        ("at([1.5, 2.5], 2)", "9:63: index out of bounds"),
        ("add(2147483647, 1)", "10:41: i32 overflow"),
        ("check(0)", "12:59: remainder by zero"),
        ("repeat(\"甲\", 20)", "13:126: index out of bounds"),
        ("dive(\"s\", 2000)", "6:72: call depth exceeded"),
        ("bounce(1000, \"s\")", "7:63: index out of bounds"),
        ("grow(3, 9)", "23:11: index out of bounds"),
    ] {
        let vm = Project::new("c-return-errors-vm").run(&format!("{FAILING_LIBRARY}{call}\n"));
        failure(vm, &format!("main.jx:{expected}"));
    }
    // The host includes the source to count values that are still allocated.
    p.write(
        "host.c",
        r#"#include "out.c"
#include "out.h"
#define CHECK(ok) do { if (!(ok)) { printf("line %d\n", __LINE__); return 1; } } while (0)
#define FAILS(call, message) do { (void)(call); \
    const char *e = jxrt_error(); \
    if (!e || strcmp(e, message)) { printf("line %d: %s\n", __LINE__, e ? e : "no error"); return 1; } } while (0)
static int live(void) {
    int n = 0;
    for (jxrt_link *l = jxrt_links; l; l = l->next) n++;
    return n;
}
int main(void) {
    const double x[] = {1.5, 2.5};
    const int32_t ints[] = {4, 5};
    size_t n;
    /* The choice may come after the first call. */
    CHECK(jx_add(1, 2) == 3 && !jxrt_error());
    int before = live();
    jxrt_return_errors();
    for (int i = 0; i < 300; i++) {
        FAILS(jx_at(x, 2, 2), "main.jx:9:63: index out of bounds");
        CHECK(jx_at(x, 2, 2) == 0.0);
        CHECK(jx_at(x, 2, 1) == 2.5 && !jxrt_error());
        FAILS(jx_add(INT32_MAX, 1), "main.jx:10:41: i32 overflow");
        CHECK(jx_add(INT32_MAX, 1) == 0);
        CHECK(!jx_positive(1) && jxrt_error());
        FAILS(jx_check(0), "main.jx:12:59: remainder by zero");
        n = 9;
        FAILS(jx_repeat("甲", 3, 20, &n), "main.jx:13:126: index out of bounds");
        CHECK(n == 0 && !jx_repeat("甲", 3, 20, NULL));
        n = 9;
        CHECK(!jx_first(ints, 2, 9, &n) && n == 0 && jxrt_error());
        FAILS(jx_dive("s", 1, 2000), "main.jx:6:72: call depth exceeded");
        CHECK(jx_dive("s", 1, 1000) == 1000 && !jxrt_error());
        FAILS(jx_bounce(1000, "s", 1, &n), "main.jx:7:63: index out of bounds");
        FAILS(jx_bounce(1, "\xff", 1, &n), "main.jx: bounce: argument 2 is not valid UTF-8");
        FAILS(jx_at(NULL, 1, 0), "main.jx: at: argument 1 is NULL");
        char *s = jx_bounce(1, "ok", 2, &n);
        CHECK(!jxrt_error() && n == 2 && !strcmp(s, "ok"));
        jxrt_free(s);
        int32_t *a = jx_first(ints, 2, 1, &n);
        CHECK(!jxrt_error() && n == 1 && a[0] == 5);
        jxrt_free(a);
        CHECK(live() == before);
    }
    /* Changes made before the error stay, and shared values stay shared. */
    FAILS(jx_grow(3, 9), "main.jx:23:11: index out of bounds");
    char *s = jx_state(&n);
    CHECK(s && !strcmp(s, "[[1, 2, 3], [3, 3]]a13true900"));
    jxrt_free(s);
    CHECK(jx_grow(8, 0) == 3 && !jxrt_error());
    s = jx_state(&n);
    CHECK(s && !strcmp(s, "[[1, 2, 3], [3, 3], [8, 8]]a138true900"));
    jxrt_free(s);
    CHECK(live() == 6);
    /* The counts are right again: replaced values are freed. */
    jx_clear();
    CHECK(!jxrt_error() && live() == 4);
    return 0;
}
"#,
    );
    cc(&p, &["-DJX_NO_MAIN", "host.c", "-o", "app"]);
    let host = app(&p);
    assert_eq!(String::from_utf8_lossy(&host.stdout), "start\n");
    assert!(success(host).starts_with("start"));
}

#[test]
fn library_start_and_output_errors_reach_the_caller() {
    let p = Project::new("c-return-start");
    p.write(
        "main.jx",
        "let a = [String(1)]\nprint(\"start\")\nlet b = a[1]\nexport fn one(): i32 => 1\n",
    );
    let mut args = vec!["--diagnostic=json"];
    args.extend(EXPORT);
    args.push("--header=out.h");
    success(p.jx(&args));
    p.write(
        "host.c",
        r#"#include "out.h"
#include <stdio.h>
#include <string.h>
int main(void) {
    char first[4096];
    if (jxrt_error()) return 2;
    jxrt_return_errors();
    jxrt_init();
    if (!jxrt_error()) return 3;
    strcpy(first, jxrt_error());
    for (int i = 0; i < 3; i++)
        if (jx_one() != 0 || !jxrt_error() || strcmp(first, jxrt_error())) return 4;
    puts(first);
    return 0;
}
"#,
    );
    cc(&p, &["-DJX_NO_MAIN", "out.c", "host.c", "-o", "app"]);
    let out = success(app(&p));
    let (start, error) = out.split_once('\n').unwrap();
    assert_eq!(start, "start");
    for part in [
        r#""line":3,"column":12"#,
        r#""message":"index out of bounds""#,
    ] {
        assert!(error.contains(part), "{error}");
    }
    #[cfg(target_os = "linux")]
    {
        let p = Project::new("c-return-output");
        p.write("main.jx", "export fn show(n: i32) { print(n) }\n");
        let mut args = EXPORT.to_vec();
        args.push("--header=out.h");
        success(p.jx(&args));
        p.write(
            "host.c",
            r#"#include "out.h"
#include <stdio.h>
int main(void) {
    jxrt_return_errors();
    for (int i = 0; i < 2; i++) {
        jx_show(1);
        if (!jxrt_error()) return 2;
        fprintf(stderr, "%s\n", jxrt_error());
    }
    return 0;
}
"#,
        );
        cc(&p, &["-DJX_NO_MAIN", "out.c", "host.c", "-o", "app"]);
        let full = fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap();
        let out = Command::new(p.0.join("app")).stdout(full).output().unwrap();
        let line = "main.jx:1:26: No space left on device (os error 28)\n";
        assert_eq!(String::from_utf8_lossy(&out.stderr), line.repeat(2));
        assert_eq!(out.status.code(), Some(0));
    }
}

/// Build the host next to the exported library and require a clean exit.
pub(super) fn host(p: &Project, code: &str) -> String {
    p.write("host.c", code);
    cc(p, &["-DJX_NO_MAIN", "host.c", "-o", "app"]);
    success(app(p))
}

const TEXTS_LIBRARY: &str = r#"let kept: string[] = []
export fn echo(xs: string[]): string[] => xs
export fn change(xs: string[]): string[] { xs[0] = xs[0] + "!"; xs.push("new"); return xs }
export fn keep(xs: string[]) { kept = xs }
export fn restore(): string[] => kept
export fn pair(xs: [string; 2]): string => xs[1] + xs[0]
export fn pick(xs: string[], i: i32): string[] => [xs[i]]
export fn total(xs: string[]): i32 { let n = 0; for x in xs { n += x.length }; return n }
"#;

#[test]
fn c_programs_exchange_string_arrays() {
    let p = Project::new("c-texts");
    p.write("main.jx", TEXTS_LIBRARY);
    let mut args = EXPORT.to_vec();
    args.push("--header=out.h");
    success(p.jx(&args));
    let header = fs::read_to_string(p.0.join("out.h")).unwrap();
    for part in [
        "const char **jx_echo(const char *const *a0, const size_t *a0_lens, size_t a0_len, \
         size_t **result_lens, size_t *result_len);",
        "void jx_keep(const char *const *a0, const size_t *a0_lens, size_t a0_len);",
    ] {
        assert!(header.contains(part), "missing {part} in {header}");
    }
    let out = host(
        &p,
        r#"#include "out.c"
#include "out.h"
#define CHECK(ok) do { if (!(ok)) { printf("line %d\n", __LINE__); return 1; } } while (0)
#define FAILS(call, message) do { (void)(call); \
    const char *e = jxrt_error(); \
    if (!e || strcmp(e, message)) { printf("line %d: %s\n", __LINE__, e ? e : "no error"); return 1; } } while (0)
static int live(void) {
    int n = 0;
    for (jxrt_link *l = jxrt_links; l; l = l->next) n++;
    return n;
}
int main(void) {
    const char *in[] = {"a\0b", "", "你好😀", NULL};
    const size_t sizes[] = {3, 0, 10, 0};
    size_t n, *lens;
    const char **out = jx_echo(in, sizes, 4, &lens, &n);
    CHECK(n == 4 && lens[0] == 3 && !lens[1] && lens[2] == 10 && !lens[3]);
    CHECK(!memcmp(out[0], "a\0b", 4) && !*out[1] && !strcmp(out[2], "你好😀") && !*out[3]);
    /* A result is also an argument, without a cast. */
    const char **again = jx_echo(out, lens, n, &lens, &n);
    jxrt_free(out);
    CHECK(n == 4 && lens[0] == 3 && !memcmp(again[0], "a\0b", 4) && !strcmp(again[2], "你好😀"));
    jxrt_free(again);
    /* Without lengths, a zero byte ends each string. */
    out = jx_change(in, NULL, 3, NULL, &n);
    CHECK(n == 4 && !strcmp(out[0], "a!") && !strcmp(out[3], "new") && !strcmp(in[0], "a"));
    jxrt_free(out);
    out = jx_echo(NULL, NULL, 0, &lens, &n);
    CHECK(out && lens && n == 0);
    jxrt_free(out);
    out = jx_echo(in, NULL, 1, NULL, NULL);
    CHECK(!strcmp(out[0], "a"));
    jxrt_free(out);
    char *s = jx_pair(in, sizes, 2, &n);
    CHECK(n == 3 && !memcmp(s, "a\0b", 4));
    jxrt_free(s);
    /* A later call sees the copy, not the memory of the caller. */
    char mine[] = "mine";
    const char *own[] = {mine};
    jx_keep(own, NULL, 1);
    mine[0] = 'X';
    out = jx_restore(NULL, &n);
    CHECK(n == 1 && !strcmp(out[0], "mine"));
    jxrt_free(out);
    const int counts[] = {1, 1023, 1024, 1025, 70000};
    for (int k = 0; k < 5; k++) {
        size_t count = (size_t)counts[k];
        const char **many = malloc(count * sizeof *many);
        for (size_t i = 0; i < count; i++) many[i] = i % 3 ? "ab" : "甲";
        out = jx_echo(many, NULL, count, &lens, &n);
        CHECK(n == count);
        for (size_t i = 0; i < count; i++) CHECK(!strcmp(out[i], many[i]) && lens[i] == strlen(many[i]));
        jxrt_free(out);
        CHECK(jx_total(many, NULL, count) == (int32_t)(2 * count - (count + 2) / 3));
        free(many);
    }
    jxrt_return_errors();
    int before = live();
    const char *bad[] = {"ok", "\xff"};
    const size_t hidden[] = {3, 0, 10, 1}, huge[] = {1, (size_t)INT32_MAX + 1};
    for (int i = 0; i < 100; i++) {
        lens = &n;
        n = 9;
        FAILS(jx_echo(in, NULL, 4, &lens, &n), "main.jx: echo: argument 1 at index 3 is NULL");
        CHECK(!lens && !n && !jx_echo(in, NULL, 4, NULL, NULL));
        FAILS(jx_echo(in, hidden, 4, NULL, &n), "main.jx: echo: argument 1 at index 3 is NULL");
        FAILS(jx_echo(bad, NULL, 2, NULL, &n), "main.jx: echo: argument 1 at index 1 is not valid UTF-8");
        FAILS(jx_echo(bad, huge, 2, NULL, &n), "main.jx: echo: argument 1 at index 1 is too long");
        FAILS(jx_echo(NULL, NULL, 1, NULL, &n), "main.jx: echo: argument 1 is NULL");
        FAILS(jx_echo(in, NULL, (size_t)-1, NULL, &n), "main.jx: echo: argument 1 is too long");
        FAILS(jx_pair(in, NULL, 1, &n), "main.jx: pair: argument 1 must have 2 elements");
        FAILS(jx_pick(in, NULL, 2, 2, NULL, &n), "main.jx:7:56: index out of bounds");
        out = jx_pick(in, NULL, 3, 2, NULL, &n);
        CHECK(!jxrt_error() && n == 1 && !strcmp(out[0], "你好😀"));
        jxrt_free(out);
        CHECK(live() == before);
    }
    puts("ok");
    return 0;
}
"#,
    );
    assert_eq!(out, "ok\n");
    // The index is also inside the JSON message, and the default is to exit.
    for name in ["out.c", "out.h"] {
        fs::remove_file(p.0.join(name)).unwrap();
    }
    args.insert(0, "--diagnostic=json");
    success(p.jx(&args));
    p.write(
        "host.c",
        "#include \"out.c\"\nint main(void) { const char *x[] = {\"a\", \"\\xff\"}; \
         jx_keep(x, NULL, 2); return 0; }\n",
    );
    cc(&p, &["-DJX_NO_MAIN", "host.c", "-o", "app"]);
    let output = app(&p);
    let error = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{error}");
    assert!(
        error.contains(r#""message":"keep: argument 1 at index 1 is not valid UTF-8""#),
        "{error}"
    );
}

const DEFAULTS_LIBRARY: &str = r#"let base: i32 = 10
let calls: i32 = 0
fn next(): i32 { calls += 1; return calls }
export fn setBase(n: i32) { base = n }
export fn plus(n: i32, by: i32 = 2, times: i32 = by): i32 => (n + by) * times
export fn begin(n: i32, start: i32 = n + base): i32 => start
export fn count(n: i32 = next()): i32 => n
export fn show(a: i64 = 5, b: u64 = 6, c: f64 = 0.5, d: bool = true, e: string = "é", f: string[] = [e, "z"], g: i32[] = [1, 2]): string { f.push("p"); g.push(3); return `${a} ${b} ${c} ${d} ${e} ${f} ${g}` }
export fn risky(xs: string[], i: i32 = xs.length, s: string = xs[i]): string => s
export fn taken(a: i32, b: i32 = 1, c: i32 = 2): i32 => a + b + c
export fn taken_1(a: i32): i32 => -a
export fn sum(n: i32, times: i32 = 0): i32 { if (n == 0) { return times }; return sum(n - 1, times + 1) }
"#;

#[test]
fn c_programs_omit_default_arguments() {
    let p = Project::new("c-defaults");
    // More parameters than one mask word can describe.
    let wide = (0..40)
        .map(|i| format!("p{i}: i32 = {i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let values = (0..40).map(|i| format!("p{i}")).collect::<Vec<_>>();
    let ones = ["1"; 33].join(", ");
    let source = format!(
        "{DEFAULTS_LIBRARY}export fn wide({wide}): string => String([{}])\n",
        values.join(", ")
    );
    let calls = format!(
        r#"print(plus(1), plus(1, 5), plus(1, 5, 3))
print(begin(1))
setBase(20)
print(begin(1), begin(1, 7))
print(count(), count(9), count())
print(show())
print(show(1, 2, 1.5))
print(show(1, 2, 1.5, false, "q"))
print(show(1, 2, 1.5, false, "q", ["w"], [9]))
print(show())
print(taken(1, 5), taken_1(1), sum(100000))
print(wide())
print(wide(-1))
print(wide({ones}))
"#
    );
    let vm = success(p.run(&format!("{source}{calls}")));
    let vm_error = p.run(&format!("{source}print(risky([\"a\"]))\n"));
    p.write("main.jx", &source);
    let mut args = EXPORT.to_vec();
    args.push("--header=out.h");
    success(p.jx(&args));
    let header = fs::read_to_string(p.0.join("out.h")).unwrap();
    // C cannot reach taken(1): the export taken_1 keeps that name.
    for part in [
        "int32_t jx_plus(int32_t a0, int32_t a1, int32_t a2);",
        "int32_t jx_plus_2(int32_t a0, int32_t a1);",
        "int32_t jx_plus_1(int32_t a0);",
        "int32_t jx_count_0(void);",
        "int32_t jx_taken_1(int32_t a0);",
        "taken with 1 of 3 arguments: another exported function has the name of this short form",
    ] {
        assert_eq!(header.matches(part).count(), 1, "{part} in {header}");
    }
    assert!(!header.contains("jx_plus_0") && !header.contains("jx_plus_3"));
    let code = r#"#include "out.c"
#include "out.h"
#define CHECK(ok) do { if (!(ok)) { printf("line %d\n", __LINE__); return 1; } } while (0)
#define SHOW(call) do { char *s = call; CHECK(s); puts(s); jxrt_free(s); } while (0)
static int live(void) {
    int n = 0;
    for (jxrt_link *l = jxrt_links; l; l = l->next) n++;
    return n;
}
int main(int argc, char **argv) {
    const char *w[] = {"w"}, *a[] = {"a"};
    const int32_t nine[] = {9};
    (void)argv;
    if (argc > 1) { jx_risky_1(a, NULL, 1, NULL); return 0; }
    printf("%d %d %d\n", jx_plus_1(1), jx_plus_2(1, 5), jx_plus(1, 5, 3));
    printf("%d\n", jx_begin_1(1));
    jx_setBase(20);
    printf("%d %d\n", jx_begin_1(1), jx_begin(1, 7));
    int first = jx_count_0(), given = jx_count(9);
    printf("%d %d %d\n", first, given, jx_count_0());
    SHOW(jx_show_0(NULL));
    SHOW(jx_show_3(1, 2, 1.5, NULL));
    SHOW(jx_show_5(1, 2, 1.5, false, "q", 1, NULL));
    SHOW(jx_show(1, 2, 1.5, false, "q", 1, w, NULL, 1, nine, 1, NULL));
    SHOW(jx_show_0(NULL));
    printf("%d %d %d\n", jx_taken_2(1, 5), jx_taken_1(1), jx_sum_1(100000));
    SHOW(jx_wide_0(NULL));
    SHOW(jx_wide_1(-1, NULL));
    SHOW(jx_wide_33(ONES, NULL));
    jxrt_return_errors();
    int before = live();
    for (int i = 0; i < 100; i++) {
        size_t n = 9;
        CHECK(!jx_risky_1(a, NULL, 1, &n) && !n);
        CHECK(strstr(jxrt_error(), "index out of bounds"));
        char *s = jx_risky_2(a, NULL, 1, 0, &n);
        CHECK(!jxrt_error() && n == 1 && !strcmp(s, "a"));
        jxrt_free(s);
        CHECK(live() == before);
    }
    return 0;
}
"#
    .replace("ONES", &ones);
    assert_eq!(host(&p, &code), vm);
    let output = Command::new(p.0.join("app")).arg("fail").output().unwrap();
    failure(vm_error.clone(), "index out of bounds");
    assert_eq!(output, vm_error);
}
