//! `jx build --check-report`: verdicts on array bounds checks. The program
//! keeps every check, so its behaviour never depends on the report.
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
fn check_report_lists_each_position_and_changes_no_code() {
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
  "redundant": 2,
  "kept": 1,
  "checks": [
    {{"file": "{}", "line": 1, "column": 45, "access": "read", "redundant": false, "reason": "index range is unknown"}},
    {{"file": "main.jx", "line": 4, "column": 36, "access": "read", "redundant": true, "reason": "index is compared with this length"}},
    {{"file": "main.jx", "line": 8, "column": 1, "access": "write", "redundant": true, "reason": "index range is below the minimum length"}}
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

    // The analysis runs on shared IR, so other targets report the same.
    p.write("main.jx", "print(6 * 7)\n");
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
        arm.contains("\"platform\": \"aarch64-linux\"") && arm.contains("\"checks\": []"),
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
