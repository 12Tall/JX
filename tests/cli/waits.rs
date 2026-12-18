use super::*;

const IMPORT: &str = "import {buffer,borrowRead,read} from 'std.resource'\nimport {slot,submit,planScan,planMap,after,afterEither,afterBoth,runPlan,join,joined,resultBuffer,joinFor,requestStop,cancelGroup,setDeadline,startScan,status} from 'std.task'\n";
const PREPARE: &str = "fn make(q){submit(q,buffer(1));return planScan(q)}\nconst q=slot()\n";

fn checked(name: &str, body: &str) -> Output {
    let p = Project::new(name);
    p.write("main.jx", &format!("{IMPORT}{PREPARE}{body}"));
    let out = p.backends();
    let safe = p.jx(&["run", "main.jx", "--check-safety"]);
    assert_eq!(out.status, safe.status, "{body}");
    assert_eq!(out.stdout, safe.stdout, "{body}");
    assert_eq!(out.stderr, safe.stderr, "{body}");
    out
}

#[test]
fn independent_alternative_unlocks_a_cycle_and_both_consumers() {
    let p = Project::new("wait-example");
    p.write("main.jx", include_str!("../../examples/waits.jx"));
    assert_eq!(success(p.backends()), "0 6 10 14\n");
    success(p.jx(&["check", "main.jx", "--explain"]));
    success(p.jx(&["fmt", "main.jx", "--write"]));
    assert_eq!(success(p.backends()), "0 6 10 14\n");
}

#[test]
fn planned_map_and_scan_resume_across_multiple_slices() {
    let out = checked(
        "wait-slices",
        r#"
fn two(x:i32):i32=>x+2
parallel all {
    submit(q,buffer(12289));const a=planMap(q,two);
    const b=make(q);const c=make(q);after(b,c);after(c,a);
    print(joinFor(b,60000),joined(a),joined(c));
    submit(q,resultBuffer(a));const scan=planScan(q);
    const r=borrowRead(resultBuffer(scan));
    print(read(r,0),read(r,4095),read(r,4096),read(r,8192),read(r,12288));
    print(joinFor(scan,0),join(c))
}"#,
    );
    assert_eq!(
        success(out),
        "completed false false\n2 8192 8194 16386 24578\ncompleted completed\n"
    );
}

#[test]
fn closing_last_escape_reports_chain_and_outer_cleanup_sees_all_joins() {
    let out = checked(
        "wait-cycle",
        r#"fn seed(q){parallel {return make(q)}}
fn report(ws){print(joined(ws[0]),joined(ws[1]),joined(ws[2]),join(ws[2]));return 0}
const s=seed(q);const ws=[s,s,s];errdefer report(ws);
parallel {
 ws[0]=make(q);ws[1]=make(q);ws[2]=make(q);
 afterEither(ws[0],ws[1],ws[2])
 after(ws[1],ws[0])
 after(ws[2],ws[1])
 print("never")
}"#,
    );
    assert_eq!(out.stdout, b"true true true cancelled\n");
    failure(
        out,
        "task dependency deadlock: #3 at main.jx:12:2 -> #2 at main.jx:11:2 -> #1 at main.jx:10:2 -> #3",
    );
}

#[test]
fn equal_line_numbers_in_imported_rules_keep_distinct_sources() {
    let p = Project::new("wait-sources");
    for path in ["left.jx", "right.jx"] {
        p.write(
            path,
            "import {after} from 'std.task'\nexport fn link(a,b){return after(a,b)}\n",
        );
    }
    p.write("main.jx",&format!("{IMPORT}import {{link as first}} from './left'\nimport {{link as second}} from './right'\n{PREPARE}parallel {{const a=make(q);const b=make(q);first(a,b);second(b,a)}}"));
    let out = p.backends();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("right.jx:2:28 -> #1 at ") && err.contains("left.jx:2:28 -> #2"),
        "{err}"
    );
    failure(out, "task dependency deadlock");
}

#[test]
fn aliases_self_wait_and_required_cycles_are_rejected_not_timeouts() {
    for (i, rule) in [
        "const alias=a;after(a,alias)",
        "afterEither(a,a,a)",
        "after(a,b);afterBoth(b,c,a)",
        "afterBoth(b,a,c);after(c,b)",
    ]
    .into_iter()
    .enumerate()
    {
        failure(
            checked(
                &format!("wait-self-{i}"),
                &format!(
                    "parallel all {{setDeadline(60000);const a=make(q);const b=make(q);const c=make(q);{rule}}}"
                ),
            ),
            "task dependency deadlock",
        );
    }
}

#[test]
fn wait_releases_only_the_open_batch_owning_the_target() {
    let out = checked(
        "wait-batch",
        r#"
parallel {
 const a=make(q);const b=make(q);print(afterEither(a,a,b));
 print(joinFor(a,60000),runPlan(),joined(b));
 const c=make(q);const d=make(q);print(join(a),join(b),after(c,d));
 print(runPlan(),runPlan(),join(c),join(d));
 const e=make(q);const f=make(q);print(requestStop(e),join(e),runPlan(),join(f));
}
"#,
    );
    assert_eq!(
        success(out),
        "true\ncompleted false false\ncompleted completed true\ntrue false completed completed\ntrue cancelled true completed\n"
    );
}

#[test]
fn rejected_cross_group_sealed_and_duplicate_edges_cannot_mutate_plans() {
    for (i, rule) in [
        "parallel {const c=make(q);after(c,a)}",
        "runPlan();const c=make(q);after(c,b)",
        "submit(q,buffer(1));after(a,startScan(q))",
        "after(a,b);after(a,b)",
    ]
    .into_iter()
    .enumerate()
    {
        let out = checked(
            &format!("wait-group-{i}"),
            &format!("parallel {{const a=make(q);const b=make(q);{rule}}}"),
        );
        failure(
            out,
            if i == 3 {
                "worker already has a dependency rule"
            } else {
                "dependencies require workers in the same open plan"
            },
        );
    }
}

#[test]
fn cancelled_prerequisite_releases_dependents_without_consuming_results() {
    let out = checked(
        "wait-stop",
        r#"
fn value(x:i32):i32=>x+37
parallel all {
 const a=make(q);submit(q,buffer(1));const b=planMap(q,value);
 after(b,a);print(requestStop(a),join(a),joined(b));
 print(read(borrowRead(resultBuffer(b)),0),joined(b),runPlan());
 resultBuffer(b)
}
"#,
    );
    assert_eq!(out.stdout, b"true cancelled false\n37 true false\n");
    failure(out, "worker result already taken");
}

#[test]
fn failure_policy_decides_whether_a_dependent_runs() {
    for (mode, end) in [("parallel", "cancelled"), ("parallel all", "completed")] {
        let out = checked(
            if mode == "parallel" {
                "wait-fast"
            } else {
                "wait-all"
            },
            &format!(
                r#"
fn bad(x:i32):i32=>1%x
{mode} {{const a=make(q);submit(q,buffer(1));const b=planMap(q,bad);after(a,b);print(join(a))}}
"#
            ),
        );
        assert_eq!(out.stdout, format!("{end}\n").as_bytes());
        failure(out, &format!("{mode}: #2: worker remainder by zero"));
    }
}

#[test]
fn group_stop_and_expiry_wake_unreleased_dependencies() {
    for (i, (trigger, state, cause)) in [
        ("setDeadline(0)", "expired", "task group deadline exceeded"),
        ("cancelGroup()", "cancelled", "task group cancelled"),
    ]
    .into_iter()
    .enumerate()
    {
        let out = checked(
            &format!("wait-cancel-{i}"),
            &format!(
                "parallel {{const a=make(q);const b=make(q);after(b,a);print({trigger},join(a),joinFor(b,60000))}}"
            ),
        );
        assert_eq!(out.stdout, format!("true {state} {state}\n").as_bytes());
        failure(out, cause);
    }
}

#[test]
fn deferred_rules_run_before_implicit_release_on_return_and_error() {
    let out = checked(
        "wait-defer",
        r#"
fn launch(q){parallel {const a=make(q);const b=make(q);defer after(b,a);return b}}
const w=launch(q);print(joined(w),join(w));errdefer print("outer");
parallel {const a=make(q);const b=make(q);defer after(b,a);defer after(a,b);print(7%0)}
"#,
    );
    assert_eq!(out.stdout, b"true completed\nouter\n");
    failure(out, "remainder by zero");
}

#[test]
fn imported_plan_alias_preserves_kernel_and_argument_order() {
    let p = Project::new("wait-module");
    p.write(
        "lib.jx",
        r#"import {planMap as prepare,afterBoth as link} from 'std.task'
fn scale(x:i32):i32=>x+9
fn gain(x:i32):i32{const y=scale(x);return y*2}
export fn schedule(q){return prepare(q,gain)}
fn see(w,n:i32){print(n);return w}
export fn connect(a,b,c){return link(see(a,1),see(b,2),see(c,3))}"#,
    );
    p.write("main.jx",&format!("{IMPORT}import {{schedule,connect}} from './lib'\n{PREPARE}parallel {{const a=make(q);const b=make(q);submit(q,buffer(1));const c=schedule(q);print(connect(c,b,a),read(borrowRead(resultBuffer(c)),0))}}"));
    assert_eq!(success(p.backends()), "1\n2\n3\ntrue 18\n");
}

#[test]
fn plan_arguments_require_real_workers_and_closed_functions() {
    let p = Project::new("wait-types");
    for (expr, error) in [
        ("planScan(1)", "planScan expects a task slot"),
        ("planMap(slot())", "planMap expects two arguments"),
        (
            "const y=1;fn f(x:i32):i32=>x+y;planMap(slot(),f)",
            "planMap requires a named, closed",
        ),
        ("after(1,2)", "after expects two worker handles"),
        (
            "afterEither(1,2,3)",
            "afterEither expects three worker handles",
        ),
        ("runPlan(0)", "runPlan expects no arguments"),
    ] {
        failure(p.run(&format!("{IMPORT}{expr}")), error);
        p.rejects_build(error);
    }
    failure(
        checked("wait-outside", "make(q)"),
        "planScan requires a parallel",
    );
}

#[test]
fn repl_rejects_cycle_then_reuses_slot_in_a_fresh_group() {
    let mut child = Command::new(JX)
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(format!("{IMPORT}{PREPARE}{}",r#"parallel {const a=make(q);after(a,a)}
fn f(x:i32):i32=>x+3
parallel {submit(q,buffer(1));const w=planMap(q,f);print(runPlan(),read(borrowRead(resultBuffer(w)),0))}
.exit
"#).as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.stdout, b"true 3\n", "{err}");
    assert!(
        out.status.success()
            && err.contains("task dependency deadlock")
            && err.lines().count() == 1,
        "{err}"
    );
}
