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
