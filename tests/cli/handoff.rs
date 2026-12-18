use super::*;

const IMPORT: &str = "import {buffer,borrowRead,borrowWrite,read,write,release,close,state,transfer} from 'std.resource'\nimport {slot,submit,pending,receive,cancel,status,shutdown} from 'std.task'\n";

fn checked(p: &Project, body: &str) -> Output {
    p.write("main.jx", &format!("{IMPORT}{body}"));
    let out = p.backends();
    let extra = p.jx(&["run", "main.jx", "--check-safety"]);
    assert_eq!(out.status, extra.status, "{body}");
    assert_eq!(out.stdout, extra.stdout, "{body}");
    assert_eq!(out.stderr, extra.stderr, "{body}");
    out
}

#[test]
fn example_retries_a_full_slot_after_cancellation() {
    let p = Project::new("handoff-example");
    p.write("main.jx", include_str!("../../examples/handoff.jx"));
    let expected =
        "queued transferred full open\ntrue cancelled false\nfalse queued\nreceived false 42\n";
    assert_eq!(success(p.backends()), expected);
    success(p.jx(&["check", "main.jx", "--explain"]));
    assert!(!success(p.jx(&["fmt", "main.jx", "--types"])).contains("unavailable"));
    success(p.jx(&["fmt", "main.jx", "--write"]));
    assert_eq!(success(p.backends()), expected);
}

#[test]
fn receipt_identity_never_authorizes_a_later_delivery() {
    let p = Project::new("handoff-identity");
    let out = checked(
        &p,
        r#"
const q=slot(); const qs=[q,q];const b=buffer(2);write(borrowWrite(b),1,17);
const first=submit(q,b);const copies=[first,first];const other=buffer(1);
const refused=submit(q,other);
print(qs,qs[0]==q,slot()==q,copies,first==copies[1],refused==first);
print(pending(qs[1]),state(b),close(b),status(refused),state(other),cancel(refused));
const received=receive(qs[0]);const next=submit(q,other);
print(status(first),cancel(copies[0]),pending(q),read(borrowRead(received),1));
print(cancel(next),cancel(next),status(next),pending(q),close(received));
"#,
    );
    assert_eq!(
        success(out),
        "[<task slot>, <task slot>] true false [<ticket>, <ticket>] true false\ntrue transferred false full open false\nreceived false true 17\ntrue false cancelled false true\n"
    );
}

#[test]
fn rejection_reason_preserves_the_source_and_checks_the_slot_first() {
    let p = Project::new("handoff-reject");
    let out = checked(
        &p,
        r#"
const q=slot();const b=buffer(1);const w=borrowWrite(b);
print(status(submit(q,b)),state(b),write(w,0,33),release(w));
const a=borrowRead(b);const c=borrowRead(b);
print(status(submit(q,b)),release(c),status(submit(q,b)),read(a,0));
print(close(b),status(submit(q,b)),release(a),status(submit(q,b)));
const old=buffer(0);const next=transfer(old);print(status(submit(q,old)),pending(q));
const t=submit(q,next);print(status(submit(q,b)),status(submit(q,next)),status(t));
const retry=buffer(1);print(shutdown(q),shutdown(q),status(t),cancel(t),pending(q));
print(status(submit(q,retry)),state(retry),close(retry),state(next));
"#,
    );
    assert_eq!(
        success(out),
        "borrowed open 33 true\nborrowed true borrowed 33\nfalse closing true closed\ntransferred false\nfull full queued\ntrue false discarded false false\ndisconnected open true transferred\n"
    );
}

#[test]
fn receipt_is_not_the_owner_and_final_endpoint_drop_discards() {
    let p = Project::new("handoff-drop");
    let out = checked(
        &p,
        r#"
fn launch(b){const q=slot();return submit(q,b);}
print(status(submit(slot(),buffer(1))),status(launch(buffer(1))));
let q=slot();const t=submit(q,buffer(1));
{const aliases=[[q]];q=slot();print(status(t),pending(aliases[0][0]));}
print(status(t),cancel(t));
{const unused=submit(q,buffer(0));}
print(pending(q),state(receive(q)),pending(q));
"#,
    );
    assert_eq!(
        success(out),
        "discarded discarded\nqueued true\ndiscarded false\ntrue open false\n"
    );
}

#[test]
fn lexical_drops_interleave_with_deferred_submit_and_cancel() {
    let p = Project::new("handoff-order");
    let out = checked(
        &p,
        r#"
let q=slot();const t=submit(q,buffer(1));
if true {defer cancel(t);const keep=q;q=slot();}
print(status(t));
const other=submit(q,buffer(1));
if true {const keep=q;defer cancel(other);q=slot();}
print(status(other));
const b=buffer(1);
if true {defer submit(q,b);const l=borrowRead(b);}
print(pending(q),state(b));
const x=receive(q);
{const l=borrowRead(x);defer submit(q,x);}
print(pending(q),state(x));
"#,
    );
    assert_eq!(
        success(out),
        "discarded\ncancelled\ntrue transferred\nfalse open\n"
    );
}

#[test]
fn tail_calls_drop_unforwarded_slots_before_observing_tickets() {
    let p = Project::new("handoff-tail");
    let out = checked(
        &p,
        r#"
fn inspect(t):string=>status(t)
fn tail(b):string {const a=[slot()];return inspect(submit(a[0],b));}
fn ordinary(b):string {const q=slot();defer shutdown(q);return inspect(submit(q,b));}
fn forward(q,t):string {return status(t);}
fn bothArgs(b):string {const q=slot();return forward(q,submit(q,b));}
fn iter(b):string {for q in [slot()] {return inspect(submit(q,b));}return "bad";}
print(tail(buffer(1)),ordinary(buffer(1)),bothArgs(buffer(1)),iter(buffer(1)));
"#,
    );
    assert_eq!(success(out), "discarded queued queued discarded\n");
}

#[test]
fn receive_is_single_use_and_reports_positioned_errors() {
    let p = Project::new("handoff-empty");
    for (setup, error) in [
        ("", "empty"),
        ("submit(q,buffer(1));receive(q);", "empty"),
        ("cancel(submit(q,buffer(0)));", "empty"),
        ("shutdown(q);", "disconnected"),
    ] {
        let out = checked(
            &p,
            &format!("const q=slot();{setup}errdefer print(7);receive(q);"),
        );
        assert_eq!(out.stdout, b"7\n");
        failure(out, &format!("task slot is {error}"));
    }
}

#[test]
fn error_cleanup_reclaims_unreceived_work_and_preserves_first_failure() {
    let p = Project::new("handoff-error");
    let out = checked(
        &p,
        r#"
fn report(t):bool {print(status(t),cancel(t));return true;}
const q=slot();const b=buffer(1);const t=submit(q,b);
errdefer report(t);defer receive(q);errdefer cancel(t);defer close(b);
print(5%0);
"#,
    );
    assert_eq!(out.stdout, b"cancelled false\n");
    failure(out, "remainder by zero");
}

#[test]
fn argument_order_commits_only_after_both_operands_succeed() {
    let p = Project::new("handoff-args");
    let out = checked(
        &p,
        r#"
fn get(q){print(1);return q;}
fn stop(q,b){print(2,shutdown(q));return b;}
fn observe(q,b):bool {print(pending(q),state(b));return true;}
fn fail(b,n:i32){return b;}
const q=slot();const b=buffer(1);
print(status(submit(get(q),stop(q,b))),state(b));
const live=slot();errdefer observe(live,b);
submit(get(live),fail(b,1%0));
"#,
    );
    assert_eq!(out.stdout, b"1\n2 true\ndisconnected open\n1\nfalse open\n");
    failure(out, "remainder by zero");
}

#[test]
fn task_only_imports_and_cross_module_aliases_work_in_native_code() {
    let p = Project::new("handoff-modules");
    p.write("main.jx","import {slot,pending,shutdown} from 'std.task';const q=slot();print(q,pending(q),shutdown(q));");
    assert_eq!(success(p.backends()), "<task slot> false true\n");
    p.write(
        "producer.jx",
        r#"
import {slot,submit as send} from 'std.task'
import {buffer,borrowWrite,write,close} from 'std.resource'
export const inbox=slot();export const original=buffer(1);
defer close(original);write(borrowWrite(original),0,123);
export const token=send(inbox,original);
"#,
    );
    let out = checked(
        &p,
        r#"
import {inbox as q,token,original} from './producer'
print(state(original),status(token));const b=receive(q);
print(read(borrowRead(b),0),cancel(token),status(token));
"#,
    );
    assert_eq!(success(out), "transferred queued\n123 false received\n");
}

#[test]
fn handles_cannot_be_forged_or_substituted_for_each_other() {
    let p = Project::new("handoff-types");
    for (body, error) in [
        ("slot(1)", "slot expects no arguments"),
        ("submit(slot())", "submit expects two arguments"),
        (
            "submit(slot(),borrowRead(buffer(1)))",
            "submit expects a task slot and a buffer",
        ),
        ("cancel(slot())", "cancel expects a task ticket"),
        ("status(1)", "status expects a task ticket"),
        (
            "receive(submit(slot(),buffer(0)))",
            "receive expects a task slot",
        ),
        ("shutdown(buffer(0))", "shutdown expects a task slot"),
    ] {
        failure(p.run(&format!("{IMPORT}{body}")), error);
        p.rejects_build(error);
    }
}

#[test]
fn repl_failed_lines_keep_committed_work_and_cleanup_can_cancel_it() {
    let p = Project::new("handoff-repl");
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
            br#"import {buffer,state} from 'std.resource'
import {slot,pending,receive} from 'std.task'
const q=slot();const b=buffer(1)
import {submit} from 'std.task';const t=submit(q,b);print(2%0)
print(pending(q),state(b))
const next=receive(q)
import {submit,cancel} from 'std.task';const t=submit(q,next);errdefer cancel(t);print(3%0)
print(pending(q),state(next))
.exit
"#,
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success());
    assert_eq!(
        out.stdout, b"true transferred\nfalse transferred\n",
        "{err}"
    );
    assert_eq!(err.matches("remainder by zero").count(), 2, "{err}");
    assert_eq!(err.lines().count(), 2, "{err}");
}
