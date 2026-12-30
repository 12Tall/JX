//! Public coroutine calls exercised with real pipes and stream sockets.
use super::*;
use std::io::pipe;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::time::Duration;

fn command(p: &Project, src: &str, names: &[&str]) -> Command {
    p.write("main.jx", src);
    let mut cmd = Command::new(JX);
    cmd.current_dir(&p.0)
        .args(["run", "main.jx", "--coroutines"])
        .args(names)
        .stderr(Stdio::piped())
        .stdout(Stdio::piped());
    cmd
}

#[test]
fn a_timer_and_computation_progress_before_the_parent_sends_input() {
    let p = Project::new("co-live-pipe");
    let source = r#"
fn load(n:i32):i32 {defer print("loaded"); return n + awaitStdinByte(10000)}
fn reader(){print(awaitStdinByte(0));print(load(40));return 0}
fn compute(){sleepMs(2);print(6*7);awaitTask(0);print("joined");return 0}
"#;
    let (mut observer, output) = UnixStream::pair().unwrap();
    observer
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut child = command(&p, source, &["reader", "compute"])
        .stdin(Stdio::piped())
        .stdout(OwnedFd::from(output))
        .spawn()
        .unwrap();
    // No incoming data exists until *after* the other coroutine runs.
    let mut first = [0; 6];
    observer.read_exact(&mut first).unwrap();
    assert_eq!(&first, b"-2\n42\n");
    child.stdin.take().unwrap().write_all(&[2]).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let mut rest = String::new();
    observer.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "loaded\n42\njoined\n");
}

#[test]
fn byte_streams_keep_binary_values_fifo_and_eof() {
    let p = Project::new("co-byte-io");
    let (read, mut write) = pipe().unwrap();
    write.write_all(b"A").unwrap();
    drop(write);
    let out = command(
        &p,
        include_str!("../../examples/async_bytes.jx"),
        &["reader", "compute"],
    )
    .stdin(read)
    .output()
    .unwrap();
    assert_eq!(success(out), "42\nA\n65\nreader done\njoined\n");
    let (socket, mut writer) = UnixStream::pair().unwrap();
    writer.write_all(&[0, 255]).unwrap();
    drop(writer);
    let out = command(
        &p,
        "fn read(){print(awaitStdinByte(0));return 0}",
        &["read"; 3],
    )
    .stdin(OwnedFd::from(socket))
    .output()
    .unwrap();
    assert_eq!(success(out), "0\n255\n-1\n");
}

#[test]
fn timed_out_reads_and_cancelled_tasks_unwind_once() {
    let p = Project::new("co-cancel-io");
    let (read, _held_open) = pipe().unwrap();
    let source = r#"
fn waiting(){errdefer print("stopped");defer print("read");awaitStdinByte(60000);print(99);return 0}
fn timer(){defer print("timer");sleepMs(60000);print(98);return 0}
fn stop(){defer print("cancel");print(awaitStdinByte(5));cancelTasks();return 0}
"#;
    let out = command(&p, source, &["waiting", "timer", "stop"])
        .stdin(read)
        .output()
        .unwrap();
    assert_eq!(out.stdout, b"-2\ncancel\ntimer\nread\nstopped\n");
    failure(out, "coroutine group cancelled");
}

#[test]
fn blocked_output_yields_and_times_out_without_writing() {
    let p = Project::new("co-full-output");
    let (mut reader, mut writer) = UnixStream::pair().unwrap();
    writer.set_nonblocking(true).unwrap();
    let mut bytes = 0;
    for block in [&[0; 8192][..], &[0][..]] {
        loop {
            match writer.write(block) {
                Ok(n) if n > 0 => bytes += n,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                other => panic!("unexpected write: {other:?}"),
            }
        }
    }
    writer.set_nonblocking(false).unwrap();
    writer
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let source = r#"
let ran=false
fn send(){
    if awaitStdoutByte(65,0) {cancelTasks()}
    if awaitStdoutByte(66,5) {cancelTasks()}
    if !ran {cancelTasks()}
    return 0
}
fn compute(){ran=true;return 0}
"#;
    let out = command(&p, source, &["send", "compute"])
        .stdout(OwnedFd::from(writer))
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let mut sent = Vec::new();
    reader.read_to_end(&mut sent).unwrap();
    assert_eq!(sent, vec![0; bytes]);
}

#[test]
fn unsupported_streams_report_the_call_site_and_run_cleanup() {
    let p = Project::new("co-file-input");
    p.write("disk", "A");
    let out = command(
        &p,
        "fn read(){defer print(9);\nawaitStdinByte(1000);return 0}",
        &["read"],
    )
    .stdin(fs::File::open(p.0.join("disk")).unwrap())
    .output()
    .unwrap();
    assert_eq!(out.stdout, b"9\n");
    failure(out, "main.jx:2:1: awaitStdinByte: expected a pipe");
}

#[test]
fn simultaneous_readers_preserve_order_and_finish_before_cleanup_waiters() {
    let p = Project::new("co-data-order");
    let src = r#"
fn read(id:i32) { defer print("done",id);print(id,awaitStdinByte(10000));return 0 }
fn left(){return read(1)}
fn right(){return read(2)}
fn notify(){print("ready");awaitTask(1);print("joined");return 0}
"#;
    let (mut observer, output) = UnixStream::pair().unwrap();
    observer
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut child = command(&p, src, &["left", "right", "notify"])
        .stdin(Stdio::piped())
        .stdout(OwnedFd::from(output))
        .spawn()
        .unwrap();
    let mut ready = [0; 6];
    observer.read_exact(&mut ready).unwrap();
    assert_eq!(&ready, b"ready\n");
    child.stdin.take().unwrap().write_all(&[255, 0]).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let mut result = String::new();
    observer.read_to_string(&mut result).unwrap();
    assert_eq!(result, "1 255\ndone 1\n2 0\ndone 2\njoined\n");
}

#[test]
fn cancellation_drops_an_already_queued_byte_without_resuming() {
    let p = Project::new("co-queued-cancel");
    let (read, mut write) = pipe().unwrap();
    let mut remaining = read.try_clone().unwrap();
    write.write_all(b"xy").unwrap();
    drop(write);
    let out = command(
        &p,
        r#"
fn reader(){defer print(1);errdefer print(2);print(awaitStdinByte(0));return 0}
fn stop(){defer print(3);cancelTasks();return 0}
"#,
        &["reader", "stop"],
    )
    .stdin(read)
    .output()
    .unwrap();
    assert_eq!(out.stdout, b"3\n2\n1\n");
    failure(out, "coroutine group cancelled");
    // The first byte was consumed before cancellation, the second was not.
    let mut rest = Vec::new();
    remaining.read_to_end(&mut rest).unwrap();
    assert_eq!(rest, b"y");
}

#[test]
fn imported_input_waits_yield_while_a_child_runs() {
    let p = Project::new("co-process-input");
    p.write(
        "reader.jx",
        r#"
import {pollStdinByte as poll} from "std.io"
export fn read() { print(poll(10000),awaitStdinByte(10000),poll(0)); return 0 }
"#,
    );
    let src = r#"
import {read} from "./reader"
import {spawnProcess,tryWait,closeProcess} from "std.os"
fn reader() => read()
fn worker() {
    const child,e = spawnProcess("/bin/sleep",["30"])
    if e != null { throw e }
    defer closeProcess(child)
    sleepMs(1)
    const _,status = tryWait(child)
    print(status)
    awaitTask(0)
    return 0
}
"#;
    let (mut observer, output) = UnixStream::pair().unwrap();
    observer
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut child = command(&p, src, &["reader", "worker"])
        .stdin(Stdio::piped())
        .stdout(OwnedFd::from(output))
        .spawn()
        .unwrap();
    // Only send input once the other task has started and polled its child.
    let mut first = [0; 11];
    observer.read_exact(&mut first).unwrap();
    assert_eq!(&first, b"WouldBlock\n");
    child
        .stdin
        .take()
        .unwrap()
        .write_all("中".as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let mut rest = String::new();
    observer.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "228 184 173\n");
}

#[test]
fn pending_stream_failure_reports_the_imported_call_site() {
    let p = Project::new("co-import-stream");
    let src = "import {read} from './input'\nfn reader() => read()";
    for name in ["pollStdinByte", "awaitStdinByte"] {
        let import = if name == "pollStdinByte" {
            "import {pollStdinByte} from 'std.io'"
        } else {
            ""
        };
        p.write(
            "input.jx",
            &format!("{import}\nexport fn read() {{defer print(42);\n{name}(0);return 0}}"),
        );
        let out = command(&p, src, &["reader"])
            .stdin(fs::File::open(p.0.join("input.jx")).unwrap())
            .output()
            .unwrap();
        assert_eq!(out.stdout, b"42\n");
        failure(out, &format!("input.jx:3:1: {name}: expected a pipe"));
    }
}

#[test]
fn coroutine_poll_checks_limits_timeouts_and_cleanup_without_blocking() {
    let p = Project::new("co-input-limits");
    let (reader, _writer) = pipe().unwrap();
    let src = r#"
import {pollStdinByte as poll} from "std.io"
fn work(){
    try { poll(-1) } catch(e) { print(e) }
    try { poll(60001) } catch(e) { print(e) }
    try { poll(true) } catch(e) { print(e) }
    print(poll(0),poll(5))
    defer poll(10)
    return 0
}
"#;
    let out = command(&p, src, &["work"]).stdin(reader).output().unwrap();
    let limit = "pollStdinByte: timeout must be 0..60000 ms";
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("{limit}\n{limit}\npollStdinByte expects an i32\n-2 -2\n")
    );
    failure(out, "pollStdinByte cannot wait during coroutine cleanup");
}
