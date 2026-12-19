//! Synchronous file tools on the VM and standalone Linux backends.
use super::*;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

const JSON: &str = "--diagnostic=json";

// No input fixtures exist at check/build time. Each backend gets its own
// working directory, distinct from the source and executable directory.
pub(super) fn compare(case: &str, source: &str, json: bool, test: impl Fn(&Path, Command)) {
    let p = Project::new(case);
    p.write("main.jx", source);
    success(p.jx(&["check", "main.jx"]));
    for (name, flag) in [("elf", "--backend=jx"), ("rust", "--backend=rust")] {
        let mut args = vec!["build", "main.jx", flag, "-o", name];
        if json {
            args.insert(0, JSON);
        }
        success(p.jx(&args));
    }
    let source = p.0.join("main.jx");
    for backend in ["vm", "elf", "rust"] {
        let cwd = p.0.join(format!("{backend}-work"));
        fs::create_dir(&cwd).unwrap();
        let mut cmd = if backend == "vm" {
            let mut vm = Command::new(JX);
            if json {
                vm.arg(JSON);
            }
            vm.arg("run").arg(&source).args(["--check-safety", "--"]);
            vm
        } else {
            if backend == "elf" {
                fs::remove_file(&source).unwrap();
            }
            Command::new(p.0.join(backend))
        };
        cmd.current_dir(&cwd)
            .env_clear()
            .env("PATH", "/nonexistent");
        test(&cwd, cmd);
    }
}

pub(super) fn expect(out: Output, status: i32, stdout: &str, stderr: &str) {
    assert_eq!(out.status.code(), Some(status), "{out:?}");
    assert_eq!(out.stdout, stdout.as_bytes(), "{out:?}");
    assert_eq!(out.stderr, stderr.as_bytes(), "{out:?}");
}

#[test]
fn arguments_preserve_user_bytes_and_normal_exit() {
    let source = r#"
import {argCount, arg as get, setExitCode} from "std.process"
defer print("done")
errdefer print("unexpected")
setExitCode(17)
print(argCount())
for i in -1..(argCount()+1) {
    const value, e = get(i)
    if e == null { print(i, value.length, value) } else { print(i, e) }
}
setExitCode(255)
"#;
    compare("file-args", source, false, |_, mut cmd| {
        expect(
            cmd.output().unwrap(),
            255,
            "0\n-1 ArgOutOfRange\n0 ArgOutOfRange\ndone\n",
            "",
        );
        let out = cmd
            .args(["甲 乙", "", "--jit", "--"])
            .arg(OsStr::from_bytes(b"\xff"))
            .arg("🙂")
            .output()
            .unwrap();
        expect(
            out,
            255,
            concat!(
                "6\n-1 ArgOutOfRange\n0 3 甲 乙\n1 0 \n2 5 --jit\n3 2 --\n",
                "4 InvalidUtf8\n5 1 🙂\n6 ArgOutOfRange\ndone\n"
            ),
            "",
        );
    });
    let p = Project::new("file-args-short");
    p.write("main.jx", source);
    expect(
        p.jx(&["main.jx", "--", "--check-safety"]),
        255,
        "1\n-1 ArgOutOfRange\n0 14 --check-safety\n1 ArgOutOfRange\ndone\n",
        "",
    );
}

#[test]
fn lexical_join_checks_both_inputs_and_utf8_length() {
    let source = r#"
import {joinPath as join} from "std.path"
import {fromCode} from "std.ascii"
fn show(base:string, part:string):i32 {
    const path, err = join(base, part)
    if err != null { print(err); return 0 }
    if path.length > 100 { print(path.length) } else { print(path) }
    return 0
}
show("/", "甲.jx")
show("src//", "./a//b/")
show("a/link", "../b")
show("a", "b c\\d")
show("src", "/abs")
show("", "part")
show("src", "")
show("dir"+fromCode(0), "file")
show("dir", fromCode(0)+"file")
let pad = "a"
for i in 0..12 { pad += pad }
show(pad.slice(0,4091), "甲")
show(pad.slice(0,4092), "甲")
"#;
    compare("file-join", source, false, |_, mut cmd| {
        expect(
            cmd.output().unwrap(),
            0,
            concat!(
                "/甲.jx\nsrc/./a//b/\na/link/../b\na/b c\\d\n",
                "InvalidPath\nInvalidPath\nInvalidPath\nInvalidPath\nInvalidPath\n4093\nInvalidPath\n"
            ),
            "",
        );
    });
}

#[test]
fn exclusive_creation_counts_bytes_and_preserves_targets() {
    let source = r#"
import {writeTextNew as create} from "std.fs"
import {fromCode} from "std.ascii"
fn publish(path:string, data:string):i32 {
    const bytes, err = create(path, data)
    if err == null { return bytes + 1 }
    print(err)
    return -1
}
print(publish("alias/结果", "甲🙂"+fromCode(0)+"\n"))
print(publish("empty", ""))
publish("dir/结果", "overwrite")
publish("occupied", "overwrite")
publish("dangling", "overwrite")
publish("absent/file", "x")
publish("empty/file", "x")
publish("file/", "x")
publish("dir/.", "x")
publish("dir/..", "x")
publish("/", "x")
publish("bad"+fromCode(0), "x")
"#;
    compare("file-publish", source, false, |cwd, mut cmd| {
        fs::create_dir(cwd.join("dir")).unwrap();
        symlink("dir", cwd.join("alias")).unwrap();
        symlink("empty", cwd.join("occupied")).unwrap();
        symlink("missing", cwd.join("dangling")).unwrap();
        expect(
            cmd.output().unwrap(),
            0,
            concat!(
                "10\n1\nAlreadyExists\nAlreadyExists\nAlreadyExists\n",
                "NotFound\nNotFound\nInvalidPath\nInvalidPath\nInvalidPath\nInvalidPath\nInvalidPath\n"
            ),
            "",
        );
        let path = cwd.join("dir/结果");
        assert_eq!(fs::read(&path).unwrap(), "甲🙂\0\n".as_bytes());
        assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o177, 0);
        assert!(fs::read(cwd.join("empty")).unwrap().is_empty());
        assert!(cwd.join("occupied").is_symlink() && cwd.join("dangling").is_symlink());
        assert_eq!(fs::read_dir(cwd).unwrap().count(), 5);
        assert_eq!(fs::read_dir(cwd.join("dir")).unwrap().count(), 1);
    });
}

#[test]
fn streams_consume_one_lookahead_and_keep_output_order() {
    let source = r#"
import {readStdin, writeStdout, writeStderr} from "std.io"
fn show(limit:i32):i32 {
    const text, e = readStdin(limit)
    if e != null { print(e); return 0 }
    print(text.length, text)
    return 0
}
show(-1)
show(16777217)
show(3)
show(3)
show(0)
const a, ea = writeStdout("🙂")
const b, eb = writeStderr("甲\n")
if ea == null { print(a+1) }
if eb == null { print(b) }
const _, c = writeStdout("尾")
const _, d = writeStderr("末")
"#;
    compare("file-streams", source, false, |_, mut cmd| {
        for (input, body) in [
            ("甲X乙".as_bytes(), "TooLarge\n1 乙\n0 \n"),
            (b"\xffabc\x80", "TooLarge\nInvalidUtf8\n0 \n"),
            (b"a\0b", "3 a\0b\n0 \n0 \n"),
        ] {
            let (reader, mut writer) = std::io::pipe().unwrap();
            writer.write_all(input).unwrap();
            drop(writer);
            let out = cmd.stdin(reader).output().unwrap();
            expect(
                out,
                0,
                &format!("InvalidLimit\nInvalidLimit\n{body}🙂5\n4\n尾"),
                "甲\n末",
            );
        }
    });
}

#[test]
fn pipe_failure_is_recoverable() {
    let source = r#"
import {writeStdout,writeStderr} from "std.io"
const _, err = writeStdout("x")
if err != null {
    const _, other = writeStderr(err)
}
"#;
    compare("file-epipe", source, false, |_, mut cmd| {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        expect(cmd.stdout(writer).output().unwrap(), 0, "", "BrokenPipe");
    });
}

#[test]
fn diagnostics_separate_user_stderr_and_override_exit() {
    let source = r#"
import {setExitCode} from "std.process"
import {writeStderr} from "std.io"
setExitCode(42)
const _, e = writeStderr("user")
setExitCode(256)
"#;
    compare("file-json", source, true, |_, mut cmd| {
        let mut out = cmd.output().unwrap();
        out.stderr = out
            .stderr
            .strip_prefix(b"user\n")
            .unwrap_or_else(|| panic!("{out:?}"))
            .to_vec();
        let report = diagnostics::report(out, b"");
        assert!(report.contains("exit code must be in 0..255"), "{report}");
    });
}

#[test]
fn write_counts_require_their_own_success_guard() {
    let p = Project::new("file-count-proof");
    let source = r#"
import {writeTextNew} from "std.fs"
const n, err = writeTextNew("created","甲")
const _, other = writeTextNew("second","")
if other == null { print(n) }
"#;
    p.write("main.jx", source);
    for args in [
        &["check", "main.jx"][..],
        &["run", "main.jx", "--check-safety"],
        &["build", "main.jx", "-o", "elf"],
        &["build", "main.jx", "--backend=rust", "-o", "rust"],
    ] {
        failure(p.jx(args), "unchecked result 'n'");
        assert_eq!(fs::read_dir(&p.0).unwrap().count(), 1);
    }
    let out = p.jx(&["run", "main.jx"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"3\n");
    assert!(String::from_utf8_lossy(&out.stderr).contains("warning: unchecked result 'n'"));
    fs::remove_file(p.0.join("second")).unwrap();
    failure(p.jx(&["run", "main.jx"]), "unchecked result 'n'");
}

#[test]
fn line_count_example_preserves_previous_report() {
    let source = include_str!("../../examples/file_lines.jx");
    compare("file-lines", source, false, |cwd, mut cmd| {
        expect(cmd.output().unwrap(), 2, "", "usage INPUT OUTPUT\n");
        cmd.args(["input.jx", "report"]);
        let input = cwd.join("input.jx");
        let report = cwd.join("report");
        for (bytes, error) in [
            (None, "NotFound"),
            (Some(&b"\xff"[..]), "InvalidUtf8"),
            (Some(&[b'x'; 27]), "TooLarge"),
        ] {
            if let Some(bytes) = bytes {
                fs::write(&input, bytes).unwrap();
            }
            expect(cmd.output().unwrap(), 1, "", &format!("read {error}\n"));
            assert!(!report.exists());
        }
        fs::write(&input, "print(\"甲\")\nprint(\"乙\")\n").unwrap();
        fs::set_permissions(&input, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::File::open(&input).is_err() {
            expect(cmd.output().unwrap(), 1, "", "read PermissionDenied\n");
            assert!(!report.exists());
        }
        fs::set_permissions(&input, fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(cwd, fs::Permissions::from_mode(0o555)).unwrap();
        if fs::File::create(cwd.join("probe")).is_err() {
            expect(cmd.output().unwrap(), 1, "", "write PermissionDenied\n");
            assert!(!report.exists());
        }
        fs::set_permissions(cwd, fs::Permissions::from_mode(0o755)).unwrap();
        for (data, lines) in [
            ("print(\"甲\")\nprint(\"乙\")\n", 2),
            ("", 0),
            ("x\r\ny", 2),
        ] {
            fs::write(&input, data).unwrap();
            let expected = format!("lines={lines}\n");
            expect(cmd.output().unwrap(), 0, &expected, "");
            fs::write(&input, "").unwrap();
            expect(cmd.output().unwrap(), 1, "", "write AlreadyExists\n");
            assert_eq!(fs::read_to_string(&report).unwrap(), expected);
            fs::remove_file(&report).unwrap();
        }

        // The report has already been published when the stdout pipe fails.
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        expect(
            cmd.stdout(writer).output().unwrap(),
            1,
            "",
            "stdout BrokenPipe\n",
        );
        assert_eq!(fs::read_to_string(&report).unwrap(), "lines=0\n");
    });
}

#[test]
fn write_limits_use_encoded_bytes_before_any_io() {
    let source = r#"
import {writeTextNew} from "std.fs"
import {writeStdout, writeStderr} from "std.io"
let text = "🙂"
for i in 0..22 { text += text }
const written, ok = writeTextNew("exact", text)
if ok == null { print(written) }
const extra = text + "!"
const _, a = writeTextNew("overflow", extra)
const _, b = writeTextNew("", extra)
const _, c = writeStdout(extra)
const _, d = writeStderr(extra)
print(a,b,c,d)
"#;
    compare("file-size", source, false, |cwd, mut cmd| {
        expect(
            cmd.output().unwrap(),
            0,
            "16777216\nTooLarge InvalidPath TooLarge TooLarge\n",
            "",
        );
        assert_eq!(
            fs::metadata(cwd.join("exact")).unwrap().len(),
            16 * 1024 * 1024
        );
        assert_eq!(fs::read_dir(cwd).unwrap().count(), 1);
    });
}

#[test]
fn operation_aliases_still_require_their_call_forms() {
    let p = Project::new("file-call-form");
    let imports = r#"
import {writeStdout as emit} from "std.io"
import {setExitCode as status, arg as pick} from "std.process"
import {joinPath as join} from "std.path"
"#;
    for (source, error) in [
        (
            "const code = status(2)",
            "setExitCode can only be used as a statement",
        ),
        (
            "print(status(42))",
            "setExitCode can only be used as a statement",
        ),
        ("emit('unsafe')", "writeStdout requires const value, err"),
        (
            "const [n,e] = emit('unsafe')",
            "writeStdout requires const value, err",
        ),
        (
            "const n,e = pick(index: 0)",
            "arg does not accept named arguments",
        ),
        ("const n,e = join('dir')", "joinPath expects two arguments"),
    ] {
        p.write("main.jx", &format!("{imports}{source}"));
        for args in [
            &["run", "main.jx"][..],
            &["check", "main.jx"],
            &["build", "main.jx", "-o", "elf"],
            &["build", "main.jx", "--backend=rust", "-o", "rust"],
        ] {
            let out = p.jx(args);
            assert!(out.stdout.is_empty(), "{out:?}");
            failure(out, error);
        }
        assert_eq!(fs::read_dir(&p.0).unwrap().count(), 1);
    }
}

#[test]
fn repl_keeps_aliases_and_separates_write_proofs() {
    let p = Project::new("file-alias-repl");
    let (reader, mut writer) = std::io::pipe().unwrap();
    let script = r#"import {writeTextNew as create} from "std.fs"
const n,err = create("x","甲")
if err == null { print(n+1) }
import {writeTextNew as again} from "std.fs"
const m,fault = again("x","Y")
if fault != null { print(fault) }
print(m)
print(n)
.exit
"#;
    writer.write_all(script.as_bytes()).unwrap();
    drop(writer);
    let out = Command::new(JX)
        .current_dir(&p.0)
        .arg("repl")
        .stdin(reader)
        .output()
        .unwrap();
    expect(
        out,
        0,
        "4\nAlreadyExists\n3\n",
        concat!(
            "<repl>:1:7: unchecked result 'm' after writeTextNew failed\n",
            "<repl>:1:7: warning: unchecked result 'n' from writeTextNew\n"
        ),
    );
    assert_eq!(fs::read(p.0.join("x")).unwrap(), "甲".as_bytes());
}
