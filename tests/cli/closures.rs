use super::*;

#[test]
fn arrow_lambdas_accept_direct_and_higher_order_calls() {
    let p = Project::new("lambda-calls");
    p.write(
        "main.jx",
        r#"
fn apply(f,x)=>f(x)
const inc=x=>x+1
const add=(x,y)=>x+y
const absolute=(n:i32)=>{if n<0{return -n};return n}
print(inc(2),add(3,4),absolute(-5),apply(v=>v*3,4),(()=>7)())
"#,
    );
    success(p.jx(&["check", "main.jx"]));
    assert_eq!(success(p.backends()), "3 7 5 12 7\n");
    success(p.jx(&["fmt", "--write", "main.jx"]));
    assert!(success(p.jx(&["fmt", "main.jx"])).contains("no changes"));
    assert_eq!(success(p.backends()), "3 7 5 12 7\n");
}

#[test]
fn arrow_lambda_factories_own_independent_captured_cells() {
    let p = Project::new("lambda-state");
    p.write(
        "main.jx",
        r#"
fn make(n)=>x=>{n+=x;return n}
const a=make(10)
const alias=a
const b=make(1)
print(a(1),alias(2),b(4),make(5)(2))
"#,
    );
    assert_eq!(success(p.backends()), "11 13 5 7\n");
}

#[test]
fn arrow_lambdas_share_inferred_locals_and_call_imported_closures() {
    let p = Project::new("lambda-import");
    p.write("lib.jx", "export fn shift(n)=>x=>x+n");
    p.write(
        "main.jx",
        r#"
import {shift as offset} from "./lib"
fn run(n){
    let total=n
    const add=i=>{total+=i;return total}
    const get=()=>total
    const twice=i=>i*2
    const adjust=x=>twice(x)+n
    print(add(2),get(),adjust(3))
    return get()
}
run(3)
print(offset(4)(2))
"#,
    );
    assert_eq!(success(p.backends()), "5 5 9\n6\n");
}

#[test]
fn arrow_lambdas_hold_read_leases_until_scope_exit_or_throw() {
    let p = Project::new("lambda-lease");
    p.write(
        "main.jx",
        r#"
import {buffer,borrowRead as share,read,tryClose} from "std.resource"
fn direct(b){const r=share(b);return i=>read(r,i)}
fn wrapped(b){const r=[share(b)];return i=>read(r[0],i)}
fn relay(b)=>wrapped(b)
const a=buffer(1)
{const f=direct(a);print(f(0),tryClose(a))}
print(tryClose(a))
const b=buffer(1)
try {
    const f=relay(b)
    print(f.call(0),tryClose(b))
    throw "exit"
} catch(e){print(e,tryClose(b))}
"#,
    );
    assert_eq!(success(p.backends()), "0 false\ntrue\n0 false\nexit true\n");
}

#[test]
fn arrow_lambda_object_expressions_preserve_named_function_syntax() {
    let p = Project::new("lambda-object");
    let program = r#"
fn object()=>{x:1}
const wrap=x=>({x:x+1})
print(object().x,wrap(3).x)
"#;
    assert_eq!(success(p.run(program)), "1 4\n");
}

#[test]
fn inferred_lambda_captures_do_not_enable_untyped_user_class_fields() {
    let p = Project::new("lambda-class");
    let program = r#"
class Closure(value)
fn make(n)=>x=>x+n
print(make(1)(Closure(2).value))
"#;
    assert_eq!(success(p.run(program)), "3\n");
    p.rejects_build("requires explicit types for all fields of class 'Closure'");
}

#[test]
fn inferred_capture_layouts_never_change_vm_integer_widths() {
    let p = Project::new("lambda-width");
    for (program, expected, rust, _jx) in [
        (
            "fn make(n)=>()=>n\nprint(make(1)(),make(false)())",
            "1 false\n",
            "consistent type for each captured variable",
            "consistent type for each captured variable",
        ),
        (
            "fn make(n)=>x=>{n=x;return n>>>1}\nprint(make(i64(7))(-1))",
            "2147483647\n",
            "cannot change the type of a captured variable",
            "cannot change the type of a captured variable",
        ),
        (
            "fn make(n){const a=n;return x=>{a[0]=x;return a[0]>>>1}}\nprint(make([i64(7)])(-1))",
            "2147483647\n",
            "strict AOT expected I64, got I32",
            "JX backend: expected i64, got i32",
        ),
    ] {
        assert_eq!(success(p.run(program)), expected);
        p.rejects_build(rust);
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        failure(machine::compile(&p), _jx);
    }
    p.write(
        "main.jx",
        "fn make(n:i64)=>x=>{n=x;return n>>>1}\nprint(make(7)(-1))",
    );
    assert_eq!(success(p.backends()), "9223372036854775807\n");
}

#[test]
fn invalid_arrow_lambdas_fail_before_execution() {
    let p = Project::new("lambda-errors");
    for (source, reason) in [
        ("const f=x=>y=>x+y", "cannot be nested"),
        ("const f=(x,x)=>x", "duplicate parameter"),
        ("const f=(x=1)=>x", "simple required names"),
        ("const f=x=>x;f(...[1])", "argument spread requires"),
        ("const f=x=>{if x>0{return x}}", "lambda must return"),
        ("const f=()=>", "expected expression"),
        ("const f=(x)\n=>x", "expected expression"),
        ("while false {const f=x=>{break;return x}}", "break outside"),
    ] {
        p.write("main.jx", &format!("print(1)\n{source}"));
        for action in ["run", "check", "fmt"] {
            let out = p.jx(&[action, "main.jx"]);
            assert!(out.stdout.is_empty(), "{source}");
            failure(out, reason);
        }
        p.rejects_build(reason);
    }
}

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
