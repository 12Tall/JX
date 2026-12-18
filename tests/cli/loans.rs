use super::*;

fn rejected(p: &Project, source: &str, reason: &str) {
    p.write("main.jx", source);
    let mut diagnostic = None;
    for args in [
        &["main.jx"][..],
        &["check", "main.jx"],
        &["run", "main.jx", "--check-safety"],
        &["build", "main.jx", "-o", "app"],
        &["build", "main.jx", "--check-safety", "-o", "app"],
    ] {
        let out = p.jx(args);
        assert!(out.stdout.is_empty(), "{source}");
        assert_eq!(
            diagnostic.get_or_insert_with(|| out.stderr.clone()),
            &out.stderr
        );
        failure(out, reason);
        assert!(!p.0.join("app").exists());
    }
}

#[test]
fn inferred_readers_and_exclusive_writes_use_the_original_slot() {
    let p = Project::new("borrow-scalar");
    p.write(
        "main.jx",
        r#"
fn work(n:i32):i32 {
    let x = n
    const r = &x
    const s = &x
    const sum = raw r[0] + raw s[0] + x
    const w = &x
    raw w[0] = sum
    raw w[0]++
    raw w[0] *= 2
    x += 2
    return x
}
{ const x=9; let r=&x;print(raw r[0],work(3)); }
"#,
    );
    assert_eq!(success(p.both()), "9 22\n");
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        "9 22\n"
    );
    rejected(
        &p,
        "print(9);\n{ let x=1;const p=&x;print(x);raw p[0]++; }",
        "exclusive write borrow of 'x' at 2:19",
    );
    rejected(
        &p,
        "{ let x=1;const p=&x;x=3;print(raw p[0]); }",
        "shared read borrow",
    );
    rejected(
        &p,
        "{ let x=1;const r=&x;const w=&x;raw w[0]++;print(raw r[0]); }",
        "write borrow conflicts",
    );
    rejected(&p, "{ const x=1;let p=&x;raw p[0]=4; }", "read-only borrow");
}

#[test]
fn last_use_handles_branch_exits_loop_backedges_and_repeated_declarations() {
    let p = Project::new("borrow-flow");
    p.write(
        "main.jx",
        r#"
fn branch(flag:bool):i32 {
    let n=3
    const ref=&n
    if flag {raw ref[0]+=1;} else {n=9;}
    n++
    return n
}
fn sum():i32 {
    let count=0
    const ptr=&count
    for i in 0..4 { if i==2 {continue;} raw ptr[0]+=i; }
    count++
    for j in 0..3 {const q=&count;raw q[0]+=j;}
    return count
}
print(branch(true),branch(false),sum())
"#,
    );
    assert_eq!(success(p.both()), "5 10 8\n");
    rejected(
        &p,
        "{let n=0;const p=&n;for i in 0..2 {print(raw p[0]);n++;}}",
        "shared read borrow",
    );
    rejected(
        &p,
        "{let n=0;const p=&n;{let n=1;print(raw p[0]);}}",
        "shadow 'n'",
    );
}

#[test]
fn checked_element_capture_is_once_and_freezes_the_subscript_not_the_array() {
    let p = Project::new("borrow-capture");
    p.write(
        "main.jx",
        r#"
let calls=0
fn next():i32 {calls++;return 1;}
fn test(a:i32[]):i32 {
    const p=&a[next()]
    raw p[0] += 2
    raw p[0] *= 3
    let i:i32=0
    const q=&a[i]
    i=1
    raw q[0] = 7
    return a.push(9)
}
const items:i32[]=[1,2]
print(test(items),items,calls)
{ const fixed:[i32;2]=[8,11];const p=&fixed[0];const q=&fixed[1];raw p[0]+=raw q[0];print(fixed); }
"#,
    );
    assert_eq!(success(p.both()), "3 [7, 12, 9] 1\n[19, 11]\n");
    p.write(
        "main.jx",
        "{const a:i32[]=[0];print(7);const p=&a[2];print(8);}",
    );
    let out = p.both();
    assert_eq!(out.stdout, b"7\n");
    failure(out, "index out of bounds");
}

#[test]
fn array_alias_admission_checks_identity_not_contents() {
    let p = Project::new("borrow-alias");
    let header = r#"fn copy(a:i32[],b:i32[],i:i32,j:i32):i32 {
    const writer=&a[i]
    const reader=&b[j]
    raw writer[0]=raw reader[0]+5
    return a[i]
}
const a:i32[]=[1,2]
const b:i32[]=[1,2]
print(copy(a,b,0,0),copy(a,a,1,0),a,b)
"#;
    p.write("main.jx", &format!("{header}print(copy(a,a,0,0));"));
    success(p.jx(&["check", "main.jx"]));
    let out = p.backends();
    assert_eq!(out.stdout, b"6 11 [6, 11] [1, 2]\n");
    let message = String::from_utf8(out.stderr.clone()).unwrap();
    assert!(
        message.contains("main.jx:3:") && message.contains("at 2:"),
        "{message}"
    );
    failure(out, "borrow conflict");
    rejected(
        &p,
        "{const a:i32[]=[1];const b=a;const r=&a[0];const w=&b[0];raw w[0]=raw r[0];}",
        "borrow conflict",
    );
}

#[test]
fn resize_and_ordinary_element_access_respect_alias_permissions() {
    let p = Project::new("borrow-move");
    for (action, expected) in [
        ("b.push(3)", "array resize"),
        ("b.pop()", "array resize"),
        ("b[0]=3", "element write"),
        ("print(b[0])", "element read"),
    ] {
        let src = format!(
            "fn edit(a:i32[],b:i32[],i:i32):i32 {{const p=&a[i];{action};raw p[0]++;return a[0];}}\nconst a:i32[]=[1,2];const b:i32[]=[1,2];print(edit(a,b,0));print(edit(a,a,0));"
        );
        p.write("main.jx", &src);
        let out = p.backends();
        assert!(out.stdout.ends_with(b"2\n"));
        failure(out, expected);
    }
    for action in ["a.push(0)", "a.pop()", "a[0]=5", "a=[3]"] {
        rejected(
            &p,
            &format!("{{let a:i32[]=[1];const x=&a[0];{action};print(raw x[0]);}}"),
            "borrow conflict",
        );
    }
    p.write(
        "main.jx",
        "{const a:i32[]=[1,2];const p=&a[1];a[0]=3;raw p[0]=a[0]+1; a.push(5);print(a);}",
    );
    assert_eq!(success(p.backends()), "[3, 4, 5]\n");
}

#[test]
fn untracked_escapes_and_unproven_effects_fail_closed() {
    let p = Project::new("borrow-escape");
    for text in [
        "print(p);",
        "const q=p;",
        "let q=[p];",
        "const o={p};",
        "p=3;",
        "print(p[0]);",
        "print(`${p}`);",
        "save(p);",
    ] {
        rejected(
            &p,
            &format!("{{let x=1;const p=&x;{text}}}"),
            "cannot be rebound, copied or escape",
        );
    }
    for (text, why) in [
        (
            "fn bad(){let x=0;const p=&x;return p;}",
            "cannot be rebound, copied or escape",
        ),
        ("fn bad(){let x=0;return &x;}", "cannot escape"),
        ("const x=0;export const p=&x;", "must be local"),
        (
            "{let x=1;const p=&x;print(raw p[1]);}",
            "only permits raw access at [0]",
        ),
        (
            "{let x=1;const p=&x;const q=&p;}",
            "cannot itself be a borrow",
        ),
        ("{let x=1;print(raw x[0]);}", "requires a scoped borrow"),
        (
            "fn bad(a:i32[]){const p=&a[0];touch(a);return raw p[0];}",
            "cannot prove call effects",
        ),
        (
            "let a:i32[]=[1];fn next(){a=[2];return 0;} {const p=&a[next()];print(raw p[0]);}",
            "capture the index separately",
        ),
    ] {
        rejected(&p, text, why);
    }
}

#[test]
fn guard_order_laziness_and_handoff_follow_operand_evaluation() {
    let p = Project::new("borrow-guards");
    p.write(
        "main.jx",
        r#"
fn change(a:i32[],b:i32[],i:i32,flag:bool):i32 {
    const p=&a[0]
    const q=&a[raw p[0]]
    const n=flag ? b[i] : 1
    for j in 0..3 {raw q[0]+=j+n;}
    return a[0]
}
const a:i32[]=[0]
print(change(a,a,0,false))
{let n=3;const p=&n;{let n=5;print(n);} n=raw p[0]+1;print(n);}
{const r=&a[0];a[0]=raw r[0]+1;print(a);}
"#,
    );
    assert_eq!(success(p.both()), "6\n5\n4\n[7]\n");
    for (expr, why) in [
        ("print(b[5], b[i])", "index out of bounds"),
        ("const q=&a[b[i]]", "borrow conflict: element read"),
        ("const q=&a[b.pop()]", "borrow conflict: array resize"),
        ("if b[i]==1 {print(9);}", "borrow conflict: element read"),
    ] {
        p.write("main.jx",&format!("fn test(a:i32[],b:i32[],i:i32):i32 {{const p=&a[0]; {expr};raw p[0]++;return a[0];}} const a:i32[]=[9];test(a,a,0);"));
        let out = p.both();
        assert!(out.stdout.is_empty());
        failure(out, why);
    }
    rejected(
        &p,
        "{let a:i32[]=[1];const p=&a[raw p[0]];}",
        "own initializer",
    );
    rejected(&p, "{let x=1;const p=&x;const p=&x;}", "already defined");
    rejected(
        &p,
        "{let a:i32[]=[1];let b:i32[]=a;const p=&a[0];{let a:i32[]=[1];b.pop();}print(raw p[0]);}",
        "cannot shadow",
    );
}

#[test]
fn inferred_slot_values_cannot_smuggle_aggregates_or_disable_overflow() {
    let p = Project::new("borrow-dynamic");
    for src in [
        "{let x=[1];const p=&x;print(raw p[0]);}",
        "{let x=1;const p=&x;raw p[0]=[1];}",
    ] {
        failure(p.run(src), "slot borrow requires a scalar");
        p.rejects_build("slot borrow requires a scalar");
    }
    failure(
        p.run("{const x={n:1};const p=&x;raw p[0].n++;}"),
        "slot borrow requires a scalar",
    );
    p.write("main.jx", "{let x=2147483647;const p=&x;raw p[0]++;}");
    failure(p.both(), "i32 overflow");
    let mut child = Command::new(JX)
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"{let x=0;const p=&x;raw p[0]++;print(x);}\n{let x=1;const p=&x;print(x);raw p[0]++;}\n{let x=4;const p=&x;print(raw p[0]);}\n.exit\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"1\n4\n");
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("borrow conflict")
    );
}

#[test]
fn modules_formatting_and_existing_raw_identifiers_stay_compatible() {
    let p = Project::new("borrow-tools");
    p.write(
        "lib.jx",
        "export fn bump(x:i32){let n=x;const p=&n;raw p[0]+=1;return n;}",
    );
    let src = "import { bump } from './lib'\nlet raw=[6];print(raw[0]&3,bump(41));\n{let x=1;const r=&x;print(raw r[0]);}\n";
    p.write("main.jx", src);
    assert_eq!(success(p.both()), "2 42\n1\n");
    for file in ["main.jx", "lib.jx"] {
        let original = fs::read_to_string(p.0.join(file)).unwrap();
        success(p.jx(&["fmt", file, "--all"]));
        assert_eq!(fs::read_to_string(p.0.join(file)).unwrap(), original);
        success(p.jx(&["fmt", file, "--all", "--write"]));
        assert!(success(p.jx(&["fmt", file, "--all"])).contains("no changes"));
    }
    assert_eq!(success(p.both()), "2 42\n1\n");
    p.write(
        "lib.jx",
        "export fn bump(x:i32){let n=x;const p=&n;n++;return raw p[0];}",
    );
    failure(p.jx(&["main.jx"]), "lib.jx:1:");
    p.rejects_build("borrow conflict");
}
