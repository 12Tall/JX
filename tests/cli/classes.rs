use super::*;

#[test]
fn class_imports_share_type_constructor_and_defaults_in_the_defining_module() {
    let p = Project::new("class-module");
    p.write(
        "user.jx",
        r#"
export let created = 0
fn next(): i32 { created++; return created }
export class User(name: string, id: i32 = next(), active: bool = true, scores: i32[] = [])
export fn newUser(name: string): User => User(name)
export fn show(u: User): string => `${u.id}:${u.name}:${u.active}:${u.scores.length}`
"#,
    );
    p.write(
        "main.jx",
        r#"
import { User as Member, show, created, newUser } from "./user"
const a: Member = Member("李", active: false)
const alias = a
alias.scores.push(3)
const b = newUser(name: "王")
const c = Member(scores: [], id: 90, name: "钱")
const {name, id} = a
print(show(u: a), show(b), show(c), created)
print(name, id, a == alias, a == b, b.scores == c.scores)
const before = Later(y: 4)
class Later(x: i32 = 2, y: i32 = x)
struct Old { point: Later }
print(Old { point: before }.point, Later(), Later {x: 1, y: 5})
class Empty()
print(Empty() == Empty())
"#,
    );
    assert_eq!(
        success(p.backends()),
        "1:李:false:1 2:王:true:0 90:钱:true:0 2\n李 1 true false false\nLater {x: 2, y: 4} Later {x: 2, y: 2} Later {x: 1, y: 5}\nfalse\n"
    );
}

#[test]
fn named_arguments_run_in_source_order_before_sparse_nested_defaults() {
    let p = Project::new("named-order");
    p.write("main.jx", r#"
let log = ""
fn mark(n: i32): i32 { log += String(n); return n }
fn digits(a: i32, b: i32 = mark(2), c: i32 = mark(3), d: i32 = mark(4)): i32 => a*1000 + b*100 + c*10 + d
class Batch(id: i32, x: i32 = digits(d: mark(7), a: mark(8)), y: i32 = mark(6), z: i32 = mark(9))
const batch = Batch(mark(1), z: mark(5), y: mark(0))
print(log, batch.id, batch.x, batch.y, batch.z)
log = ""
print(digits(c: mark(5), a: mark(9), d: mark(8)), log)
print(digits(b: digits(d: 1, a: 2), a: 3), digits(4, d: 5))
"#);
    assert_eq!(
        success(p.both()),
        "1507823 1 8237 0 5\n9258 5982\n226134 4235\n"
    );
}

#[test]
fn named_tail_recursion_and_default_prologues_do_not_grow_frames() {
    let p = Project::new("named-tail");
    p.write(
        "main.jx",
        r#"
fn step(n: i32, delta: i32 = 1, total: i32 = 0): i32 =>
    n == 0 ? total : more(total: total + delta, n: n - 1)
fn more(n: i32, delta: i32 = 2, total: i32 = 0): i32 =>
    n == 0 ? total : step(n - 1, total: total + delta)
print(step(total: 10, n: 200000))
"#,
    );
    assert_eq!(success(p.both()), "300010\n");
}

#[test]
fn named_argument_errors_and_class_declaration_conflicts_do_not_publish_outputs() {
    let p = Project::new("named-errors");
    for (call, msg) in [
        (
            "C(x:1, 2)",
            "positional argument cannot follow a named argument",
        ),
        ("C(x:1, x:2)", "duplicate argument 'x'"),
        ("C(1, x:2)", "duplicate argument 'x'"),
        ("C(1, z:2)", "unknown argument 'z'"),
        ("C(y:2)", "missing required argument 'x'"),
        ("C(1,2,3, y:4)", "too many positional arguments"),
        ("String(value:1)", "String does not accept named arguments"),
        ("fn C(): i32 => 1", "already defined"),
        ("struct C {}", "already defined"),
        ("class C()", "already defined"),
        ("class i32()", "built-in type"),
        ("class X(x, x)", "duplicate parameter"),
        ("class X(x=1, y)", "required parameter cannot follow"),
        ("fn f() { class X() }", "top level"),
    ] {
        let source = format!("class C(x: i32, y: i32 = 2)\n{call}");
        failure(p.run(&source), msg);
        p.rejects_build(msg);
    }
    failure(
        p.run("class X(v:i32)\nclass Y(v:i32)\nconst bad: X = Y(v:1)"),
        "expected matching struct type",
    );
    p.rejects_build("expected matching struct type");
    let cycle = "class 'Link' has a required field cycle";
    failure(p.run("class Link(next: Link)"), cycle);
    p.rejects_build(cycle);
}

#[test]
fn array_argument_length_errors_point_to_the_call_boundary() {
    let p = Project::new("named-array-position");
    for args in ["y: [1]", "1, [1]"] {
        let source = format!("class C(x: i32 = 1, y: [i32;2] = [3,4])\nprint(C(\n    {args}\n))");
        let expected = "main.jx:2:7: expected array of length 2, got 1";
        failure(p.run(&source), expected);
        p.rejects_build(expected);
    }
}

#[test]
fn class_dynamic_fields_undefined_and_old_class_identifiers() {
    let p = Project::new("class-dynamic");
    let source = r#"
class User(name, age = 18, active = true)
let u = User("张三", active: false)
print(u.name, u.age, u.active)
u.age = "成年"
print(u.age, User(active: undefined, name: "甲").active)
fn info(名, 值 = 3) => `${名}:${值}`
print(info(值: true ? 2 : 1, 名: "点"))
"#;
    assert_eq!(
        success(jx(&["-e", source])),
        "张三 18 false\n成年 undefined\n点:2\n"
    );
    p.write("main.jx", source);
    p.rejects_build("strict AOT requires explicit types");
    failure(
        p.run("class Link(next = 0)\nconst link = Link()\nlink.next = link"),
        "would create a cycle",
    );
    failure(
        p.run("class C(x)\nconst c = C(1)\nc.extra = 2"),
        "property 'extra' not found",
    );
    p.write(
        "main.jx",
        "let class = 4\nclass\nprint(class)\nclass Box(class: i32)\nprint(Box(class: 5).class)",
    );
    assert_eq!(success(p.both()), "4\n5\n");
}

#[test]
fn named_defaults_cannot_read_later_supplied_fields_or_shadowed_callees() {
    let p = Project::new("named-tdz");
    p.write(
        "main.jx",
        "class P(x:i32 = y, y:i32 = 1)\nprint(P(y:2, x:7))\nprint(P(y:9))",
    );
    let out = p.backends();
    assert_eq!(out.stdout, b"P {x: 7, y: 2}\n");
    failure(out, "cannot access 'y' before initialization");
    p.write(
        "main.jx",
        "class P(x:i32)\nfn f(a:P = P(x:2), P:i32 = 1): P => a\nprint(f(P:8))",
    );
    failure(p.backends(), "cannot access 'P' before initialization");
}

#[test]
fn repl_rebinds_named_calls_after_failed_class_import() {
    let p = Project::new("class-repl");
    p.write("one.jx", "export class Pair(a: i32, b: i32 = 1)");
    p.write("two.jx", "export class Pair(b: i32, a: i32 = 2)");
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
            br#"fn build() => Pair(b: 6, a: 5)
import {Pair} from './one'; print(build()); missing()
import {Pair} from './two'
build()
class Item(name,
    size = 3)
class Item()
Item(size:
    4, name: 'test')
"#,
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "Pair {a: 5, b: 6}\nPair {b: 6, a: 5}\nItem {name: test, size: 4}\n"
    );
    let errors = String::from_utf8(out.stderr).unwrap();
    assert_eq!(errors.lines().count(), 2, "{errors}");
    assert!(errors.contains("unknown function 'missing'"));
    assert!(errors.contains("class 'Item' is already defined"));
}
