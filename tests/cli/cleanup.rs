use super::*;

fn checked(p: &Project, source: &str) -> Output {
    p.write("main.jx", source);
    let out = p.both();
    let extra = p.jx(&["run", "main.jx", "--check-safety"]);
    assert_eq!(out.status, extra.status, "{source}");
    assert_eq!(out.stdout, extra.stdout, "{source}");
    assert_eq!(out.stderr, extra.stderr, "{source}");
    out
}

#[test]
fn slot_pool_returns_once_on_normal_and_early_exit() {
    let p = Project::new("cleanup-pool");
    let source = include_str!("../../examples/cleanup.jx");
    let expected = "release 7\n0 [5, 7]\nwork 7\nrelease 7\n14 [5, 7]\n";
    assert_eq!(success(checked(&p, source)), expected);
    assert!(!success(p.jx(&["check", "main.jx", "--explain"])).contains("#print"));
    assert!(!success(p.jx(&["fmt", "main.jx", "--types"])).contains("unavailable"));
    success(p.jx(&["fmt", "main.jx", "--write"]));
    assert!(success(p.jx(&["fmt", "main.jx"])).contains("no changes"));
    assert_eq!(success(p.both()), expected);
}

#[test]
fn registrations_are_lifo_and_capture_values_not_slots() {
    let p = Project::new("cleanup-lifo");
    let out = checked(
        &p,
        r#"
fn mark(n:i32):i32 {print("capture",n);return n;}
fn show(a:i32,b:i32,c:i32=mark(3)):i32 {print("call",a,b,c);return 0;}
defer print("outer")
{
    let x=7
    let a:i32[]=[1]
    defer print("A",x,a)
    defer show(mark(1),mark(2))
    errdefer print("not on success")
    defer print("C")
    x=8
    a.push(2)
    a=[0]
    print("body",x,a)
}
print("after")
"#,
    );
    assert_eq!(
        success(out),
        "capture 1\ncapture 2\nbody 8 [0]\nC\ncapture 3\ncall 1 2 3\nA 7 [1, 2]\nafter\nouter\n"
    );
}

#[test]
fn loop_transfers_and_switch_fallthrough_obey_lexical_blocks() {
    let p = Project::new("cleanup-loop");
    let out = checked(
        &p,
        r#"
defer print("end")
for i in 0..4 {
    defer print("iteration",i)
    switch (i) {
        case 0: defer print("case 0");
        case 1: defer print("case 1"); continue;
        default: defer print("break switch");break;
    }
    {defer print("break loop");break;}
}
for(let n=0;n<2;n++) {defer print("step",n);continue;}
let k=0
do {defer print("do",k);k++;} while (k<2)
while k>0 {defer print("while",k); k--; if k==1 {continue;} break;}
"#,
    );
    assert_eq!(
        success(out),
        "case 0\ncase 1\niteration 0\ncase 1\niteration 1\nbreak switch\nbreak loop\niteration 2\nstep 0\nstep 1\ndo 0\ndo 1\nwhile 2\nwhile 1\nend\n"
    );
}

#[test]
fn return_expression_finishes_before_cleanup_even_in_recursive_calls() {
    let p = Project::new("cleanup-return");
    let out = checked(
        &p,
        r#"
fn append(a:i32[],n:i32):i32 {return a.push(n);}
fn descend(a:i32[],n:i32):i32 {
    defer append(a,n)
    if n==0 {return a.length;}
    return descend(a,n-1)
}
fn leave(a:i32[]):i32 {
    defer print("returning",a)
    for i in 0..2 {
        defer append(a,5)
        if i==0 {return a.pop();}
    }
    return 0
}
const a:i32[]=[]
print(descend(a,3),a)
print(leave(a),a)
"#,
    );
    assert_eq!(
        success(out),
        "0 [0, 1, 2, 3]\nreturning [0, 1, 2, 5]\n3 [0, 1, 2, 5]\n"
    );
}

#[test]
fn failing_argument_never_registers_and_skipped_branches_do_nothing() {
    let p = Project::new("cleanup-capture");
    let out = checked(
        &p,
        r#"
fn mark(i:i32):i32 {print(i);return i;}
defer print("A")
if false {defer print(mark(8));}
errdefer print("B")
{defer print("C");errdefer print(mark(1),1%mark(0),mark(2));}
defer print("never")
"#,
    );
    assert_eq!(out.stdout, b"1\n0\nC\nB\nA\n");
    failure(out, "remainder by zero");
}

#[test]
fn first_failure_wins_and_each_cleanup_has_its_own_exit_reason() {
    let p = Project::new("cleanup-failure");
    p.write(
        "ops.jx",
        r#"
defer print("module exit")
export fn clean(n:i32):i32 {
    defer print("done",n)
    errdefer print("failed",n)
    return 1%n
}
"#,
    );
    for (return_value, diagnostic) in [("1", "ops.jx:6:"), ("2147483647", "main.jx:8:")] {
        let out = checked(
            &p,
            &format!(
                r#"
import {{clean as finish}} from './ops'
fn f(n:i32):i32 {{
    defer print("first")
    errdefer print("rollback")
    defer finish(0)
    defer finish(1)
    return n+1
}}
errdefer print("outer")
print(f({return_value}))
"#
            ),
        );
        assert_eq!(
            out.stdout,
            b"module exit\ndone 1\nfailed 0\ndone 0\nrollback\nfirst\nouter\n"
        );
        assert_eq!(String::from_utf8_lossy(&out.stderr).lines().count(), 1);
        failure(out, diagnostic);
    }
}

#[test]
fn catch_restores_the_calling_scope_and_preserves_the_first_failure() {
    let p = Project::new("catch-first");
    p.write(
        "ops.jx",
        r#"
fn cleanup():i32 {
    try {throw "inside"} catch (e) {print("cleanup",e)}
    throw "secondary"
}
export fn fail(n:i32):i32 {
    if n>0 {return fail(n-1)}
    defer print("last")
    defer cleanup()
    errdefer print("first")
    throw "数量"+"错误"
}
"#,
    );
    p.write(
        "main.jx",
        r#"
import {fail} from "./ops"
fn recover():string {
    let count:i32=2
    defer print("done")
    errdefer print("not on success")
    try {
        count+=3
        print(8,1+fail(20000))
        return "unreachable"
    } catch (e) {
        defer print("handler",count)
        return e
    }
}
const e="outside"
print(recover(),e)
"#,
    );
    let expected = "first\ncleanup inside\nlast\nhandler 5\ndone\n数量错误 outside\n";
    success(p.jx(&["check", "main.jx"]));
    assert_eq!(success(p.backends()), expected);
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        expected
    );
}

#[test]
fn handlers_cover_cleanup_failures_and_retire_on_loop_and_return_exits() {
    let p = Project::new("catch-exits");
    p.write(
        "main.jx",
        r#"
fn bad():i32 {throw "cancelled"}
fn leave(ok:bool):string {
    try {
        if ok {return "ok"}
        errdefer print("rollback")
        defer bad()
        errdefer print("already skipped")
        return "unreachable"
    } catch (e) {return e}
}
try {
    print(leave(true),leave(false))
    for i in 0..4 {
        try {
            defer print("step",i)
            if i==0 {continue}
            if i==2 {break}
            print(1%(i-1))
        } catch (err) {print(err)}
    }
    throw "outer"
} catch (err) {print("caught",err)}
print("after")
"#,
    );
    success(p.jx(&["check", "main.jx"]));
    assert_eq!(
        success(p.backends()),
        "rollback\nok cancelled\nstep 0\nstep 1\nremainder by zero\nstep 2\ncaught outer\nafter\n"
    );
}

#[test]
fn rethrow_reports_its_own_location_once_after_cleanup() {
    let p = Project::new("catch-rethrow");
    p.write(
        "main.jx",
        r#"fn bad():i32 {throw "secondary"}
defer bad()
errdefer print("outer")
try {throw "root"} catch (err) {
    defer print("handler")
    throw err+"!"
}
"#,
    );
    success(p.jx(&["check", "main.jx"]));
    let out = p.backends();
    assert_eq!(out.stdout, b"handler\nouter\n");
    assert_eq!(out.stderr, b"main.jx:6:5: root!\n");
    failure(out, "root!");
}

#[test]
fn catch_binding_is_lexical_and_throw_calls_survive_formatting() {
    let p = Project::new("catch-binding");
    p.write(
        "main.jx",
        r#"
interface Note {call():string}
fn later():Note {
    try {throw ("keep")} catch(e) {return fn Note()=>e}
}
fn throw(s:string):string => s+"!"
const e="outside"
const saved=later()
throw("call")
print(throw("call"),saved(),e)
"#,
    );
    success(p.jx(&["fmt", "main.jx", "--write"]));
    success(p.jx(&["check", "main.jx"]));
    assert_eq!(success(p.backends()), "call! keep outside\n");
    for (source, reason) in [
        ("try {throw 'x'} catch(e) {e='new'}", "cannot assign"),
        ("try {} catch(e) {}\nprint(e)", "unknown"),
        ("try {const x=1;throw 'x'} catch(e) {print(x)}", "unknown"),
    ] {
        failure(p.run(source), reason);
        p.rejects_build(reason);
    }
}

#[test]
fn catch_keeps_raw_text_but_uncaught_diagnostics_escape_controls() {
    let p = Project::new("catch-controls");
    p.write("main.jx","const x = \"🙂甲\\n\\\"x\\\\\\t\u{85}\u{2028}\"\ntry {throw x} catch(e) {print(e);throw e+\"!\"}");
    let out = p.backends();
    assert_eq!(out.stdout, "🙂甲\n\"x\\\t\u{85}\u{2028}\n".as_bytes());
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .ends_with("🙂甲\\n\"x\\\\t\\u{85}\u{2028}!\n")
    );
    let check = |out: Output| {
        let line = String::from_utf8(out.stderr.clone()).unwrap();
        failure(out, "JX0000");
        assert_eq!(line.lines().count(), 1);
        assert!(
            line.contains(r#""message":"🙂甲\\n\"x\\\\t\\u{85}\u2028!""#),
            "{line}"
        );
    };
    check(p.jx(&["--diagnostic=json", "run", "main.jx"]));
    for backend in ["--backend=rust", "--backend=jx"] {
        if backend == "--backend=jx" && !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            continue;
        }
        success(p.jx(&[
            "--diagnostic=json",
            "build",
            "main.jx",
            backend,
            "-o",
            "app",
        ]));
        check(p.app());
        fs::remove_file(p.0.join("app")).unwrap();
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn catch_preserves_json_reader_detail_across_cleanup_and_jit() {
    let p = Project::new("catch-json");
    p.write(
        "main.jx",
        r#"
fn parse(s:string) {print(JSON.parse(s))}
try {defer parse("[");parse("{")} catch(e) {print(e)}
try {throw JSON.parse('"hello"')} catch(e) {print(e)}
try {throw JSON.parse("null")} catch(e) {print(e)}
try {throw 1} catch(e) {print(e)}
try {throw ""} catch(e) {print(e.length)}
"#,
    );
    let expected = "JSON.parse at byte 1: expected a quoted object key\nhello\nthrow expects a string\nthrow expects a string\n0\n";
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        expected
    );
    assert_eq!(success(p.jx(&["run", "main.jx", "--jit"])), expected);
    success(machine::compile(&p));
    assert_eq!(success(p.app()), expected);
}

#[test]
fn malformed_handlers_and_incomplete_return_paths_fail_before_execution() {
    let p = Project::new("catch-parse");
    for (source, reason) in [
        ("try {}", "expected 'catch'"),
        ("try {} catch () {}", "expected identifier"),
        ("try {} catch (e) {const e=1}", "already defined"),
        ("throw\n'late'", "same line"),
        (
            "fn f():i32 {try {return 1} catch(e) {print(e)}}",
            "must return on all paths",
        ),
    ] {
        p.write("main.jx", &format!("print(42)\n{source}"));
        for action in ["run", "check"] {
            let out = p.jx(&[action, "main.jx"]);
            assert!(out.stdout.is_empty(), "{source}");
            failure(out, reason);
        }
        p.rejects_build(reason);
    }
}

#[test]
fn deferred_borrows_cannot_escape_or_invalidate_a_live_outer_loan() {
    let p = Project::new("cleanup-loan");
    let out = checked(
        &p,
        "{const a:i32[]=[1,2];const p=&a[0..2];defer print(raw p[1],p.length);a.pop();print(a);}",
    );
    assert_eq!(success(out), "[1]\n2 2\n");
    for (body, error) in [
        ("defer print(p);", "cannot be rebound"),
        ("defer edit(p);", "cannot defer a borrow helper"),
        ("{defer shrink(a);}raw p[0]++;", "cannot prove call effects"),
        ("defer a.pop();", "defer requires"),
        ("defer shrink(a:a);", "defer requires"),
        ("errdefer a[0]++;", "defer requires"),
    ] {
        p.write("main.jx",&format!("fn edit(p){{raw p[0]++;}} fn shrink(a:i32[]):i32{{return a.pop();}} print(42);{{const a:i32[]=[1];const p=&a[0];{body}}}"));
        for cmd in [&["main.jx"][..], &["check", "main.jx"]] {
            let out = p.jx(cmd);
            assert!(out.stdout.is_empty());
            failure(out, error);
        }
        p.rejects_build(error);
    }
}

#[test]
fn deferred_effects_invalidate_alias_facts_at_exit_not_registration() {
    let p = Project::new("cleanup-effects");
    // Before leave, a still contains b; afterwards the cleanup removed it.
    let src = "fn clear(a){a[0]=[0];return 0;} const b=[0]; const a=[b]; {defer clear(a);} b[0]=a;print(b);";
    p.write("main.jx", src);
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        "[[[0]]]\n"
    );
    p.write("main.jx", &src.replace("clear(a);}", "clear(a);b[0]=a;}"));
    failure(p.jx(&["check", "main.jx"]), "cycle");
}

#[test]
fn captures_are_checked_now_but_calls_are_checked_on_exit_edges() {
    let p = Project::new("cleanup-exit-loans");
    let header = r#"
fn show(n:i32):i32 {print(n);return 0;}
fn shrink(a:i32[]):i32 {print("pop",a.length);return a.pop();}
const a:i32[]=[2,3]
"#;
    let out = checked(
        &p,
        &format!(
            r#"{header}
{{
    const p=&a[1]
    defer show(raw p[0])
    {{errdefer shrink(a);}}
    raw p[0]++
    print(a)
}}
{{const q=&a[1];defer shrink(a);raw q[0]++;}}
print(a)
"#
        ),
    );
    assert_eq!(success(out), "[2, 4]\n3\npop 2\n[2]\n");
    let out = checked(
        &p,
        &format!("{header}{{const p=&a[1];{{errdefer shrink(a);print(1%0);}}raw p[0]++;}}"),
    );
    assert_eq!(out.stdout, b"pop 2\n");
    failure(out, "remainder by zero");
    for jump in ["break", "continue"] {
        p.write(
            "main.jx",
            &format!(
                "{header}{{const p=&a[1];for i in 0..1 {{defer shrink(a);{jump};}} raw p[0]++;}}"
            ),
        );
        failure(p.jx(&["main.jx"]), "cannot prove call effects");
        p.rejects_build("cannot prove call effects");
    }
}

#[test]
fn unrelated_jumps_do_not_erase_cycle_proofs() {
    let p = Project::new("cleanup-jump-facts");
    let header = "fn clear(a){a[0]=[0];return 0;} const b=[0];const a=[b];";
    for jump in ["break", "continue"] {
        for body in [
            format!("for i in 0..1 {{{jump};}}b[0]=a;defer clear(a);"),
            format!("for i in 0..1 {{{jump};defer clear(a);}}b[0]=a;"),
            format!("defer clear(a);for i in 0..1 {{{jump};}}b[0]=a;"),
        ] {
            p.write("main.jx", &format!("{header}{body}"));
            failure(p.jx(&["check", "main.jx"]), "cycle");
        }
        p.write(
            "main.jx",
            &format!("{header}for i in 0..1 {{defer clear(a);{jump};}} b[0]=a;print(b);"),
        );
        assert_eq!(
            success(p.jx(&["run", "main.jx", "--check-safety"])),
            "[[[0]]]\n"
        );
    }
}

#[test]
fn recursive_returns_with_pending_cleanups_unwind_at_the_call_limit() {
    let p = Project::new("cleanup-frames");
    let out = checked(
        &p,
        r#"
fn note(n:i32):i32 {print(n);return 0;}
fn f(n:i32):i32 {
    errdefer note(n)
    if n==0 {return 0;}
    return f(n-1)
}
print(f(1025))
"#,
    );
    let expected: String = (2..=1025).map(|n| format!("{n}\n")).collect();
    assert_eq!(out.stdout, expected.as_bytes());
    failure(out, "call depth exceeded");
}

#[test]
fn only_pending_registrations_block_tail_frame_reuse() {
    let p = Project::new("cleanup-tail-paths");
    let out = checked(
        &p,
        r#"
fn f(n:i32):i32 {
    if n==0 {defer print(7); return 0;}
    if n==2 {defer print(2); return f(n-1);}
    return f(n-1)
}
fn leaf():i32 {return 7;}
fn sum(n:i32):i32 {
    if n==0 {return leaf();}
    return 1+sum(n-1)
}
defer print(9)
print(f(20000),sum(1023))
"#,
    );
    assert_eq!(success(out), "7\n2\n0 1030\n9\n");
}

#[test]
fn output_failures_become_jx_errors_during_cleanup() {
    let p = Project::new("cleanup-output");
    for action in ["defer print(1)", "print(2)"] {
        p.write("main.jx", &format!("errdefer print(0);{action}"));
        success(p.build());
        let run = |cmd: &mut Command| {
            cmd.current_dir(&p.0)
                .stdout(fs::File::options().write(true).open("/dev/full").unwrap())
                .output()
                .unwrap()
        };
        let vm = run(Command::new(JX).arg("main.jx"));
        let native = run(&mut Command::new(p.0.join("app")));
        fs::remove_file(p.0.join("app")).unwrap();
        assert_eq!(vm.status, native.status);
        assert_eq!(vm.stderr, native.stderr);
        failure(vm, "os error 28");
    }
}

#[test]
fn cleanup_depth_is_bounded_without_losing_outer_registrations() {
    let p = Project::new("cleanup-depth");
    let out = checked(
        &p,
        "fn again():i32{defer again();return 0;} errdefer print(1);defer again();",
    );
    assert_eq!(out.stdout, b"1\n");
    failure(out, "cleanup depth exceeded");
}

#[test]
fn repl_cleanup_runs_before_rollback_without_leaking_to_next_input() {
    let p = Project::new("cleanup-repl");
    p.write(
        "ops.jx",
        "export fn put(free:i32[],n:i32):i32{return free.push(n);}",
    );
    let mut child = Command::new(JX)
        .arg("repl")
        .current_dir(&p.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            br#"const free:i32[]=[2,3]
import {put} from './ops';const slot=free.pop();defer put(free,slot);errdefer print("failed",slot);missing()
print(free)
const slot=4;defer print(slot)
fn defer(n:i32):i32=>n+1
let errdefer=5
print(defer(errdefer))
.exit
"#,
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        out.stdout,
        b"failed 3\n[2, 3]\n4\n6\n",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("unknown function 'missing'"));
    assert_eq!(err.lines().count(), 1, "{err}");
}
