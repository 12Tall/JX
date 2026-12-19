use super::*;

#[test]
fn escaping_callbacks_share_one_balance_per_factory_call() {
    let p = Project::new("closures-account");
    p.write("main.jx", include_str!("../../examples/closures.jx"));
    success(p.jx(&["check", "main.jx"]));
    assert_eq!(success(p.backends()), "15 11 15\n");
}

#[test]
fn parameters_and_outer_writes_use_the_same_cell() {
    let p = Project::new("closures-params");
    p.write(
        "main.jx",
        r#"
interface Step { call(n:i32):i32 }
fn make(total:i32):Step {
    total++
    const f = fn Step(n) {total += n; return total}
    total++
    print(f(0),total)
    return f
}
const a = make(5)
const alias = a
const b = make(10)
print(a(1), alias(n:2), b(1), a(0), alias==a, a==b)
"#,
    );
    assert_eq!(success(p.backends()), "7 7\n12 12\n8 10 13 10 true false\n");
}

#[test]
fn callbacks_compose_and_respect_lexical_shadowing() {
    let p = Project::new("closures-compose");
    p.write(
        "main.jx",
        r#"
interface Step { call(n:i32):i32 }
fn call(value:i32):i32 => value+7
fn compose(f:Step):Step {
    let offset:i32=1
    const add = fn Step(n) => f(n)+offset
    { let offset:i32=10; const other=fn Step(n)=>n+offset; print(other(1)) }
    offset++
    return fn Step(n) => add(add(n))
}
const c = compose(fn Step from call)
print(c(3))
"#,
    );
    assert_eq!(success(p.backends()), "11\n21\n");
}

#[test]
fn imported_factory_retains_captures_and_defining_module() {
    let p = Project::new("closures-lib");
    p.write(
        "lib.jx",
        r#"
export interface Step { call(n:i32):i32 }
let scale:i32=2
export fn make(start:i32):Step => fn Step(n) => start + scale*n
export fn update():i32 { scale++; return scale }
"#,
    );
    p.write(
        "main.jx",
        r#"
import {Step, make, update} from "./lib"
const scale=100
const f:Step=make(4)
print(f.call(3))
update()
print(f.call(3))
"#,
    );
    assert_eq!(success(p.backends()), "10\n13\n");
}

#[test]
fn malformed_closures_fail_before_execution() {
    let p = Project::new("closures-errors");
    for (code, reason) in [
        ("const f=fn Other(n)=>n", "single 'call' method"),
        ("const f=fn Step(n:bool)=>1", "interface signature mismatch"),
        ("const f=fn Step(n)=>false", "interface signature mismatch"),
        (
            "const f=fn Step(n) { if n>1 {return n} }",
            "interface signature mismatch",
        ),
        (
            "const f=fn Step from missing",
            "expected a local function matching",
        ),
        (
            "fn bad():Step {const k=1;return fn Step(n){k=n;return k}}",
            "cannot assign to const 'k'",
        ),
        (
            "fn bad():Step {let [k]=[1];return fn Step(n)=>k+n}",
            "destructured bindings cannot be captured",
        ),
        ("const f=fn Step(n)=>fn Step(n)=>n", "cannot be nested"),
        (
            "class Box<T>(v:T)\nconst f=fn Step(n){const Box=42;return Box(1).v}",
            "shadows generic class 'Box'",
        ),
        (
            "fn bad(f:Step=fn Step(n)=>n):i32=>f(1)",
            "closures are not supported in parameter defaults",
        ),
        ("class C { get():Step => fn Step(n)=>n }", "class bodies"),
        (
            "while false {const f=fn Step(n){break;return n}}",
            "break outside",
        ),
    ] {
        p.write(
            "main.jx",
            &format!("interface Step {{call(n:i32):i32}}\nprint(42)\n{code}"),
        );
        for action in ["run", "check"] {
            let out = p.jx(&[action, "main.jx"]);
            assert!(out.stdout.is_empty(), "{code}");
            failure(out, reason);
        }
        p.rejects_build(reason);
        failure(p.jx(&["build", "main.jx", "-o", "app"]), reason);
        assert!(!p.0.join("app").exists());
    }
}

#[test]
fn captured_state_keeps_type_checks_and_rejects_reference_cycles() {
    let p = Project::new("closures-cycles");
    failure(
        p.run(
            r#"
interface Step {call(n:i32):i32}
fn make():Step {
    let x:i32=0
    return fn Step(n) {x="wrong";return n}
}
const f=make()
print(f(1))
"#,
        ),
        "expected an in-range i32",
    );
    p.write(
        "main.jx",
        r#"
interface Step {call(n:i32):i32}
fn make():Step {
    let f:Step=fn Step(n)=>n
    f=fn Step(n)=>f(n)
    return f
}
make()
"#,
    );
    failure(p.backends(), "would create a cycle");
}

#[test]
fn formatter_preserves_expression_and_block_callbacks() {
    let p = Project::new("closures-fmt");
    p.write(
        "main.jx",
        concat!(
            "interface Step{call(n:i32):i32}\n",
            "fn apply(cb:Step):i32=>cb(2)\n",
            "print(apply(fn Step(n)=>n+3),apply(fn Step(n){return n*2}))\n",
        ),
    );
    success(p.jx(&["fmt", "--write", "main.jx"]));
    assert!(success(p.jx(&["fmt", "main.jx"])).contains("no changes"));
    assert_eq!(success(p.backends()), "5 4\n");
}

#[test]
fn displaying_callbacks_does_not_reveal_captured_data() {
    let p = Project::new("closures-display");
    p.write(
        "main.jx",
        r#"
interface Read { call():string }
fn make(value:string):Read => fn Read() => value
const f=make("private")
print(f, [f], f())
"#,
    );
    assert_eq!(success(p.backends()), "fn Read {} [fn Read {}] private\n");
}
