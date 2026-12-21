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
fn nested_arrow_lambdas_return_callable_values_and_shadow_parameters() {
    let p = Project::new("lambda-nested");
    p.write(
        "main.jx",
        r#"
const add=x=>y=>x+y
const plus=add(7)
print(add(2)(3),(x=>y=>x+y)(4)(5),plus(3),plus.call(5))
const pick=x=>x=>x+1
const sum=x=>y=>z=>x+y+z
print(pick(9)(3),sum(1)(2)(3))
"#,
    );
    let expected = "5 9 10 12\n4 6\n";
    assert_eq!(success(p.backends()), expected);
    success(p.jx(&["fmt", "--write", "main.jx"]));
    assert!(success(p.jx(&["fmt", "main.jx"])).contains("no changes"));
    assert_eq!(success(p.backends()), expected);
}

#[test]
fn nested_arrow_lambdas_share_only_their_lexical_cells() {
    let p = Project::new("lambda-nested-state");
    p.write(
        "main.jx",
        r#"
const make=n=>{
    let total=n
    const add=v=>{total+=v;return total}
    total++
    return add
}
const a=make(1)
const b=make(10)
print(a(2),a(3),b(1))
fn counters(total){
    const scale=step=>n=>{total+=step*n;return total}
    const first=scale(2)
    const second=scale(3)
    print(first(4),second(5),total)
    return total
}
counters(1)
"#,
    );
    assert_eq!(success(p.backends()), "4 7 12\n9 24 24\n");
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn arrays_dispatch_distinct_lambdas_by_index() {
    let p = Project::new("lambda-array");
    for (source, expected) in [
        (
            r#"const make=(n:i32)=>{
    let t:i32=n
    const add=(k:i32)=>{t+=k;return t}
    const dec=(k:i32)=>{t-=k;return t}
    return [add,dec]
}
const fs=make(5)
print(fs[0].call(2),fs[1].call(1))
"#,
            "7 6\n",
        ),
        (
            r#"const f=x=>x+1;const g=x=>x*2
const fs=[f,g];const alias=fs
let cursor=0
fn next(){const i=cursor;cursor++;return i}
fn arg(){print("arg",cursor);return 4}
print(alias[next()].call(arg()),fs[next()].call(arg()),cursor)
"#,
            "arg 1\narg 2\n5 8 2\n",
        ),
        (
            r#"const fs=[(x,y)=>x-y,(x,y)=>x+y]
for i in 0..2 {
    const h=fs[i]
    print(h.call(y:2,x:9))
}
"#,
            "7\n11\n",
        ),
        (
            r#"const fs=[x=>x+1,x=>x*2]
fn arg(){print("late");return 4}
for i in [-1,2] {
    try {print(fs[i].call(arg()))} catch(e){print(e)}
}
print(fs[1].call(5))
"#,
            "index out of bounds\nindex out of bounds\n10\n",
        ),
        (
            r#"const a=x=>x+1;const b=y=>y*3
fn pick(first)=>first?[a,b]:[b,a]
const fs=pick(true);const alias=fs
const other=[a,b];other[0]=42
const more=[x=>x*2,y=>y-3]
alias[1]=more[0]
print(other[0],fs[0].call(5),fs[1].call(5))
"#,
            "42 6 10\n",
        ),
    ] {
        p.write("main.jx", source);
        check_elf_only(&p.0, "main.jx", expected, "lambda-array");
    }
    for (source, reason) in [
        (
            "const fs=[x=>x+1,(x,y)=>x+y];print(fs[0].call(7))",
            "incompatible polymorphic signature",
        ),
        (
            "const fs=[x=>x+1,y=>y*3];print(fs[0].call(x:7))",
            "incompatible polymorphic signature",
        ),
        (
            "const fs=[(x:i32)=>x+1,(x:i64)=>x+1];print(fs[0].call(7))",
            "incompatible polymorphic parameter",
        ),
        (
            r#"import {buffer} from "std.resource"
const fs=[x=>buffer(x),x=>x]
print(fs[1].call(7))
"#,
            "incompatible lambda return types",
        ),
        (
            r#"import {buffer} from "std.resource"
const fs=[x=>[buffer(x)],x=>x]
print(fs[1].call(7))
"#,
            "incompatible lambda return types",
        ),
        (
            r#"import {buffer,borrowRead,read} from "std.resource"
fn make(b){const r=borrowRead(b);return (i:i32)=>read(r,i)}
const b=buffer(1)
const fs=[x=>[make(b)],x=>x]
print(fs[1].call(0))
"#,
            "incompatible lambda return types",
        ),
    ] {
        p.write("main.jx", source);
        failure(machine::compile(&p), reason);
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn destructured_lambda_arrays_use_defaults_and_isolate_rest_writes() {
    let p = Project::new("lambda-array-patterns");
    for (source, expected) in [
        (
            r#"const [a,...tail]=[x=>x+1,x=>x*2]
print(a.call(3),tail[0].call(3))
const alias=tail
alias[0]=x=>x-2
print(tail[0].call(3))
"#,
            "4 6\n1\n",
        ),
        (
            r#"const fallback=x=>x-2
const fs=[x=>x+1,x=>x*2]
const [a,b=fallback,c=fallback]=fs
print(a.call(3),b.call(3),c.call(3))
"#,
            "4 6 1\n",
        ),
        (
            r#"const fs=[x=>x+1,x=>x*2]
const [a,...nums]=fs
const [b,...words]=fs
nums[0]=42
words[0]="changed"
print(nums[0],words[0],a.call(3),b.call(3),fs[1].call(3))
"#,
            "42 changed 4 4 6\n",
        ),
        (
            r#"const f=x=>x+1;const g=x=>x*2
const fs=[f,g];const other=[f,g]
const [a,...tail]=fs
other[1]="changed"
fs[1]=x=>x-1
print(a.call(5),tail[0].call(5),fs[1].call(5),other[1])
"#,
            "6 10 4 changed\n",
        ),
        (
            r#"fn make(n)=>[x=>x+n,y=>y*n]
fn ix(i){print("ix",i);return i}
fn pick(flag,i){
    const [[a,...tail],[c,g,h=flag?tail[ix(i)]:c]]=[make(2),make(10)]
    return h
}
print(pick(false,9).call(3))
print(pick(true,0).call(3))
try {print(pick(true,9).call(3))} catch(err){print(err)}
"#,
            "13\nix 0\n6\nix 9\nindex out of bounds\n",
        ),
    ] {
        p.write("main.jx", source);
        check_elf_only(&p.0, "main.jx", expected, "lambda-array");
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn lambda_arrays_preserve_mixed_return_layouts_and_aliases() {
    let p = Project::new("lambda-array-returns");
    for (source, expected) in [
        (
            r#"const fs=[x=>[x,x+1],x=>["a","v"+String(x),"c"]]
for i in 0..2 {
    const a=fs[i].call(7)
    print(a.length,a[i],a)
}
"#,
            "2 7 [7, 8]\n3 v7 [a, v7, c]\n",
        ),
        (
            r#"const fs=[x=>[x],y=>y*3]
for i in 0..2 {print(fs[i].call(7))}
"#,
            "[7]\n21\n",
        ),
        (
            r#"class A(value:i32)
class B(flag:bool,value:string)
const fs=[x=>A(x),x=>B(true,String(x)+"!")]
for i in 0..2 {print(fs[i].call(4).value)}
"#,
            "4\n4!\n",
        ),
        (
            r#"class Box(v:i32)
const fs=[x=>Box(x),x=>({flag:true,v:"hi"})]
for i in 0..2 {
    const a=fs[i].call(7)
    const alias=a
    print(a.v)
    alias.v=10+i
    print(a.v)
}
"#,
            "7\n10\nhi\n11\n",
        ),
        (
            r#"const fs=[x=>[x,x+1],x=>["v"+String(x),"b"]]
for i in 0..2 {
    const a=fs[i].call(3)
    const alias=a
    alias[i]=alias[1-i]
    print(a)
}
"#,
            "[4, 4]\n[v3, v3]\n",
        ),
    ] {
        p.write("main.jx", source);
        check_elf_only(&p.0, "main.jx", expected, "lambda-array");
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn lambda_array_calls_bind_names_to_the_selected_parameter_order() {
    let p = Project::new("lambda-array-named");
    for (source, expected) in [
        (
            r#"const fs=[x=>12/x,y=>y*3,x=>x>2,x=>"v"+String(x),x=>i64(x)]
for i in 0..5 {print(fs[i].call(5))}
"#,
            "2.4\n15\ntrue\nv5\n5\n",
        ),
        (
            r#"const fs=[(x,y)=>x-y,(y,x)=>10*x+y]
fn tag(n){print(n);return n}
for i in 0..2 {
    print(fs[tag(i)].call(y:tag(2),x:tag(9)))
}
"#,
            "0\n2\n9\n7\n1\n2\n9\n92\n",
        ),
        (
            r#"const fs=[(x:i32,y:string)=>x+y.length,(y:string,x:i32)=>x-y.length]
for i in 0..2 {
    const h=fs[i]
    print(h.call(x:10,y:"abc"),h.call(y:"ab",x:5))
}
"#,
            "13 7\n7 3\n",
        ),
        (
            r#"const fs=[(x,y)=>x-y,(y,x)=>x-y]
for i in 0..2 {
    print(fs[i].call(9,2),fs[i].call(y:2,x:9))
}
"#,
            "7 7\n-7 7\n",
        ),
        (
            r#"const fs=[(z,x,y)=>z+x-y,(z,y,x)=>z-x+y]
for i in 0..2 {
    print(fs[i].call(10,y:3,x:5))
}
"#,
            "12\n8\n",
        ),
    ] {
        p.write("main.jx", source);
        check_elf_only(&p.0, "main.jx", expected, "lambda-array");
    }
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
fn destructured_temporary_leases_drop_on_return_partial_binding_and_failure() {
    let p = Project::new("destructured-leases");
    p.write(
        "main.jx",
        r#"
import {buffer,borrowRead,read,tryClose} from "std.resource"
fn make(b,d)=>[borrowRead(b),borrowRead(d)]
fn consume([a,b]){print(read(a,0),read(b,0));return 0}
fn check(){
    const b=buffer(1);const d=buffer(1)
    consume(make(b,d))
    print(tryClose(b),tryClose(d))
    const e=buffer(1);const f=buffer(1)
    {const [a]=make(e,f);print(read(a,0),tryClose(e),tryClose(f))}
    print(tryClose(e))
    const g=buffer(1);const h=buffer(1)
    try {const [x,y,z]=make(g,h);print("unexpected")}
    catch(err){print(err,tryClose(g),tryClose(h))}
    return 0
}
check()
"#,
    );
    assert_eq!(
        success(p.backends()),
        "0 0\ntrue true\n0 false true\ntrue\nindex out of bounds true true\n"
    );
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
        (
            "const f=x=>{const k=x;return y=>{k=y;return k}}",
            "cannot assign to const 'k'",
        ),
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

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn reassigned_lambdas_release_leases_at_the_owning_block_exit() {
    let p = Project::new("lambda-reassigned-lease");
    let source = r#"import {buffer,borrowRead,read,tryClose} from "std.resource"
fn make(b,d){
    const r=borrowRead(b);const s=borrowRead(d)
    const a=x=>read(r,0)+x
    const c=y=>read(s,0)+y*2
    return [a,c]
}
const b=buffer(1);const d=buffer(1)
{
    let a=x=>x;
    ASSIGN
    print(a.call(3),tryClose(b))
}
print(tryClose(b),tryClose(d))
"#;
    for assignment in [
        "[a]=make(b,d)",
        "const fs=make(b,d);a=fs[0]",
        "{const fs=make(b,d);[a]=fs;fs[0]=fs[1]}",
    ] {
        p.write("main.jx", &source.replace("ASSIGN", assignment));
        check_elf_only(&p.0, "main.jx", "3 false\ntrue true\n", "lambda-array");
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn failing_destructuring_defaults_preserve_all_previous_callbacks() {
    let p = Project::new("lambda-try-default");
    p.write(
        "main.jx",
        r#"import {buffer,borrowRead,read,tryClose} from "std.resource"
fn make(b,d){
    const r=borrowRead(b);const s=borrowRead(d)
    const a=x=>read(r,0)+x
    const c=y=>read(s,0)+y*2
    return [a,c]
}
fn run(b,d,e,f,i){
    let [a,c]=make(b,d)
    let h=c
    try {
        const fs=make(e,f);
        [a,c,h=fs[i]]=fs
    } catch(err){print(err)}
    print(a.call(3),c.call(4),h.call(5),tryClose(b),tryClose(d),tryClose(e),tryClose(f))
    return 0
}
for i in [4,0] {
    const b=buffer(1);const d=buffer(1)
    const e=buffer(1);const f=buffer(1)
    run(b,d,e,f,i)
    print(tryClose(b),tryClose(d),tryClose(e),tryClose(f))
}
"#,
    );
    let expected = concat!(
        "index out of bounds\n",
        "3 8 10 false false true true\ntrue true true true\n",
        "3 8 5 true true false false\ntrue true true true\n",
    );
    check_elf_only(&p.0, "main.jx", expected, "lambda-array");
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn loop_callbacks_keep_captures_until_replaced() {
    let p = Project::new("lambda-loop-rebind");
    p.write(
        "main.jx",
        r#"import {buffer,borrowRead,read,tryClose} from "std.resource"
fn make(b,n){const r=borrowRead(b);return (x:i32)=>read(r,0)+x+n}
const b=buffer(1)
{
    let f=(x:i32)=>x
    for i in 0..3 {
        if i==0 {f=make(b,10)}
        if i==2 {f=(x:i32)=>x*2}
        print(f.call(3),tryClose(b))
    }
}
print(tryClose(b))
"#,
    );
    check_elf_only(
        &p.0,
        "main.jx",
        "13 false\n13 false\n6 true\ntrue\n",
        "lambda-array",
    );
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn later_rebinding_preserves_named_calls_on_earlier_reads_and_aliases() {
    let p = Project::new("lambda-prior-names");
    p.write(
        "main.jx",
        r#"fn run(flag){
    let f=x=>x+1
    const before=f.call(x:3)
    const alias=f
    if flag {f=y=>y*2}
    print(before,alias.call(x:4),f.call(5))
    return 0
}
run(true)
run(false)
"#,
    );
    check_elf_only(&p.0, "main.jx", "4 5 10\n4 5 6\n", "lambda-array");
}
