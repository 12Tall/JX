//! Recoverable file errors and the lifetime of the paired success value.
use super::*;

const IMPORT: &str = "import {readText} from 'std.fs'\n";
const SHOW: &str = r#"fn show(path:string, limit:i32):i32 {
    const data, err = readText(path, limit)
    if err == null { print(data) } else { print(err) }
    return 0
}
"#;
const UNCHECKED: &str = "unchecked result 'data'";

fn builds(p: &Project) -> [Output; 2] {
    let elf = Command::new(JX)
        .current_dir(&p.0)
        .env_clear()
        .env("PATH", "/nonexistent")
        .args(["build", "main.jx", "-o", "elf"])
        .output()
        .unwrap();
    let rust = p.jx(&["build", "main.jx", "--backend=rust", "-o", "rust"]);
    [elf, rust]
}

// Each reader resolves relative paths from the same temporary directory.
// Create input bytes after compilation and take the source away from both AOTs.
fn compare(p: &Project, body: &str, files: &[(&str, &[u8])], stdout: &str, fault: Option<&str>) {
    p.write("main.jx", &format!("{IMPORT}{body}"));
    compare_file(p, files, stdout, fault);
}

fn compare_file(p: &Project, files: &[(&str, &[u8])], stdout: &str, fault: Option<&str>) {
    success(p.jx(&["check", "main.jx"]));
    for built in builds(p) {
        assert!(success(built).is_empty());
    }
    for (name, data) in files {
        fs::write(p.0.join(name), data).unwrap();
    }
    let vm = p.jx(&["run", "main.jx"]);
    assert_eq!(vm.stdout, stdout.as_bytes(), "{vm:?}");
    if let Some(message) = fault {
        assert_eq!(vm.status.code(), Some(1));
        assert_eq!(vm.stderr, format!("main.jx:{message}\n").as_bytes());
    } else {
        assert!(vm.status.success() && vm.stderr.is_empty(), "{vm:?}");
    }
    fs::remove_file(p.0.join("main.jx")).unwrap();
    for name in ["elf", "rust"] {
        let out = Command::new(p.0.join(name))
            .current_dir(&p.0)
            .env_clear()
            .output()
            .unwrap();
        assert_eq!(out.status, vm.status, "{name}: {out:?}");
        assert_eq!(out.stdout, vm.stdout, "{name}: {out:?}");
        assert_eq!(out.stderr, vm.stderr, "{name}: {out:?}");
    }
}

fn rejects(p: &Project, expected: &str) {
    for out in [p.jx(&["check", "main.jx"])].into_iter().chain(builds(p)) {
        assert!(out.stdout.is_empty(), "{out:?}");
        failure(out, expected);
    }
    for exe in ["elf", "rust"] {
        assert!(!p.0.join(exe).exists(), "unexpected {exe}");
    }
}

#[test]
fn runtime_reads_preserve_empty_lines_unicode_and_embedded_nul() {
    let p = Project::new("read-text-bytes");
    let split = format!("{}🙂", "a".repeat(4095));
    let body = r#"show("empty",0)
show("两行.txt",14)
show("两行.txt",13)
show("两行.txt",0)
show("nul",3)
show("nul",16777216)
show("split",4096)
const data, err = readText("split",4099)
if err == null { print(data.length) } else { print(err) }"#;
    compare(
        &p,
        &format!("{SHOW}{body}"),
        &[
            ("empty", b""),
            ("两行.txt", "你好\n世界\n".as_bytes()),
            ("nul", b"a\0b"),
            ("split", split.as_bytes()),
        ],
        "\n你好\n世界\n\nTooLarge\nTooLarge\na\0b\na\0b\nTooLarge\n4096\n",
        None,
    );
}

#[test]
fn size_precedes_utf8_validation_including_at_a_partial_code_point() {
    let p = Project::new("read-text-invalid");
    let invalid: &[(&str, &[u8])] = &[
        ("bad", b"\xffa"),
        ("partial", b"\xe4\xb8"),
        ("continuation", b"\x80"),
        ("overlong2", b"\xc0\x80"),
        ("overlong2b", b"\xc1\xbf"),
        ("overlong3", b"\xe0\x9f\xbf"),
        ("overlong4", b"\xf0\x8f\xbf\xbf"),
        ("surrogate", b"\xed\xa0\x80"),
        ("above", b"\xf4\x90\x80\x80"),
    ];
    let mut body = format!("{SHOW}show('bad',1)\n");
    let mut expected = String::from("TooLarge\n");
    for (name, bytes) in invalid {
        body.push_str(&format!("show('{name}',{})\n", bytes.len()));
        expected.push_str("InvalidUtf8\n");
    }
    let valid = "\u{80}\u{800}\u{d7ff}\u{10000}\u{10ffff}";
    p.write("valid", valid);
    body.push_str(&format!("show('valid',{})", valid.len()));
    expected.push_str(valid);
    expected.push('\n');
    compare(&p, &body, invalid, &expected, None);
}

#[test]
fn invalid_limits_precede_path_checks_and_paths_are_limited_in_bytes() {
    let p = Project::new("read-text-paths");
    let path = format!("{}中", "./".repeat(2046));
    assert_eq!(path.len(), 4095);
    let body = format!(
        "{SHOW}show('',-1)\nshow('absent',16777217)\nshow('',1)\nshow('ok\0bad',1)\n\
         show('{path}',1)\nshow('{path}a',1)"
    );
    compare(
        &p,
        &body,
        &[("ok", b"x"), ("中", b"y")],
        "InvalidLimit\nInvalidLimit\nInvalidPath\nInvalidPath\ny\nInvalidPath\n",
        None,
    );
}

#[test]
fn missing_paths_non_files_and_access_failures_are_recoverable() {
    let p = Project::new("read-text-open");
    symlink("loop", p.0.join("loop")).unwrap();
    let mut body =
        format!("{SHOW}show('absent',1)\nshow('file/child',1)\nshow('.',1)\nshow('loop',1)");
    let mut expected = "NotFound\nNotFound\nIoError\nIoError\n".to_owned();
    p.write("private", "x");
    let private = p.0.join("private");
    fs::set_permissions(&private, fs::Permissions::from_mode(0o000)).unwrap();
    // Privileged test processes can still read a mode-000 file.
    if let Err(error) = fs::File::open(&private) {
        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
        body.push_str("\nshow('private',1)");
        expected.push_str("PermissionDenied\n");
    }
    compare(&p, &body, &[("file", b"x")], &expected, None);
}

#[test]
fn only_a_guard_on_the_paired_error_allows_access_to_data() {
    let p = Project::new("read-text-guard");
    for use_site in [
        "print(data)",
        "if err != null { print(err) }\nprint(data)",
        "if err != null { print(data) }",
        "{ const other, err = readText('ok',1)\nif err == null { print(data) } }",
        "if err == null { const data, other = readText('missing',1)\nprint(data) }",
        "fn get():string => data\nif err == null { print(get()) }",
        "class Base(a:string)\nclass Child() : Base(data)",
        "print(null != err ? data : 'ok')",
        "defer print(data)",
    ] {
        p.write(
            "main.jx",
            &format!("{IMPORT}const data, err = readText('ok',1)\n{use_site}"),
        );
        rejects(&p, UNCHECKED);
    }
}

#[test]
fn unchecked_vm_access_warns_and_cannot_read_a_failed_result() {
    let p = Project::new("read-text-warning");
    let source =
        format!("{IMPORT}const data, err = readText('file',1)\nprint(data)\nprint('continued')");
    p.write("file", "x");
    let out = p.run(&source);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"x\ncontinued\n");
    assert_eq!(
        out.stderr,
        b"main.jx:3:7: warning: unchecked result 'data' from readText\n"
    );
    fs::remove_file(p.0.join("file")).unwrap();
    let out = p.run(&source);
    assert!(out.stdout.is_empty(), "{out:?}");
    failure(
        out,
        "main.jx:3:7: unchecked result 'data' after readText failed",
    );
}

#[test]
fn warnings_are_once_per_read_site_and_never_corrupt_runtime_json() {
    let p = Project::new("read-text-loop");
    p.write("file", "ok");
    let source = format!(
        "{IMPORT}const data,err=readText('file',2)\n\
         for i in 0..3 {{print(data)}}\nprint(data)\nprint(1%0)"
    );
    let expected = b"ok\nok\nok\nok\n";
    let vm = p.run(&source);
    assert_eq!(vm.status.code(), Some(1));
    assert_eq!(vm.stdout, expected);
    assert_eq!(
        String::from_utf8(vm.stderr).unwrap(),
        "main.jx:3:22: warning: unchecked result 'data' from readText\n\
         main.jx:4:7: warning: unchecked result 'data' from readText\n\
         main.jx:5:8: remainder by zero\n"
    );
    let line = diagnostics::report(p.jx(&["--diagnostic=json", "run", "main.jx"]), expected);
    assert!(line.contains(r#""mode":"vm","phase":"runtime""#), "{line}");
    assert!(
        line.contains(r#""source":"main.jx","line":5,"column":8,"code":"JX1002""#),
        "{line}"
    );
}

#[test]
fn paired_bindings_require_the_imported_reader_and_positional_arguments() {
    let p = Project::new("read-text-pairs");
    let bind = "readText requires const value, err";
    let reader = "a fallible binding requires a call to std.fs.readText";
    for (source, error) in [
        ("readText('file',1)", bind),
        ("const [data,err]=readText('file',1)", bind),
        ("const data,err=['ok','']", reader),
        ("fn fake()=>['ok','']\nconst data,err=fake()", reader),
        (
            "const data,err=readText('file')",
            "readText expects two arguments",
        ),
        (
            "const data,err=readText(path:'file',limit:1)",
            "readText does not accept named arguments",
        ),
    ] {
        let vm = p.run(&format!("{IMPORT}{source}"));
        assert!(vm.stdout.is_empty(), "{source}");
        failure(vm, error);
        rejects(&p, error);
    }
}

#[test]
fn inherited_constructor_defaults_guard_the_pair_in_the_defining_module() {
    for (path, expected) in [("present", "from file\n"), ("missing", "fallback\n")] {
        let p = Project::new("read-text-inherited-default");
        p.write(
            "base.jx",
            &format!(
                "{IMPORT}const data,err=readText('{path}',12)\n\
                 export class Parent(x:string=err==null?data:'fallback')"
            ),
        );
        p.write(
            "main.jx",
            "import {Parent} from './base'\nclass Child : Parent\n\
             const data='shadow'\nconst err='shadow'\nprint(Child().x)",
        );
        compare_file(&p, &[("present", b"from file")], expected, None);
    }
}

#[test]
fn formatting_preserves_aliased_reads_and_guarded_ternary_returns() {
    let p = Project::new("read-text-format");
    p.write(
        "main.jx",
        "import {readText as load} from 'std.fs'\nfn lookup(path:string):string{\n\
         const text,status=load(path,4);\nreturn null==status?text:status;\n}\n\
         print(lookup('file'),lookup('absent'))\n",
    );
    success(p.jx(&["fmt", "main.jx", "--write"]));
    let text = fs::read_to_string(p.0.join("main.jx")).unwrap();
    assert!(
        text.contains("const text, status = load(path, 4)"),
        "{text}"
    );
    assert!(text.contains("null == status ? text : status"), "{text}");
    assert!(success(p.jx(&["fmt", "main.jx"])).contains("no changes"));
    compare_file(&p, &[("file", b"ok")], "ok NotFound\n", None);
}

fn repl(p: &Project, input: &[u8]) -> Output {
    let mut repl = Command::new(JX)
        .current_dir(&p.0)
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    repl.stdin.take().unwrap().write_all(input).unwrap();
    let out = repl.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    out
}

#[test]
fn repl_preserves_pairs_but_does_not_reuse_a_previous_guard() {
    let p = Project::new("read-text-repl");
    p.write("file", "ok");
    let out = repl(
        &p,
        b"import {readText as load} from 'std.fs'\n\
          const text,err=load('file',2)\n\
          if null == err {print(text)}\n\
          const missing,problem=load('absent',1)\n\
          if problem != null {print(problem)}\n\
          print(text)\n\
          print(missing)\n\
          print(null==err ? text : 'error')\n.exit\n",
    );
    assert_eq!(out.stdout, b"ok\nNotFound\nok\nok\n");
    assert_eq!(
        out.stderr,
        b"<repl>:1:7: warning: unchecked result 'text' from readText\n\
          <repl>:1:7: unchecked result 'missing' after readText failed\n"
    );
}

#[test]
fn repl_unreached_bindings_and_discarded_pairs_leave_no_names_or_warnings() {
    let p = Project::new("read-text-repl-unreached");
    let out = repl(
        &p,
        b"import {readText} from 'std.fs'\n\
          print(1%0); const data,err=readText('missing',1)\n\
          const data='ordinary'\n\
          print(data)\n\
          const _,_=readText('missing',1)\n\
          const _,_=readText('missing',1)\n\
          print(42)\n.exit\n",
    );
    assert_eq!(out.stdout, b"ordinary\n42\n", "{out:?}");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "<repl>:1:8: remainder by zero\n"
    );
}

#[test]
fn repl_forward_call_cannot_return_the_raw_pair_from_a_later_import() {
    let p = Project::new("read-text-repl-call");
    let out = repl(
        &p,
        b"fn late()=>load('x',1)\n\
          import {readText as load} from 'std.fs'\n\
          print(late())\n\
          const text,status=load('x',1)\n\
          if status!=null {print(status)}\n.exit\n",
    );
    assert_eq!(out.stdout, b"NotFound\n", "{out:?}");
    assert_eq!(
        out.stderr,
        b"<repl>:1:12: readText requires const value, err = readText(path, limit)\n"
    );
}

#[test]
fn repl_forward_reference_checks_the_later_binding_before_returning_data() {
    let p = Project::new("read-text-repl-data");
    // The old function reads a binding from the current import transaction.
    // Failing that transaction must also roll back its result metadata.
    let pending = repl(
        &p,
        b"fn late()=>data\n\
          import {readText} from 'std.fs'; const data,err=readText('x',1); print(late())\n\
          const data='ordinary'\n\
          print(late())\n.exit\n",
    );
    assert_eq!(pending.stdout, b"ordinary\n", "{pending:?}");
    assert_eq!(
        pending.stderr,
        b"<repl>:1:12: unchecked result 'data' after readText failed\n"
    );
    let script = b"fn late()=>data\n\
                   import {readText} from 'std.fs'\n\
                   const data,err=readText('x',1)\n\
                   print(late())\n\
                   print(err==null)\n.exit\n";
    let failed = repl(&p, script);
    assert_eq!(failed.stdout, b"false\n", "{failed:?}");
    assert_eq!(
        failed.stderr,
        b"<repl>:1:12: unchecked result 'data' after readText failed\n"
    );
    p.write("x", "x");
    let ok = repl(&p, script);
    assert_eq!(ok.stdout, b"x\ntrue\n", "{ok:?}");
    assert_eq!(
        ok.stderr,
        b"<repl>:1:12: warning: unchecked result 'data' from readText\n"
    );
}

#[test]
fn handled_error_returns_normally_and_the_success_path_keeps_data() {
    let p = Project::new("read-text-return");
    compare(
        &p,
        r#"fn read(path:string):i32 {
    defer print("done")
    errdefer print("rollback")
    const data, err = readText(path,4)
    if err != null { print(err); return 0 }
    print(data)
    return 1
}
print(read("absent"))
print(read("file"))
const ignored, status = readText("missing",1)
print(status)"#,
        &[("file", b"text")],
        "NotFound\ndone\n0\ntext\ndone\n1\nNotFound\n",
        None,
    );
}

#[test]
fn runtime_and_cleanup_failures_run_errdefer_and_keep_the_first_error() {
    for (file, diagnostic, first) in [
        ("missing", "2:24: remainder by zero", "NotFound"),
        ("file", "9:9: i32 overflow", "ok"),
    ] {
        let p = Project::new("read-text-cleanup");
        let body = format!(
            "fn fail(n:i32):i32 => 1%n\n\
             fn read(n:i32):i32 {{\n\
             defer print('done')\n\
             errdefer print('rollback')\n\
             defer fail(0)\n\
             const data, err = readText('{file}',2)\n\
             if err != null {{ print(err); return 0 }} else {{ print(data) }}\n\
             return n+1\n}}\nprint(read(2147483647))"
        );
        compare(
            &p,
            &body,
            &[("file", b"ok")],
            &format!("{first}\nrollback\ndone\n"),
            Some(diagnostic),
        );
    }
}
