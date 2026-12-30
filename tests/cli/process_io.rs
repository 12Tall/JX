//! Ordinary VM process and stream calls. Keep a time bound around programs
//! that could deadlock if a pipe or a wait accidentally became blocking.
use super::*;
use std::io::pipe;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

const OS: &str = r#"import {spawnProcess, tryWait, readOutput, readErrorOutput, kill, closeProcess} from "std.os"
"#;
const IO: &str = "import {pollStdinByte} from 'std.io'\n";

fn command(p: &Project, src: &str) -> Command {
    p.write("main.jx", &format!("{OS}{IO}{src}"));
    let mut cmd = Command::new("timeout");
    cmd.current_dir(&p.0).args(["15", JX, "run", "main.jx"]);
    cmd
}

#[test]
fn concurrent_children_leave_the_loop_free_and_keep_independent_pipes() {
    let p = Project::new("process-concurrent");
    let src = r#"
const fast,b = spawnProcess("/bin/sh",["-c","sleep 0.05; read x || printf '%s' \"$JX_TEST:$1\"; exit 7","sh","*"])
if b != null { throw b }
const slow,a = spawnProcess("/bin/sleep",["30"])
if a != null { throw a }
let ticks = 0
while true {
    const _,busy = tryWait(slow)
    if busy != "WouldBlock" { throw "blocked" }
    const _,pending = readOutput(slow,4)
    if pending != "WouldBlock" { throw "read blocked" }
    ticks++
    const code,err = tryWait(fast)
    if err == null { print(code,ticks > 0); break }
    if err != "WouldBlock" { throw err }
}
const again,err = tryWait(fast)
if err == null { print(again,kill(fast,true)) }
const data,o = readOutput(fast,65536)
if o == null { print(data) }
const end,e = readOutput(fast,4)
if e == null { print(end == "") }
print(kill(slow,false))
for i in 0..2 {
    while true {
        const _,s = tryWait(slow)
        if s != "WouldBlock" { print(s); break }
    }
}
const alias = slow
print(closeProcess(alias),closeProcess(slow))
try { kill(alias,true) } catch (error) { print(error) }
"#;
    let output = command(&p, src).env("JX_TEST", "parent").output().unwrap();
    assert_eq!(
        success(output),
        "7 true\n7 false\nparent:*\ntrue\ntrue\nSignaled\nSignaled\ntrue false\nprocess closed\n"
    );
    success(p.jx(&["check", "main.jx"]));
}

#[test]
fn large_simultaneous_output_matches_byte_for_byte() {
    let p = Project::new("process-large");
    let src = r#"
import {writeStdout,writeStderr} from "std.io"
const child,e = spawnProcess("/usr/bin/python3",["-c","import os\nfor i in range(256):\n os.write(1,b'abcd'*1024)\n os.write(2,b'WXYZ'*1024)"])
if e != null { throw e }
let a = true
let b = true
while a ? true : b {
    const out,x = readOutput(child,8191)
    if x == null {
        a = out != ""
        const _,err = writeStdout(out)
        if err != null { throw err }
    } else if x != "WouldBlock" { throw x }
    const log,y = readErrorOutput(child,8191)
    if y == null {
        b = log != ""
        const _,err = writeStderr(log)
        if err != null { throw err }
    } else if y != "WouldBlock" { throw y }
}
while true {
    const result,status=tryWait(child)
    if status == null { if result != 0 { throw "failed" }; break }
    if status != "WouldBlock" { throw status }
}
"#;
    let out = command(&p, src).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr[..out.stderr.len().min(512)])
    );
    assert!(out.stdout == b"abcd".repeat(262144));
    assert!(out.stderr == b"WXYZ".repeat(262144));
}

#[test]
fn split_utf8_invalid_bytes_truncated_tail_and_limits() {
    let p = Project::new("process-utf8");
    let src = r#"
const child,e=spawnProcess("/bin/sh",["-c","printf 'abc中🙂x\\377z\\344\\270'"])
if e != null { throw e }
const _,a=readOutput(child,3)
const _,b=readErrorOutput(child,65537)
print(a,b)
while true {
    const out,err=readOutput(child,4)
    if err == null {
        if out == "" { break }
        print(out)
    } else if err != "WouldBlock" { print(err) }
}
"#;
    assert_eq!(
        success(command(&p, src).output().unwrap()),
        "InvalidLimit InvalidLimit\nabc\n中\n🙂\nx\nInvalidUtf8\nz\nInvalidUtf8\n"
    );
}

#[test]
fn spawn_limits_errors_and_checked_bindings() {
    let p = Project::new("process-errors");
    p.write("noexec", "text");
    let src = r#"
import {fromCode} from "std.ascii"
fn attempt(path,args) {
    const _,err=spawnProcess(path,args)
    print(err)
    return 0
}
attempt("echo",[])
attempt("./missing",[])
attempt("./noexec",[])
attempt("/bin/true",[fromCode(0)])
const args: string[] = []
for i in 0..129 { args.push("x") }
attempt("/bin/true",args)
let text="a"
for i in 0..16 { text+=text }
attempt("/bin/true",[text])
let children = null
for i in 0..64 {
    const p,e=spawnProcess("/bin/true",[])
    if e != null { throw e }
    children = [p,children]
}
attempt("/bin/true",[])
print(closeProcess(children[0]))
const child,issue=spawnProcess("/bin/true",[])
if issue == null {print(closeProcess(child))}
"#;
    assert_eq!(
        success(command(&p, src).output().unwrap()),
        "InvalidPath\nNotFound\nPermissionDenied\nInvalidArgument\nTooLarge\nTooLarge\nTooLarge\ntrue\ntrue\n"
    );
    failure(
        p.run(&format!("{OS}spawnProcess('/bin/true',[])")),
        "requires const value, err",
    );
    p.write(
        "main.jx",
        &format!("{OS}const child,e=spawnProcess('/bin/true',[])\nprint(child)"),
    );
    failure(p.jx(&["check", "main.jx"]), "unchecked result");
}

#[test]
fn input_poll_preserves_bytes_and_timeout_semantics() {
    let p = Project::new("process-poll");
    let (reader, _writer) = pipe().unwrap();
    let mut cmd = command(&p, "print(pollStdinByte(0),pollStdinByte(40))");
    let start = Instant::now();
    assert_eq!(success(cmd.stdin(reader).output().unwrap()), "-2 -2\n");
    assert!(start.elapsed() >= Duration::from_millis(40));
    let (socket, mut send) = UnixStream::pair().unwrap();
    send.write_all(&[0, 255]).unwrap();
    drop(send);
    let src = "print(pollStdinByte(0),pollStdinByte(1),pollStdinByte(60000))";
    assert_eq!(
        success(
            command(&p, src)
                .stdin(OwnedFd::from(socket))
                .output()
                .unwrap()
        ),
        "0 255 -1\n"
    );
    let (reader, mut writer) = pipe().unwrap();
    writer.write_all(b"AB").unwrap();
    drop(writer);
    assert_eq!(
        success(command(&p, src).stdin(reader).output().unwrap()),
        "65 66 -1\n"
    );
    assert_eq!(
        success(command(&p, src).stdin(Stdio::null()).output().unwrap()),
        "-1 -1 -1\n"
    );
    let file = fs::File::open(p.0.join("main.jx")).unwrap();
    failure(
        command(&p, src).stdin(file).output().unwrap(),
        "pollStdinByte: expected a pipe",
    );
    for timeout in [-1, 60001] {
        failure(
            p.run(&format!("{IO}pollStdinByte({timeout})")),
            "timeout must be 0..60000",
        );
    }
}

#[test]
fn all_backends_reject_even_unused_aliases_at_import() {
    let p = Project::new("process-build");
    for name in [
        "spawnProcess",
        "tryWait",
        "readOutput",
        "readErrorOutput",
        "kill",
        "closeProcess",
        "pollStdinByte",
    ] {
        let module = if name == "pollStdinByte" { "io" } else { "os" };
        p.write(
            "main.jx",
            &format!("import {{{name} as unused}} from 'std.{module}'\nprint(42)"),
        );
        success(p.jx(&["check", "main.jx"]));
        for options in [
            &[][..],
            &["--backend=rust"],
            &["--backend=c"],
            &["--backend=llvm"],
            &["--backend=jx", "--target=x86_64-windows"],
            &["--backend=jx", "--target=aarch64-linux"],
            &["--backend=jx", "--target=aarch64-none-virt"],
        ] {
            let mut args = vec!["build", "main.jx", "-o", "app"];
            args.extend_from_slice(options);
            failure(p.jx(&args), &format!("main.jx:1:9: {name} requires the VM"));
            assert!(!p.0.join("app").exists());
        }
    }
}

#[test]
fn signals_reach_descendants_and_release_both_writers() {
    let p = Project::new("process-group");
    let src = r#"
const child,e=spawnProcess("/bin/sh",["-c","sleep 30 & echo ready; wait"])
if e != null { throw e }
while true {
    const text,a=readOutput(child,32)
    if a == null { if text != "" { break } }
}
print(kill(child,true))
while true {
    const _,s=tryWait(child)
    if s != "WouldBlock" { print(s); break }
}
// A surviving sleep would still own a writer on stderr.
while true {
    const data,b=readErrorOutput(child,32)
    if b == null { if data == "" { break } }
}
print(closeProcess(child))
"#;
    assert_eq!(
        success(command(&p, src).output().unwrap()),
        "true\nSignaled\ntrue\n"
    );
}

#[test]
fn repeated_close_and_last_reference_release_leave_no_fds_or_children() {
    let p = Project::new("process-reap");
    let src = r#"
import {readDir,readText} from "std.fs"
import {processId} from "std.os"
fn snapshot() {
    const fds,a=readDir("/proc/self/fd",4096)
    if a != null { throw a }
    const path="/proc/self/task/"+String(processId())+"/children"
    const children,b=readText(path,4096)
    if b != null { throw b }
    print(children == "")
    return fds
}
const before=snapshot()
for i in 0..200 {
    const p,e=spawnProcess("/bin/true",[])
    if e != null { throw e }
    if i % 2 == 0 { closeProcess(p) }
}
print(snapshot()==before)
"#;
    assert_eq!(
        success(command(&p, src).output().unwrap()),
        "true\ntrue\ntrue\n"
    );
}

#[test]
fn exit_reaps_unclosed_children_even_on_error() {
    let p = Project::new("process-exit");
    let source = r#"
const child,e=spawnProcess("/bin/sh",["-c","echo $$; exec sleep 30"])
if e != null { throw e }
while true {
    const text,err=readOutput(child,32)
    if err == null { print(text); break }
}
"#;
    for end in ["", "throw 'expected failure'"] {
        let output = command(&p, &format!("{source}{end}")).output().unwrap();
        let pid = String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse::<u32>()
            .unwrap();
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
        if end.is_empty() {
            success(output);
        } else {
            failure(output, "expected failure");
        }
    }
}
