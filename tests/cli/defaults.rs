//! Black-box coverage for default parameters in the interpreter and native CLI.
use super::{JX, Project as Fixture, success};
use std::io::Write;
use std::process::{Command, Output, Stdio};

fn failure(out: &Output, expected: &str) {
    let error = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{error}");
    assert!(
        error.contains(expected),
        "expected {expected:?}, got {error:?}"
    );
    assert!(!error.contains("panicked"));
}

#[test]
fn omission_is_not_undefined_and_dynamic_objects_keep_identity() {
    let f = Fixture::new("dynamic-defaults");
    f.write(
        "main.jx",
        r#"
        let count = 0;
        function side() { count += 1; return 10; }
        function pair(a = side(), b = a) { return [a, b]; }
        print(pair(), pair(undefined), pair(9, undefined), count);
        const shared = {value: 0};
        function fresh(obj = {value: 0}, alias = obj) {
            alias.value += 1;
            return obj;
        }
        print(fresh() == fresh(), fresh().value);
        print(fresh(shared) == shared, fresh(shared).value, shared.value);
    "#,
    );
    assert_eq!(
        success(f.jx(&["main.jx"])),
        "[10, 10] [undefined, undefined] [9, undefined] 1\nfalse 1\ntrue 2 2\n"
    );
}

#[test]
fn typed_defaults_evaluate_in_order_in_the_defining_module() {
    let f = Fixture::new("scope-order");
    f.write(
        "lib.jx",
        r#"
        export const trace: i32[] = [];
        export fn calc(a: i32, b: i32 = helper(a + seed), c: i32 = helper(b + 1)): i32 {
            let seed: i32 = 99;
            b += 1;
            return a + b + c;
        }
        fn helper(n: i32): i32 { trace.push(n); return n; }
        const seed: i32 = 10;
    "#,
    );
    f.write(
        "main.jx",
        r#"
        import {trace, calc} from './lib.jx';
        const seed: i32 = 200;
        fn helper(n: i32): i32 { trace.push(n); return n; }
        const first = calc(helper(1));
        print(first, trace);
        print(calc(helper(2), helper(3)), trace);
        print(calc(helper(4), helper(5), helper(6)), trace);
    "#,
    );
    assert_eq!(
        success(f.backends()),
        "25 [1, 11, 12]\n10 [1, 11, 12, 2, 3, 4]\n16 [1, 11, 12, 2, 3, 4, 4, 5, 6]\n"
    );
}

#[test]
fn typed_container_defaults_are_neither_shared_literals_nor_copied_aliases() {
    let f = Fixture::new("containers");
    f.write(
        "main.jx",
        r#"
        fn wrap(a: i32[] = [], b: i32[] = a, pair: Pair = Pair { values: b }): Pair {
            b.push(7);
            return pair;
        }
        struct Pair { values: i32[] }
        const original: i32[] = [];
        const first = wrap();
        const second = wrap();
        const third = wrap(original);
        const fourth = wrap(original);
        print(first == second, first.values == second.values, third == fourth);
        print(third.values == original, fourth.values == original, first, second, original);
    "#,
    );
    assert_eq!(
        success(f.backends()),
        "false false false\ntrue true Pair {values: [7]} Pair {values: [7]} [7, 7]\n"
    );
}

#[test]
fn recursive_initializers_and_deep_mutual_tail_calls_with_omissions() {
    let f = Fixture::new("recursion");
    f.write(
        "lib.jx",
        r#"
        export let ticks: i32 = 0;
        export fn even(n: i32, a: i32[] = [tick()]): i32 {
            return n == 0 ? a[0] : odd(n - 1);
        }
        fn odd(n: i32): i32 { return n == 0 ? 0 : even(n - 1); }
        fn tick(): i32 { ticks += 1; return 7; }
    "#,
    );
    f.write(
        "main.jx",
        r#"
        import {even, ticks} from './lib.jx';
        print(start(), ticks, sum(8), sum(8, 123));
        fn start(): i32 { return even(100000); }
        fn sum(n: i32, value: i32 = n == 0 ? 0 : n + sum(n - 1)): i32 {
            return value;
        }
    "#,
    );
    assert_eq!(success(f.backends()), "7 50001 36 123\n");
}

#[test]
fn uninitialized_parameters_shadow_globals_and_functions_only_when_read() {
    let f = Fixture::new("tdz");
    f.write(
        "lib.jx",
        "const y: i32 = 90;\nfn callee(): i32 { return 99; }\n\
        export fn later(use: bool, x: i32 = use ? y : 8, y: i32 = 9): i32 { return x; }\n\
        export fn own(x: i32 = x): i32 { return x; }\n\
        export fn called(x: i32 = callee(), callee: i32 = 3): i32 { return x; }\n",
    );
    let prelude = "import {later, own, called} from './lib.jx';\nprint(later(true, 5), later(false), own(6), called(7));\n";
    f.write("main.jx", prelude);
    assert_eq!(success(f.backends()), "5 8 6 7\n");
    for (call, error) in [
        (
            "later(true)",
            "lib.jx:3:43: cannot access 'y' before initialization",
        ),
        (
            "own()",
            "lib.jx:4:24: cannot access 'x' before initialization",
        ),
        (
            "called()",
            "lib.jx:5:27: cannot access 'callee' before initialization",
        ),
    ] {
        f.write("main.jx", &format!("{prelude}print({call});\n"));
        let out = f.backends();
        assert_eq!(out.stdout, b"5 8 6 7\n");
        failure(&out, error);
    }
}

#[test]
fn unrelated_defaults_do_not_enlarge_recursive_frames() {
    let f = Fixture::new("wide-default");
    let params: String = (0..550).map(|i| format!("s{i}: string, ")).collect();
    f.write(
        "main.jx",
        &format!(
            "fn depth(n: i32): i32 {{ return n == 0 ? 0 : 1 + depth(n - 1); }}\n\
         fn unused({params}x: i32 = 1): i32 {{ return x; }}\n\
         print(depth(1000));"
        ),
    );
    assert_eq!(success(f.backends()), "1000\n");
}

#[test]
fn shadowed_call_in_nested_default_traps_only_if_evaluated() {
    let f = Fixture::new("nested-shadow");
    f.write(
        "main.jx",
        r#"
        fn f(x: string = "" + String(1), String: i32 = 0): string { return x; }
        print(f("ok"));
        print(f());
    "#,
    );
    let out = f.backends();
    assert_eq!(out.stdout, b"ok\n");
    failure(&out, "cannot access 'String' before initialization");
}

#[test]
fn destructuring_preserves_array_target_annotations_including_defaults() {
    let f = Fixture::new("unpack-dynamic");
    f.write(
        "main.jx",
        r#"
        let b: string[] = ["old"];
        fn f(a: i32[] = []): i32 {
            [a] = [[1]];
            a.push(2);
            [a, b] = [[a.length], []];
            b.push("new");
            return a[0];
        }
        print(f(), b[0]);
    "#,
    );
    assert_eq!(success(f.backends()), "2 new\n");
}

#[test]
fn forward_global_reads_still_check_initialization_at_runtime() {
    let f = Fixture::new("forward-global");
    f.write(
        "main.jx",
        "print(read(5));\nprint(read());\nfn read(value: i32 = latest): i32 { return value; }\nconst latest = 42;\n",
    );
    let out = f.backends();
    assert_eq!(out.stdout, b"5\n");
    failure(
        &out,
        "main.jx:3:22: cannot access 'latest' before initialization",
    );
}

#[test]
fn invalid_defaults_and_calls_are_rejected_at_the_relevant_location() {
    let f = Fixture::new("invalid");
    for (source, vm, native) in [
        (
            "fn bad(a: i32 = 1,\n       b: i32): i32 { return b; }",
            "2:8: required parameter",
            "2:8: required parameter",
        ),
        (
            "fn bad(a: i32, a: i32 = 1): i32 { return a; }",
            "duplicate parameter 'a'",
            "duplicate parameter 'a'",
        ),
        (
            "fn f(a: i32, b: i32 = 1): i32 { return a; }\nf();",
            "2:1: 'f' expects 1 to 2 arguments, got 0",
            "2:1: 'f' expects 1 to 2 arguments, got 0",
        ),
        (
            "fn f(a: i32, b: i32 = 1): i32 { return a; }\nf(1, 2, 3);",
            "2:1: 'f' expects 1 to 2 arguments, got 3",
            "2:1: 'f' expects 1 to 2 arguments, got 3",
        ),
        (
            "fn f(x: i32 =\n  false): i32 { return x; }\nf();",
            "2:3: expected an in-range i32 integer",
            "2:3: expected an in-range i32 integer",
        ),
        (
            "fn f(x: i32 = 8): i32 { return x; }\nf(undefined);",
            "2:1: expected an in-range i32 integer",
            "2:3: strict AOT does not support undefined",
        ),
    ] {
        f.write("main.jx", source);
        failure(&f.jx(&["main.jx"]), vm);
        failure(&f.build(), native);
        assert!(!f.0.join("app").exists());
    }
}

#[test]
fn vm_casts_all_supplied_arguments_atomically_before_running_defaults() {
    let mut child = Command::new(JX)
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
            br#"
        let row = [2147483647]
        let matrix = [row]
        fn first() { print('first'); return matrix; }
        fn second() { print('second'); return row; }
        fn make_default() { print('default'); return 3; }
        fn conflict(a: f64[][], b: [f64; 1], c: i32 = make_default()) { print('entered'); }
        conflict(first(), second())
        print(row[0] + 1)
        let fixed: [[i32; 1]; 1] = matrix
        row[0] = 3
        print(fixed)
        .exit
    "#,
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"first\nsecond\n[[3]]\n");
    let stderr = String::from_utf8(out.stderr).unwrap();
    let errors: Vec<_> = stderr.lines().collect();
    assert_eq!(errors.len(), 2, "{stderr}");
    assert!(errors[0].contains("incompatible array kind"), "{stderr}");
    assert!(errors[1].contains("i32 overflow"), "{stderr}");
}
