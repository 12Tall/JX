use super::*;

const IMPORT: &str = "import {slot,submit,pending,status,startScan,startMap,join,joinFor,joined,requestStop,resultBuffer,setDeadline,cancelGroup} from 'std.task'\nimport {buffer,borrowRead,read,close} from 'std.resource'\n";

fn checked(name: &str, source: &str) -> Output {
    let p = Project::new(name);
    p.write("main.jx", &format!("{IMPORT}{source}"));
    let out = p.backends();
    let extra = p.jx(&["run", "main.jx", "--check-safety"]);
    assert_eq!(out.status, extra.status, "{source}");
    assert_eq!(out.stdout, extra.stdout, "{source}");
    assert_eq!(out.stderr, extra.stderr, "{source}");
    out
}

#[test]
fn example_polls_and_retries_without_consuming_result() {
    let p = Project::new("deadline-example");
    p.write("main.jx", include_str!("../../examples/deadline.jx"));
    let expected = "true completed 7\n";
    assert_eq!(success(p.backends()), expected);
    success(p.jx(&["check", "main.jx", "--explain"]));
    assert!(!success(p.jx(&["fmt", "main.jx", "--types"])).contains("unavailable"));
    success(p.jx(&["fmt", "main.jx", "--write"]));
    assert_eq!(success(p.backends()), expected);
}

#[test]
fn zero_wait_preserves_aliases_and_the_right_to_stop() {
    let out = checked(
        "deadline-poll",
        r#"
const q=slot();parallel all {
 for i in 0..24 {
  submit(q,buffer(1048576)); const w=startScan(q);const alias=[w];
  const seen=joinFor(alias[0],0);
  if seen=="timeout" {
    if joined(w) {print("early")}
    const won=requestStop(w);const end=joinFor(w,60000);
    if won!=(end=="cancelled") {print("lost")}
  } else {if seen!="completed" {print("bad status")}}
  if joined(alias[0])==false {print("missing join")}
  if join(w)!=joinFor(w,0) {print("changed")}
  if join(w)=="completed" {close(resultBuffer(alias[0]))}
 }
}
print("ok")
"#,
    );
    assert_eq!(success(out), "ok\n");
}

#[test]
fn deadline_is_monotone_and_inherited_through_both_group_modes() {
    let out = checked(
        "deadline-monotone",
        r#"
parallel {
 print(setDeadline(120000),setDeadline(180000));
 parallel all {
  print(setDeadline(200000),setDeadline(60000));
  parallel {print(setDeadline(90000),setDeadline(30000))}
 }
 print(setDeadline(90000));
}
parallel all {print(setDeadline(2147483647))}
"#,
    );
    assert_eq!(
        success(out),
        "true false\nfalse true\nfalse true\ntrue\ntrue\n"
    );
}

#[test]
fn stopped_ancestor_prevents_nested_admission_and_keeps_pending_delivery() {
    for (name, stop, cause) in [
        (
            "deadline-inherit",
            "setDeadline(0)",
            "task group deadline exceeded",
        ),
        ("deadline-cancel", "cancelGroup()", "task group cancelled"),
    ] {
        let out = checked(
            name,
            &format!(
                r#"
fn report(q,t){{print(pending(q),status(t));return 0}}
const q=slot();const t=submit(q,buffer(2));errdefer report(q,t);
parallel all {{print({stop},cancelGroup(),setDeadline(30000));parallel {{print(cancelGroup(),setDeadline(0));startScan(q)}}}}
"#
            ),
        );
        assert_eq!(out.stdout, b"true false false\nfalse false\ntrue queued\n");
        failure(out, cause);
    }
}

#[test]
fn expiry_waits_for_all_workers_before_outer_error_cleanup() {
    let out = checked(
        "deadline-exit",
        r#"
fn seed(q){parallel {submit(q,buffer(0));return startScan(q)}}
fn report(ws){print(joined(ws[0]),joined(ws[1]),requestStop(ws[0]),requestStop(ws[1]));return 0}
const q=slot();const s=seed(q);const jobs=[s,s];errdefer report(jobs);
parallel all {
 submit(q,buffer(1048576));jobs[0]=startScan(q);
 submit(q,buffer(1048576));jobs[1]=startScan(q);
 print(setDeadline(0));defer print("inside");
}
"#,
    );
    assert_eq!(out.stdout, b"true\ninside\ntrue true false false\n");
    failure(out, "task group deadline exceeded");
}

#[test]
fn return_does_not_escape_cancelled_group_and_committed_results_survive() {
    let out = checked(
        "deadline-return",
        r#"
fn f(x:i32):i32=>x+19
fn launch(q){parallel {submit(q,buffer(1));const w=startMap(q,f);print(join(w));print(cancelGroup(),cancelGroup());print(joinFor(w,0),read(borrowRead(resultBuffer(w)),0));return 42}}
errdefer print("outside");print(launch(slot()));
"#,
    );
    assert_eq!(
        out.stdout,
        b"completed\ntrue false\ncompleted 19\noutside\n"
    );
    failure(out, "task group cancelled");
}

#[test]
fn cleanup_deadline_keeps_parent_error_and_lifo_order() {
    let out = checked(
        "deadline-first",
        r#"
errdefer print("outer");parallel {
  defer print("last");errdefer cancelGroup();defer setDeadline(0);defer print("first");print(1%0)
}
"#,
    );
    assert_eq!(out.stdout, b"first\nlast\nouter\n");
    failure(out, "remainder by zero");
}

#[test]
fn time_arguments_require_valid_context_arity_type_and_sign() {
    for (i,(s,e)) in [
        ("setDeadline(1)","task group operation requires"),
        ("cancelGroup()","task group operation requires"),
        ("parallel {setDeadline(-1)}","timeout must be non-negative"),
        ("parallel {const q=slot();submit(q,buffer(0));const w=startScan(q);join(w);joinFor(w,-1)}","timeout must be non-negative"),
    ].into_iter().enumerate(){failure(checked(&format!("deadline-error-{i}"),s),e);}
    let p = Project::new("deadline-types");
    for (s, e) in [
        (
            "joinFor(slot(),2)",
            "joinFor expects a worker handle and an i32 timeout",
        ),
        ("joinFor(1)", "joinFor expects two arguments"),
        ("setDeadline(false)", "setDeadline expects an i32 timeout"),
        ("cancelGroup(0)", "cancelGroup expects no arguments"),
    ] {
        failure(p.run(&format!("{IMPORT}{s}")), e);
        p.rejects_build(e);
    }
}

#[test]
fn cross_module_helpers_share_the_innermost_budget_and_preserve_argument_order() {
    let p = Project::new("deadline-module");
    p.write(
        "lib.jx",
        r#"import {setDeadline as limit,joinFor as wait} from 'std.task'
export fn shorten(n:i32){return limit(n)}
export fn observe(w,n:i32){return wait(w,n)}"#,
    );
    p.write("main.jx",&format!("{IMPORT}{}",r#"import {shorten,observe} from './lib'
fn delay(){print(2);return 60000}
fn get(q){print(1);return startScan(q)}
parallel {print(shorten(60000),setDeadline(90000));const q=slot();submit(q,buffer(0));print(observe(get(q),delay()))}
"#));
    assert_eq!(success(p.backends()), "true false\n1\n2\ncompleted\n");
}

#[test]
fn repl_deadline_does_not_leak_into_next_input() {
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
const t=submit(q,buffer(1))
parallel {setDeadline(0);startScan(q)}
print(pending(q),status(t))
parallel all {print(joinFor(startScan(q),60000))}
parallel {cancelGroup()}
parallel {print(setDeadline(10000))}
.exit
"#
            )
            .as_bytes(),
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"true queued\ncompleted\ntrue\n", "{err}");
    assert!(
        err.contains("task group deadline exceeded") && err.contains("task group cancelled"),
        "{err}"
    );
    assert_eq!(err.lines().count(), 2, "{err}");
}
