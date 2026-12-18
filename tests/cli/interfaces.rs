use super::*;

#[test]
fn interface_calls_mix_direct_receivers_and_runtime_arrays() {
    let p = Project::new("interfaces-speakers");
    p.write("main.jx", include_str!("../../examples/interfaces.jx"));
    assert_eq!(success(p.backends()), "旺财 汪汪\n汪汪\n喵喵\n");
}

#[test]
fn multiple_contracts_accept_shared_signatures_and_forward_declarations() {
    let p = Project::new("interfaces-multiple");
    p.write(
        "main.jx",
        r#"
class Both(n:i32) : Left, Right {
    read() => n
    change(x) { n += x; return read() }
    text() => `n=${n}`
}
interface Left { read():i32; change(x:i32):i32 }
interface Right { text():string; read():i32 }
fn same(a:Left,b:Right) => a==b
const obj=Both(4)
let a:Left=obj
let b:Right=obj
print(a.change(x:5),b.text(),a.read(),b.read(),same(a,b))
print(same(obj,Both(9)))
"#,
    );
    assert_eq!(success(p.backends()), "9 n=9 9 9 true\nfalse\n");
}

#[test]
fn interface_array_writes_keep_identity_and_observe_live_replacements() {
    let p = Project::new("interfaces-array");
    p.write(
        "main.jx",
        r#"
interface Step { hit(x:i32):i32 }
class A(n:i32=0):Step { hit(x){ n+=x; return n } }
class B(n:i32=10):Step { hit(x){ n-=x; return n } }
const a=A()
const b=B()
let cells:Step[]=[a,b]
const alias=cells
for s,i in cells {
    if i==0 { alias[1]=a; alias.push(b) }
    print(s.hit(x:2))
}
const last=cells.pop()
print(last==b,last.hit(3),a.n,b.n,alias==cells)
const pair:[Step;2]=[b,a]
print(pair[0].hit(1),pair[1].hit(1),pair)
"#,
    );
    assert_eq!(
        success(p.backends()),
        "2\n4\ntrue 7 4 7 true\n6 5 [B {n: 6}, A {n: 5}]\n"
    );
}

#[test]
fn interface_results_fields_and_conditional_receivers_preserve_aliases() {
    let p = Project::new("interfaces-results");
    p.write(
        "main.jx",
        r#"
interface Value { get():i32 }
class One : Value {get()=>1}
class Two : Value {get()=>2}
class Holder(value:Value) { set(value:Value) {this.value=value;return this} }
fn choose(flag:bool):Value => flag ? One() : Two()
fn chooseAgain(flag:bool):Value { if flag { return One() }; return Two() }
const h=Holder(choose(true))
const old=h.value
const next=chooseAgain(false)
print(h.set(next).value.get(),old.get(),h.value==next,old==next)
let x:Value=One()
print(x.get())
x=Two()
print(x.get(),choose(false).get(),chooseAgain(true).get())
"#,
    );
    assert_eq!(success(p.backends()), "2 1 true false\n1\n2 2 1\n");
}

#[test]
fn strict_context_conditionals_dispatch_through_parameters_assignments_and_fields() {
    let p = Project::new("interfaces-context");
    let program = r#"
class Wrap(value:R)
struct Box { value:R }
fn use(r:R):i32 => r.get()
fn run(flag:bool):i32 {
    let r:R=A()
    r=flag ? A() : B()
    const wrap=Wrap(flag ? A() : B())
    const box=Box {value:flag ? A() : B()}
    print(use(flag ? A() : B()),use(r:flag ? A() : B()),r.get(),wrap.value.get(),box.value.get())
    wrap.value=flag ? B() : A()
    box.value=flag ? B() : A()
    print(wrap.value.get(),box.value.get())
    return r.get()
}
print(run(true),run(false))
"#;
    for header in [
        "interface R { get():i32 }\nclass A:R { get()=>1 }\nclass B:R { get()=>2 }",
        "class R { get()=>0 }\nclass A:R { get()=>1 }\nclass B:R { get()=>2 }",
    ] {
        p.write("main.jx", &format!("{header}\n{program}"));
        assert_eq!(
            success(p.backends()),
            "1 1 1 1 1\n2 2\n2 2 2 2 2\n1 1\n1 2\n"
        );
    }
}

#[test]
fn strict_context_nested_conditional_returns_keep_identity_and_skip_unused_arms() {
    let p = Project::new("interfaces-context-return");
    p.write(
        "main.jx",
        r#"
class Base(n:i32) { get()=>n }
class Child:Base { get()=>n+1 }
const a=Base(10)
const b=Child(20)
let trace=0
fn left():Base { trace=trace*10+1; return a }
fn right():Child { trace=trace*10+2; return b }
fn choose(first:bool,second:bool):Base {
    defer print("done")
    return first ? left() : second ? right() : left()
}
fn use(r:Base):i32=>r.get()
print(use(true ? a : b),use(false ? a : b))
const x=choose(true,true)
const y=choose(false,true)
const z=choose(false,false)
y.n+=10
print(trace,x==a,y==b,z==a,x.get(),y.get(),b.n)
"#,
    );
    assert_eq!(
        success(p.backends()),
        "10 21\ndone\ndone\ndone\n121 true true true 10 31 30\n"
    );
}

#[test]
fn strict_context_conditionals_reject_unrelated_lookalikes() {
    let p = Project::new("interfaces-context-reject");
    let error = "expected matching struct type";
    for contract in ["interface R { get():i32 }", "class R { get()=>0 }"] {
        let source = format!(
            "{contract}\nclass A:R {{ get()=>1 }}\nclass B {{ get()=>2 }}\n\
             fn use(r:R):i32=>r.get()\nprint(use(false ? A() : B()))"
        );
        failure(p.run(&source), error);
        p.rejects_build(error);
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            failure(machine::compile(&p), error);
            assert!(!p.0.join("app").exists());
        }
    }
}

#[test]
fn parent_interface_and_super_share_state_without_slicing() {
    let p = Project::new("interfaces-super");
    p.write(
        "main.jx",
        r#"
interface Read { get():i32 }
interface Extra { again():i32 }
class Base(n:i32) : Read { get() => n }
class Mid : Base, Extra { override get()=>super.get()+1; again()=>get()+get() }
class Child : Mid { get()=>super.get()+1 }
const child=Child(2)
const b=Base(7)
let all:Base[]=[child,b]
let read:Read[]=[b,child]
let extra:Extra[]=[child,Mid(8)]
all[0].n+=3
print(all[0].get(),read[1].get(),extra[0].again(),child.n)
print(all[0]==read[1],all[1]==extra[0],read[1]==child)
"#,
    );
    assert_eq!(success(p.backends()), "7 7 14 5\ntrue false true\n");
}

#[test]
fn an_inherited_untyped_method_is_constrained_only_on_implementing_subclasses() {
    let p = Project::new("interfaces-inherited");
    p.write(
        "main.jx",
        r#"
interface Double { twice(x:i32):i32 }
class Generic { twice(x) => x+x }
class Numbers : Double, Generic
class More : Numbers { override twice(x) => super.twice(x)+1 }
let items:Double[]=[Numbers(),More()]
for item in items {print(item.twice(7))}
print(Generic().twice("x"))
"#,
    );
    assert_eq!(success(p.backends()), "14\n15\nxx\n");
}

#[test]
fn named_dispatch_evaluates_receiver_then_actuals_once() {
    let p = Project::new("interfaces-order");
    p.write(
        "main.jx",
        r#"
interface Calc { mix(a:i32,b:i32):i32 }
class A : Calc { mix(a,b) => 10*a+b }
class B : Calc { mix(a,b) => 10*b+a }
let trace=0
fn mark(i:i32):i32 { trace=10*trace+i; return i }
let ops:Calc[]=[A(),B()]
fn replace():i32 { ops[1]=A(); return mark(2) }
print(ops[mark(1)].mix(b:replace(),a:mark(3)),trace,ops[1].mix(1,2))
"#,
    );
    assert_eq!(success(p.backends()), "23 123 12\n");
}

#[test]
fn exported_interfaces_keep_private_types_and_defining_module_state() {
    let p = Project::new("interfaces-imports");
    p.write(
        "contract.jx",
        r#"
class Key(id:i32)
export interface Codec { transform(x:Key):Key }
export fn run(op:Codec,n:i32):i32 => op.transform(Key(n)).id
"#,
    );
    p.write(
        "impl.jx",
        r#"
import {Codec as Trait} from "./contract"
let marker=0
class Add : Trait { transform(x) { marker++; x.id+=marker; return x } }
export fn make():Trait=>Add()
"#,
    );
    p.write(
        "main.jx",
        r#"
import {Codec as C,run} from "./contract"
import {make} from "./impl"
class Key(id:string)
class Twice : C {transform(x){x.id*=2; return x}}
let ops:C[]=[make(),Twice(),make()]
for op in ops {print(run(op,6))}
"#,
    );
    assert_eq!(success(p.backends()), "7\n12\n8\n");
}

#[test]
fn interface_dispatch_keeps_tail_recursion_bounded() {
    let p = Project::new("interfaces-tail");
    p.write(
        "main.jx",
        r#"
interface Hop { jump(n:i32):i32 }
class A : Hop { jump(n) => n==0 ? 11 : turn(n-1) }
class B : Hop { jump(n) => n==0 ? 22 : turn(n-1) }
const hops:[Hop;2]=[A(),B()]
fn turn(n:i32):i32 => hops[n%2].jump(n)
print(turn(100000))
"#,
    );
    assert_eq!(success(p.backends()), "11\n");
}

#[test]
fn interface_contract_errors_prevent_initialization_and_artifacts() {
    let p = Project::new("interfaces-invalid");
    for (src, err) in [
        ("interface I { f():i32 } class C : I", "missing method 'f'"),
        (
            "interface I { f():i32 } class C(f:i32) : I",
            "missing method 'f'",
        ),
        (
            "interface I { f():i32 } class C : I { f()=>false }",
            "interface signature mismatch",
        ),
        (
            "interface I { f(x:i32):i32 } class C : I { f(y)=>y }",
            "interface signature mismatch",
        ),
        (
            "interface I { f(x:i32):i32 } class C : I { f(x:string)=>1 }",
            "interface signature mismatch",
        ),
        (
            "interface I { f(x:i32):i32 } class C : I { f(x=1)=>1 }",
            "interface signature mismatch",
        ),
        (
            "interface I { f():i32 } class C : I { f() {if true {return 1}} }",
            "interface signature mismatch",
        ),
        (
            "interface I { f():i32 } interface J { f():string } class C:I,J {f()=>1}",
            "incompatible interface signatures",
        ),
        ("interface I {} class C : I,I", "duplicate interface"),
        ("interface I {} class C : I()", "has no constructor"),
        ("interface I { f():Missing }", "unknown type 'Missing'"),
        ("interface I { f(this:i32):i32 }", "cannot declare 'this'"),
        (
            "interface I {} class C : I { override f()=>1 }",
            "requires a parent class",
        ),
        ("class A\nclass B\nclass C : A,B", "only one parent class"),
    ] {
        let out = p.run(&format!("print(123)\n{src}"));
        assert!(out.stdout.is_empty());
        failure(out, err);
        p.rejects_build(err);
    }
}

#[test]
fn interface_implementation_is_nominal_and_array_aliases_are_invariant() {
    let p = Project::new("interfaces-nominal");
    p.write(
        "a.jx",
        "export interface I { f():i32 }\nexport class Yes : I { f()=>1 }",
    );
    p.write("b.jx", "export interface I { f():i32 }");
    let header =
        "import {I as First, I as Again, Yes} from './a'\nimport {I as Second} from './b'\n";
    failure(
        p.run(&format!("{header}class C : First,Again {{f()=>1}}")),
        "duplicate interface",
    );
    p.rejects_build("duplicate interface");
    for src in [
        "const x:Second=Yes()",
        "class No {f()=>1}\nlet x:First=No()",
        "let xs:First[]=[Yes()]\nclass No {f()=>2}\nxs.push(No())",
    ] {
        failure(
            p.run(&format!("{header}{src}")),
            "expected matching struct type",
        );
        p.rejects_build("expected matching struct type");
    }
    failure(
        p.run(&format!(
            "{header}let xs:Yes[]=[Yes()]\nlet entries:First[]=xs"
        )),
        "incompatible array element type",
    );
    assert!(!p.build().status.success());
    assert!(!p.0.join("app").exists());
}

#[test]
fn interface_values_cannot_fabricate_objects_or_cycles() {
    let p = Project::new("interfaces-cycles");
    for construct in ["I {}", "I()"] {
        failure(
            p.run(&format!("interface I {{}}\nprint({construct})")),
            "cannot construct interface",
        );
        assert!(!p.build().status.success());
        assert!(!p.0.join("app").exists());
    }
    p.write(
        "main.jx",
        r#"
interface Node { count():i32 }
class Branch(children:Node[]=[]) : Node { count()=>children.length }
const b=Branch()
b.children.push(b)
"#,
    );
    failure(p.backends(), "cycl");
}

#[test]
fn contextual_interfaces_win_over_a_common_parent_without_the_contract() {
    let p = Project::new("interfaces-join");
    p.write(
        "main.jx",
        r#"
interface I { get():i32 }
class Base
class A : Base,I { get()=>1 }
class B : Base,I { get()=>2 }
fn pick(flag:bool):I => flag ? A() : B()
print(pick(false).get())
let xs:I[]=[true ? A() : B()]
xs.push(false ? A() : B())
for x in xs { print(x.get()) }
"#,
    );
    assert_eq!(success(p.backends()), "2\n1\n2\n");
}

#[test]
fn inherited_this_can_satisfy_an_interface_declared_only_on_the_child() {
    let p = Project::new("interfaces-bridge");
    p.write(
        "base.jx",
        r#"
export interface View { view():View; get():i32 }
export class Root { view()=>this }
"#,
    );
    p.write(
        "main.jx",
        r#"
import {View as V, View as Alias, Root as Parent} from "./base"
class Item : Parent,V { get()=>7 }
let x:Alias=Item()
print(x.view().get(),x.view()==x)
"#,
    );
    assert_eq!(success(p.both()), "7 true\n");
}

#[test]
fn forward_return_layouts_and_rebound_contract_parameters_remain_polymorphic() {
    let p = Project::new("interfaces-forward");
    p.write(
        "main.jx",
        r#"
class Base { get():i32=>1 }
class Child : Base { get()=>2 }
fn pick(flag:bool):Base => flag ? Base() : later()
fn later():Base => Child()
fn relay() => pick(false)
const stored = relay()
interface Service { replace(x:Base):i32 }
class Worker : Service {
    replace(x) { x=Base(); return x.get() }
}
let s:Service=Worker()
print(pick(false).get(),Worker().replace(Child()),s.replace(Child()),stored.get(),relay().get())
"#,
    );
    assert_eq!(success(p.both()), "2 1 1 2 2\n");
}

#[test]
fn interface_only_joins_revisit_forward_calls_and_globals() {
    let p = Project::new("interfaces-join-forward");
    p.write(
        "main.jx",
        r#"
interface I { get():i32 }
class A:I { get()=>1 }
class B:I { get()=>2 }
fn pick(flag:bool) => flag ? A() : later()
fn later() => B()
fn outer() => pick(false)
const first = true ? A() : second
const second = B()
print(first.get(), outer().get())
"#,
    );
    assert_eq!(success(p.backends()), "1 2\n");
}

#[test]
fn inherited_implementations_must_return_before_initializers_can_run() {
    let p = Project::new("interfaces-incomplete");
    for body in ["if ok { return 1 }", "if ok { return 1 }; return"] {
        let src = format!(
            "interface I {{ get(ok:bool):i32 }}\nclass Base {{ get(ok:bool) {{ {body} }} }}\nclass C : Base,I\nprint(123)\nprint(C().get(false))"
        );
        let vm = p.run(&src);
        assert!(vm.stdout.is_empty());
        failure(vm, "interface signature mismatch");
        p.rejects_build("interface signature mismatch");
    }
}

#[test]
fn repl_interfaces_survive_growth_without_retaining_failed_implementations() {
    let p = Project::new("interfaces-repl");
    p.write("i.jx", "export interface Foreign { f():i32 }");
    let mut child = Command::new(JX)
        .current_dir(&p.0)
        .arg("repl")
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
            br#"interface Local {
 f():i32
}
class A : Local { f()=>2 }
let xs:Local[]=[A()]
import {Foreign} from './i'; class B : Local,Foreign { f()=>3 }; missing()
import {Foreign as Other} from './i'
class B : Local,Other { f()=>4 }
let b:Other=B()
print(xs.push(b),xs[0].f(),xs[1].f())
class C : Foreign { f()=>5 }
print(b.f())
"#,
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "2 2 4\n4\n",
        "{err}"
    );
    assert!(
        err.contains("unknown function 'missing'")
            && err.contains("'Foreign' is not a parent class"),
        "{err}"
    );
    assert_eq!(err.lines().count(), 2, "{err}");
}
