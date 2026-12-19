//! Public build selection, independent of the optional strict language census.
use super::diagnostics::report;
use super::*;

const JX_FLAG: &str = "--backend=jx";
const RUST: &str = "--backend=rust";
const STRICT: &str = "--aot=strict";
const JSON: &str = "--diagnostic=json";
const LINUX: &str = "--target=x86_64-linux";

fn without_tools(p: &Project, args: &[&str]) -> Output {
    Command::new(JX)
        .current_dir(&p.0)
        .env_clear()
        .env("PATH", "")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn default_matches_explicit_jx_without_rustc() {
    let p = Project::new("default-image");
    for (source, expected) in [
        ("fn twice(n:i32):i32=>n+n\nprint(twice(21))", "42\n"),
        ("if false { print(null) }\nprint(2.5)", "2.5\n"),
    ] {
        p.write("main.jx", source);
        assert_eq!(success(p.jx(&["run", "main.jx"])), expected);
        assert!(success(machine::compile(&p)).is_empty());
        let image = fs::read(p.0.join("app")).unwrap();
        assert!(image.starts_with(b"\x7fELF"));
        fs::remove_file(p.0.join("app")).unwrap();
        for isolated in [false, true] {
            let args = ["build", "main.jx", "-o", "app"];
            let output = if isolated {
                without_tools(&p, &args)
            } else {
                p.jx(&args)
            };
            assert!(success(output).is_empty());
            assert!(fs::read(p.0.join("app")).unwrap() == image, "{source}");
            assert_eq!(success(p.app()), expected);
            fs::remove_file(p.0.join("app")).unwrap();
        }
    }
}

#[test]
fn default_rejection_never_invokes_a_fallback_compiler() {
    let p = Project::new("default-no-fallback");
    // Rust can compile this pure tail cycle. Never execute its output.
    p.write("main.jx", "fn f(x:i32):i32 {return f(x)}\nprint(f(1))");
    let reference = machine::compile(&p);
    let expected = reference.stderr.clone();
    failure(reference, "JX backend");
    let args = ["build", "main.jx", "-o", "app"];
    for out in [p.jx(&args), without_tools(&p, &args)] {
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(out.stderr, expected);
        assert!(out.stdout.is_empty());
        assert!(!p.0.join("app").exists());
    }
    // Observe even a failed fallback whose error the driver might suppress.
    p.write("rustc", "#!/bin/sh\n: > invoked\nexit 1\n");
    fs::set_permissions(p.0.join("rustc"), fs::Permissions::from_mode(0o755)).unwrap();
    let out = Command::new(JX)
        .current_dir(&p.0)
        .env_clear()
        .env("PATH", &p.0)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stderr, expected);
    assert!(out.stdout.is_empty());
    assert!(!p.0.join("app").exists());
    assert!(!p.0.join("invoked").exists());
}

#[test]
fn explicit_backends_override_strict_in_either_order() {
    let p = Project::new("backend-order");
    p.write("main.jx", "print(42)");
    for flags in [&[STRICT][..], &[RUST], &[RUST, STRICT], &[STRICT, RUST]] {
        let mut args = vec!["build", "main.jx", "-o", "app"];
        args.extend_from_slice(flags);
        failure(without_tools(&p, &args), "cannot launch rustc");
        assert!(!p.0.join("app").exists());
        assert_eq!(fs::read_dir(&p.0).unwrap().count(), 1);
    }
    for flags in [[STRICT, JX_FLAG], [JX_FLAG, STRICT]] {
        let mut args = vec!["build", "main.jx", LINUX];
        args.extend(flags);
        args.extend(["-o", "app"]);
        success(without_tools(&p, &args));
        assert_eq!(success(p.app()), "42\n");
        fs::remove_file(p.0.join("app")).unwrap();
    }
}

#[test]
fn invalid_backends_and_implicit_targets_preserve_outputs() {
    let p = Project::new("backend-invalid");
    p.write("main.jx", "print(42)");
    p.write("existing", "keep");
    let target = "--target requires --backend=jx";
    let conflict = "conflicting --backend options";
    for (flags, mode, message) in [
        (&[JX_FLAG, JX_FLAG][..], "jx-aot", "duplicate --backend"),
        (&[RUST, RUST], "rust-aot", "duplicate --backend"),
        (&[JX_FLAG, RUST], "jx-aot", conflict),
        (&[RUST, JX_FLAG], "rust-aot", conflict),
        (&["--backend=other"], "jx-aot", "unsupported build option"),
        (&["--bad", RUST], "rust-aot", "unsupported build option"),
        (&["-o", RUST], "jx-aot", "unsupported build option '-o'"),
        (&[LINUX], "jx-aot", target),
        (&[STRICT, LINUX], "rust-aot", target),
        (&[LINUX, RUST], "rust-aot", target),
    ] {
        for name in ["app", "existing"] {
            let mut args = vec![JSON, "build", "main.jx", "-o", name];
            args.extend_from_slice(flags);
            let line = report(without_tools(&p, &args), b"");
            assert!(
                line.contains(&format!(r#""mode":"{mode}","phase":"driver""#)),
                "{line}"
            );
            assert!(line.contains(message), "{line}");
            assert!(!p.0.join("app").exists());
            assert_eq!(fs::read(p.0.join("existing")).unwrap(), b"keep");
            assert_eq!(fs::read_dir(&p.0).unwrap().count(), 2);
        }
    }
}

#[test]
fn json_mode_and_repro_follow_the_selected_backend() {
    let p = Project::new("backend-repro");
    for (flags, mode, replay) in [
        (&[][..], "jx-aot", JX_FLAG),
        (&[JX_FLAG, STRICT], "jx-aot", JX_FLAG),
        (&[STRICT, JX_FLAG], "jx-aot", JX_FLAG),
        (&[RUST], "rust-aot", STRICT),
        (&[STRICT], "rust-aot", STRICT),
        (&[RUST, STRICT], "rust-aot", STRICT),
        (&[STRICT, RUST], "rust-aot", STRICT),
    ] {
        let mut args = vec![JSON, "build", "main.jx"];
        args.extend_from_slice(flags);
        args.extend(["--check-safety", "-o", "app"]);
        p.write("main.jx", "print(missing)");
        let line = report(without_tools(&p, &args), b"");
        let original = args.join(r#"",""#);
        assert!(
            line.contains(&format!(
                r#""mode":"{mode}","phase":"compile","repro":[["jx","{original}"]]"#
            )),
            "{line}"
        );
        assert!(line.contains(r#""code":"JX2003""#));
        assert!(!p.0.join("app").exists());

        p.write("main.jx", "print(42)\nprint(1%0)");
        success(p.jx(&args));
        let line = report(p.app(), b"42\n");
        assert!(line.contains(&format!(r#""mode":"{mode}","phase":"runtime","repro":[["jx","--diagnostic=json","build","main.jx","{replay}","--check-safety","-o","./jx-repro"],["./jx-repro"]]"#)), "{line}");
        assert!(line.contains(r#""code":"JX1002""#));
        fs::remove_file(p.0.join("app")).unwrap();
    }
}

#[test]
fn output_names_are_never_parsed_as_backend_flags() {
    let p = Project::new("backend-filename");
    for name in [STRICT, RUST, JX_FLAG, LINUX] {
        let args = [JSON, "build", "main.jx", "-o", name];
        p.write("main.jx", "print(missing)");
        let line = report(without_tools(&p, &args), b"");
        assert!(
            line.contains(r#""mode":"jx-aot","phase":"compile""#),
            "{line}"
        );
        p.write("main.jx", "print(42)");
        success(without_tools(&p, &args));
        let output = Command::new(p.0.join(name)).env_clear().output().unwrap();
        assert_eq!(success(output), "42\n");
    }
    fs::remove_file(p.0.join(JX_FLAG)).unwrap();
    let args = [JSON, "build", "main.jx", "-o", JX_FLAG, RUST];
    let line = report(without_tools(&p, &args), b"");
    assert!(
        line.contains(r#""mode":"rust-aot","phase":"driver""#),
        "{line}"
    );
    assert!(line.contains("cannot launch rustc"), "{line}");
    assert!(!p.0.join(JX_FLAG).exists());
}

#[test]
fn safety_rejection_precedes_compilation() {
    let p = Project::new("backend-safety");
    p.write("main.jx", "print(99)\nconst a={}\na.self=a");
    let check = p.jx(&["check", "main.jx"]);
    let expected = check.stderr.clone();
    failure(check, "safety: property assignment would create a cycle");
    for flags in [&[][..], &[JX_FLAG], &[RUST], &[STRICT]] {
        let mut args = vec!["build", "main.jx", "--check-safety", "-o", "app"];
        args.extend_from_slice(flags);
        let out = without_tools(&p, &args);
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert_eq!(out.stderr, expected, "{args:?}");
        assert!(!p.0.join("app").exists());
    }
}

#[test]
fn llvm_ir_uses_shared_lowering_without_external_tools() {
    let p = Project::new("llvm-export");
    p.write("math.jx", "export fn affine(x:f64):f64 => x * 2.0 + 1.0");
    p.write(
        "main.jx",
        r#"
import { affine as transform } from "./math"
fn add(x:i32,y:i32):i32 => x+y
for i in 0..4 { print("甲", transform(i / 8), add(i, 1)) }
"#,
    );
    let args = [
        "build",
        "main.jx",
        "--backend=llvm",
        "--emit=llvm-ir",
        "-o",
        "a.ll",
    ];
    success(without_tools(&p, &args));
    let ir = fs::read_to_string(p.0.join("a.ll")).unwrap();
    for expected in [
        "fmul double",
        "fadd double",
        "call { i32, i1 } @llvm.sadd.with.overflow",
        "br i1",
        "define i32 @main()",
        r"\E7\94\B2",
    ] {
        assert!(ir.contains(expected), "missing {expected}");
    }
    let mut other = args;
    other[5] = "b.ll";
    success(without_tools(&p, &other));
    assert_eq!(ir, fs::read_to_string(p.0.join("b.ll")).unwrap());
    p.write("main.jx", "print(7)");
    failure(without_tools(&p, &args), "a.ll");
    assert_eq!(ir, fs::read_to_string(p.0.join("a.ll")).unwrap());
}

#[test]
fn llvm_missing_tools_unsupported_types_and_invalid_options_do_not_fall_back() {
    let p = Project::new("llvm-errors");
    p.write("main.jx", "print(42)");
    for (opts, expected) in [
        (&["--backend=llvm", "-O3"][..], "cannot launch python3"),
        (&["--backend=llvm", RUST], "conflicting --backend"),
        (&["--backend=llvm", LINUX], "--target requires"),
        (
            &["--backend=llvm", "--emit=llvm-ir", "-O3"],
            "before optimization",
        ),
        (&["--emit=llvm-ir"], "require --backend=llvm"),
        (&[JX_FLAG, "-O3"], "require --backend=llvm"),
    ] {
        let mut args = vec!["build", "main.jx", "-o", "app"];
        args.extend_from_slice(opts);
        failure(without_tools(&p, &args), expected);
        assert!(!p.0.join("app").exists());
    }
    p.write("main.jx", "print([1,2])");
    let line = report(
        without_tools(
            &p,
            &[JSON, "build", "main.jx", "--backend=llvm", "-o", "app"],
        ),
        b"",
    );
    assert!(
        line.contains(r#""mode":"llvm-aot","phase":"compile""#),
        "{line}"
    );
    assert!(line.contains("LLVM backend: unsupported type"), "{line}");
    assert!(!p.0.join("app").exists());
}
