use super::*;

#[test]
fn automatic_constructors_group_required_before_defaults_without_reordering_calls() {
    let p = Project::new("parent-automatic");
    p.write(
        "main.jx",
        r#"
let trace = 0
fn mark(x:i32):i32 { trace = trace*10+x; return x }
class Leaf(c:i32, z:i32=mark(6)) : Middle
class Middle(b:i32, y:i32=mark(5)) : Root
class Root(a:i32, x:i32=mark(4))
const one = Leaf(mark(1), c:mark(3), b:mark(2))
print(trace, one.a, one.b, one.c, one.x, one.y, one.z)
trace = 0
const two = Leaf(1,2,3, mark(7), z:mark(9), y:mark(8))
print(trace, two)
"#,
    );
    assert_eq!(
        success(p.backends()),
        "132456 1 2 3 4 5 6\n798 Leaf {a: 1, x: 7, b: 2, y: 8, c: 3, z: 9}\n"
    );
}

#[test]
fn explicit_parent_arguments_run_once_and_do_not_redeclare_fields() {
    let p = Project::new("parent-forward");
    p.write(
        "main.jx",
        r#"
let trace = 0
fn mark(n:i32):i32 { trace = trace*10+n; return n }
class Animal(name:string, age:i32=1) { older() {age++; return this} }
class Dog(name:string, age:i32=3) : Animal(name, age:age)
class Puppy(name:string) : Dog(name, age:0)
class Pair(a:i32,b:i32) { sum() => a+b }
class Child(n:i32) : Pair(b:mark(n+1),a:mark(n))
class Next(m:i32=4) : Child
const d=Dog("D")
print(d.older()==d, d, Animal("A").age, Puppy("P").age)
const c=Next(2)
print(c, c.sum(), trace)
const literal = Puppy { name:"X", age:7 }
print(literal.older().age)
"#,
    );
    assert_eq!(
        success(p.both()),
        "true Dog {name: D, age: 4} 1 0\nNext {a: 2, b: 3, n: 2, m: 4} 5 32\n8\n"
    );
}

#[test]
fn lexical_super_and_dynamic_this_share_one_instance_across_three_levels() {
    let p = Project::new("parent-super");
    p.write(
        "main.jx",
        r#"
class Base(n:i32=0) {
    title() => "B"
    run() { n++; return title() }
    change(n:i32) { this.n=n; return this }
    add(x:i32=1) {n+=x; return this}
}
class Mid : Base {
    override title() => super.title()+"M"
    run() => super.run()+"!"
    parentTitle() => super.title()
}
class Gap : Mid
class Leaf : Gap {
    title() => super.title()+"L"
    chain() => super.change(4).add(x:3)
    read(n:i32=super.title().length) => this.n+n
}
const obj = Leaf()
print(obj.chain()==obj, obj.run(), obj.n, obj.parentTitle(), obj.read())
print(Base().run(), Mid().run())
"#,
    );
    assert_eq!(success(p.both()), "true BML! 8 B 10\nB BM!\n");
}

#[test]
fn parent_parameters_dispatch_on_the_concrete_class_and_preserve_identity() {
    let p = Project::new("parent-annotation");
    p.write(
        "main.jx",
        r#"
class Animal(name:string) {
    speak() => "?"
    rename(name:string): Animal { this.name=name; return this }
}
class Dog : Animal { speak() => "woof" }
class Cat : Animal { speak() => "meow" }
fn greet(a:Animal) => a.name+":"+a.speak()
const dog=Dog("D")
print(greet(dog),greet(Cat("C")),greet(Animal("A")))
print(dog.rename("X")==dog, greet(dog))
"#,
    );
    assert_eq!(success(p.both()), "D:woof C:meow A:?\ntrue X:woof\n");
}

#[test]
fn inherited_private_types_defaults_and_methods_keep_their_definition_module() {
    let p = Project::new("parent-imports");
    p.write(
        "seed.jx",
        "export let calls=0; export fn next():i32 { calls++; return calls }",
    );
    p.write(
        "base.jx",
        r#"
import {next as create} from "./seed"
class Key(id:i32)
let counter=10
fn key():Key => Key(create())
export class Base(tag:Key=key(), limit:i32=counter) {
    name() => "A"
    read() => `${name()}:${tag.id+limit+counter}`
}
"#,
    );
    p.write(
        "middle.jx",
        r#"
import {Base as A} from "./base"
export class Middle : A { name() => super.name()+"B" }
"#,
    );
    p.write(
        "main.jx",
        r#"
import {Middle as M} from "./middle"
import {calls} from "./seed"
class Key(id:string)
fn key() => Key("bad")
const counter=100
class Final : M { name() => super.name()+"C" }
const a=Final()
const b=Final(limit:20)
print(a.read(), b.read(), a.tag==b.tag, calls, counter)
"#,
    );
    assert_eq!(success(p.backends()), "ABC:21 ABC:32 false 2 100\n");
}

#[test]
fn inherited_tail_calls_and_super_reuse_frames() {
    let p = Project::new("parent-tail");
    p.write(
        "main.jx",
        r#"
class Base(v:i32) {
    tick(n:i32):i32 => n==0 ? v : step(n-1)
    step(n:i32):i32 => tick(n)
}
class Counter : Base {
    override step(n:i32):i32 { v++; return super.step(n) }
}
print(Counter(7).tick(100000))
"#,
    );
    assert_eq!(success(p.backends()), "100007\n");
}

#[test]
fn inheritance_diagnostics_reject_cycles_duplicates_bad_overrides_and_forwarding() {
    let p = Project::new("parent-invalid");
    for (src, err) in [
        ("class B : B", "inheritance cycle"),
        ("class A : B\nclass B : C\nclass C : A", "inheritance cycle"),
        ("struct A {}\nclass B : A", "not a parent class"),
        ("class B : Missing", "not a parent class"),
        (
            "class A(a:i32)\nclass B(a:i32=2) : A",
            "duplicate inherited field 'a'",
        ),
        (
            "class A(a:i32)\nclass B(a:i32) : A(3)",
            "duplicate inherited field 'a'",
        ),
        (
            "class A(a:i32)\nclass B(a:string) : A(a)",
            "incompatible forwarded field",
        ),
        (
            "class A(a:i32)\nclass B : A()",
            "missing required argument 'a'",
        ),
        (
            "class A(a:i32)\nclass B : A(weird:2)",
            "unknown argument 'weird'",
        ),
        (
            "class A(x:i32)\nclass B : A { x() => 3 }",
            "conflicts with an inherited field",
        ),
        (
            "class A { x() => 3 }\nclass B(x:i32) : A",
            "conflicts with an inherited method",
        ),
        (
            "class A\nclass B : A { override x() => 1 }",
            "cannot override 'x'",
        ),
        (
            "class A { x(i:i32):i32 => i }\nclass B : A { x(i:string) => 2 }",
            "override signature mismatch",
        ),
        (
            "class A { x(i:i32=1) => i }\nclass B : A { x(i:i32) => 2 }",
            "override signature mismatch",
        ),
        (
            "class A { x():i32 => 1 }\nclass B : A { x() => false }",
            "override signature mismatch",
        ),
        (
            "class A\nclass B : A { x() => super.noSuch() }",
            "unknown parent method 'noSuch'",
        ),
        ("class B { override x()=>1 }", "requires a parent class"),
        ("class B { x()=>super.x() }", "requires a parent class"),
    ] {
        failure(p.run(src), err);
        p.rejects_build(err);
    }
}

#[test]
fn inherited_defaults_do_not_capture_child_parameters_aliases_or_string() {
    let p = Project::new("parent-lexical");
    p.write(
        "a.jx",
        r#"
export const seed=7
export class A(val:i32=seed, text:string=String(1))
"#,
    );
    p.write(
        "b.jx",
        r#"
fn String(x:i32):string => "original"
export class B(text:string=String(1))
"#,
    );
    p.write(
        "main.jx",
        r#"
import {A,seed as n} from "./a"
import {B} from "./b"
fn String(x:i32):string => "wrong"
class Sub(n:i32):A
class Next : B
const seed=8
class Parent(x:i32=seed)
class Local(seed:i32):Parent
class Child : Local
class Also(Parent:i32):Parent(Parent)
print(Sub(99).val,Sub(99).text,Next().text,Local(99).x,Child(98).x,Also(9).x,n)
"#,
    );
    assert_eq!(success(p.backends()), "7 1 original 8 8 9 7\n");
}

#[test]
fn forwarding_and_override_types_use_nominal_identity_not_import_names() {
    let p = Project::new("parent-types");
    p.write("a.jx", "export class Key(id:i32)");
    p.write(
        "b.jx",
        r#"
import {Key as K} from "./a"
export class Base(k:K) { read(x:K):K=>x }
"#,
    );
    p.write(
        "main.jx",
        r#"
import {Key as X, Key as Y} from "./a"
import {Base} from "./b"
class B(k:X):Base(k) { read(x:Y):X=>x }
class C(k:Y):Base(k) { override read(x)=>x }
const k=X(1)
print(B(k).read(k)==k, C(k).read(k)==k)
"#,
    );
    assert_eq!(success(p.both()), "true true\n");
    for (src, err) in [
        ("class D(k:Key):Base(k)", "incompatible forwarded field"),
        (
            "class D : Base { read(x:Key):Key=>x }",
            "override signature mismatch",
        ),
    ] {
        failure(
            p.run(&format!(
                "import {{Base}} from './b'\nclass Key(id:i32)\n{src}"
            )),
            err,
        );
        p.rejects_build(err);
    }
}

#[test]
fn inherited_override_contracts_and_skipped_super_calls_are_checked() {
    let p = Project::new("parent-contracts");
    for (src, err) in [
        (
            "class A\nclass B : A { get(x=super.missing())=>x }\nprint(B().get(3))",
            "unknown parent method 'missing'",
        ),
        (
            "class A { f():i32=>1 }\nclass B : A { f() {} }",
            "override signature mismatch",
        ),
        (
            "class A { f():i32=>1 }\nclass B : A { f() { if true {return 1} } }",
            "override signature mismatch",
        ),
    ] {
        failure(p.run(src), err);
        p.rejects_build(err);
    }
    for src in [
        "class A { f(x:i32):i32=>x }\nclass B : A { override f(x):i32=>1 }\nprint(B().f('bad'))",
        "class A { f():i32=>1 }\nclass B : A { override f()=>1==1 }\nfn read(a:A)=>a.f()\nprint(read(B()))",
    ] {
        failure(p.run(src), "expected an in-range i32 integer");
        p.rejects_build("strict AOT expected I32");
    }
}

#[test]
fn forward_calls_wait_for_the_concrete_super_result_layout() {
    let p = Project::new("parent-retry");
    for make_first in [true, false] {
        let make = "fn make()=>B()";
        let classes = "class A { pass(x:A):A=>x }\nclass B : A { get()=>super.pass(make()) }";
        let (first, last) = if make_first {
            (make, classes)
        } else {
            (classes, make)
        };
        p.write("main.jx", &format!("{first}\n{last}\nprint(B().get())"));
        assert_eq!(success(p.backends()), "B {}\n");
    }
}

#[test]
fn inherited_default_failures_report_the_original_source_after_nested_calls() {
    let p = Project::new("parent-position");
    p.write(
        "base.jx",
        "fn one():i32=>1\nexport class A(x:i32=one() % 0)",
    );
    p.write("mid.jx", "import {A} from './base'\nexport class B : A");
    p.write(
        "main.jx",
        "import {B} from './mid'\nclass C : B\nprint(C(x:3).x)\nprint(C().x)",
    );
    let out = p.backends();
    assert_eq!(out.stdout, b"3\n");
    failure(out, "base.jx:2:");
}

#[test]
fn deep_inheritance_is_bounded_and_parent_arrays_dispatch_by_instance() {
    let p = Project::new("parent-bound");
    let mut src = String::from("class C0(n:i32=1) { value() => n }\n");
    for n in 1..64 {
        src.push_str(&format!("class C{n} : C{}\n", n - 1));
    }
    src.push_str("print(C63().value())\n");
    p.write("main.jx", &src);
    assert_eq!(success(p.backends()), "1\n");
    src.push_str("class C64 : C63");
    failure(p.run(&src), "inheritance depth exceeds 64 classes");
    p.rejects_build("inheritance depth exceeds 64 classes");
    let src = "class A { label()=>1 }\nclass B : A { label()=>2 }\nclass C : A { label()=>3 }\nlet xs:A[]=[B(),C()]\nfor x in xs {print(x.label())}";
    p.write("main.jx", src);
    assert_eq!(success(p.both()), "2\n3\n");
}

#[test]
fn repl_retains_parents_and_rolls_back_failed_imported_subclasses() {
    let p = Project::new("parent-repl");
    p.write(
        "base.jx",
        "const n=3; export class A(x:i32=n) { read()=>x }",
    );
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
            br#"import {A as Base} from './base'
class B : Base {
    read() => super.read()+2
}
print(B().read())
import {A as Again} from './base'; class C : B { read()=>99 }; missing()
class C : B { read()=>super.read()+3 }
print(C().read(),B(1).read())
"#,
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let errors = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "5\n8 3\n",
        "{errors}"
    );
    assert!(errors.contains("unknown function 'missing'"), "{errors}");
    assert_eq!(errors.lines().count(), 1, "{errors}");
}
