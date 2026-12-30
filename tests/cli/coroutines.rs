use super::*;

fn tasks(case: &str, source: &str, names: &[&str]) -> Output {
    let p = Project::new(case);
    p.write("main.jx", source);
    let mut args = vec!["run", "main.jx", "--coroutines"];
    args.extend(names);
    p.jx(&args)
}

#[test]
fn nested_vm_frames_resume_and_waiters_observe_cleanup() {
    let example = include_str!("../../examples/coroutines.jx");
    assert_eq!(
        success(tasks("co-example", example, &["producer", "consumer"])),
        "producing\nwaiting\nproduced\n42\n"
    );
}

#[test]
fn catch_restores_the_suspended_caller_and_loop_cursor() {
    let p = Project::new("co-catch");
    p.write(
        "main.jx",
        r#"
fn action(i:i32):i32 {defer print("release",i);yieldNow();throw "bad"}
fn a() {
    for i in 0..2 {
        try {print(i,action(i))} catch (e) {print(e,i);yieldNow()}
    }
    return 0
}
fn b() {print("start");awaitTask(0);print("done");return 0}
"#,
    );
    for mode in ["--coroutines", "--isolated=1"] {
        assert_eq!(
            success(p.jx(&["run", "main.jx", mode, "a", "b"])),
            "start\nrelease 0\nbad 0\nrelease 1\nbad 1\ndone\n"
        );
    }
}

#[test]
fn fifo_preserves_loops_and_wakes_each_waiter_once() {
    let source = r#"
fn a() {for n in 0..3 { print(n); yieldNow() }; return 0}
fn b() {for n in 0..3 { print(n+10); yieldNow() }; return 0}
fn c() {awaitTask(1); print(100); awaitTask(0); print(101); return 0}
"#;
    assert_eq!(
        success(tasks("co-fifo", source, &["a", "b", "c", "c"])),
        "0\n10\n1\n11\n2\n12\n100\n100\n101\n101\n"
    );
}

#[test]
fn group_cancellation_unwinds_sleeping_tasks_without_resuming_them() {
    let source = r#"
fn a() {defer print("a"); errdefer print("error"); awaitTask(1); print(99); return 0}
fn b() {defer print("b"); cancelTasks(); print(98); return 0}
"#;
    let out = tasks("co-cancel", source, &["a", "b"]);
    assert_eq!(out.stdout, b"b\nerror\na\n");
    failure(out, "coroutine group cancelled");
}

#[test]
fn errors_win_over_cleanup_failures_and_completed_tasks_stay_complete() {
    let source = r#"
fn bad() {return 2147483647 + 1}
fn a() {errdefer print("never"); defer print("finished"); return 0}
fn b() {defer bad(); yieldNow(); return 0}
fn c() {defer print("failed"); awaitTask(9); return 0}
"#;
    let out = tasks("co-fail", source, &["a", "b", "c"]);
    assert_eq!(out.stdout, b"finished\nfailed\n");
    failure(out, "invalid coroutine index");
}

#[test]
fn required_cycles_report_the_closing_edge_and_stop_the_queue() {
    let s =
        "fn a(){awaitTask(1);return 1}\nfn b(){awaitTask(0);return 2}\nfn c(){print(99);return 0}";
    let out = tasks("co-cycle", s, &["a", "b", "c"]);
    assert!(out.stdout.is_empty());
    failure(out, "coroutine dependency deadlock: [1, 0, 1]");
    failure(
        tasks("co-self", s, &["b"]),
        "coroutine dependency deadlock: [0, 0]",
    );
}

#[test]
fn unsafe_inputs_or_unknown_entries_fail_before_initializers() {
    for (tag, src, message) in [
        ("co-unknown", "print(99)", "zero-argument"),
        (
            "co-param",
            "print(99)\nfn a(x:i32){return x}",
            "zero-argument",
        ),
        (
            "co-lease",
            "print(99)\nfn a(){let x=1;const p=&x;yieldNow();return 0}",
            "coroutines do not support borrows",
        ),
    ] {
        let out = tasks(tag, src, &["a"]);
        assert!(out.stdout.is_empty());
        failure(out, message);
    }
}

fn isolated(case: &str, source: &str, workers: &str, names: &[&str]) -> Output {
    let p = Project::new(case);
    p.write("main.jx", source);
    let mut args = vec!["run", "main.jx", workers];
    args.extend(names);
    p.jx(&args)
}

#[test]
fn isolated_workers_publish_completion_only_after_cleanup() {
    for n in [1, 2, 4] {
        let out = isolated(
            &format!("isolated-{n}"),
            include_str!("../../examples/isolated.jx"),
            &format!("--isolated={n}"),
            &["--task-stats", "count", "count", "report"],
        );
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, b"45\n45\ndone\n");
        assert!(
            String::from_utf8(out.stderr)
                .unwrap()
                .starts_with(&format!("isolated: workers={n} completed=3 steals="))
        );
    }
}

#[test]
fn isolated_wait_cycles_cancel_and_unwind_once_on_each_owner() {
    let src = r#"
fn fail(){return 2147483647+1}
fn first(){defer print(1); errdefer fail(); awaitTask(1); print(99); return 0}
fn second(){defer print(2); awaitTask(0); print(99); return 0}
"#;
    let out = isolated("isolated-cycle", src, "--isolated=2", &["first", "second"]);
    assert!(
        out.stdout == b"1\n2\n" || out.stdout == b"2\n1\n",
        "{out:?}"
    );
    failure(out, "coroutine dependency deadlock");
    let out = isolated(
        "isolated-stop",
        "fn stop(){defer print(7); cancelTasks();return 0}\nfn never(){print(99);return 0}",
        "--isolated=1",
        &["stop", "never"],
    );
    assert_eq!(out.stdout, b"7\n");
    failure(out, "coroutine group cancelled");
}

#[test]
fn isolated_rejects_shared_state_and_invalid_graphs_before_dispatch() {
    for (i, (code, message)) in [
        ("import {min} from 'std.math'", "without imports or borrows"),
        ("let x=0", "functions-only"),
        ("print(99)", "functions-only"),
        (
            "fn bad(){parallel all {print(1)};return 0}",
            "parallel groups",
        ),
        (
            "fn bad(){defer missing();return 0}",
            "unsupported isolated call",
        ),
        ("fn bad(){awaitTask();return 0}", "invalid arguments"),
        (
            "fn bad(){let x=1;const y=&x;return 0}",
            "without imports or borrows",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let src = format!("fn run(){{print(42);return 0}}\n{code}");
        let out = isolated(
            &format!("isolated-preflight-{i}"),
            &src,
            "--isolated=2",
            &["run"],
        );
        assert!(out.stdout.is_empty());
        failure(out, message);
    }
    for workers in ["--isolated=0", "--isolated=33", "--isolated=x"] {
        failure(isolated("isolated-bounds", "", workers, &["x"]), "1 to 32");
    }
}

#[test]
fn user_functions_shadow_scheduler_names() {
    let source = "fn yieldNow(){print(4);return 0}\nfn a(){yieldNow();print(5);return 0}\nfn b(){print(6);return 0}";
    assert_eq!(
        success(tasks("co-shadow", source, &["a", "b"])),
        "4\n5\n6\n"
    );
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[path = "coroutine_io.rs"]
mod io;

#[test]
fn timers_preserve_frames_and_yield_to_the_ready_queue() {
    let source = r#"
fn work(n:i32):i32 {
    let sum = n
    for i in 0..3 { if sleepMs(0) { sum += i } }
    sleepMs(1)
    return sum
}
fn first() { defer print("done"); print(work(39)); return 0 }
fn other() { print(1); awaitTask(0); print(2); return 0 }
"#;
    assert_eq!(
        success(tasks("co-timers", source, &["first", "other"])),
        "1\n42\ndone\n2\n"
    );
}

#[test]
fn event_calls_check_arguments_and_respect_user_functions() {
    for (expr, message) in [
        ("sleepMs(-1)", "nonnegative i32"),
        ("awaitStdinByte(true)", "nonnegative i32"),
        ("awaitStdinByte()", "invalid arguments"),
        ("awaitStdoutByte(256, 0)", "i32 byte"),
        ("awaitStdoutByte(-1, 500)", "i32 byte"),
        ("awaitStdoutByte(1, -1)", "nonnegative i32"),
    ] {
        let src = format!("fn work(){{defer print(7);{expr};return 0}}");
        let out = tasks("co-event-args", &src, &["work"]);
        assert_eq!(out.stdout, b"7\n");
        failure(out, message);
    }
    let source = "fn sleepMs(){return 3} fn awaitStdinByte(){return 4} fn awaitStdoutByte(){return 5} fn a(){print(sleepMs(),awaitStdinByte(),awaitStdoutByte());return 0}";
    assert_eq!(success(tasks("co-event-shadow", source, &["a"])), "3 4 5\n");
    let out = isolated(
        "co-io-owner",
        "fn work(){sleepMs(1);return 0}",
        "--isolated=1",
        &["work"],
    );
    failure(out, "unsupported isolated call");
}

#[test]
fn imports_initialize_once_and_resume_in_the_defining_module() {
    let p = Project::new("co-modules");
    p.write(
        "state.jx",
        r#"
print("init")
let n = 0
export fn bump() { n++; return n }
export fn count() => n
"#,
    );
    p.write(
        "worker.jx",
        r#"
import {bump} from "./state"
import {min as smaller} from "std.math"
export fn work() {
    const n = bump()
    defer print("done", n)
    yieldNow()
    return smaller(bump(), 10)
}
"#,
    );
    p.write(
        "main.jx",
        r#"
import {work as run} from "./worker"
import {count} from "./state.jx"
fn first() { print(run()); return 0 }
fn second() { print(count()); awaitTask(0); print(count()); return 0 }
"#,
    );
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--coroutines", "first", "second"])),
        "init\n1\ndone 1\n2\n2\n"
    );
}

#[test]
fn transitive_borrows_fail_before_any_initializer() {
    let p = Project::new("co-import-loan");
    p.write(
        "main.jx",
        "import {work} from './worker'\nfn start() => work()",
    );
    p.write(
        "worker.jx",
        "import {bad} from './leaf'\nexport fn work() => bad()",
    );
    for src in [
        "let n=1; const x=&n; export fn bad() => 0",
        "export fn bad(){let n=1; const x=&n; yieldNow(); return 0}",
    ] {
        p.write("leaf.jx", &format!("print(99)\n{src}"));
        let out = p.jx(&["run", "main.jx", "--coroutines", "start"]);
        assert!(out.stdout.is_empty());
        failure(out, "leaf.jx: coroutines do not support borrows");
    }
}

#[test]
fn imported_failures_identify_the_resumed_task_and_unwind_callers() {
    let p = Project::new("co-error-source");
    p.write(
        "main.jx",
        "import {fail} from './worker'\nfn start(){defer print(1);fail();return 0}\nfn other()=>0",
    );
    for (expr, error) in [
        ("awaitTask(9)", "invalid coroutine index"),
        ("throw 'failed'", "failed"),
    ] {
        p.write(
            "worker.jx",
            &format!("export fn fail() {{defer print(2);yieldNow();\n{expr};return 0}}"),
        );
        let out = p.jx(&["run", "main.jx", "--coroutines", "start", "other"]);
        assert_eq!(out.stdout, b"2\n1\n");
        failure(out, &format!("worker.jx:2:1: {error}"));
    }
}

#[test]
fn imported_entries_use_visible_aliases_and_check_arity_before_initialization() {
    let p = Project::new("co-entry-alias");
    p.write(
        "jobs.jx",
        "print(1)\nexport fn job(){yieldNow();print(3);return 0}\nexport fn takes(n) => n",
    );
    p.write(
        "main.jx",
        "import {job as start, takes} from './jobs'\nprint(2)",
    );
    for name in ["job", "takes"] {
        let out = p.jx(&["run", "main.jx", "--coroutines", name]);
        assert!(out.stdout.is_empty());
        failure(out, "zero-argument coroutine function");
    }
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--coroutines", "start"])),
        "1\n2\n3\n"
    );
}
