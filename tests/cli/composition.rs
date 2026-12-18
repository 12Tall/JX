use super::*;

#[test]
fn explicit_conflict_resolution_and_automatic_forwarding_work_together() {
    let p = Project::new("composition-car");
    p.write("main.jx", include_str!("../../examples/composition.jx"));
    assert_eq!(success(p.backends()), "启动 200 kW 启动 150 kW\n开始导航\n");
}

#[test]
fn repeated_components_and_outer_objects_have_independent_state() {
    let p = Project::new("composition-local");
    p.write(
        "main.jx",
        r#"
class Twin(n:i32, ...Counter(n) as left, ...Counter(value:n*2) as right) {
    add(x:i32=1) => left.add(x)
    rightAdd(x:i32=1) => this.right.add(x)
    sum(left:i32=right.value) => this.left.value+left
    reset() { left.value = 0; this.right.value++ }
}
class Counter(value:i32=0) { add(x:i32=1) { value+=x; return value } }
const a=Twin(3)
const b=Twin(n:3)
print(a.add(),a.add(x:4),a.rightAdd(2),a.sum(),b.sum())
a.reset()
print(a.sum(),b.sum(),a,b)
"#,
    );
    assert_eq!(
        success(p.both()),
        "4 8 8 16 9\n9 9 Twin {n: 3} Twin {n: 3}\n"
    );
}

#[test]
fn component_creation_order_does_not_add_constructor_arguments() {
    let p = Project::new("composition-order");
    p.write(
        "main.jx",
        r#"
let log=0
fn mark(x:i32):i32 {log=log*10+x;return x}
class Bin(a:i32,b:i32=mark(5)) {get()=>a*10+b}
class Box(...Bin(b:mark(2),a:mark(3)), label:i32, ...Clock) { read()=>get()+tick() }
class Clock(t:i32=mark(4)) { tick()=>t }
let box=Box(label:mark(1))
print(log,box.read(),box)
class Other(...Bin(1))
print(Other().get(),log)
"#,
    );
    assert_eq!(success(p.backends()), "1234 36 Box {label: 1}\n15 12345\n");
}

#[test]
fn mixed_parent_and_interface_dispatch_enters_the_right_instance() {
    let p = Project::new("composition-dispatch");
    p.write(
        "main.jx",
        r#"
interface Reader { read(x:i32):i32 }
class Inner(n:i32) { read(x:i32):i32 { n+=x;return n } }
class Other:Inner { read(x)=>-1 }
class Bundle(...Inner(2))
class Base(...Bundle):Reader { twice()=>read(1)+this.read(2) }
class Child(extra:i32):Base { override read(x)=>super.read(x)+extra }
class Negative:Reader { read(x)=>-x }
const c=Child(10)
let xs:Base[]=[Base(),c]
let ys:Reader[]=[c,xs[0],Negative()]
for v in xs {print(v.twice())}
for v in ys {print(v.read(x:3))}
print(xs[1]==ys[0], c, xs[0])
"#,
    );
    assert_eq!(
        success(p.both()),
        "8\n28\n18\n8\n-3\ntrue Child {extra: 10} Base {}\n"
    );
}

#[test]
fn forwarding_preserves_defaults_named_arguments_patterns_and_this() {
    let p = Project::new("composition-args");
    p.write(
        "main.jx",
        r#"
class Inner(n:i32) {
    count(a:i32,b:i32=n,c:i32=b+1) => a*100+b*10+c
    set(n:i32) { this.n=n; return this }
    pair([a,b]:[i32;2],x:i32=a) => a+b+x+n
    bump(){ n++ }
}
class Outer(...Inner(3))
let log=0
const o=Outer()
fn mark(n:i32):i32 { log=10*log+n; return n }
fn receiver():Outer { mark(1);return o }
print(receiver().count(c:mark(2),a:mark(3)),log)
const inner=o.set(6)
o.bump()
print(o.count(2),o.pair([1,2]),inner.n,inner==o.set(8),inner==o)
"#,
    );
    assert_eq!(success(p.backends()), "332 123\n278 11 7 true false\n");
}

#[test]
fn contract_bridges_constrain_only_an_implementing_outer_class() {
    let p = Project::new("composition-contract");
    p.write(
        "main.jx",
        r#"
interface Op { calc(x:i32):i32 }
class Double {calc(x)=>x+x}
class A(...Double):Op
class B(...Double)
class C:B,Op
let ops:Op[]=[A(),C()]
for op in ops {print(op.calc(4))}
print(B().calc("J"),Double().calc("X"))
"#,
    );
    assert_eq!(success(p.both()), "8\n8\nJJ XX\n");
    let out = p.run(
        "interface I { f(x:i32):i32 } class T { f(x)=>1 } class A(...T):I\nprint(A().f(false))",
    );
    failure(out, "expected an in-range i32");
    p.rejects_build("expected I32");
}

#[test]
fn cross_module_forwarding_retains_private_components_and_default_bindings() {
    let p = Project::new("composition-imports");
    p.write(
        "motor.jx",
        r#"
const seed=7
class Hidden(n:i32=seed) { value(x:i32=n+seed):i32=>x }
export class Motor(...Hidden)
"#,
    );
    p.write(
        "box.jx",
        r#"
import {Motor as M} from './motor'
export class Box(...M as motor) { inner()=>motor.value() }
"#,
    );
    p.write(
        "main.jx",
        r#"
import {Box as B} from './box'
class Hidden
const seed=99
class C(tag:i32):B { override value(x:i32=1)=>super.value()+x }
let boxes:B[]=[B(),C(4)]
for b in boxes { print(b.value(),b.inner(),b) }
"#,
    );
    assert_eq!(success(p.backends()), "14 14 Box {}\n15 14 C {tag: 4}\n");
}

#[test]
fn ordinary_composition_stays_public_and_auto_components_are_not_bases() {
    let p = Project::new("composition-privacy");
    let header =
        "class Engine(power:i32=1) {run()=>power}\nclass Car(name:string,...Engine as motor)\n";
    p.write("main.jx",&format!("{header}class Public(engine:Engine)\nconst x=Public(Engine(4))\nprint(x.engine.power,Car(\"x\"),Car(\"y\").run())"));
    assert_eq!(success(p.backends()), "4 Car {name: x} 1\n");
    for (line, msg) in [
        ("print(Car('x').motor.power)", "property 'motor' not found"),
        ("print(Car('x').Engine)", "property 'Engine' not found"),
        ("Car('x').motor=Engine()", "property 'motor' not found"),
        ("const {motor}=Car('x')", "property 'motor' not found"),
        ("const e:Engine=Car('x')", "expected matching struct type"),
        ("print(Car {name:'x'})", "requires constructor call"),
    ] {
        let vm = p.run(&format!("{header}{line}"));
        failure(vm, msg);
        let err = p.build();
        assert!(!String::from_utf8_lossy(&err.stderr).contains("#component:"));
        failure(err, msg);
        assert!(!p.0.join("app").exists());
    }
}

#[test]
fn invalid_components_are_rejected_before_user_code_or_build_output() {
    let p = Project::new("composition-invalid");
    for (src, err) in [
        ("class X(...Missing)", "not a component class"),
        ("interface I {} class X(...I)", "not a component class"),
        ("struct S {} class X(...S)", "not a component class"),
        ("class X(...X)", "composition cycle"),
        ("class X(...Y)\nclass Y:X", "composition cycle"),
        (
            "class X(...Y)\nclass Y(...Z)\nclass Z(...X)",
            "composition cycle",
        ),
        (
            "class T(x:i32)\nclass X(...T)",
            "missing required argument 'x'",
        ),
        (
            "class T(x:i32)\nclass X(...T(x),x:i32)",
            "later parameter 'x'",
        ),
        ("class T\nclass X(...T(z:1))", "unknown argument 'z'"),
        (
            "class T\nclass X(...T,...T as b)",
            "requires distinct aliases",
        ),
        (
            "class T\nclass X(...T as a,...T as a)",
            "duplicate component name",
        ),
        (
            "class T\nclass X(t:i32,...T as t)",
            "conflicts with a member",
        ),
        (
            "class T { f()=>1 } class X(...T as a,...T as b)",
            "component method conflict for 'f'",
        ),
        (
            "class T { f()=>1 } class U { f()=>2 } class X(...T,...U)",
            "component method conflict for 'f'",
        ),
        (
            "class T { f()=>1 } class U { f()=>2 } class X(...T):U",
            "component method conflict for 'f'",
        ),
        (
            "class T { f()=>1 } class X(...T as motor){ swap(){this.motor=T()} }",
            "cannot assign to component",
        ),
        (
            "class T { f()=>1 } interface I {f():string} class X(...T):I",
            "interface signature mismatch",
        ),
    ] {
        let out = p.run(&format!("print(123)\n{src}"));
        assert!(out.stdout.is_empty(), "{src}");
        failure(out, err);
        p.rejects_build(err);
    }
}

#[test]
fn component_alias_identity_and_hidden_edges_are_checked() {
    let p = Project::new("composition-identity");
    p.write("a.jx", "export class E");
    p.write("b.jx", "export class E");
    let src = "import {E as A,E as B} from './a'\nclass C(...A,...B)";
    failure(p.run(src), "requires distinct aliases");
    p.rejects_build("requires distinct aliases");
    p.write(
        "main.jx",
        "import {E as A} from './a'\nimport {E as B} from './b'\nclass C(...A,...B)\nprint(C())",
    );
    assert_eq!(success(p.backends()), "C {}\n");
    p.write(
        "main.jx",
        r#"
class Holder(items:Outer[]) { add(x:Outer)=>items.push(x) }
class Outer(...Holder([]))
const x=Outer()
print(x.add(x))
"#,
    );
    failure(p.backends(), "cycle");
}

#[test]
fn forwarded_tail_recursion_reuses_the_component_receiver() {
    let p = Project::new("composition-tail");
    p.write(
        "main.jx",
        r#"
interface Step { go(n:i32):i32 }
class Worker { go(n:i32):i32=>n==0 ? 42 : next(n-1) }
class Task(...Worker):Step
const tasks:[Step;2]=[Task(),Task()]
fn next(n:i32):i32 => tasks[n%2].go(n)
print(next(100000))
"#,
    );
    assert_eq!(success(p.backends()), "42\n");
}

#[test]
fn inherited_forwarders_verify_the_component_not_its_declaring_base() {
    let p = Project::new("composition-exact-bridge");
    p.write(
        "main.jx",
        r#"
class A { f(x)=>x.take(this) }
class B:A
class Use { take(b:B):i32=>1 }
interface I { f(x:Use):i32 }
class P(...B)
class C:P,I
let items:I[]=[C()]
print(C().f(Use()),items[0].f(Use()))
"#,
    );
    assert_eq!(success(p.backends()), "1 1\n");
}

#[test]
fn explicit_component_selection_can_delegate_a_statement_only_method() {
    let p = Project::new("composition-unit");
    p.write(
        "main.jx",
        r#"
class E { start(){ print(1) } }
class G { start(){ print(2) } }
class C(...E,...G) { start()=>E.start(); other()=>this.G.start() }
class D(...C)
D().start()
C().other()
"#,
    );
    assert_eq!(success(p.backends()), "1\n2\n");
    p.write(
        "main.jx",
        "class E { start(){} } class C(...E) { start()=>E.start() } print(C().start())",
    );
    p.rejects_build("does not return a value");
}

#[test]
fn inferred_component_returns_keep_tail_bridges_and_their_cast_boundary() {
    let p = Project::new("composition-bridge-tail");
    p.write(
        "main.jx",
        r#"
interface Step { go(n:i32):i32 }
class W { go(n:i32)=>n==0 ? 42 : t.go(n-1) }
class T(...W):Step
const t=T()
print(t.go(100000))
"#,
    );
    assert_eq!(success(p.both()), "42\n");
    p.write(
        "worker.jx",
        "export class W { go(n:i32)=>n==0 ? false : go(n-1) }",
    );
    let bad = p.run("import {W} from './worker'\ninterface Step {go(n:i32):i32}\nclass T(...W):Step\nprint(T().go(100000))");
    assert!(String::from_utf8_lossy(&bad.stderr).contains("main.jx:3:"));
    failure(bad, "expected an in-range i32 integer");
    p.rejects_build("expected I32");
}

#[test]
fn private_component_names_are_scoped_per_declaring_class() {
    let p = Project::new("composition-private-layers");
    p.write(
        "base.jx",
        r#"
class E(n:i32=1) { a()=>n }
export class Base(...E as part) { first()=>part.a() }
"#,
    );
    p.write(
        "main.jx",
        r#"
import { Base as Parent } from './base'
class G(n:i32=2) { b()=>n }
class Base(...G as part):Parent { second()=>part.b() }
class Last(...G(3) as super) { third()=>super.b() }
const obj=Base()
print(obj.a(),obj.b(),obj.first(),obj.second(),obj,Last().third())
"#,
    );
    assert_eq!(success(p.backends()), "1 2 1 2 Base {} 3\n");
}

#[test]
fn inherited_components_require_constructor_calls_even_in_skipped_defaults() {
    let p = Project::new("composition-literals");
    let decl = "class E\nclass A(n:i32,...E)\nclass B:A\n";
    for line in [
        "print(B {})",
        "fn f(a=A {n:2})=>a\nprint(f(1))",
        "print(B {n:1})",
    ] {
        let vm = p.run(&format!("{decl}{line}"));
        failure(vm, "requires constructor call");
        p.rejects_build("requires constructor call");
    }
}

#[test]
fn repl_keeps_components_across_submissions_and_rolls_back_failed_imports() {
    let p = Project::new("composition-repl");
    p.write("module.jx", "export class Increment { get()=>100 }");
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
            br#"class Local(n:i32=1) { get(){ n++; return n } }
class Wrapper(
...Local
)
const old=Wrapper()
print(old.get())
import {Increment} from './module'; class Temp(...Increment); missing()
class Temp(...Local(8))
print(Temp().get(),old.get())
class Bad(...Increment)
import {Increment as New} from './module'
class Another(...New)
print(Another().get(),old.get())
"#,
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "2\n9 3\n100 4\n",
        "{err}"
    );
    assert!(
        err.contains("unknown function 'missing'") && err.contains("not a component class"),
        "{err}"
    );
    assert_eq!(err.lines().count(), 2, "{err}");
}
