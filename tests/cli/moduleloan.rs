use super::*;

fn reject(p: &Project, source: &str, reason: &str) {
    p.write("main.jx", source);
    for args in [
        &["main.jx"][..],
        &["check", "main.jx"],
        &["run", "main.jx", "--check-safety"],
    ] {
        let out = p.jx(args);
        assert!(out.stdout.is_empty(), "initializer ran: {source}");
        failure(out, reason);
    }
    p.rejects_build(reason);
}

#[test]
fn renamed_formulas_keep_argument_order_and_distinct_module_effects() {
    let p = Project::new("borrow-imports");
    p.write("plus.jx", "export fn change(p,n:i32){raw p[0]+=n;}\nexport fn read(p)=>raw p[0]\nexport fn unused(q)=>raw q[0]");
    p.write("minus.jx", "export fn change(p,n:i32){raw p[0]-=n;}");
    let source = r#"
import {change as add, read} from './plus'
import {change as sub} from './minus'
fn tick(i:i32):i32 {print(i);return i;}
fn work():i32 {
    let n=40
    add(&n,tick(5))
    const ptr=&n
    sub(n:tick(3),p:ptr)
    return read(ptr)
}
print(work())
"#;
    p.write("main.jx", source);
    let expected = "5\n3\n42\n";
    assert_eq!(success(p.both()), expected);
    assert_eq!(success(p.jx(&["-e", source])), expected);
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        expected
    );
    for args in [
        ["check", "main.jx", "--explain"],
        ["fmt", "main.jx", "--types"],
    ] {
        let text = success(p.jx(&args));
        assert!(
            !text.contains("#borrow") && !text.contains("unavailable"),
            "{text}"
        );
    }
    success(p.jx(&["fmt", "main.jx", "--write"]));
    assert_eq!(success(p.both()), expected);
}

#[test]
fn projection_only_imports_initialize_once_and_capture_the_callers_index() {
    let p = Project::new("borrow-source");
    p.write(
        "lib.jx",
        "print('loaded')\nexport fn at(a:i32[],i:i32)=>&a[i]",
    );
    p.write(
        "main.jx",
        r#"
import {at} from './lib'
import {at as element} from './lib.jx'
let calls=0
fn next():i32 {calls++;return 1;}
{const a:i32[]=[4,8];const p=element(a,next());const q=at(a,0);raw p[0]+=raw q[0];print(a,calls);}
"#,
    );
    assert_eq!(success(p.both()), "loaded\n[4, 12] 1\n");
    p.write(
        "main.jx",
        "import {at} from './lib'\n{const a:i32[]=[2];const p=at(a,1);print(99);}",
    );
    let out = p.both();
    assert_eq!(out.stdout, b"loaded\n");
    failure(out, "main.jx:2:");
}

#[test]
fn diamond_imports_follow_nominal_types_not_spellings() {
    let p = Project::new("borrow-diamond");
    p.write(
        "types.jx",
        "print('types')\nexport struct Pair{x:i32,y:i32}",
    );
    p.write("api.jx", "import {Pair as Row} from './types'\nexport fn left(v:Row)=>&v.x\nexport fn add(p,q){raw p[0]+=raw q[0];}");
    // No explicit raw or address syntax in the client: both effects must
    // still be lowered. The local helper also uses an imported field type.
    p.write(
        "client.jx",
        r#"
import {Pair as Item} from './types.jx'
import {left as first,add} from './api'
fn right(v:Item)=>&v.y
export fn update(v:Item):i32 {const p=first(v);const q=right(v);add(p,q);return v.x;}
"#,
    );
    p.write("main.jx", "import {Pair as Box} from './types'\nimport {update} from './client'\nconst v=Box{x:12,y:30};print(update(v),v.x)");
    assert_eq!(success(p.backends()), "types\n42 42\n");
    p.write("other.jx", "export struct Pair{x:i32,y:i32}");
    reject(
        &p,
        "import {Pair as Row} from './other'\nimport {left} from './api'\n{const a=Row{x:1,y:2};const p=left(a);}",
        "same known owner type",
    );
}

#[test]
fn two_import_names_for_one_layout_cannot_elide_field_guards() {
    let p = Project::new("borrow-layout");
    p.write(
        "types.jx",
        "export struct Pair{x:i32}\nexport fn first(v:Pair)=>&v.x\nexport fn inc(p){raw p[0]++;}",
    );
    p.write(
        "main.jx",
        r#"
import {Pair as A,first,inc} from './types'
import {Pair as B} from './types.jx'
fn step(a:A,b:B):i32 {const ptr=first(a);b.x++;inc(ptr);return a.x;}
const v=A{x:0};const w=B{x:0};print(step(v,w),w.x);print(step(v,v))
"#,
    );
    success(p.jx(&["check", "main.jx"]));
    let out = p.backends();
    assert_eq!(out.stdout, b"1 1\n");
    failure(out, "borrow conflict");
    reject(
        &p,
        "import {Pair as A,first,inc} from './types'\nimport {Pair as B} from './types.jx'\n{const a=A{x:1};const b:B=a;const ptr=first(a);b.x++;inc(ptr);}",
        "borrow conflict",
    );
}

#[test]
fn hidden_helpers_and_unsafe_calls_fail_before_initialization() {
    let p = Project::new("borrow-private");
    p.write("ops.jx", "print('init')\nfn hidden(p)=>raw p[0]\nexport fn at(a)=>&a[0]\nexport fn inc(p){raw p[0]++;}\nexport fn read(p)=>raw p[0]");
    reject(
        &p,
        "import {hidden} from './ops'",
        "does not export 'hidden'",
    );
    for (body, why) in [
        ("fn f(a:i32[]){return at(a);}", "cannot escape"),
        ("{let x=2;inc(x);}", "requires a scoped borrow"),
        ("{const x=2;inc(&x);}", "read-only borrow"),
        (
            "{const a:i32[]=[2];const p=at(a);a.push(3);print(read(p));}",
            "borrow conflict",
        ),
        (
            "{const a:i32[]=[2];const p=at(a);print(a[0]);inc(p);}",
            "borrow conflict",
        ),
        (
            "{let x=1;const p=&x;{let inc=1;inc(p);}}",
            "cannot be rebound",
        ),
        (
            "{const a:i32[]=[2];const p=at(a);const leak=[p];}",
            "cannot be rebound",
        ),
        ("{let x=1;const p=&x;let v=inc(p);}", "standalone"),
        ("fn f(x=at(3))=>x", "not supported in defaults"),
        ("class Box { bad(a)=>at(a) }", "not supported in defaults"),
        ("const alias=read", "must be called"),
        ("inc=1", "cannot assign to borrow helper"),
    ] {
        reject(
            &p,
            &format!("import {{at,inc,read}} from './ops'\n{body}"),
            why,
        );
    }
    p.write("bad.jx", "print(42)\nexport fn nope(a)=>&a");
    reject(&p, "import {nope} from './bad'", "bad.jx:2:");
}

#[test]
fn arithmetic_errors_keep_the_defining_file_and_do_not_commit_the_store() {
    let p = Project::new("borrow-location");
    p.write("math.jx", "export fn increase(p) {\n    raw p[0] += 1\n}");
    p.write(
        "main.jx",
        "import {increase as bump} from './math'\n{let x=2147483647;bump(&x);print(x);}",
    );
    let out = p.both();
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("math.jx:2:"));
    failure(out, "i32 overflow");
}

#[test]
fn repl_commits_imported_effects_only_after_successful_initialization() {
    let p = Project::new("borrow-repl");
    p.write(
        "ops.jx",
        "print('loaded')\nexport fn inc(p){raw p[0]++;}\nexport fn first(a)=>&a[0]",
    );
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
            br#"import {inc,first} from './ops';missing()
import {inc,first} from './ops'
{const a:i32[]=[41];const p=first(a);inc(p);print(a);}
let first=0
let inc=0
fn first(a)=>&a[1]
{const a:i32[]=[1];const p=first(a);a[0]=5;inc(p);}
{let x=1;inc(&x);print(x);}
.exit
"#,
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let err = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.stdout, b"loaded\n[42]\n2\n", "{err}");
    assert!(
        err.contains("unknown function 'missing'") && err.contains("borrow conflict"),
        "{err}"
    );
    assert_eq!(err.matches("already defined").count(), 3, "{err}");
    assert!(!err.contains("#borrow"), "{err}");
}
