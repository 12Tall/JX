use super::*;

const IMPORT: &str = "import {buffer,borrowRead,borrowWrite,read,write,release,close,state} from 'std.resource'\nimport {slot,submit,pending,receive,cancel,status,shutdown,startScan,requestStop,joined,join,resultBuffer} from 'std.task'\n";
const BAD: &str = "fn bad(q){ const b=buffer(2); write(borrowWrite(b),0,2147483647);write(borrowWrite(b),1,1);submit(q,b);return startScan(q) }\n";

fn checked(name: &str, body: &str) -> Output {
    let p = Project::new(name);
    p.write("main.jx", &format!("{IMPORT}{body}"));
    let out = p.backends();
    let extra = p.jx(&["run", "main.jx", "--check-safety"]);
    assert_eq!(out.status, extra.status, "{body}");
    assert_eq!(out.stdout, extra.stdout, "{body}");
    assert_eq!(out.stderr, extra.stderr, "{body}");
    out
}

#[test]
fn example_returns_only_joined_children() {
    let p = Project::new("worker-example");
    p.write("main.jx", include_str!("../../examples/workers.jx"));
    let expected = "started false false\ntrue completed 2 5 4\ntrue completed 7 10 9\n";
    assert_eq!(success(p.backends()), expected);
    success(p.jx(&["check", "main.jx", "--explain"]));
    assert!(!success(p.jx(&["fmt", "main.jx", "--types"])).contains("unavailable"));
    success(p.jx(&["fmt", "main.jx", "--write"]));
    assert_eq!(success(p.backends()), expected);
}

#[test]
fn start_claims_delivery_once_and_reuse_is_independent() {
    let out = checked(
        "worker-identity",
        r#"
const q=slot(); const b=buffer(1);write(borrowWrite(b),0,37);
const t=submit(q,b);
parallel all {
 const a=startScan(q);const aliases=[a,a];
 print(state(b),status(t),pending(q),cancel(t),aliases,aliases[1]==a);
 const next=submit(q,buffer(0)); const other=startScan(q);
 print(status(next),a==other,shutdown(q),joined(a));
 print(join(aliases[0]),joined(a),requestStop(a),join(a),read(borrowRead(resultBuffer(a)),0));
 print(close(resultBuffer(other)),join(other));
 resultBuffer(aliases[1]);
}
"#,
    );
    assert_eq!(out.stdout,b"transferred started false false [<work>, <work>] true\nstarted false true false\ncompleted true false completed 37\ntrue completed\n");
    failure(out, "worker result already taken");
}

#[test]
fn group_required_before_claim_and_slot_errors_are_positioned() {
    for (name, code, error) in [
        (
            "worker-no-group",
            "fn report(q,t){print(status(t),pending(q));return 0}const t=submit(q,buffer(1));errdefer report(q,t);startScan(q)",
            "startScan requires a parallel all block",
        ),
        (
            "worker-empty",
            "parallel all {startScan(q)}",
            "task slot is empty",
        ),
        (
            "worker-shutdown",
            "shutdown(q);parallel all {startScan(q)}",
            "task slot is disconnected",
        ),
    ] {
        let out = checked(name, &format!("const q=slot();{code}"));
        if name == "worker-no-group" {
            assert_eq!(out.stdout, b"queued true\n");
        }
        failure(out, error);
    }
}

#[test]
fn stop_and_completion_have_one_winner() {
    let out = checked(
        "worker-stop",
        r#"
const q=slot();
parallel all {
 for i in 0..24 {
    const b=buffer(1048576);write(borrowWrite(b),0,i);submit(q,b);
    const w=startScan(q); const stopped=requestStop(w);
    if requestStop(w) {print("duplicate")}
    if joined(w) {print("early")}
    const end=join(w);
    if stopped {if end!="cancelled" {print("lost")}}
    else {if end!="completed" {print("wrong")}
          if read(borrowRead(resultBuffer(w)),1048575)!=i {print("wrong cells")}}
    if joined(w)==false {print("unjoined")}
    if join(w)!=end {print("unstable")}
    if requestStop(w) {print("late")}
 }
}
print("ok")
"#,
    );
    assert_eq!(success(out), "ok\n");
}

#[test]
fn group_joins_unreferenced_failures_in_launch_order() {
    let out = checked(
        "worker-errors",
        &format!(
            "{BAD}const q=slot();errdefer print('outer');parallel all {{bad(q);submit(q,buffer(1));startScan(q);bad(q);defer print('inner');}}"
        ),
    );
    assert_eq!(out.stdout, b"inner\nouter\n");
    failure(
        out,
        "parallel all: #1: worker i32 overflow; #3: worker i32 overflow",
    );
}

#[test]
fn first_error_survives_group_cancellation_and_cleanup_failure() {
    for (name, body) in [
        ("worker-parent", "print(1%0)"),
        ("worker-cleanup", "defer failLater()"),
        ("worker-join-failure", "join(w)"),
    ] {
        let out = checked(
            name,
            &format!(
                "{BAD}fn failLater(){{return 3%0}}const q=slot();errdefer print('outside');parallel all {{const w=bad(q);submit(q,buffer(1048576));startScan(q);errdefer print('inside');defer failLater();{body}}}"
            ),
        );
        assert_eq!(out.stdout, b"inside\noutside\n");
        failure(
            out,
            if name == "worker-join-failure" {
                "worker i32 overflow"
            } else {
                "remainder by zero"
            },
        );
    }
}

#[test]
fn nested_groups_join_only_their_children_on_loop_exits() {
    let out = checked(
        "worker-nested",
        r#"
const q=slot(); fn display(items){print(joined(items[0]),joined(items[1]));return 0}
parallel all {
 submit(q,buffer(0)); const first=startScan(q); const jobs=[first,first];
 for i in 0..4 {
   defer display(jobs);
   parallel all {
     submit(q,buffer(0)); jobs[1]=startScan(q);defer display(jobs);
     if i==0 {continue} break
   }
 }
 print(join(first));
}
"#,
    );
    assert_eq!(
        success(out),
        "false false\nfalse true\nfalse false\nfalse true\ncompleted\n"
    );
}

#[test]
fn group_limit_counts_unjoined_children_across_nesting() {
    let out = checked(
        "worker-limit",
        r#"
fn report(t,q){print(status(t),pending(q));return 0}
const q=slot();
parallel all {
 submit(q,buffer(0));const first=startScan(q);
 for i in 0..15 { submit(q,buffer(0));startScan(q) }
 print(join(first));
 parallel all {
    submit(q,buffer(0));startScan(q);
    const t=submit(q,buffer(1));errdefer report(t,q);startScan(q)
 }
}
"#,
    );
    assert_eq!(out.stdout, b"completed\nqueued true\n");
    failure(out, "worker limit exceeded (16 unjoined workers)");
}

#[test]
fn module_helpers_and_deferred_calls_use_dynamic_parent_group() {
    let p = Project::new("worker-import");
    p.write("ops.jx","import {startScan as go,joined} from 'std.task'\nexport fn launch(n:i32,q){if n==0{return go(q)}return launch(n-1,q)}\nexport fn show(w){print(joined(w));return 0}");
    p.write("main.jx",&format!("{IMPORT}import {{launch,show}} from './ops'\nconst q=slot();fn run(){{parallel all {{submit(q,buffer(1));const w=launch(20000,q);defer show(w);submit(q,buffer(2));defer startScan(q);return w}}}} const w=run();print(joined(w),join(w),pending(q))"));
    assert_eq!(success(p.backends()), "false\ntrue completed false\n");
}

#[test]
fn worker_operations_reject_other_opaque_types() {
    let p = Project::new("worker-types");
    for (body, error) in [
        ("startScan(buffer(1))", "startScan expects a task slot"),
        ("join(slot())", "join expects a worker handle"),
        ("joined(0)", "joined expects a worker handle"),
        (
            "resultBuffer(submit(slot(),buffer(1)))",
            "resultBuffer expects a worker handle",
        ),
        ("requestStop(0)", "requestStop expects a worker handle"),
        ("join()", "join expects one argument"),
    ] {
        failure(p.run(&format!("{IMPORT}{body}")), error);
        p.rejects_build(error);
    }
}

#[test]
fn repl_error_joins_escaped_handles_and_removes_group_context() {
    let mut child = Command::new(JX)
        .arg("repl")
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
            format!(
                "{IMPORT}{}",
                r#"const q=slot()
fn make(){parallel all {submit(q,buffer(1));return startScan(q)}}
const jobs=[make()]
parallel all {submit(q,buffer(1));jobs[0]=startScan(q);print(1%0)}
print(joined(jobs[0]),requestStop(jobs[0]))
const t=submit(q,buffer(0))
startScan(q)
print(status(t),pending(q))
parallel all {jobs[0]=startScan(q)}
print(joined(jobs[0]),join(jobs[0]))
.exit
"#
            )
            .as_bytes(),
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success());
    assert_eq!(
        out.stdout, b"true false\nqueued true\ntrue completed\n",
        "{err}"
    );
    assert!(
        err.contains("remainder by zero")
            && err.contains("startScan requires a parallel all block"),
        "{err}"
    );
    assert_eq!(err.lines().count(), 2, "{err}");
}

#[test]
fn contextual_parallel_and_cleanup_in_unwinding_calls() {
    let out = checked(
        "worker-context",
        r#"
fn parallel(x:i32){return x+1}
fn cleanup(q){errdefer print("spurious");parallel all {submit(q,buffer(1));const w=startScan(q);print(join(w))}return 0}
const all=2;print(parallel(all));const q=slot();errdefer cleanup(q);print(5%0)
"#,
    );
    assert_eq!(out.stdout, b"3\ncompleted\n");
    failure(out, "remainder by zero");
}
