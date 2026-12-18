use super::*;

const IMPORT: &str = "import {buffer,borrowRead,borrowWrite,read,write,release,close,tryClose,state} from 'std.resource'\n";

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
fn example_and_opaque_types_survive_formatting() {
    let p = Project::new("resource-example");
    p.write("main.jx", include_str!("../../examples/resources.jx"));
    let expected = "false open\nfalse closing\n42\nclosed\n";
    assert_eq!(success(p.backends()), expected);
    success(p.jx(&["check", "main.jx", "--explain"]));
    let hints = success(p.jx(&["fmt", "main.jx", "--types"]));
    assert!(!hints.contains("unavailable") && !hints.contains(": buffer"));
    success(p.jx(&["fmt", "main.jx", "--write"]));
    assert_eq!(success(p.backends()), expected);
}

#[test]
fn aliases_share_close_but_not_independent_read_admissions() {
    let p = Project::new("resource-alias");
    let out = checked(
        &p,
        r#"
const b=buffer(2); const alias=b;
const w=borrowWrite(alias);print(read(w,0),write(w,1,-17),release(w));
const a=borrowRead(b);const copy=[a];print(tryClose(alias),state(b));
const c=borrowRead(alias);
print(b,alias==b,b==buffer(2),a==c,a==copy[0],copy,a==b,String(a));
print(close(b),close(alias),tryClose(b),state(alias));
print(release(copy[0]),release(a),state(b),read(c,1));
print(release(c),state(b),close(b),tryClose(alias));
"#,
    );
    assert_eq!(
        success(out),
        "0 -17 true\nfalse open\n<buffer> true false false true [<lease>] false <lease>\nfalse false false closing\ntrue false closing -17\ntrue closed true true\n"
    );
}

#[test]
fn invalid_admissions_released_access_and_bounds_are_checked() {
    let p = Project::new("resource-invalid");
    for (body, message) in [
        ("buffer(-1)", "buffer size must be in"),
        ("buffer(1048577)", "buffer size must be in"),
        (
            "read(borrowRead(buffer(0)),0)",
            "buffer index out of bounds",
        ),
        ("write(borrowWrite(b),-1,3)", "buffer index out of bounds"),
        ("read(borrowRead(b),1)", "buffer index out of bounds"),
        ("write(borrowRead(b),0,1)", "buffer lease is read-only"),
        (
            "const l=borrowRead(b);borrowWrite(b)",
            "buffer borrow conflict",
        ),
        (
            "const l=borrowWrite(b);borrowRead(b)",
            "buffer borrow conflict",
        ),
        (
            "const l=borrowWrite(b);borrowWrite(b)",
            "buffer borrow conflict",
        ),
        (
            "const l=borrowWrite(b);close(b);borrowRead(b)",
            "buffer is closing",
        ),
        ("close(b);borrowWrite(b)", "buffer is closed"),
        (
            "const l=borrowWrite(b);const a=l;release(l);write(a,0,9)",
            "buffer lease already released",
        ),
        (
            "const l=borrowRead(b);release(l);const t=borrowWrite(b);read(l,0)",
            "buffer lease already released",
        ),
    ] {
        let out = checked(&p, &format!("const b=buffer(1);{body}"));
        failure(out, message);
    }
}

#[test]
fn arguments_are_evaluated_once_before_checking_revocation() {
    let p = Project::new("resource-args");
    let out = checked(
        &p,
        r#"
fn first(x){print(1);return x;}
fn second(x):i32 {print(2,release(x));return -1;}
fn third():i32 {print(3);return 11;}
const b=buffer(1);const l=borrowWrite(b);
write(first(l),second(l),third());
"#,
    );
    assert_eq!(out.stdout, b"1\n2 true\n3\n");
    failure(out, "buffer lease already released");
}

#[test]
fn deferred_builtin_aliases_capture_original_values_across_modules() {
    let p = Project::new("resource-modules");
    p.write(
        "pool.jx",
        r#"
import {buffer,borrowWrite,close as stop,release as give,write} from 'std.resource'
export const old=buffer(1);defer stop(old);
export fn create()=>buffer(1)
export fn fill(x):i32 {const w=borrowWrite(x);defer give(w);return write(w,0,42);}
"#,
    );
    let out = checked(
        &p,
        r#"
import {old,create,fill} from './pool'
let x=create();const a=x;
{defer close(x);defer close(a);print(fill(a));x=create();const l=borrowRead(a);defer release(l);print(read(l,0));}
print(state(old),state(a),state(x));
{const l=borrowWrite(x);defer release(l);defer close(x);defer write(l,0,5);}
print(state(x));
"#,
    );
    assert_eq!(success(out), "42\n42\nclosed closed open\nclosed\n");
}

#[test]
fn failed_deferred_access_keeps_first_error_and_continues_release() {
    let p = Project::new("resource-unwind");
    for (tail, error) in [
        ("", "buffer lease is read-only"),
        ("print(3%0);", "remainder by zero"),
    ] {
        let out = checked(
            &p,
            &format!(
                r#"
fn inspect(x):i32 {{ print(state(x));return 0; }}
fn run(x):i32 {{
    const l=borrowRead(x);
    errdefer inspect(x);defer release(l);defer inspect(x);errdefer close(x);
    defer write(l,0,7);{tail}return 0;
}}
const b=buffer(1);defer inspect(b);run(b);
"#
            ),
        );
        assert_eq!(out.stdout, b"closing\nclosed\nclosed\n");
        failure(out, error);
    }
}

#[test]
fn last_alias_drop_interleaves_with_lexical_cleanup_even_on_error() {
    let p = Project::new("resource-drop");
    for tail in ["return 1;", "return 1%0;"] {
        let out = checked(
            &p,
            &format!(
                r#"
fn poll(x):i32 {{print(state(x));return 0;}}
fn work(x):i32 {{defer poll(x);const a=[borrowRead(x)];close(x);defer poll(x);{tail}}}
const b=buffer(0);work(b);
"#
            ),
        );
        assert_eq!(out.stdout, b"closing\nclosed\n");
        if tail.contains('%') {
            failure(out, "remainder by zero");
        } else {
            success(out);
        }
    }
}

#[test]
fn temporary_leases_end_at_consumption_and_tail_frames_release_locals() {
    let p = Project::new("resource-temporaries");
    let out = checked(
        &p,
        r#"
fn end(x):bool=>tryClose(x)
fn tail(x):bool {const l=borrowRead(x);return end(x);}
fn ordinary(x):bool {const l=borrowRead(x);defer release(l);return end(x);}
fn loopTail(x,n:i32):bool {const l=borrowWrite(x);return n==0 ? end(x) : loopTail(x,n-1);}
const a=buffer(1);print(read(borrowRead(a),0),tryClose(a));
const b=buffer(1);print(borrowRead(b)==borrowRead(b),tryClose(b));
const c=buffer(1);print(String(borrowRead(c)),tryClose(c));
const d=buffer(1);print([borrowRead(d)].length,tryClose(d));
const e=buffer(1);print(borrowRead(e),tryClose(e));print(tryClose(e));
print(tail(buffer(1)),ordinary(buffer(1)),loopTail(buffer(1),20000));
"#,
    );
    assert_eq!(
        success(out),
        "0 true\nfalse true\n<lease> true\n1 true\n<lease> false\ntrue\ntrue false true\n"
    );
}

#[test]
fn transferred_temporaries_and_replaced_globals_release_the_last_reference() {
    let p = Project::new("resource-take");
    let out = checked(
        &p,
        r#"
import {slot,submit,status} from 'std.task'
fn probe(b):bool=>tryClose(b)
fn f(b,x):bool{return probe(b)}
const a=buffer(1)
print(f(a,borrowRead(a)),tryClose(a))
const b=buffer(1)
print(f(b,[borrowRead(b)]),tryClose(b))
const c=buffer(1)
print(`${borrowRead(c)} ${tryClose(c)}`)
const d=buffer(1)
let l=borrowRead(d)
fn replace(){l=borrowRead(buffer(1));return tryClose(d)}
print(replace(),tryClose(d))
let q=slot()
const ticket=submit(q,buffer(1))
fn reset(){q=slot();return status(ticket)}
print(reset(),status(ticket))
const e=buffer(1);const held=borrowRead(e)
print(f(e,held),release(held),tryClose(e))
"#,
    );
    assert_eq!(
        success(out),
        "true true\ntrue true\n<lease> true\ntrue true\ndiscarded discarded\nfalse true true\n"
    );
}

#[test]
fn tail_lease_lifetime_does_not_depend_on_inference_or_dispatch() {
    let p = Project::new("resource-bridges");
    let out = checked(
        &p,
        r#"
fn probe(x):bool=>tryClose(x)
fn middle(x){const l=borrowRead(x);return probe(x);}
fn outer(x):bool=>middle(x)
const b=buffer(1);
interface Probe { check():bool }
class P : Probe { check():bool=>tryClose(b) }
fn test(p:Probe,l=borrowRead(b)){return p.check();}
const other=buffer(1);
fn next(){print(tryClose(other));return P();}
fn wrap():Probe{const l=borrowRead(other);return next();}
fn iterate(x):bool {
    for item in [borrowRead(x),borrowRead(x)] {return probe(x);}
    return false;
}
fn pass(x,l):bool{return probe(x);}
fn viaArg(x):bool{const l=borrowRead(x);return pass(x,l);}
print(middle(buffer(1)),outer(buffer(1)),test(P()),iterate(buffer(1)),viaArg(buffer(1)));
wrap();
"#,
    );
    assert_eq!(success(out), "true true true true true\ntrue\n");
}

#[test]
fn conditional_tail_bridge_releases_each_iteration_without_growing_the_stack() {
    let p = Project::new("resource-conditional");
    let out = checked(
        &p,
        r#"
const b=buffer(1);
fn step(n:i32){return walk(n);}
fn walk(n:i32):bool {
    const l=borrowWrite(b);
    return n>0 ? (n>1 ? step(n-1) : step(0)) : true;
}
print(walk(20000),tryClose(b));
"#,
    );
    assert_eq!(success(out), "true true\n");
}

#[test]
fn failed_return_keeps_result_through_frame_cleanup_only() {
    let p = Project::new("resource-failed-return");
    let out = checked(
        &p,
        r#"
const b=buffer(1);
fn inspect():bool {print(tryClose(b));return true;}
fn make(){
    errdefer inspect();
    defer read(borrowRead(buffer(1)),2);
    return borrowRead(b);
}
errdefer inspect();make();
"#,
    );
    assert_eq!(out.stdout, b"false\ntrue\n");
    failure(out, "buffer index out of bounds");
}

#[test]
fn managed_values_cannot_be_forged_or_confused_with_scoped_borrows() {
    let p = Project::new("resource-types");
    for (body, error) in [
        ("release(buffer(0))", "release expects a buffer lease"),
        ("close(borrowRead(buffer(1)))", "close expects a buffer"),
        ("read([0],0)", "read expects a buffer lease"),
        ("write(0,1)", "write expects three arguments"),
        ("{let i=1;const p=&i;defer release(p);}", "scoped borrow"),
    ] {
        failure(p.run(&format!("{IMPORT}{body}")), error);
        p.rejects_build(error);
    }
}

#[test]
fn repl_retains_state_and_cleans_up_before_import_rollback() {
    let p = Project::new("resource-repl");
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
            br#"import {buffer,borrowRead,read,state} from 'std.resource'
const b=buffer(1)
const l=borrowRead(b)
import {close,release} from 'std.resource';errdefer close(b);defer release(l);print(2%0)
print(state(b))
print(read(l,0))
import {close,release} from 'std.resource';print(close(b),release(l))
.exit
"#,
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"closed\ntrue false\n", "{err}");
    assert_eq!(err.lines().count(), 2, "{err}");
    assert!(err.contains("remainder by zero") && err.contains("lease already released"));
}
