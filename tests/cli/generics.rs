//! Generic classes at the file, type and runtime boundaries.
use super::*;

fn rejects_source(p: &Project, source: &str, expected: &str) {
    p.write("main.jx", source);
    for action in ["run", "check"] {
        let out = p.jx(&[action, "main.jx"]);
        assert!(out.stdout.is_empty(), "{source}");
        failure(out, expected);
    }
    p.rejects_build(expected);
    failure(p.jx(&["build", "main.jx", "-o", "app"]), expected);
    assert!(!p.0.join("app").exists());
}

#[test]
fn inferred_and_explicit_stacks_share_a_type_but_not_storage() {
    let p = Project::new("generic-stacks");
    let example = include_str!("../../examples/generic_stack.jx");
    p.write("main.jx", example);
    success(p.jx(&["check", "main.jx"]));
    assert_eq!(success(p.backends()), "3 7 paste 2\n");
}

#[test]
fn scalar_instances_substitute_only_type_positions() {
    let p = Project::new("generic-scalar");
    p.write(
        "main.jx",
        r#"
class Box<A>(value: A) {
    exchange(A: A): A { const old: A = value; value = A; return old }
}
const n = Box(5)
const b = Box(false)
print(n.exchange(8), b.exchange(true), n.value, b.value)
"#,
    );
    assert_eq!(success(p.backends()), "5 false 8 true\n");
}

#[test]
fn explicit_and_inferred_i64_instances_keep_high_bits() {
    let p = Project::new("generic-wide");
    p.write(
        "main.jx",
        r#"
class Box<T>(value: T) { get(): T => value }
const x: Box<i64> = Box(4294967297)
const y = Box<i64>(2)
print(x.get(), y.get() << 32)
"#,
    );
    assert_eq!(success(p.backends()), "4294967297 8589934592\n");
}

#[test]
fn named_arguments_bind_by_field_and_run_once_in_source_order() {
    let p = Project::new("generic-named");
    p.write(
        "main.jx",
        r#"
let log = 0
fn mark(n: i32): i32 { log = log * 10 + n; return n }
class Pair<T>(x: T, y: T, seq: i32)
const a = Pair(seq: mark(2), y: true, x: false)
const b = Pair<i32>(y: mark(4), seq: mark(1), x: mark(3))
print(log, a.x, a.y, a.seq, b.x, b.y, b.seq)
"#,
    );
    assert_eq!(success(p.backends()), "2413 false true 2 3 4 1\n");
}

#[test]
fn floating_instances_keep_the_backends_record_layout_limits() {
    let p = Project::new("generic-float");
    let scalar = r#"class Box<T>(value: T) { get(): T => value }
const x: Box<f64> = Box(1.25)
const y = Box<f64>(1)
print(x.get(), x.get() + y.get())"#;
    assert_eq!(success(p.run(scalar)), "1.25 2.25\n");
    p.rejects_build(
        "main.jx:1:14: strict AOT requires an i32, i64, bool, string, array or struct signature",
    );
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        failure(
            machine::compile(&p),
            "main.jx:1:14: unsupported JX backend record field layout",
        );
        assert!(!p.0.join("app").exists());
    }

    let array = r#"class Stack<T>(items: T[]) { take(): T => items.pop() }
const s: Stack<f64> = Stack([1.25, 2.5])
print(s.take(), s.take())"#;
    p.write("main.jx", array);
    p.rejects_build(
        "main.jx:1:16: strict AOT requires an i32, i64, bool, string, array or struct signature",
    );
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    check_float_elf(&p.0, "2.5 1.25\n");
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    assert_eq!(success(p.run(array)), "2.5 1.25\n");
}

#[test]
fn different_type_arguments_create_distinct_nominal_types() {
    let p = Project::new("generic-identity");
    // Indirect assignments still exercise each backend's nominal check.
    let source = "class Box<T>(value: T)\nconst b = Box(true)\nconst bad: Box<i32> = b";
    let reason = "expected matching struct type";
    failure(p.run(source), reason);
    p.rejects_build(reason);
    failure(p.jx(&["build", "main.jx", "-o", "app"]), reason);
    assert!(!p.0.join("app").exists());
}

#[test]
fn direct_constructors_report_both_types_before_execution() {
    let p = Project::new("generic-initializers");
    for (call, actual) in [
        ("Box(true)", "Box<bool>"),
        ("Box<int64>(1)", "Box<i64>"),
        ("Other(1)", "Other<i32>"),
    ] {
        let source = format!(
            "class Box<T>(v:T)\nclass Other<T>(v:T)\nprint(42)\nconst a: Box<int32> = {call}"
        );
        rejects_source(
            &p,
            &source,
            &format!("main.jx:4:23: expected matching struct type 'Box<i32>', got '{actual}'"),
        );
    }
    p.write(
        "main.jx",
        "class Box<T>(v:T)\nconst a: Box<int64> = Box<i64>(1)\nprint(a.v << 32)",
    );
    success(p.jx(&["check", "main.jx"]));
    assert_eq!(success(p.backends()), "4294967296\n");
}

#[test]
fn invalid_instantiations_point_to_the_call_before_any_execution() {
    let p = Project::new("generic-diagnostics");
    let conflict = "conflicting types for 'T' in 'Stack': expected i32, got string";
    let arity = "'Stack' expects exactly one type argument";
    for (call, col, reason) in [
        (
            "Stack([])",
            1,
            "cannot infer type parameter 'T' for 'Stack'",
        ),
        (r#"Stack([1,"x"])"#, 10, conflict),
        (r#"Stack<i32>(["x"])"#, 13, conflict),
        ("Stack<i32,string>([])", 6, arity),
        ("Stack<>([])", 6, arity),
    ] {
        let source = format!("class Stack<T>(items: T[])\nprint(42)\n{call}");
        let expected = format!("main.jx:3:{col}: {reason}");
        rejects_source(&p, &source, &expected);
    }
}

#[test]
fn templates_stay_local_to_their_module() {
    let p = Project::new("generic-export");
    rejects_source(
        &p,
        "export class Box<T>(value: T)",
        "main.jx:1:1: generic classes cannot be exported",
    );
}

#[test]
fn local_bindings_cannot_silently_redirect_constructor_calls() {
    let p = Project::new("generic-shadow");
    let reason = "shadows generic class 'Box'";
    for stmt in [
        "fn f(Box:i32) => Box(1)",
        "{ print(Box(1))\nconst Box = 9 }",
        "class Other() { Box(n:i32):i32 => n\nget() => Box(1) }",
    ] {
        let source = format!("class Box<T>(v:T)\n{stmt}");
        rejects_source(&p, &source, reason);
    }
}

#[test]
fn imported_base_methods_cannot_shadow_local_generic_constructors() {
    let p = Project::new("generic-import-shadow");
    p.write("lib.jx", "export class Base() { Box(x:i32):i32 => x+3 }");
    for child in ["class Child : Base", "class Child(...Base)"] {
        let source = format!(
            r#"import {{Base}} from "./lib"
class Box<T>(v:T)
{child} {{ get() => Box(1) }}
print(Child().get())"#
        );
        rejects_source(&p, &source, "shadows generic class 'Box'");

        let distinct = format!(
            r#"import {{Base}} from "./lib"
class Holder<T>(v:T)
{child} {{ get():i32 => Holder(1).v + Box(1) }}
print(Child().get())"#
        );
        p.write("main.jx", &distinct);
        success(p.jx(&["check", "main.jx"]));
        assert_eq!(success(p.backends()), "5\n");
    }
}

#[test]
fn formatter_distinguishes_type_arguments_from_comparisons_and_shifts() {
    let p = Project::new("generic-format");
    let source = "class Box<T>(value:T)\nconst x:Box<i32> =Box<i32>(7)\nprint(x.value<9,x.value>4,x.value>>1)\n";
    assert_eq!(success(p.run(source)), "true true 3\n");
    success(p.jx(&["fmt", "--write", "main.jx"]));
    assert_eq!(
        fs::read_to_string(p.0.join("main.jx")).unwrap(),
        "class Box<T>(value: T)\nconst x: Box<i32> = Box<i32>(7)\nprint(x.value < 9, x.value > 4, x.value >> 1)\n"
    );
    assert!(success(p.jx(&["fmt", "main.jx"])).contains("no changes"));
    assert_eq!(success(p.jx(&["run", "main.jx"])), "true true 3\n");
}
