use super::*;

#[test]
fn one_body_specializes_by_call_not_first_value() {
    let p = Project::new("infer-kinds");
    let source = r#"
fn add(a, b) => a + b
fn twice(x) => add(x, x)
fn pick(ok: bool, a, b) => ok ? a : b
function id(x) { return x }
fn fromInt(x): i32 => x + 1
fn zero() => 0
print(twice(4), twice("甲"), twice(9), pick(true, id(false), true))
print(add("J", "X"), add(1, 2), fromInt(zero()), id([3, 4])[1])
"#;
    p.write("main.jx", source);
    assert_eq!(success(p.both()), "8 甲甲 18 false\nJX 3 1 4\n");
    assert_eq!(fs::read_to_string(p.0.join("main.jx")).unwrap(), source);
    let dynamic = "fn add(x, y) => x+y\nprint(add(1,2),add(1.5,2),add('a','b'),add(2,3))";
    assert_eq!(success(p.run(dynamic)), "3 3.5 ab 5\n");
    p.rejects_build(
        "strict AOT requires an explicit numeric conversion for floating-point literals",
    );
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    check_float_elf(&p.0, "3 3.5 ab 5\n");
}

#[test]
fn imported_instances_keep_definition_globals_and_nominal_types() {
    let p = Project::new("infer-module");
    p.write(
        "lib.jx",
        r#"
export fn id(x) => x
export fn field({x: value}) => id(value)
export fn read() => answer
export fn run() { return 5; }
const answer = id(run())
"#,
    );
    p.write(
        "left.jx",
        r#"
import {id, field} from './lib'
export class Pair(x: string)
export fn label(p: Pair) => field(id(p))
"#,
    );
    p.write(
        "main.jx",
        r#"
import {field as get, id as keep, read, run} from './lib'
import {Pair as Text, label} from './left'
class Pair(x: i32)
struct P {}
const t = Text("hi")
const a = Pair(7)
const answer = keep(read())
print(keep(a) == a, keep(t) == t, keep(a) == keep(t), label(t), get(a), get(t))
print(answer, run(), keep(P {}))
"#,
    );
    assert_eq!(success(p.both()), "true true false hi 7 hi\n5 5 P {}\n");
}

#[test]
fn recursive_results_and_tail_groups_are_per_instance() {
    let p = Project::new("infer-recursion");
    p.write(
        "main.jx",
        r#"
fn fib(n) => n < 2 ? n : fib(n-1) + fib(n-2)
fn left(n, x) => n > 0 ? right(x: x, n: n-1) : x
fn right(n, x) { return left(n, x) }
fn swap(n, a, b) => n == 0 ? String(a) : swap(n-1, b, a)
print(fib(15), left(100000, "ok"), right(100000, 42), swap(100001, true, "done"))
"#,
    );
    assert_eq!(success(p.both()), "610 ok 42 done\n");
}

#[test]
fn defaults_patterns_and_named_arguments_preserve_order_and_laziness() {
    let p = Project::new("infer-defaults");
    p.write(
        "main.jx",
        r#"
fn log(x) { print(x); return x }
fn combine([a,b], x = log(a), y = log(b)) => x + y
fn pick(x = log(3)) => x
fn id(x) => x
fn nested(value, b = id(value), c = b) => c
print(combine([4,5],y: log(9)),combine([1,2],y: log("B"),x: log("A")))
print(pick("first"),pick(),pick(false),nested("Q"),nested(7))
"#,
    );
    assert_eq!(
        success(p.backends()),
        "9\n4\nB\nA\n13 AB\n3\nfirst 3 false Q 7\n"
    );
    p.write("main.jx", "fn f(x = y, y = 9) => x\nprint(f(y: 4))");
    failure(p.backends(), "cannot access 'y' before initialization");
}

#[test]
fn inferred_parameters_preserve_aliases_array_kinds_and_lexical_scopes() {
    let p = Project::new("infer-containers");
    p.write(
        "main.jx",
        r#"
fn first(data) => data[0]
fn change(xs, v) { xs.push(v); return xs }
fn count(xs) {
    let sum = 0
    for x, i in xs {
        if i == 0 { continue }
        const value = first(x)
        sum += value
    }
    return sum
}
let a: i32[] = [4]
const alias = change(a, 5)
print(alias == a, first(a), first([true]), first("🙂x"), count([[0],[3],[4]]))
print(a, change(a, 6).pop(), a.length)
"#,
    );
    assert_eq!(success(p.backends()), "true 4 true 🙂 7\n[4, 5] 6 2\n");
    let source = "fn reset(xs) { xs = []; return xs }\nlet a:i32[] = [7]\nprint(reset(a),a)";
    assert_eq!(success(p.run(source)), "[] [7]\n");
    p.rejects_build("element type for an empty array");
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        failure(
            super::machine::compile(&p),
            "main.jx:1:21: strict AOT requires an element type for an empty array literal; supply an explicit array type",
        );
        assert!(!p.0.join("app").exists());
    }
}

#[test]
fn inferred_shapes_do_not_create_nested_dynamic_array_constraints() {
    let p = Project::new("infer-constraints");
    for (params, target) in [("x", "x"), ("x, y = x", "y")] {
        let source = format!(
            "fn f({params}) {{ {target}[0] = [1]; return x[0].push(2) }}\n\
            let row: i32[] = []\nlet bound: [i32[];1] = [row]\nprint(f(bound))\nprint(f([row]))"
        );
        let vm = p.run(&source);
        assert_eq!(vm.stdout, b"2\n");
        failure(vm, "requires a dynamic array");
        p.rejects_build("cannot prove the nested array constraint");
    }
    p.write(
        "main.jx",
        r#"
fn f(x: [i32[]; 1], n) { x[0] = [n]; return x[0].push(2) }
fn g(x, row) { x[0] = row; return x[0].push(3) }
let row: i32[] = []
print(f([row], 1), g([row], row), row)
"#,
    );
    assert_eq!(success(p.backends()), "2 1 [3]\n");
}

#[test]
fn skipped_defaults_still_link_records_and_keep_tdz_branches_lazy() {
    let p = Project::new("infer-skipped");
    for source in [
        "struct P { x: i32 }\nfn f(p = P {}) => p\nprint(f(7))",
        "struct P { x: i32 }\nfn f(b, x = b ? g(P {}) : 7, g = 1) => x\nprint(f(false))",
    ] {
        let vm = p.run(source);
        assert_eq!(vm.stderr, p.build().stderr);
        failure(vm, "missing field 'x' in struct 'P'");
        assert!(!p.0.join("app").exists());
    }
    let function = "fn f(b, x = b ? g() : 'ok', g = 1) => x";
    p.write("main.jx", &format!("{function}\nprint(f(false))"));
    assert_eq!(success(p.backends()), "ok\n");
    p.write("main.jx", &format!("{function}\nprint(f(true))"));
    failure(p.backends(), "cannot access 'g' before initialization");
}

#[test]
fn strict_inference_rejects_unresolved_and_conflicting_signatures() {
    let p = Project::new("infer-errors");
    for (source, reason) in [
        ("fn id(x) => x", "cannot infer signature of 'id'"),
        ("fn f(n) => f(n)\nprint(f(0))", "cannot infer return type"),
        (
            "fn f(n) { if n { return 1 } }\nprint(f(true))",
            "every return path",
        ),
        (
            "fn f(n) => n ? 1 : 's'\nprint(f(true))",
            "expected I32, got String",
        ),
        (
            "fn f(n) { n = 's'; return n }\nf(1)",
            "expected I32, got String",
        ),
        ("fn f(x,y) => x+y\nf(1,'s')", "expected I32, got String"),
        ("fn f(x,y) => x+y\nf(1,z:2)", "unknown argument 'z'"),
        ("fn f(x) => x\nf([])", "cannot infer argument"),
        ("fn f(x) => f([x])\nf(1)", "nesting limit"),
        ("fn f(x) => x\nprint(f({k:1}))", "dynamic object"),
    ] {
        p.write("main.jx", source);
        p.rejects_build(reason);
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        if reason == "dynamic object" {
            check_elf_only(&p.0, "main.jx", "{k: 1}\n", "object");
        }
    }
    p.write("main.jx", "fn f(x) => x\nprint(f(1)/2)");
    p.rejects_build("unsupported strict AOT operator '/'");
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    check_float_elf(&p.0, "0.5\n");
}

#[test]
fn inferred_calls_keep_runtime_diagnostics_in_the_defining_module() {
    let p = Project::new("infer-positions");
    p.write("ops.jx", "export fn add(x, y) => x + y");
    p.write(
        "main.jx",
        "import {add as plus} from './ops'\nprint(plus('A','B'))\nprint(plus(2147483647, 1))",
    );
    let err = p.backends();
    assert_eq!(err.stdout, b"AB\n");
    failure(err, "ops.jx:1:26:");
    p.write(
        "main.jx",
        "fn id(x) => x\nconst a = id(b)\nconst b = 2\nprint(a)",
    );
    failure(p.backends(), "cannot access 'b' before initialization");
}
