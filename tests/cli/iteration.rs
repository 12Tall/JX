use super::*;

#[test]
fn ranges_evaluate_endpoints_once_and_keep_the_index_independent() {
    let p = Project::new("ranges");
    p.write(
        "main.jx",
        r#"
let calls = 0
fn mark(n: i32): i32 { calls++; print(n); return n }
let n = 10
let i = 42
for n, i in mark(n)..mark(12) + 1 {
    print(i, n)
    n = 1; i = 8
}
for x in 3..3 { print(0) }
for x in 4..-2 { print(0) }
for x in -2147483648..2147483647 { print(x); break }
for x in 2147483645..2147483647 { print(x) }
for x, j in -2..0x2 { if j == 2 { continue } print(x, j) }
print(n, i, calls)
let in = 5
for in in in..7 { print(in) }
for (let z = 0; z < 2; z++) { print(z) }
"#,
    );
    assert_eq!(
        success(p.backends()),
        "10\n12\n0 10\n1 11\n2 12\n-2147483648\n2147483645\n2147483646\n-2 0\n-1 1\n1 3\n10 42 2\n5\n6\n0\n1\n"
    );
}

#[test]
fn iteration_reads_live_elements_but_ignores_growth_and_stops_on_shrink() {
    let p = Project::new("iter-array");
    p.write(
        "main.jx",
        r#"
let source: i32[] = [2,4,6]
const alias = source
let calls = 0
fn get(): i32[] { calls++; return source }
for n, i in get() {
    print(i, n)
    if i == 0 { alias[1] = 8; source = [9] }
    alias.push(12)
    n++
}
print(calls, source, alias)
for n in alias { print(n, alias.pop()) }
print(alias)
let empty: i32[] = []
for item in empty { print(99) }
let fixed = [3, 5]
for fixed, i in fixed { print(fixed + i) }
print(fixed)
"#,
    );
    assert_eq!(
        success(p.both()),
        "0 2\n1 8\n2 6\n1 [9] [2, 8, 6, 12, 12, 12]\n2 12\n8 12\n6 12\n[2, 8, 6]\n3\n6\n[3, 5]\n"
    );
}

#[test]
fn iteration_reuses_patterns_and_preserves_unicode_scalar_indices() {
    let p = Project::new("iter-pattern");
    p.write("lib.jx", "export class Person(name: string, age: i32 = 18)");
    p.write(
        "main.jx",
        r#"
import {Person as User} from "./lib"
const name = "外层"
const users = [User("张三"), User(age: 22, name: "李四")]
for {name: label, age}, i in users {
    age++
    print(i, label, age, name)
}
for user in users { user.age++ }
print(users[0].age, users[1].age)
for [x,y], i in [[3,4],[5,6]] { print(i, x+y) }
for ch, offset in "甲🙂é" { print(offset, ch) }
for ch in "" { print(0) }
for ch in "🌏" { print(ch) }
"#,
    );
    assert_eq!(
        success(p.both()),
        "0 张三 19 外层\n1 李四 23 外层\n19 23\n0 7\n1 11\n0 甲\n1 🙂\n2 e\n3 ́\n🌏\n"
    );
    assert_eq!(
        success(jx(&[
            "-e",
            "for {x, y: z}, i in [{x:1},{x:2,y:3}] {print(i,x,z)}"
        ])),
        "0 1 undefined\n1 2 3\n"
    );
}

#[test]
fn nested_iteration_switch_and_tail_returns_release_only_their_own_cursors() {
    let p = Project::new("iter-control");
    p.write(
        "main.jx",
        r#"
fn down(n: i32, sum: i32 = 0): i32 {
    for x in 0..2 {
        for ch in "甲🙂" {
            if n == 0 { return sum }
            return down(sum: sum + x + 1, n: n-1)
        }
    }
    return -1
}
for [a,b], i in [[1,2],[3,4]] {
    for j in 0..5 {
        const k = j + a
        switch(j) {
            case 0: continue
            case 1: break
            default: if j == 3 { continue }
        }
        if j == 4 { break }
        print(i, k)
    }
    print(b, down(100000))
}
"#,
    );
    assert_eq!(
        success(p.both()),
        "0 2\n0 3\n2 100000\n1 4\n1 5\n4 100000\n"
    );
}

#[test]
fn parameter_patterns_feed_defaults_named_arguments_and_tail_calls() {
    let p = Project::new("iter-params");
    p.write("lib.jx", r#"
export class Point(x: i32, y: i32)
export fn mix({x: left, y}: Point, [a,b]: [i32; 2], s:i32 = left + a, d:i32 = b + y, f:i32 = 9): i32 {
    left++
    return s * 100 + d * 10 + f
}
export function walk([n, sum]: [i32;2], step:i32 = 1, add:i32 = 2): i32 {
    if n == 0 { return sum }
    return walk([n-step, sum+add], add: 3)
}
"#);
    p.write(
        "main.jx",
        r#"
import {Point, mix as calc, walk} from "./lib"
const p = Point(1,2)
print(calc(p,[3,4]), calc(p,[3,4],1,f:6), calc(p,[3,4],d:99))
print(calc(p,[3,4], d:1, f:2, s:3), p.x, walk([100000, 4]))
fn tail({x}: Point): i32 => x
fn combine([v]: i32[], n:i32 = tail(p), k:i32 = v): i32 => n+k
print(combine([3], k: calc(p,[3,4],f:2)), tail(p))
"#,
    );
    assert_eq!(success(p.both()), "469 166 1399\n312 1 300003\n463 1\n");
    assert_eq!(
        success(jx(&[
            "-e",
            "fn f({x:y, missing}, [a], z = a + y) => [z,missing]\nprint(f({x:4},[5]))"
        ])),
        "[9, undefined]\n"
    );
}

#[test]
fn parameter_patterns_check_names_shapes_and_evaluation_order() {
    let p = Project::new("iter-param-errors");
    for (source, message) in [
        (
            "fn f([x,\n x]: [i32;2]):i32 => x",
            "2:2: duplicate parameter 'x'",
        ),
        ("fn f(x, {a:\n  x}) => x", "2:3: duplicate parameter 'x'"),
        (
            "fn f([x]:[i32;1]):i32 => x\nf()",
            "2:1: 'f' expects 1 argument, got 0",
        ),
        ("print(1.0..foo)", "1:11: expected property name"),
        ("print(0x10..a)", "1:12: expected property name"),
    ] {
        failure(p.run(source), message);
        p.rejects_build(message);
    }
    for (source, msg) in [
        ("fn f({a:b}, b) => b", "duplicate parameter 'b'"),
        ("fn f([x], {x}) => x", "duplicate parameter 'x'"),
        ("fn f([x]) { const x = 1 }", "'x' is already defined"),
        (
            "fn f([x] = [1]) => x",
            "destructured parameters must be required",
        ),
        ("fn f(a = 1, [x]) => x", "required parameter cannot follow"),
        (
            "fn f([x]: [i32;1], z:i32=1): i32 => x+z\nf(z:2)",
            "missing required positional argument 1",
        ),
        (
            "fn f([x]: [i32;1]): i32 => x\nf(x:2)",
            "unknown argument 'x'",
        ),
        (
            "fn f([x]:i32):i32 => x\nf(1)",
            "array destructuring requires an array",
        ),
        ("class Bad([x])", "expected identifier"),
    ] {
        failure(p.run(source), msg);
        p.rejects_build(msg);
    }
    p.write(
        "main.jx",
        r#"
fn noisy(n: i32): i32 { print(n); return n }
fn read([a,b]: i32[], x: i32 = noisy(3), y: i32 = noisy(4)): i32 => b
print(read([noisy(1)], y: noisy(2)))
"#,
    );
    let out = p.both();
    assert_eq!(out.stdout, b"1\n2\n");
    failure(out, "index out of bounds");
}

#[test]
fn repl_multiline_iteration_does_not_leak_hidden_or_user_bindings() {
    let mut child = Command::new(JX)
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"let i = 20\nfor x, i in 10..\n13 {\nprint(x, i)\n}\nfor [a,b] in [[1]] { print(b) }\nlet a = 4; let x = 3\nprint(i,a,x)\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "10 0\n11 1\n12 2\n20 4 3\n"
    );
    let errors = String::from_utf8(out.stderr).unwrap();
    assert_eq!(errors.lines().count(), 1, "{errors}");
    assert!(errors.contains("index out of bounds"));
}

#[test]
fn for_in_rejects_invalid_sources_bindings_and_scope_leaks() {
    let p = Project::new("iter-errors");
    for (src, msg) in [
        (
            "for x in 1 {}",
            "for in expects an array, string or i32 range",
        ),
        ("for x in false..1 {}", "range endpoints must be i32"),
        ("for x in 0..true {}", "range endpoints must be i32"),
        ("for x in 0..2 print(x)", "expected '{'"),
        ("for x in 1..2..3 {}", "expected '{'"),
        ("for x,x in [1] {}", "already defined"),
        ("for [x,x] in [[1,2]] {}", "already defined"),
        ("for {x:y},y in [1] {}", "already defined"),
        ("for x in [1] { let x = 1 }", "already defined"),
        (
            "for {x} in [1] {}",
            "object destructuring requires an object or struct",
        ),
        ("for [x] in [1] {}", "array destructuring requires an array"),
        ("for x,i in [1] {} print(i)", "unknown variable 'i'"),
        ("for x in [1] {} print(x)", "unknown variable 'x'"),
        ("fn f(): i32 { for n in 0..1 { return n } }", "return"),
    ] {
        failure(p.run(src), msg);
        p.rejects_build(msg);
    }
    p.write("main.jx", "for [x, y] in [[1]] { print(x,y) }");
    failure(p.both(), "index out of bounds");
}
