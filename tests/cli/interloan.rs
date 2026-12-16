use super::*;

fn reject(p: &Project, src: &str, why: &str) {
    p.write("main.jx", src);
    for args in [
        &["main.jx"][..],
        &["run", "main.jx", "--check-safety"],
        &["check", "main.jx"],
    ] {
        let out = p.jx(args);
        assert!(out.stdout.is_empty(), "{src}");
        failure(out, why);
    }
    p.rejects_build(why);
}

#[test]
fn read_and_write_contracts_preserve_scalar_slots_and_argument_order() {
    let p = Project::new("inter-formulas");
    p.write(
        "main.jx",
        r#"
fn inc(p){raw p[0]++;}
fn add(p, by:i32){raw p[0]+=by;}
fn read(p)=>raw p[0]
fn mix(p, x:i32, y:i32){raw p[0]=raw p[0]+x*10+y;}
fn step(x:i32):i32 {print(x);return x;}
fn total(a,b)=>raw a[0]+raw b[0]
fn run(n:i32):i32 {
    let x=n
    inc(&x)
    add(&x,2)
    const p=&x
    mix(y:step(1), p:p, x:step(2))
    add(by:1,p:p)
    print(read(p))
    const r=&x
    const s=&x
    return total(r,s)
}
print(run(17))
"#,
    );
    assert_eq!(success(p.both()), "1\n2\n42\n84\n");
    let explain = success(p.jx(&["check", "main.jx", "--explain"]));
    assert!(!explain.contains("#borrow"));
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        "1\n2\n42\n84\n"
    );
    assert!(!success(p.jx(&["fmt", "main.jx", "--types"])).contains("#borrow"));
}

#[test]
fn returned_elements_keep_the_caller_origin_and_single_index_evaluation() {
    let p = Project::new("inter-project");
    p.write(
        "main.jx",
        r#"
let calls=0
fn next():i32 {calls++;return 1;}
fn at(a:i32[],i:i32)=>&a[i]
fn first(a)=>&a[0]
fn add(p,q){raw p[0]+=raw q[0];}
fn apply(a:i32[],flag:bool):i32 {
    const p=at(a,next())
    const q=first(a)
    if flag {add(p,q);} else {a[1]=9;}
    return a.push(4)
}
const xs:i32[]=[2,3]
print(apply(xs,true),xs,calls)
print(apply(xs,false),xs,calls)
"#,
    );
    assert_eq!(success(p.both()), "3 [2, 5, 4] 1\n4 [2, 9, 4, 4] 2\n");
    for code in ["a.push(2);", "a.pop();", "a[0]=4;", "a=[7];"] {
        reject(
            &p,
            &format!(
                "fn first(a)=>&a[0]\n{{let a:i32[]=[1];const p=first(a);{code}print(raw p[0]);}}"
            ),
            "borrow conflict",
        );
    }
    p.write(
        "main.jx",
        "fn second(a)=>&a[1]\n{const a:i32[]=[1];const p=second(a);print(9);}",
    );
    failure(p.both(), "index out of bounds");
}

#[test]
fn projected_alias_checks_are_dynamic_only_when_identity_or_index_is_unknown() {
    let p = Project::new("inter-dynamic");
    p.write(
        "main.jx",
        r#"
fn at(a,i)=>&a[i]
fn set(p,q) {raw p[0]=raw q[0]+1;}
fn go(a:i32[],b:i32[],i:i32):i32 {
    const x=at(a,0)
    const y=at(b,i)
    set(x,y)
    return a[0]
}
const a:i32[]=[2,4]
const b:i32[]=[2,4]
print(go(a,b,0),go(a,a,1),a,b)
print(go(a,a,0))
"#,
    );
    success(p.jx(&["check", "main.jx"]));
    let out = p.both();
    assert_eq!(out.stdout, b"3 5 [5, 4] [2, 4]\n");
    failure(out, "borrow conflict");
}

#[test]
fn local_addresses_and_unproven_retention_never_escape() {
    let p = Project::new("inter-reject");
    for (source, expected) in [
        ("fn bad(a)=>&a", "cannot escape"),
        (
            "fn bad(){const local:i32[]=[1];return &local[0];}",
            "cannot escape",
        ),
        ("fn bad(a){let p=&a;return p;}", "cannot be rebound"),
        (
            "fn first(a)=>&a[0]\n{const p=first([1]);}",
            "stable caller binding",
        ),
        (
            "fn first(a)=>&a[0]\nfn f(a:i32[]){return first(a);}",
            "cannot escape",
        ),
        (
            "fn read(p)=>raw p[0]\n{let x=1;print(read(x));}",
            "requires a scoped borrow",
        ),
        (
            "fn plus(p,q){raw p[0]+=raw q[0];}\n{let x=1;const p=&x;plus(p,p);}",
            "borrow conflict",
        ),
        (
            "fn add(p){raw p[0]++;}\n{const x=2;const p=&x;add(p);}",
            "read-only borrow",
        ),
        (
            "fn add(p){raw p[0]++;}\n{let x=2;const p=&x;print(x);add(p);}",
            "exclusive write borrow",
        ),
        (
            "fn keep(p){sink=p;} let sink=0;{let x=1;const p=&x;keep(p);}",
            "cannot be rebound",
        ),
        ("fn retain(p)=>true ? raw p[0] : p", "cannot be copied"),
        ("export fn peek(p)=>raw p[0] + p", "cannot be copied"),
        (
            "fn bump(p){raw p[0]++;}\n{let x=0;const p=&x;let y=bump(p);}",
            "standalone",
        ),
        (
            "fn get(p)=>raw p[0]\n{let n=1;const p=&n;{let get=2;print(get(p));}}",
            "cannot be rebound",
        ),
    ] {
        reject(&p, source, expected);
    }
}

#[test]
fn independent_fields_may_be_written_but_not_rebound_or_accessed_through_aliases() {
    let p = Project::new("inter-fields");
    let src = include_str!("../../examples/borrow_calls.jx");
    p.write("main.jx", src);
    assert_eq!(success(p.both()), "22 15\n42\n");
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        "22 15\n42\n"
    );
    success(p.jx(&["fmt", "main.jx", "--write"]));
    assert_eq!(success(p.both()), "22 15\n42\n");
    let intro = "struct Pair { x:i32,y:i32 }\nfn add(p,n:i32){raw p[0]+=n;}\n";
    p.write("main.jx",&format!("{intro}{{const a=Pair{{x:1,y:2}};const p=&a.x;const q=&a.y;add(p,2);raw q[0]+=raw p[0];print(a.x,a.y);}}"));
    assert_eq!(success(p.both()), "3 5\n");
    for op in [
        "b.x=9;",
        "a.x++;",
        "print(b.x);",
        "const q=&b.x;print(raw q[0]);",
    ] {
        reject(
            &p,
            &format!("{intro}{{const a=Pair{{x:1,y:2}};const b=a;const p=&a.x;{op}add(p,3);}}"),
            "borrow conflict",
        );
    }
    reject(
        &p,
        &format!(
            "{intro}{{let a:Pair=Pair{{x:1,y:2}};const p=&a.x;a=Pair{{x:2,y:1}};print(raw p[0]);}}"
        ),
        "borrow conflict",
    );
}

#[test]
fn projections_validate_declarations_and_preserve_loop_liveness() {
    let p = Project::new("inter-boundaries");
    for src in [
        "fn absent(a:Pair)=>&a.z",
        "fn wrong(a:i32)=>&a[0]",
        "fn missing(a:Unknown)=>&a.x",
    ] {
        reject(
            &p,
            &format!("struct Pair{{x:i32}}\n{src}\nprint(123)"),
            "returned borrow requires",
        );
    }
    reject(
        &p,
        "fn first(a)=>&a[0]\n{const a:i32[]=[1];for (const p=first(a);false;) { print(raw p[0]); }}",
        "not a for header",
    );
    reject(
        &p,
        "fn first(a)=>&a[0]\nfn inc(p){raw p[0]++;}\n{const a:i32[]=[3];const p=first(a);for i in 0..2 {inc(p);a[0]++;}}",
        "borrow conflict",
    );
    p.write("main.jx",r#"
struct Pair { x:i32, y:i32 }
fn field(a:Pair)=>&a.x
fn inc(p){raw p[0]++;}
{ const pair=Pair{x:1,y:2};const p=field(pair);const xs:i32[]=[3];xs[0]++;pair.y=xs[0];inc(p);print(pair.x,pair.y); }
{ let x=0;for (;x<3;inc(&x)) {if x==1 {continue;} print(x);}print(x); }
"#);
    assert_eq!(success(p.both()), "2 4\n0\n2\n3\n");
}

#[test]
fn unused_formulas_and_typed_projected_indices_follow_call_rules() {
    let p = Project::new("inter-casts");
    p.write("main.jx", "fn unused(p)=>raw p[0]\nprint(42)");
    assert_eq!(success(p.both()), "42\n");
    let header = "fn at(a:i32[],i:i32)=>&a[i]\nfn plain(a:i32[],i:i32)=>a[i]\n";
    assert_eq!(success(p.run(&format!("{header}{{const a:i32[]=[4,5];print(plain(a,1.0));const p=at(a,1.0); print(raw p[0]);}}"))),"5\n5\n");
    failure(
        p.run(&format!(
            "{header}{{const a:i32[]=[4,5];const p=at(a,1.25);}}"
        )),
        "expected an in-range i32 integer",
    );
    failure(
        p.run("fn untyped(a,i)=>&a[i]\n{const a:i32[]=[4,5];const p=untyped(a,1.0);}"),
        "loan index must be i32",
    );
    p.write(
        "main.jx",
        &format!(
            "{header}{{const a:i32[]=[4,5];const i=1;const p=at(a,i);print(raw p[0], plain(a,i));}}"
        ),
    );
    // Calls without a proven closed effect must be outside the loan.
    failure(p.jx(&["check", "main.jx"]), "cannot prove call effects");
    p.write("main.jx",&format!("{header}{{const a:i32[]=[4,5];const i=1;const p=at(a,i);const value=raw p[0];print(value,plain(a,i));}}"));
    assert_eq!(success(p.both()), "5 5\n");
}

#[test]
fn field_guards_compare_actual_instances_before_access() {
    let p = Project::new("inter-field-dynamic");
    for op in [
        "b.x=7;",
        "b.x++;",
        "print(b.x);",
        "const q=&b.x;print(raw q[0]);",
    ] {
        p.write("main.jx",&format!("struct Pair{{x:i32,y:i32}} fn f(a:Pair,b:Pair):i32{{const p=&a.x;b.y++;{op}raw p[0]++;return a.x;}}\nconst a=Pair{{x:1,y:2}};const b=Pair{{x:1,y:2}};print(f(a,b),b.y);print(f(a,a));"));
        success(p.jx(&["check", "main.jx"]));
        let out = p.both();
        assert!(out.stdout.ends_with(b"2 3\n"));
        failure(out, "borrow conflict");
    }
}
