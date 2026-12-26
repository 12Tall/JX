//! Array bounds checks that are proven redundant: removed by default, kept by
//! `--keep-checks`, listed by `--check-report`. Behaviour never depends on it.
use super::*;

const SOURCE: &str = "import { pick } from './lib.jx'
fn sum(a: i32[]): i32 {
    let s = 0
    for i in 0..a.length { s += a[i] }
    return s
}
const v: i32[] = [3, 5]
v[1] = 6
print(sum(v), pick(v, 1))
print(pick(v, 2))
";

#[test]
fn removed_checks_are_reported_and_change_no_behaviour() {
    let p = Project::new("check-report");
    p.write("main.jx", SOURCE);
    p.write("lib.jx", "export fn pick(a: i32[], i: i32): i32 => a[i]\n");
    success(p.jx(&["build", "main.jx", "-o", "plain"]));
    success(p.jx(&[
        "build",
        "main.jx",
        "-o",
        "app",
        "--check-report=checks.json",
    ]));
    let lib = fs::canonicalize(p.0.join("lib.jx")).unwrap();
    assert_eq!(
        fs::read_to_string(p.0.join("checks.json")).unwrap(),
        format!(
            r#"{{
  "version": 1,
  "source": "main.jx",
  "platform": "x86_64-linux",
  "removed": 2,
  "kept": 1,
  "redundant": 2,
  "checks": [
    {{"file": "{}", "line": 1, "column": 45, "access": "read", "removed": false, "redundant": false, "reason": "index range is unknown"}},
    {{"file": "main.jx", "line": 4, "column": 36, "access": "read", "removed": true, "redundant": true, "reason": "index is compared with this length"}},
    {{"file": "main.jx", "line": 8, "column": 1, "access": "write", "removed": true, "redundant": true, "reason": "index range is below the minimum length"}}
  ]
}}
"#,
            lib.display()
        )
    );
    assert_eq!(
        fs::read(p.0.join("plain")).unwrap(),
        fs::read(p.0.join("app")).unwrap()
    );
    let out = p.app();
    assert!(!out.status.success());
    assert_eq!(out.stdout, b"9 6\n");
    assert!(String::from_utf8_lossy(&out.stderr).contains("1:45: index out of bounds"));

    // The same program with every check, and the same behaviour.
    success(p.jx(&[
        "build",
        "main.jx",
        "-o",
        "kept",
        "--keep-checks",
        "--check-report=kept.json",
    ]));
    let kept = fs::read_to_string(p.0.join("kept.json")).unwrap();
    assert!(
        kept.contains("\"removed\": 0,\n  \"kept\": 3,\n  \"redundant\": 2,")
            && !kept.contains("\"removed\": true"),
        "{kept}"
    );
    let all = Command::new(p.0.join("kept")).output().unwrap();
    assert_eq!(
        (all.status.code(), all.stdout, all.stderr),
        (out.status.code(), out.stdout, out.stderr)
    );
    // Debug builds of jx keep all checks, to test the proofs.
    if !cfg!(debug_assertions) {
        let size = |name| fs::metadata(p.0.join(name)).unwrap().len();
        assert!(size("app") < size("kept"), "nothing was removed");
    }

    // Other targets keep their checks, and say so.
    p.write("main.jx", "for x in [1, 2] { print(x) }\n");
    success(p.jx(&[
        "build",
        "main.jx",
        "-o",
        "arm",
        "--backend=jx",
        "--target=aarch64-linux",
        "--check-report=arm.json",
        "--trust-report=trust.json",
    ]));
    let arm = fs::read_to_string(p.0.join("arm.json")).unwrap();
    assert!(
        arm.contains("\"platform\": \"aarch64-linux\"")
            && arm.contains("\"removed\": 0,\n  \"kept\": 1,\n  \"redundant\": 1,"),
        "{arm}"
    );
    assert!(p.0.join("trust.json").exists());
}

#[test]
fn check_report_failures_publish_nothing() {
    let p = Project::new("check-report-failures");
    p.write("main.jx", "print(1)\n");
    for (args, message) in [
        (
            &["--backend=rust", "--check-report=a.json"][..],
            "--check-report requires the JX backend",
        ),
        (
            &["--backend=rust", "--keep-checks"],
            "--keep-checks requires the JX backend",
        ),
        (&["--check-report="], "--check-report requires a file path"),
        (&["--check-report"], "--check-report requires a file path"),
        (
            &["--check-report=a.json", "--check-report=b.json"],
            "duplicate --check-report",
        ),
        // The first report is withdrawn when the second cannot be written.
        (
            &["--trust-report=a.json", "--check-report=a.json"],
            "a.json: ",
        ),
    ] {
        let mut all = vec!["build", "main.jx", "-o", "app"];
        all.extend_from_slice(args);
        failure(p.jx(&all), message);
        for name in ["app", "a.json", "b.json"] {
            assert!(!p.0.join(name).exists(), "{name} after {args:?}");
        }
    }
    p.write("app", "old");
    let all = ["build", "main.jx", "-o", "app", "--check-report=a.json"];
    failure(p.jx(&all), "app: ");
    assert!(!p.0.join("a.json").exists());
}

/// Every row is one way to reach managed memory, with its reported position.
#[test]
fn no_alloc_names_the_first_managed_value_and_publishes_nothing() {
    let p = Project::new("no-alloc");
    p.write("existing", "keep");
    p.write("lib.jx", "export fn label(n: i32): string => `n ${n}`\n");
    for (source, expected) in [
        (
            "print(1)\nconst a: i32[] = [1, 2]",
            "main.jx:2:18: JX backend: x86_64-linux: --no-alloc: this array needs",
        ),
        (
            "struct P { x: i32 }\nprint(P { x: 1 }.x)",
            "main.jx:2:7: JX backend: x86_64-linux: --no-alloc: a struct or class value",
        ),
        (
            "fn f(s: string): string => s + \"!\"\nprint(f(\"a\"))",
            "main.jx:1:30: JX backend: x86_64-linux: --no-alloc: string concatenation",
        ),
        (
            "fn f(s: string): string => s.slice(1, 2)\nprint(f(\"ab\"))",
            "--no-alloc: 'slice' or a string index",
        ),
        (
            "fn f(n: i32): string => String(n)\nprint(f(1))",
            "--no-alloc: converting a value to a string",
        ),
        ("let o = {a: 1}\nprint(o.a)", "--no-alloc: a dynamic value"),
        (
            "try { print(1 % 0) } catch (e) { print(2) }",
            "--no-alloc: an exception value",
        ),
        (
            "import { toUpper } from \"std.ascii\"\nprint(toUpper(\"a\"))",
            "main.jx:2:7: JX backend: x86_64-linux: --no-alloc: 'toUpper'",
        ),
        // Code that never runs, and code in another module.
        (
            "if false { const a = [1]\nprint(a[0]) }",
            "--no-alloc: this array",
        ),
        (
            "import { label } from \"./lib\"\nprint(label(2))",
            "lib.jx:1:41: JX backend: x86_64-linux: --no-alloc",
        ),
    ] {
        p.write("main.jx", source);
        success(p.jx(&["build", "main.jx", "-o", "plain"]));
        fs::remove_file(p.0.join("plain")).unwrap();
        for path in ["new", "existing"] {
            failure(
                p.jx(&["build", "main.jx", "--no-alloc", "-o", path]),
                expected,
            );
        }
        assert!(!p.0.join("new").exists());
        assert_eq!(fs::read(p.0.join("existing")).unwrap(), b"keep");
    }
    for target in ["aarch64-linux", "x86_64-windows"] {
        p.write("main.jx", "const a: i32[] = [1]\nprint(a[0])");
        let target = format!("--target={target}");
        let args = [
            "build",
            "main.jx",
            "--backend=jx",
            &target,
            "--no-alloc",
            "-o",
            "new",
        ];
        failure(p.jx(&args), "--no-alloc: this array needs managed memory");
    }
    for backend in ["--backend=c", "--backend=rust"] {
        failure(
            p.jx(&["build", "main.jx", backend, "--no-alloc", "-o", "new"]),
            "--no-alloc requires the JX backend",
        );
    }
}

#[test]
fn no_alloc_keeps_programs_that_use_only_fixed_storage() {
    let p = Project::new("no-alloc-ok");
    p.write(
        "main.jx",
        r#"import { clamp, sqrt } from "std.math"
let total: i64 = 0
fn unused(): string => String(1)
fn add(n: i32) { total += i64(n) }
fn fact(n: i32): i32 { if n == 0 { return 1 }; return n * fact(n - 1) }
fn risky(n: i32): i32 { defer print("done", n); errdefer print("failed"); return 100 % n }
for i in 0..5 { add(i) }
const name = "café"
print(name, name.length, name == "x", total, fact(5), sqrt(2.0), clamp(9, 1, 5), u64(7) << 3)
print(risky(7), risky(0))
"#,
    );
    let vm = p.jx(&["run", "main.jx"]);
    assert_eq!(vm.status.code(), Some(1));
    success(p.jx(&["build", "main.jx", "--no-alloc", "-o", "app"]));
    success(p.jx(&["build", "main.jx", "-o", "plain"]));
    assert_eq!(p.app(), vm);
    // The option only rejects. It never changes the program.
    assert_eq!(
        fs::read(p.0.join("app")).unwrap(),
        fs::read(p.0.join("plain")).unwrap()
    );
}
