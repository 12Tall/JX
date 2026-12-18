use super::*;

#[test]
fn methods_share_instance_identity_and_respect_lexical_shadowing() {
    let p = Project::new("methods-counter");
    p.write(
        "main.jx",
        r#"
let value = 900
fn get(): i32 => 1000
class Counter(value: i32 = 0) {
    set(value: i32) { this.value = value; return this }
    add(n = 1) { value += n; return this }
    twice() => add(get())
    local(value: i32) {
        { let value = 3; value++; this.value += value }
        return value + this.value
    }
    get(): i32 => value
}
const c = Counter()
const alias = c.set(3).add().twice()
print(alias == c, c.get(), c.local(5), alias.value, value, get())
print(Counter(1).add(n: 2).get(), c)
"#,
    );
    assert_eq!(
        success(p.backends()),
        "true 8 17 12 900 1000\n3 Counter {value: 12}\n"
    );
}

#[test]
fn receiver_is_evaluated_once_before_arguments_and_lazy_defaults() {
    let p = Project::new("methods-eval");
    p.write(
        "main.jx",
        r#"
let trace = 0
fn record(n: i32): i32 { trace = 10 * trace + n; return n }
class Box(x: i32) {
    mix(a: i32, b: i32 = record(x), c: i32 = record(8)) {
        x = 100*a + 10*b + c
        return this
    }
    get() => x
}
let selected = Box(4)
const first = selected
fn select(): Box { record(1); return selected }
fn replace(): i32 { selected = Box(7); return record(2) }
print(select().mix(c: replace(), a: record(3)).get(), trace, first.x, selected.x)
"#,
    );
    assert_eq!(success(p.both()), "342 1234 342 7\n");
}

#[test]
fn methods_dispatch_by_nominal_type_across_aliases_and_private_factories() {
    let p = Project::new("methods-module");
    p.write(
        "first.jx",
        r#"
let count = 0
export class Box(n:i32) {
    push(x: i32) { n += x; count++; return this }
    read() => n + count
}
class Secret { read() => 17 }
export fn make() => Secret()
"#,
    );
    p.write(
        "second.jx",
        r#"
export class Box(n: string) {
    push(x: string) { n += x; return this }
    read() => n + "!"
}
"#,
    );
    p.write(
        "main.jx",
        r#"
import {Box as IntBox, make} from "./first"
import {Box as TextBox} from "./second"
fn read(x) => x.read()
const count = 100
const a = IntBox(10)
const b = TextBox("J")
print(read(a.push(2)), read(b.push("X")), read(a), read(make()), count)
let xs: i32[] = []
print(xs.push(4), xs.pop(), "abc".slice(1,3))
"#,
    );
    assert_eq!(success(p.both()), "13 JX! 13 17 100\n1 4 bc\n");
}

#[test]
fn method_result_types_break_lazy_global_cycles_without_skipping_checks() {
    let p = Project::new("methods-lazy-globals");
    let class = "class C { same(): C => this; take(x) => this }";
    p.write("main.jx", &format!("{class}\nconst a = true ? C() : a.same()\nconst b = false ? b.take(1) : a\nprint(a.same() == a, b == a)"));
    assert_eq!(success(p.backends()), "true true\n");
    p.write(
        "main.jx",
        &format!("{class}\nconst a = false ? C() : a.same()\na.take(1)"),
    );
    failure(p.backends(), "cannot access 'a' before initialization");
    p.write(
        "main.jx",
        &format!("{class}\nconst a = true ? C() : a.same(1)\na.take(1)"),
    );
    p.rejects_build("'same' expects 0 arguments, got 1");
}

#[test]
fn methods_infer_each_call_and_reuse_frames_for_tail_cycles() {
    let p = Project::new("methods-tail");
    p.write(
        "main.jx",
        r#"
class Repeat {
    twice(x) => x+x
    left(n: i32, x) => n == 0 ? x : this.right(x: x, n: n-1)
    right(n: i32, x) { return left(n, x) }
}
class Empty
const r = Repeat()
print(r.twice(4), r.twice("哈"), r.left(100000, "ok"), r.right(100000, 5))
print(Empty() == Empty())
"#,
    );
    assert_eq!(success(p.both()), "8 哈哈 ok 5\nfalse\n");
}

#[test]
fn methods_reuse_patterns_and_isolate_loop_bindings() {
    let p = Project::new("methods-patterns");
    p.write(
        "main.jx",
        r#"
class Pair(a:i32,b:i32) {
    swap() { [a,b] = [b,a]; return this }
    sum([x,y]:[i32;2], extra:i32 = x + a, m:i32 = b) {
        let total = extra + y + m
        for a, b in [1,2] { total += a+b }
        for (let a = 0; a < 2; a++) { total += a }
        return total + a + b
    }
}
const p = Pair(1,2)
print(p.swap().sum([4,5], m: 3), p.a, p.b)
"#,
    );
    assert_eq!(success(p.both()), "22 2 1\n");
}

#[test]
fn method_diagnostics_exclude_the_implicit_receiver_and_preserve_module_positions() {
    let p = Project::new("methods-errors");
    for (call, msg) in [
        ("C().get(1)", "'get' expects 0 arguments, got 1"),
        ("C().set()", "'set' expects 1 to 2 arguments, got 0"),
        ("C().set(z: 1)", "unknown argument 'z'"),
        ("C().set(b: 1)", "missing required argument 'a'"),
        ("C().set(1,2,3,b:4)", "expected at most 2, got 3"),
        ("C().parts(b:1)", "missing required positional argument 1"),
        ("C().missing()", "unknown method 'missing'"),
        (
            "'hi'.slice(start:0,end:1)",
            "method 'slice' does not accept named arguments",
        ),
    ] {
        let src = format!(
            "class C {{\nget():i32 => 0\nset(a:i32, b:i32=1):i32 => a+b\nparts([x]:[i32;1], b:i32):i32 => x+b\n}}\n{call}"
        );
        failure(p.run(&src), msg);
        p.rejects_build(msg);
    }
    p.write("lib.jx", "export class Item(n:i32) {\n next() => n + 1\n}");
    p.write(
        "main.jx",
        "import {Item} from './lib'\nprint(Item(2147483647).next())",
    );
    failure(p.both(), "lib.jx:2:14:");
}

#[test]
fn statement_methods_update_fields_without_fabricating_a_return_value() {
    let p = Project::new("method-statement");
    let class = r#"class Log(n: i32 = 0) {
    tick(k: i32) { if k == 0 { return }; n += k }
    twice(k: i32) { tick(k); this.tick(k) }
}"#;
    p.write(
        "main.jx",
        &format!("{class}\nconst log = Log()\nlog.tick(0)\nlog.twice(9)\nprint(log.n)"),
    );
    assert_eq!(success(p.backends()), "18\n");
    assert_eq!(
        success(p.run(&format!("{class}\nprint(Log().tick(2))"))),
        "undefined\n"
    );
    p.rejects_build("does not return a value");
}

#[test]
fn methods_reject_receiver_rebinding_member_collisions_and_premature_reads() {
    let p = Project::new("methods-this");
    for (src, msg) in [
        ("class C { m() => 1; m() => 2 }", "duplicate method 'm'"),
        ("class C(m:i32) { m() => m }", "conflicts with a field"),
        (
            "let x=7; class C { x()=>2; inc(){ x++ } }",
            "cannot assign to method 'x'",
        ),
        (
            "let x=7; class C { x()=>2; read()=>x }",
            "method 'x' must be called",
        ),
        (
            "fn x()=>1; class C(x:i32) { read()=>x() }",
            "field 'x' is not callable",
        ),
        ("class C { f(this) => this }", "cannot declare 'this'"),
        ("class C { f() { let this = 1 } }", "cannot declare 'this'"),
        (
            "class C { f() { for this in 0..1 {} } }",
            "cannot declare 'this'",
        ),
        ("class C { f() { this = 1 } }", "cannot rebind 'this'"),
        ("class C { f() { [this] = [1] } }", "cannot rebind 'this'"),
        (
            "class C(n:i32) { f() { return n; let n=3 } }\nprint(C(1).f())",
            "cannot access 'n' before initialization",
        ),
    ] {
        failure(p.run(src), msg);
        p.rejects_build(msg);
    }
    p.write(
        "main.jx",
        "class C(n:i32) { f(a:i32=n, n:i32=3) => a }\nprint(C(1).f(n:2))",
    );
    failure(p.backends(), "cannot access 'n' before initialization");
}

#[test]
fn method_field_patterns_preserve_array_annotations_and_shared_identity() {
    let p = Project::new("methods-field-patterns");
    p.write(
        "main.jx",
        r#"
const xs = "shadowed"
class C(xs: i32[] = [], count: i32 = 0) {
    reset() { [xs, count] = [[], xs.length]; return this }
    append(x: i32) { xs.push(x); return this }
}
const c = C().append(7).append(8)
const old = c.xs
print(c.reset().append(9).xs, old, c.count, xs)
"#,
    );
    assert_eq!(success(p.backends()), "[9] [7, 8] 2 shadowed\n");
}

#[test]
fn vm_dynamic_method_sites_rebind_labels_and_preserve_nonmethod_this() {
    let source = r#"
const this = 3
class Left(v) { calc(a, b) => `${v}:${a}-${b}` }
class Right(v) { calc(b, a) => `${v}:${b}/${a}` }
fn call(x) => x.calc(b: 4, a: 2)
for obj in [Left("L"), Right(5), Left(true)] { print(call(obj)) }
class Log { write(x) { print(x) } }
print(Log().write(this))
"#;
    assert_eq!(
        success(jx(&["-e", source])),
        "L:2-4\n5:4/2\ntrue:2-4\n3\nundefined\n"
    );
}

#[test]
fn repl_methods_survive_growth_and_rolled_back_classes_do_not_alias_new_slots() {
    let p = Project::new("methods-repl");
    p.write("lib.jx", "export const marker = 1");
    let mut child = Command::new(JX)
        .arg("repl")
        .current_dir(&p.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let script = r#"class A(n) {
    inc() {
        n++
        return this
    }
    read() => n
}
let keep = A(2)
let escaped = keep
import {marker} from './lib'; class B { read() => 41 }; escaped = B(); missing()
class B { read() => 42 }
print(keep.inc().read(), B().read())
print(escaped.read())
print(keep.read())
"#;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let errors = String::from_utf8(out.stderr).unwrap();
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "3 42\n3\n",
        "{errors}"
    );
    assert!(errors.contains("unknown function 'missing'"), "{errors}");
    assert!(
        errors.contains("method 'read' not found") || errors.contains("unknown method 'read'"),
        "{errors}"
    );
    assert_eq!(errors.lines().count(), 2, "{errors}");
}
