use super::*;

const IMPORT: &str = "import {slot,submit,startScan,startMap,requestStop,joined,join,resultBuffer,status,pending,cancel} from 'std.task'\nimport {buffer,borrowWrite,borrowRead,read,write,close,state} from 'std.resource'\n";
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
fn example_maps_two_functions_and_joins_before_return() {
    let p = Project::new("parallel-example");
    p.write("main.jx", include_str!("../../examples/parallel.jx"));
    let expected = "true 4 0 7\ntrue -11 1 22\n";
    assert_eq!(success(p.backends()), expected);
    success(p.jx(&["check", "main.jx", "--explain"]));
    assert!(!success(p.jx(&["fmt", "main.jx", "--types"])).contains("unavailable"));
    success(p.jx(&["fmt", "main.jx", "--write"]));
    assert_eq!(success(p.backends()), expected);
}

#[test]
fn caught_failures_leave_the_enclosing_group_open() {
    let out = checked(
        "parallel-catch",
        r#"
fn bad(x:i32):i32=>3%x
fn ok(x:i32):i32=>x+4
fn fail() {defer print("cleanup");throw "local"}
const q=slot()
parallel {
    try {fail()} catch(e) {print(e)}
    for i in 0..2 {
        try {parallel all {submit(q,buffer(1));startMap(q,bad)}} catch(e) {print(i,e)}
    }
    submit(q,buffer(1));print(read(borrowRead(resultBuffer(startMap(q,ok))),0))
}
"#,
    );
    assert_eq!(
        success(out),
        "cleanup\nlocal\n0 parallel all: #1: worker remainder by zero\n1 parallel all: #1: worker remainder by zero\n4\n"
    );
}

#[test]
fn map_matches_ordinary_checked_scalar_calls_and_lazy_choices() {
    let out = checked(
        "parallel-formula",
        r#"
const q=slot(); const b=buffer(513);
for i in 0..513 {write(borrowWrite(b),i,i-256)}
const t=submit(q,b);
parallel {
 const a=startMap(q,rotate); print(status(t),state(b),pending(q),cancel(t));
 const result=resultBuffer(a);defer close(result);const r=borrowRead(result);
 for i in 0..513 {if read(r,i)!=rotate(i-256) {print("wrong",i)}}
 print(join(a),joined(a),read(r,256));
}
fn rotate(x:i32):i32 {return x==0 ? 17 : (x<0 ? -x*7 : (17%x)+((x&15)^3))}
"#,
    );
    assert_eq!(
        success(out),
        "started transferred false false\ncompleted true 17\n"
    );
}

#[test]
fn imported_transform_and_builtin_alias_resolve_to_original_declarations() {
    let p = Project::new("parallel-import");
    p.write(
        "ops.jx",
        "print('init');export fn adjust(x:i32):i32 => x*2-1",
    );
    p.write("main.jx",r#"import {adjust as f} from './ops'
import {slot,submit,startMap as go,resultBuffer} from 'std.task'
import {buffer,borrowRead,read} from 'std.resource'
fn adjust(x:i32):i32 => x+42
fn startMap(x:i32):i32 => x+11
const q=slot();submit(q,buffer(1));parallel {const w=go(q,f);print(read(borrowRead(resultBuffer(w)),0),startMap(1),adjust(1))}
"#);
    assert_eq!(success(p.backends()), "init\n-1 12 43\n");
}

#[test]
fn captures_calls_waits_defaults_and_shadowed_functions_are_rejected_before_execution() {
    let p = Project::new("parallel-reject");
    for (decl, call) in [
        ("const k=1;fn f(x:i32):i32=>x+k", "startMap(q,f)"),
        ("fn f(x:i32):i32=>f(x)", "startMap(q,f)"),
        ("fn f(x:i32):i32=>join(x)", "startMap(q,f)"),
        ("fn f(x:i32):i32{print(x);return x}", "startMap(q,f)"),
        ("fn f(x:i32=2):i32=>x", "startMap(q,f)"),
        ("fn f(x:i32):i32=>[x][0]", "startMap(q,f)"),
        ("fn f(x:i32):i32=>x/2", "startMap(q,f)"),
        ("fn f(x:i32):i32=>x", "const f=1;startMap(q,f)"),
        ("fn f(x:i32):i32=>x", "for f in 0..1 {startMap(q,f)}"),
        ("fn f(x:i32):i32=>x", "startMap(q,f(2))"),
        ("fn f(x:i32):i32=>x", "startMap(q,f);const f=1"),
        ("fn f(x)=>x", "startMap(q,f)"),
    ] {
        let src = format!(
            "{IMPORT}{decl}\nprint(123);const q=slot();submit(q,buffer(1));parallel {{{call}}}"
        );
        let err = "startMap requires a named, closed fn(i32): i32";
        let out = p.run(&src);
        assert_eq!(out.stdout, b"", "{src}");
        failure(out, err);
        failure(p.jx(&["check", "main.jx"]), err);
        p.rejects_build(err);
    }
    let huge = format!(
        "{IMPORT}fn f(x:i32):i32=>x{}\nstartMap(slot(),f)",
        "+1".repeat(32)
    );
    failure(p.run(&huge), "at most 64 nodes");
}

#[test]
fn map_checks_arity_slot_type_and_group_before_claim() {
    let p = Project::new("parallel-invalid");
    for (call, error) in [
        ("startMap(slot())", "startMap expects two arguments"),
        (
            "startMap(slot(),f:f)",
            "startMap does not accept named arguments",
        ),
        (
            "startMap(buffer(1),f)",
            "startMap expects a task slot and a scalar function",
        ),
    ] {
        failure(p.run(&format!("{IMPORT}fn f(x:i32):i32=>x\n{call}")), error);
        p.rejects_build(error);
    }
    let out = checked(
        "parallel-outside",
        r#"
fn f(x:i32):i32=>x
fn report(t){print(status(t));return 0}
const q=slot();const t=submit(q,buffer(1));errdefer report(t);startMap(q,f)
"#,
    );
    assert_eq!(out.stdout, b"queued\n");
    failure(out, "startMap requires a parallel block");
}

#[test]
fn fast_failure_is_reported_after_join_before_outer_error_cleanup() {
    let out = checked(
        "parallel-fast",
        r#"
fn f(x:i32):i32=>1%x
const q=slot();
fn seed(q){parallel {submit(q,buffer(0));return startMap(q,f)}}
fn report(jobs){print(joined(jobs[0]),joined(jobs[1]));return 0}
const seedJob=seed(q);const jobs=[seedJob,seedJob];errdefer report(jobs);
parallel {
 submit(q,buffer(1048576));jobs[0]=startScan(q);
 submit(q,buffer(1));jobs[1]=startMap(q,f);
 defer print("inside");
}
"#,
    );
    assert_eq!(out.stdout, b"inside\ntrue true\n");
    failure(out, "parallel: #2: worker remainder by zero");
}

#[test]
fn parallel_all_keeps_independent_results_and_aggregates_map_failures() {
    let out = checked(
        "parallel-all",
        r#"
fn overflow(x:i32):i32=>2147483647+(x+1)
fn zero(x:i32):i32=>5%x
fn good(x:i32):i32=>x+7
const q=slot();parallel all {
 submit(q,buffer(1));startMap(q,overflow);
 submit(q,buffer(1));const w=startMap(q,good);
 submit(q,buffer(1));startMap(q,zero);
 print(read(borrowRead(resultBuffer(w)),0));
}
"#,
    );
    assert_eq!(out.stdout, b"7\n");
    failure(
        out,
        "parallel all: #1: worker i32 overflow; #3: worker remainder by zero",
    );
}

#[test]
fn parent_error_wins_and_nested_groups_have_separate_failure_latches() {
    let out = checked(
        "parallel-nested",
        r#"
fn bad(x:i32):i32=>3%x
fn ok(x:i32):i32=>x+4
const q=slot();parallel {
 submit(q,buffer(1));startMap(q,bad);
 parallel {submit(q,buffer(1));print(read(borrowRead(resultBuffer(startMap(q,ok))),0))}
 print(2147483647+1)
}
"#,
    );
    assert_eq!(out.stdout, b"4\n");
    failure(out, "i32 overflow");
}

#[test]
fn deferred_map_runs_in_group_and_aliases_take_only_one_result() {
    let out = checked(
        "parallel-defer",
        r#"
fn f(x:i32):i32=>x+2
const q=slot();const t=submit(q,buffer(0));parallel {defer startMap(q,f)}
print(status(t));parallel {submit(q,buffer(1));const w=startMap(q,f);const jobs=[w,w];
 print(read(borrowRead(resultBuffer(jobs[1])),0),join(jobs[0]));resultBuffer(w)}
"#,
    );
    assert_eq!(out.stdout, b"started\n2 completed\n");
    failure(out, "worker result already taken");
}

#[test]
fn cancellation_never_publishes_partial_maps_or_cancels_unrelated_work() {
    let out = checked(
        "parallel-stop",
        r#"
fn f(x:i32):i32=>x+11
const q=slot();parallel {
 for i in 0..18 {
    submit(q,buffer(1048576));const job=startMap(q,f);const stopped=requestStop(job);
    if stopped {if join(job)!="cancelled" {print("wrong terminal")}}
    else {if read(borrowRead(resultBuffer(job)),1048575)!=11 {print("bad result")}}
    if requestStop(job) { print("duplicate") }
 }
 submit(q,buffer(1));print(join(startMap(q,f)));
}
"#,
    );
    assert_eq!(success(out), "completed\n");
}

#[test]
fn repl_summaries_follow_retained_functions_and_import_rollback() {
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
fn f(x:i32):i32=>x+5
fn kept(x:i32):i32=>x+6;print(1%0)
print(kept(0))
const s=submit(q,buffer(1))
parallel {print(read(borrowRead(resultBuffer(startMap(q,kept))),0))}
import {min} from 'std.math';fn bad(x:i32):i32=>x+7;print(1%0)
print(bad(0))
const t=submit(q,buffer(1))
parallel {startMap(q,bad)}
print(status(t))
fn bad(x:i32):i32=>x+8
print(bad(0))
parallel {print(read(borrowRead(resultBuffer(startMap(q,f))),0))}
print(status(t))
.exit
"#
            )
            .as_bytes(),
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"6\n6\nqueued\n8\n5\nstarted\n", "{err}");
    assert!(
        err.matches("remainder by zero").count() == 2
            && err.contains("unknown function 'bad'")
            && err.contains("startMap requires a named"),
        "{err}"
    );
    assert_eq!(err.lines().count(), 4, "{err}");
}
