use super::*;

const JSON: &str = "--diagnostic=json";

pub(super) fn report(out: Output, stdout: &[u8]) -> String {
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(out.stdout, stdout);
    let line = String::from_utf8(out.stderr).unwrap();
    assert!(
        line.starts_with("{\"version\":\"") && line.ends_with("}\n"),
        "{line:?}"
    );
    assert_eq!(line.lines().count(), 1);
    assert!(!line.contains("panicked"));
    line
}

#[test]
fn compile_diagnostics_point_at_the_bad_operand_and_distinguish_missing_files() {
    let p = Project::new("diagnostics-compile");
    p.write("main.jx", "fn f(x:i32):i32 {return x + true}\nprint(f(1))");
    let args = [JSON, "build", "main.jx", "--backend=jx", "-o", "app"];
    let line = report(p.jx(&args), b"");
    assert!(line.contains(r#""phase":"compile""#));
    assert!(
        line.contains(
            r#""line":1,"column":29,"code":"JX2005","message":"JX backend: expected i32, got bool""#
        ),
        "{line}"
    );
    assert_eq!(line, report(p.jx(&args), b""));
    assert!(!p.0.join("app").exists());
    p.write("main.jx", "print(missing)");
    for backend in ["--backend=jx", "--aot=strict"] {
        let line = report(p.jx(&[JSON, "build", "main.jx", backend, "-o", "app"]), b"");
        assert!(
            line.contains(r#""line":1,"column":7,"code":"JX2003""#),
            "{line}"
        );
        assert!(!p.0.join("app").exists());
    }
    p.write("main.jx", "print(1");
    for subcommand in ["run", "check", "build"] {
        let mut args = vec![JSON, subcommand, "main.jx"];
        if subcommand == "build" {
            args.extend(["-o", "app"]);
        }
        let line = report(p.jx(&args), b"");
        assert!(line.contains(r#""line":1,"column":8,"code":"JX2004","message":"expected ')' to close argument list""#),"{line}");
    }
    let line = report(p.jx(&[JSON, "run", "missing.jx"]), b"");
    assert!(line.contains(r#""phase":"file""#));
    assert!(line.contains(r#""source":"missing.jx","line":null,"column":null"#));
    let line = report(p.jx(&[JSON, "-e", "// not-for-replay\nprint(1%0)"]), b"");
    assert!(line.contains(r#""repro":[]"#) && !line.contains("not-for-replay"));
}

#[test]
fn runtime_reports_match_across_jits_and_relocated_binaries_without_source() {
    let p = Project::new("diagnostics-runtime");
    let file = "甲:4\".jx";
    let src = "fn f(x:i32):i32 {return 5%x}\nprint(f(2))\nprint(f(0))";
    p.write(file, src);
    let suffix = r#""source":"甲:4\".jx","line":1,"column":26,"code":"JX1002","message":"remainder by zero","hint":"Check that the right operand of % is nonzero."}"#;
    for (mode, flags) in [
        ("vm", &[][..]),
        ("jit", &["--jit", "--jit-stats"]),
        ("jit-hot", &["--jit-hot=2", "--jit-stats"]),
    ] {
        let mut args = vec![JSON, "run", file];
        args.extend(flags);
        let line = report(p.jx(&args), b"1\n");
        assert!(line.contains(&format!(r#""mode":"{mode}","phase":"runtime""#)));
        assert!(line.trim_end().ends_with(suffix), "{line}");
    }
    let plain = p.jx(&["run", file]);
    assert_eq!(
        plain.stderr,
        format!("{file}:1:26: remainder by zero\n").as_bytes()
    );
    for (mode, flag) in [("jx-aot", "--backend=jx"), ("rust-aot", "--aot=strict")] {
        for json in [false, true] {
            let mut args = vec!["build", file, flag, "-o", "original"];
            if json {
                args.insert(0, JSON);
            }
            success(p.jx(&args));
            fs::rename(p.0.join("original"), p.0.join("app")).unwrap();
            fs::remove_file(p.0.join(file)).unwrap();
            let out = p.app();
            if json {
                let line = report(out, b"1\n");
                assert!(line.contains(&format!(r#""mode":"{mode}","phase":"runtime","repro":[["jx","--diagnostic=json","build","甲:4\".jx","{flag}","-o","./jx-repro"],["./jx-repro"]]"#)),"{line}");
                assert!(line.trim_end().ends_with(suffix), "{line}");
            } else {
                assert_eq!(out.status.code(), Some(1));
                assert_eq!(out.stderr, plain.stderr);
            }
            p.write(file, src);
        }
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn standalone_argument_cast_keeps_the_call_site_after_cleanup_and_relocation() {
    let p = Project::new("diagnostic-cast");
    p.write("dep.jx", "fn accept(n:i32):i32 => n\nexport fn send(x:f64):i32 {\nerrdefer print('cleanup')\nreturn accept(x)\n}");
    p.write(
        "main.jx",
        "import {send} from './dep'\nprint(send(2.0))\nprint(send(1.5))",
    );
    let expected = b"2\ncleanup\n";
    let vm = report(p.jx(&[JSON, "run", "main.jx"]), expected);
    success(p.jx(&[JSON, "build", "main.jx", "--backend=jx", "-o", "original"]));
    fs::rename(p.0.join("original"), p.0.join("app")).unwrap();
    for file in ["dep.jx", "main.jx"] {
        fs::remove_file(p.0.join(file)).unwrap();
    }
    let line = report(p.app(), expected);
    let detail = |s: &str| s.split_once(r#""source":"#).unwrap().1.to_owned();
    assert_eq!(detail(&line), detail(&vm));
    assert!(line.contains(r#"/dep.jx","line":4,"column":8,"#), "{line}");
    assert!(line.contains("expected an in-range i32 integer"));
    assert!(!line.contains("1.5"));
}

#[test]
fn diagnostic_keeps_the_imported_failure_location_through_cleanup() {
    let p = Project::new("diagnostics-cleanup");
    p.write("dep.jx", "export fn fail(n:i32):i32 {return 5%n}");
    p.write(
        "main.jx",
        "import {fail} from './dep'\nfn test():i32 {defer print(9); return fail(0)}\nprint(test())",
    );
    let vm = report(p.jx(&[JSON, "run", "main.jx"]), b"9\n");
    success(p.jx(&[JSON, "build", "main.jx", "-o", "app"]));
    let aot = report(p.app(), b"9\n");
    for line in [vm, aot] {
        assert!(
            line.contains(r#"/dep.jx","line":1,"column":36,"code":"JX1002""#),
            "{line}"
        );
        assert!(
            line.contains(r#""repro":[["jx","--diagnostic=json""#) && line.contains(r#""main.jx""#)
        );
    }
}
