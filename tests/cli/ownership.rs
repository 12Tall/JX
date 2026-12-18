use super::*;

const IMPORT: &str = "import {buffer,borrowRead,borrowWrite,read,write,release,close,tryClose,state,transfer,tryTransfer} from 'std.resource'\n";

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
fn publication_example_keeps_old_cleanup_away_from_new_owner() {
    let p = Project::new("own-example");
    p.write("main.jx", include_str!("../../examples/ownership.jx"));
    let expected = "true open\ntransferred false open\n42\n";
    assert_eq!(success(p.backends()), expected);
    success(p.jx(&["check", "main.jx", "--explain"]));
    assert!(!success(p.jx(&["fmt", "main.jx", "--types"])).contains("unavailable"));
    success(p.jx(&["fmt", "main.jx", "--write"]));
    assert_eq!(success(p.backends()), expected);
}

#[test]
fn generations_revoke_all_aliases_without_changing_contents() {
    let p = Project::new("own-generations");
    let out = checked(
        &p,
        r#"
const a=buffer(3);const copies=[[a,a]];
const w=borrowWrite(a);write(w,0,-2147483648);write(w,2,2147483647);release(w);
const b=transfer(copies[0][1]);const c=tryTransfer(b);
print(a==copies[0][0],a==b,b==c,a==c,state(copies[0][1]),state(b),state(c));
print(close(a),tryClose(b),tryTransfer(a)==a,tryTransfer(b)==b);
const r=borrowRead(c);print(read(r,0),read(r,1),read(r,2),release(w));
print(close(c),state(c),tryTransfer(c)==c,release(r),state(c));
print(state(a),state(b),close(b),close(c),tryTransfer(c)==c);
"#,
    );
    assert_eq!(
        success(out),
        "true false false false transferred transferred open\nfalse false true true\n-2147483648 0 2147483647 false\nfalse closing true true closed\ntransferred transferred false true true\n"
    );
}

#[test]
fn rejected_attempts_preserve_all_admissions_for_retry() {
    let p = Project::new("own-retry");
    let out = checked(
        &p,
        r#"
const b=buffer(1);const a=borrowRead(b);const c=borrowRead(b);
print(tryTransfer(b)==b,release(a),tryTransfer(b)==b,state(b),read(c,0));
release(c);const w=borrowWrite(b);const failed=tryTransfer(b);
print(failed==b,write(w,0,77),release(w));
const next=tryTransfer(failed);print(next!=b,state(b),read(borrowRead(next),0));
print(close(next));
"#,
    );
    assert_eq!(
        success(out),
        "true true true open 0\ntrue 77 true\ntrue transferred 77\ntrue\n"
    );
}

#[test]
fn strict_rejection_checks_phase_before_access_and_preserves_cleanup() {
    let p = Project::new("own-reject");
    for (setup, phase, message) in [
        (
            "const r=borrowRead(b);",
            "open",
            "cannot transfer a borrowed buffer",
        ),
        (
            "const w=borrowWrite(b);",
            "open",
            "cannot transfer a borrowed buffer",
        ),
        (
            "const w=borrowWrite(b);close(b);",
            "closing",
            "buffer is closing",
        ),
        ("close(b);", "closed", "buffer is closed"),
        (
            "const next=transfer(b);",
            "transferred",
            "buffer ownership transferred",
        ),
    ] {
        let out = checked(
            &p,
            &format!(
                r#"
fn observe(x):bool {{print(state(x),close(x));return true;}}
const b=buffer(1);{setup}errdefer observe(b);print(transfer(b));
"#
            ),
        );
        let done = phase == "closed";
        assert_eq!(out.stdout, format!("{phase} {done}\n").as_bytes());
        failure(out, message);
    }
}

#[test]
fn stale_reads_writes_and_second_moves_fail_after_successor_closes() {
    let p = Project::new("own-stale");
    for operation in ["borrowRead", "borrowWrite", "transfer"] {
        for close in ["", "close(next);"] {
            let out = checked(
                &p,
                &format!(
                    "const b=buffer(0);const arr=[b];const next=transfer(b);{close}{operation}(arr[0]);"
                ),
            );
            failure(out, "buffer ownership transferred");
        }
    }
}

#[test]
fn imported_transfer_aliases_and_module_initializers_share_generations() {
    let p = Project::new("own-import");
    p.write(
        "handoff.jx",
        r#"
import {buffer,transfer as send,close as finish,borrowWrite,write,release} from 'std.resource'
export const source=buffer(1);defer finish(source);
export fn forward(x){defer finish(x);return send(x);}
{const w=borrowWrite(source);defer release(w);write(w,0,123);}
export const published=forward(source);
"#,
    );
    let out = checked(
        &p,
        r#"
import {source,published as b,forward} from './handoff'
print(state(source),state(b));const next=forward(b);defer close(next);
print(state(b),read(borrowRead(next),0),state(next));
"#,
    );
    assert_eq!(success(out), "transferred open\ntransferred 123 open\n");
}

#[test]
fn argument_order_and_cleanup_capture_select_the_actual_generation() {
    let p = Project::new("own-order");
    let out = checked(
        &p,
        r#"
fn mark(x,n:i32){print(n,state(x));return x;}
fn report(x):bool {print(state(x),close(x));return true;}
let b=buffer(0);const original=b;const box=[b];
{
    defer report(box[0]);defer close(b);
    b=transfer(mark(b,1));box[0]=b;
    defer report(b);defer close(transfer(mark(b,2)));
    print(state(original),state(box[0]));
}
const current=buffer(1);
print(state(current),transfer(current)==mark(current,3),state(current));
"#,
    );
    assert_eq!(
        success(out),
        "1 open\n2 open\ntransferred transferred\ntransferred false\ntransferred false\n3 transferred\nopen false transferred\n"
    );
}

#[test]
fn failed_cleanup_does_not_rollback_a_committed_transfer_or_mask_first_error() {
    let p = Project::new("own-fail");
    for (tail, reason) in [
        ("", "buffer ownership transferred"),
        ("print(3%0);", "remainder by zero"),
    ] {
        let out = checked(
            &p,
            &format!(
                r#"
fn show(x):bool {{print(state(x));return true;}}
const src=buffer(1);
errdefer show(src);defer close(src);
const dst=transfer(src);errdefer show(dst);errdefer close(dst);
defer transfer(src);{tail}
"#
            ),
        );
        assert_eq!(out.stdout, b"closed\ntransferred\n");
        failure(out, reason);
    }
}

#[test]
fn cleanup_held_leases_block_handoff_until_the_last_alias_drops() {
    let p = Project::new("own-capture");
    let out = checked(
        &p,
        r#"
fn attempt(b):bool{const next=tryTransfer(b);print(b==next,state(b));return true;}
const b=buffer(1);
{defer attempt(b);errdefer release(borrowRead(b));defer attempt(b);}
const c=buffer(1);
{defer attempt(c);defer release(borrowWrite(c));defer attempt(c);}
print(state(b),state(c));
"#,
    );
    assert_eq!(
        success(out),
        "true open\nfalse transferred\ntrue open\nfalse transferred\ntransferred transferred\n"
    );
}

#[test]
fn bounded_tail_relay_passes_one_generation_per_step() {
    let p = Project::new("own-relay");
    let out = checked(
        &p,
        r#"
fn relay(x,n:i32){
    if n==0 {return x;}
    {const l=borrowWrite(x);defer release(l);write(l,0,read(l,0)+1);}
    return relay(transfer(x),n-1);
}
const first=buffer(1);const last=relay(first,20000);
print(state(first),read(borrowRead(last),0),close(last));
"#,
    );
    assert_eq!(success(out), "transferred 20000 true\n");
}

#[test]
fn transfer_only_accepts_a_single_managed_buffer() {
    let p = Project::new("own-type");
    for (body, error) in [
        ("transfer()", "transfer expects one argument"),
        ("tryTransfer(1,2)", "tryTransfer expects one argument"),
        (
            "transfer(borrowRead(buffer(1)))",
            "transfer expects a buffer",
        ),
        ("tryTransfer([1])", "tryTransfer expects a buffer"),
        ("{let x=1;const q=&x;transfer(q);}", "scoped borrow"),
    ] {
        failure(p.run(&format!("{IMPORT}{body}")), error);
        p.rejects_build(error);
    }
}

#[test]
fn repl_rolls_back_bindings_not_successful_handoffs() {
    let p = Project::new("own-repl");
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
            br#"import {buffer,borrowWrite,write,read,release,state,close} from 'std.resource'
const a=buffer(1)
const w=borrowWrite(a)
import {transfer} from 'std.resource';const dest=transfer(a)
print(state(a),write(w,0,8),release(w))
import {transfer} from 'std.resource';const dest=transfer(a);errdefer close(dest);print(1%0)
print(state(a),close(a))
import {transfer} from 'std.resource';const dest=transfer(buffer(0));print(state(dest))
.exit
"#,
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success());
    assert_eq!(
        out.stdout, b"open 8 true\ntransferred false\nopen\n",
        "{err}"
    );
    assert_eq!(err.lines().count(), 2, "{err}");
    assert!(err.contains("cannot transfer a borrowed buffer") && err.contains("remainder by zero"));
}
