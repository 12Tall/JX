use super::*;

const IMPORT: &str = "import {buffer,borrowRead,borrowWrite,write,read,release,close,state,transfer} from 'std.resource'\nimport {slot,submit,status,pending,receive,planScan,planMap,startScan,startMap,after,afterBoth,afterEither,join,joinFor,joined,resultBuffer,requestStop,setDeadline,cancelGroup,runPlan} from 'std.task'\n";
const HELPERS: &str = "fn make(q){submit(q,buffer(8));return planScan(q)}\nconst q=slot()\n";
fn checked(name: &str, body: &str) -> Output {
    let p = Project::new(name);
    p.write("main.jx", &format!("{IMPORT}{body}"));
    let out = p.backends();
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
    assert_eq!(success(p.backends()), output);
    success(p.jx(&["check", "main.jx", "--explain"]));
    success(p.jx(&["fmt", "main.jx", "--write"]));
    assert_eq!(success(p.backends()), output);
}

#[test]
fn read_scan_example_preserves_shared_input_and_separate_results() {
    let p = Project::new("read-scan-example");
    p.write("main.jx", include_str!("../../examples/read_scan.jx"));
    let expected = "completed false\n99 3 10\n";
    assert_eq!(success(p.backends()), expected);
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        expected
    );
}

#[test]
fn borrowed_scan_keeps_aliases_read_only_until_the_last_join() {
    let out = checked(
        "read-scan-alias",
        r#"
import {planReadScan as scan} from 'std.task'
const q=slot();const source=buffer(65537);const alias=[source];
write(borrowWrite(source),0,5);write(borrowWrite(source),65536,-2);
const local=borrowRead(alias[0]);
parallel all {
 const a=scan(source);const b=scan(alias[0]);const c=scan(source);const d=scan(alias[0]);
 print(read(local,0),release(local),status(submit(q,alias[0])));
 print(joinFor(a,60000),join(b),join(c),status(submit(q,source)));
 print(read(borrowRead(resultBuffer(d)),65536),status(submit(q,alias[0])));
 print(read(borrowRead(receive(q)),65536),read(borrowRead(resultBuffer(a)),0))
}"#,
    );
    assert_eq!(
        success(out),
        "5 true borrowed\ncompleted completed completed borrowed\n3 queued\n-2 5\n"
    );
}

#[test]
fn borrowed_scan_rejects_writers_and_returns_permissions_on_errors() {
    for (name, action, error) in [
        (
            "read-scan-writer",
            "const w=borrowWrite(b);defer release(w);scan(b)",
            "buffer borrow conflict",
        ),
        (
            "read-scan-conflict",
            "scan(b);borrowWrite(b)",
            "buffer borrow conflict",
        ),
        (
            "read-scan-failed",
            "write(borrowWrite(b),0,2147483647);write(borrowWrite(b),1,1);join(scan(b))",
            "worker i32 overflow",
        ),
        (
            "read-scan-expiry",
            "scan(b);setDeadline(0)",
            "task group deadline exceeded",
        ),
    ] {
        let out = checked(
            name,
            &format!(
                r#"
import {{planReadScan as scan}} from 'std.task'
const b=buffer(2);const q=slot();errdefer report(q,b);
fn report(q,b){{print(status(submit(q,b)));return 0}}
parallel all {{{action}}}"#
            ),
        );
        assert_eq!(out.stdout, b"queued\n", "{name}");
        failure(out, error);
    }
}

#[test]
fn write_map_example_uses_adjacent_partitions_and_keeps_the_buffer() {
    let p = Project::new("write-map-example");
    p.write("main.jx", include_str!("../../examples/write_map.jx"));
    let expected = "completed completed\n2 6 -4 -6\n";
    assert_eq!(success(p.backends()), expected);
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        expected
    );
}

#[test]
fn partitioned_maps_respect_evaluation_order_and_wait_for_the_last_alias() {
    let out = checked(
        "write-map-alias",
        r#"
import {planWriteMap as map} from 'std.task'
fn add(x:i32):i32=>x+5
fn mark(b){print(0);return b}
fn bound(x:i32):i32{print(x);return x}
const b=buffer(131075);const aliases=[b];const q=slot();
write(borrowWrite(b),65537,9)
parallel all {
 const left=map(mark(b),bound(1),bound(65538),add)
 const right=map(aliases[0],65538,131075,add)
 after(right,left)
 print(joinFor(right,60000),status(submit(q,b)),join(left))
 const all=map(b,0,131075,add);print(join(all),joinFor(right,0))
}
print(status(submit(q,b)))
const r=borrowRead(receive(q));print(read(r,0),read(r,1),read(r,65537),read(r,65538),read(r,131074))
"#,
    );
    assert_eq!(
        success(out),
        "0\n1\n65538\ncompleted borrowed completed\ncompleted completed\nqueued\n5 10 19 10 10\n"
    );
}

#[test]
fn partitioned_maps_reject_overlap_and_never_publish_partial_output() {
    for (name, action, error, expected) in [
        (
            "overlap",
            "map(b,1,3,add);map(alias[0],2,4,add)",
            "overlapping buffer write ranges",
            "1 2 3 4\n",
        ),
        (
            "read",
            "map(b,1,3,add);scan(alias[0])",
            "buffer borrow conflict",
            "1 2 3 4\n",
        ),
        (
            "writer",
            "const w=borrowWrite(b);defer release(w);map(b,1,3,add)",
            "buffer borrow conflict",
            "1 2 3 4\n",
        ),
        (
            "bounds",
            "map(b,0,5,add)",
            "buffer write range out of bounds",
            "1 2 3 4\n",
        ),
        (
            "rollback",
            "map(b,0,2,add);map(b,2,4,fail)",
            "worker remainder by zero",
            "6 7 3 4\n",
        ),
        (
            "result",
            "resultBuffer(map(b,1,3,add))",
            "planWriteMap writes back to its input",
            "1 7 8 4\n",
        ),
    ] {
        let out = checked(
            &format!("write-map-{name}"),
            &format!(
                r#"
import {{planWriteMap as map,planReadScan as scan}} from 'std.task'
fn add(x:i32):i32=>x+5
fn fail(x:i32):i32=>10%(4-x)
fn inspect(b){{const r=borrowRead(b);print(read(r,0),read(r,1),read(r,2),read(r,3));return 0}}
const b=buffer(4);const alias=[b];errdefer inspect(b)
for i in 0..4 {{write(borrowWrite(b),i,i+1)}}
parallel all {{{action}}}
"#
            ),
        );
        assert_eq!(out.stdout, expected.as_bytes(), "{name}");
        failure(out, error);
    }
}

#[test]
fn write_map_checks_arity_types_and_closed_kernels() {
    let p = Project::new("write-map-types");
    for (action, error) in [
        ("map(b,0,1)", "planWriteMap expects four arguments"),
        ("map(b,0,true,add)", "planWriteMap expects a buffer"),
        (
            "const y=1;fn f(x:i32):i32=>x+y;map(b,0,1,f)",
            "planWriteMap requires a named, closed",
        ),
    ] {
        failure(p.run(&format!("{IMPORT}import {{planWriteMap as map}} from 'std.task'\nfn add(x:i32):i32=>x+5\nconst b=buffer(1);{action}")),error);
        p.rejects_build(error);
    }
}

#[test]
fn mixed_range_example_scans_relative_to_each_start_and_writes_only_the_left() {
    let out = checked(
        "mixed-ranges",
        r#"
import {planRangeScan as scan,planWriteMap as map} from 'std.task'
fn add(x:i32):i32=>x+2
fn mark(x:i32):i32{print(x);return x}
const b=buffer(65540);const q=slot();const alias=[b]
write(borrowWrite(b),2,8);write(borrowWrite(b),65539,-3)
parallel all {
 const r=scan(alias[0],mark(2),mark(65540));const w=map(b,0,2,add)
 const empty=scan(b,1,1);after(r,w)
 print(join(w),join(empty),status(submit(q,b)))
 const s=resultBuffer(r);print(read(borrowRead(s),0),read(borrowRead(s),65537))
 print(status(submit(q,b)),read(borrowRead(receive(q)),0))
}"#,
    );
    assert_eq!(
        success(out),
        "2\n65540\ncompleted completed borrowed\n8 5\nqueued 2\n"
    );
    let p = Project::new("mixed-range-example");
    p.write("main.jx", include_str!("../../examples/mixed_ranges.jx"));
    assert_eq!(success(p.backends()), "15 11\n6 4\n");
}

#[test]
fn mixed_ranges_reject_conflicts_in_both_orders_and_release_on_unwind() {
    for (name, action, error) in [
        ("bounds", "scan(b,-1,1)", "buffer read range out of bounds"),
        ("reverse", "scan(b,2,1)", "buffer read range out of bounds"),
        ("end", "scan(b,1,5)", "buffer read range out of bounds"),
        (
            "reader",
            "scan(b,1,3);map(alias[0],2,4,add)",
            "buffer borrow conflict",
        ),
        (
            "writer",
            "map(b,0,2,add);parallel {scan(alias[0],1,4)}",
            "buffer borrow conflict",
        ),
        (
            "whole",
            "scan(b,1,3);borrowWrite(alias[0])",
            "buffer borrow conflict",
        ),
    ] {
        let out = checked(
            &format!("mixed-{name}"),
            &format!(
                r#"
import {{planRangeScan as scan,planWriteMap as map}} from 'std.task'
fn add(x:i32):i32=>x+2
fn inspect(b){{print(read(borrowWrite(b),0));return 0}}
const b=buffer(4);const alias=[b];errdefer inspect(b)
parallel all {{{action}}}"#
            ),
        );
        assert_eq!(out.stdout, b"0\n", "{name}");
        failure(out, error);
    }
}

#[test]
fn checked_vector_blocks_preserve_offsets_tails_and_sequential_errors() {
    let out = checked(
        "vector-blocks",
        r#"
import {planWriteMap,planRangeScan} from 'std.task'
fn inc(x:i32):i32=>3+x
fn flip(x:i32):i32=>x^7
fn scale(x:i32):i32=>-2*x
fn sub(x:i32):i32=>9-x
const b=buffer(4134)
write(borrowWrite(b),0,77);write(borrowWrite(b),4133,91)
parallel all {
 join(planWriteMap(b,1,4133,inc))
 join(planWriteMap(b,1,4133,scale))
 const a=resultBuffer(planRangeScan(b,1,4133))
 print(read(borrowRead(a),4095),read(borrowRead(a),4131))
 const q=slot();submit(q,b)
 const c=resultBuffer(planMap(q,flip));submit(q,c)
 const d=resultBuffer(startMap(q,sub));submit(q,d)
 const e=resultBuffer(startScan(q))
 print(read(borrowRead(e),0),read(borrowRead(e),4131),read(borrowRead(e),4133))
}"#,
    );
    assert_eq!(success(out), "-24576 -24792\n-65 49507 49436\n");
    for (name, action, error) in [
        (
            "scan",
            "join(planRangeScan(b,1,4133))",
            "worker i32 overflow",
        ),
        (
            "write",
            "join(planWriteMap(b,1,4133,inc))",
            "worker i32 overflow",
        ),
        (
            "ordered",
            "join(planWriteMap(b,1,4133,branch))",
            "worker remainder by zero",
        ),
    ] {
        let out = checked(
            &format!("vector-error-{name}"),
            &format!(
                r#"
import {{planRangeScan,planWriteMap}} from 'std.task'
fn inc(x:i32):i32=>x+1
fn branch(x:i32):i32=>x==0 ? 1%x : x+1
const b=buffer(4134)
write(borrowWrite(b),4096,2147483647);write(borrowWrite(b),4097,1);write(borrowWrite(b),4098,-1)
fn observe(b){{const r=borrowRead(b);print(read(r,1),read(r,4096),read(r,4097));return true}}
defer observe(b)
parallel {{ {action} }}"#
            ),
        );
        assert_eq!(out.stdout, b"0 2147483647 1\n");
        failure(out, error);
    }
}

#[test]
fn compound_vector_maps_preserve_selected_branches_and_checked_intermediates() {
    let out = checked(
        "compound-maps",
        r#"
import {planWriteMap} from 'std.task'
fn scale(x:i32):i32=>7+(-3*x)
fn clip(x:i32):i32=>x < -10 ? -10 : (x > 11 ? 11 : x)
fn magnitude(x:i32):i32=>x < 0 ? -x : x
fn square(x:i32):i32=>x*x
fn crossed(x:i32):i32=>x < 20 ? 20 : (x > 10 ? 10 : x)
const b=buffer(4132)
write(borrowWrite(b),0,-7);write(borrowWrite(b),4096,9);write(borrowWrite(b),4131,-1)
parallel all {
 join(planWriteMap(b,0,4132,scale));join(planWriteMap(b,0,4132,clip))
 join(planWriteMap(b,0,4132,magnitude));join(planWriteMap(b,0,4132,square))
 print(read(borrowRead(b),0),read(borrowRead(b),4096),read(borrowRead(b),4131))
 write(borrowWrite(b),99,0);join(planWriteMap(b,0,4132,crossed))
 print(read(borrowRead(b),0),read(borrowRead(b),99))
}"#,
    );
    assert_eq!(success(out), "121 100 100\n10 20\n");
    for (name, value, expr) in [
        ("intermediate", "1073741824", "x*2-1"),
        ("addition", "1073741823", "2*x+2"),
        ("square", "-46341", "x*x"),
        ("abs", "-2147483647-1", "x<0 ? -x : x"),
    ] {
        let out = checked(
            &format!("compound-{name}"),
            &format!(
                r#"
import {{planWriteMap}} from 'std.task'
fn f(x:i32):i32=>{expr}
const b=buffer(4132)
write(borrowWrite(b),0,-9);write(borrowWrite(b),4127,{value})
fn report(b){{print(read(borrowRead(b),0));return true}}
defer report(b)
parallel {{ join(planWriteMap(b,0,4132,f)) }}"#
            ),
        );
        assert_eq!(out.stdout, b"-9\n");
        failure(out, "worker i32 overflow");
    }
}

#[test]
fn reused_scratch_preserves_held_results_transfers_and_nested_groups() {
    let out = checked(
        "scratch-loans",
        r#"
import {planRangeScan as scan,planWriteMap as map} from 'std.task'
fn inc(x:i32):i32=>x+1
const n=4097;const b=buffer(n);const q=slot()
write(borrowWrite(b),0,7)
parallel all {
 const held=resultBuffer(scan(b,0,n));const r=borrowRead(held)
 const moved=resultBuffer(scan(b,0,n));print(close(held),status(submit(q,moved)))
 for i in 0..8 {
    const a=resultBuffer(scan(b,0,n));close(a)
    parallel {map(b,0,n,inc)}
    const s=resultBuffer(scan(b,0,n));const check=borrowRead(s)
    if read(check,n-1)!=7+(i+1)*n {print("stale")}
    release(check);close(s)
 }
 print(read(r,n-1),release(r),state(held),read(borrowRead(receive(q)),n-1))
}
print(read(borrowRead(b),0),read(borrowRead(b),n-1))"#,
    );
    assert_eq!(success(out), "false queued\n7 true closed 7\n15 8\n");
}

#[test]
fn recycled_output_is_never_input_to_other_buffers_or_scalar_tails() {
    let out = checked(
        "recycled-output",
        r#"
import {planRangeScan as scan,planWriteMap as map} from 'std.task'
fn marker(x:i32):i32=>x+76543
fn choose(x:i32):i32=>x==0 ? 13 : x%17
const n=8199;const a=buffer(n);const b=buffer(n+2)
write(borrowWrite(b),0,101);write(borrowWrite(b),n+1,202)
parallel all {
 join(map(a,0,n,marker))
 const zero=resultBuffer(scan(b,1,n+1));const r=borrowRead(zero)
 let bad=0
 for i in 0..n {if read(r,i)!=0 {bad++}}
 print(bad,release(r),close(zero))
 const seed=resultBuffer(scan(a,0,n));close(seed)
 join(map(b,1,n+1,choose))
 const sums=resultBuffer(scan(b,1,n+1));const s=borrowRead(sums)
 for i in 0..n {if read(s,i)!=(i+1)*13 {bad++}}
 print(bad,read(s,n-1),release(s),close(sums))
}
const x=borrowRead(b);print(read(x,0),read(x,1),read(x,n),read(x,n+1))"#,
    );
    assert_eq!(
        success(out),
        "0 true true\n0 106587 true true\n101 13 13 202\n"
    );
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
fn large_fanout_preserves_range_ownership_until_last_confirmation() {
    let out = checked(
        "large-fanout",
        r#"
import {planRangeScan,planWriteMap} from 'std.task'
fn inc(x:i32):i32=>x+1
const b=buffer(524289);const q=slot()
parallel all {
 const gate=planRangeScan(b,524288,524289)
 const a=planWriteMap(b,0,65536,inc);const c=planWriteMap(b,65536,131072,inc)
 const d=planWriteMap(b,131072,196608,inc);const e=planWriteMap(b,196608,262144,inc)
 const f=planWriteMap(b,262144,327680,inc);const g=planWriteMap(b,327680,393216,inc)
 const h=planWriteMap(b,393216,458752,inc);const i=planWriteMap(b,458752,524288,inc)
 after(a,gate);after(c,gate);after(d,gate);after(e,gate)
 after(f,gate);after(g,gate);after(h,gate);after(i,gate)
 print(runPlan(),joinFor(i,60000),join(i),status(submit(q,b)))
}
const r=borrowRead(b);let total=0
for i in 0..8 {total+=read(r,i*65536)+read(r,i*65536+65535)}
print(total,read(r,524288))
"#,
    );
    assert_eq!(success(out), "true completed completed borrowed\n16 0\n");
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
