use super::*;

const IMPORT: &str = "import {buffer,borrowRead,borrowWrite,write,read,release,close,state,transfer} from 'std.resource'\nimport {slot,submit,status,pending,receive,planScan,planMap,startScan,startMap,after,afterBoth,afterEither,join,joinFor,joined,resultBuffer,requestStop,setDeadline,cancelGroup,runPlan} from 'std.task'\n";
const HELPERS: &str = "fn make(q){submit(q,buffer(8));return planScan(q)}\nconst q=slot()\n";
fn checked(name: &str, body: &str) -> Output {
    let p = Project::new(name);
    p.write("main.jx", &format!("{IMPORT}{body}"));
    let out = p.both();
    let safe = p.jx(&["run", "main.jx", "--check-safety"]);
    assert_eq!(out.status, safe.status, "{body}");
    assert_eq!(out.stdout, safe.stdout, "{body}");
    assert_eq!(out.stderr, safe.stderr, "{body}");
    out
}

#[test]
fn two_stage_example_retries_borrowed_submission_and_transfers_the_result() {
    let p = Project::new("audit-example");
    p.write("main.jx", include_str!("../../examples/audit.jx"));
    let output = "borrowed open\nstarted transferred completed\ntransferred 14 14 24\n";
    assert_eq!(success(p.both()), output);
    success(p.jx(&["check", "main.jx", "--explain"]));
    success(p.jx(&["fmt", "main.jx", "--write"]));
    assert_eq!(success(p.both()), output);
}

#[test]
fn deadlock_error_cleanup_cannot_release_rejected_plan() {
    let out = checked(
        "audit-cycle",
        &format!(
            "{HELPERS}{}",
            r#"
fn seed(q){parallel {return make(q)}}
fn inside(w){print("inside",joined(w),join(w));return 0}
fn outside(ws){print("outside",joined(ws[0]),joined(ws[1]),join(ws[0]),join(ws[1]));return 0}
const s=seed(q);const ws=[s,s];errdefer outside(ws);
parallel all {
 ws[0]=make(q);ws[1]=make(q);after(ws[1],ws[0]);
 errdefer inside(ws[1]);after(ws[0],ws[1]);
}
"#
        ),
    );
    assert_eq!(
        out.stdout,
        b"inside false cancelled\noutside true true cancelled cancelled\n"
    );
    failure(out, "task dependency deadlock");
}

#[test]
fn cleanup_error_seals_all_enclosing_groups_before_alias_waits() {
    let out = checked(
        "audit-nested",
        &format!(
            "{HELPERS}{}",
            r#"
fn report(a,b){print(joinFor(a,60000),join(b));return 0}
fn failLater(){return 1%0}
fn nested(a,q){parallel all {const b=make(q);const other=make(q);after(b,other);defer report(a,b);defer failLater();return 1}}
parallel {const outside=make(q);const jobs=[outside];print(nested(jobs[0],q))}
"#
        ),
    );
    assert_eq!(out.stdout, b"cancelled cancelled\n");
    failure(out, "remainder by zero");
}

#[test]
fn failed_join_preserves_first_error_and_rejects_late_claim() {
    let out = checked(
        "audit-admission",
        r#"
fn bad(x:i32):i32=>1%x
fn report(q,t){print(pending(q),status(t),read(borrowRead(receive(q)),0),status(t));return 0}
const q=slot();const spare=slot();const b=buffer(1);write(borrowWrite(b),0,73);
const t=submit(spare,b);errdefer report(spare,t);
parallel all {
 submit(q,buffer(1));const w=startMap(q,bad);
 errdefer startScan(spare);join(w);print("lost error")
}
"#,
    );
    assert_eq!(out.stdout, b"true queued 73 received\n");
    failure(out, "worker remainder by zero");
}

#[test]
fn cleanup_can_use_a_fresh_group_but_does_not_reset_parent_stop_or_deadline() {
    for (i, trigger, output) in [
        (0, "", "completed cancelled\n"),
        (1, "cancelGroup()", ""),
        (2, "setDeadline(0)", ""),
    ] {
        let out = checked(
            &format!("audit-child-{i}"),
            &format!(
                r#"{HELPERS}
fn clean(q,old){{parallel {{const w=make(q);print(join(w),join(old))}}return 0}}
parallel all {{const old=make(q);errdefer clean(q,old);{trigger};print(1%0)}}
"#
            ),
        );
        assert_eq!(out.stdout, output.as_bytes());
        failure(out, "remainder by zero");
    }
}

#[test]
fn already_joined_result_is_not_revoked_during_unwind() {
    let out = checked(
        "audit-result",
        &format!(
            "{HELPERS}{}",
            r#"
fn finish(w,other){const b=resultBuffer(w);defer close(b);print(read(borrowRead(b),0),joinFor(w,0),join(other));return 0}
parallel {const w=make(q);print(join(w));const pendingWork=make(q);defer finish(w,pendingWork);print(1%0)}
"#
        ),
    );
    assert_eq!(out.stdout, b"completed\n0 completed cancelled\n");
    failure(out, "remainder by zero");
}

#[test]
fn successful_deferred_wait_still_runs_the_plan_on_return() {
    let out = checked(
        "audit-success",
        &format!(
            "{HELPERS}{}",
            r#"
fn report(w){print(join(w));return 0}
fn work(q){parallel {const a=make(q);const b=make(q);after(b,a);defer report(b);return a}}
const a=work(q);print(joined(a),join(a),close(resultBuffer(a)))
"#
        ),
    );
    assert_eq!(success(out), "completed\ntrue completed true\n");
}

#[test]
fn mixed_batches_reuse_storage_without_stale_dependencies_or_quotas() {
    let out = checked(
        "audit-reuse",
        r#"
fn inc(x:i32):i32=>x+1
fn source(q,n:i32){const b=buffer(257);write(borrowWrite(b),0,n);submit(q,b);return planMap(q,inc)}
const q=slot();let total=0
parallel all {
 setDeadline(60000)
 for i in 0..64 {
    const a=source(q,i);const b=source(q,i+1);const c=source(q,i+2);
    afterEither(a,b,c);after(b,a);
    if i%2==0 {requestStop(c)}
    if joinFor(b,0)=="timeout" {join(b)}
    const mapped=resultBuffer(b);const moved=transfer(mapped);defer close(moved);
    const t=submit(q,moved);const scan=startScan(q);const r=resultBuffer(scan);defer close(r);
    if status(t)!="started" {print("lost delivery")}
    if state(mapped)!="transferred" {print("stale owner")}
    total+=read(borrowRead(r),256);join(a);join(c)
 }
}
print(total)
"#,
    );
    assert_eq!(success(out), "18528\n");
}

#[test]
fn repl_error_observation_does_not_leave_an_aborted_group_in_the_session() {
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
                "{IMPORT}{HELPERS}{}",
                r#"fn observe(w){print(join(w));return 0}
parallel {const w=make(q);defer observe(w);print(1%0)}
parallel {const w=make(q);defer observe(w)}
.exit
"#
            )
            .as_bytes(),
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.stdout, b"cancelled\ncompleted\n", "{err}");
    assert!(
        out.status.success() && err.contains("remainder by zero") && err.lines().count() == 1,
        "{err}"
    );
}
