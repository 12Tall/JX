use super::{JX, Project, failure, success};
use std::{fs::File, process::Command};

#[test]
fn do_while_runs_body_first_and_tests_only_on_completion_or_continue() {
    let p = Project::new("control-do");
    p.write(
        "main.jx",
        r#"
let runs = 0;
let tests = 0;
fn condition(): bool {
    tests++;
    print('test', tests);
    return true;
}
do {
    runs++;
    let local = runs;
    if (local == 1) continue;
    if (local == 3) break;
    print('body', local);
} while (condition());
print(runs, tests);
const again = false;
do {
    const again = true;
    print('once', again);
} while (again);
"#,
    );
    assert_eq!(
        success(p.both()),
        "test 1\nbody 2\ntest 2\n3 2\nonce true\n"
    );
}

#[test]
fn switch_dispatch_order_default_fallthrough_scopes_and_equality() {
    let p = Project::new("control-dispatch");
    p.write(
        "main.jx",
        r#"
fn mark(message: string, value: i32): i32 {
    print(message);
    return value;
}
switch (mark('selector', 2)) {
    case mark('first test', 1): print('wrong'); break;
    default: print('wrong');
    case mark('matching test', 2):
    case mark('skipped test', 3): const local = 20; print(local);
    case 4: const local = 40; print(local); break;
    case 5: print('wrong');
}
switch (7) {
    case 1: print('wrong');
    default: print('fallback');
    case mark('last test', 2): print('after default');
}
switch (mark('empty selector', 0)) {}
switch (0) { case 1: print('wrong'); }
struct Box { value: i32 }
const box = Box {value: 1};
fn mismatched(): bool { print('different type'); return true; }
switch (box) {
    case mismatched(): print('wrong'); break;
    case Box {value: 1}: print('wrong'); break;
    case box: print('same object'); break;
    default: print('wrong');
}
switch ('false') {
    case false: print('wrong'); break;
    case 'fal' + 'se': print('same text');
}
"#,
    );
    assert_eq!(
        success(p.both()),
        "selector\nfirst test\nmatching test\n20\n40\nlast test\nfallback\nafter default\nempty selector\ndifferent type\nsame object\nsame text\n"
    );
}

#[test]
fn dynamic_objects_and_structs_share_identity_across_switch_and_destructuring() {
    let p = Project::new("control-mixed");
    let source = r#"
        struct Point { x: i32 }
        fn make(x: i32 = 0): Point { return Point { x }; }
        const point = make();
        const wrapper = { point };
        const { point: alias } = wrapper;
        do {
            alias.x++;
            switch (alias) {
                case wrapper: print("wrong"); break;
                case point: print(point.x); break;
            }
        } while (point.x < 2);
        print(alias == point, wrapper.missing);
    "#;
    assert_eq!(success(p.run(source)), "1\n2\ntrue undefined\n");
    p.rejects_build("strict AOT does not support dynamic object literals");
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    super::check_elf_only(&p.0, "main.jx", "1\n2\ntrue undefined\n", "object");
}

#[test]
fn nested_break_and_continue_target_the_correct_construct_and_clean_locals() {
    let p = Project::new("control-nesting");
    p.write(
        "main.jx",
        r#"
let passes = 0;
for (let i = 0; i < 4; i++) {
    passes++;
    if (passes > 4) break;
    let outer = i + 100;
    switch (i) {
        case 0:
            let first = 10;
            switch (first) { default: let inner = 20; continue; }
        case 1:
            while (true) { let inner = 30; break; }
            print('loop exit');
            break;
        case 2:
            switch (i) { default: break; }
            print('inner switch exit');
            break;
        default: print('for default');
    }
    const after = outer + 10;
    print(after);
}
let n = 0;
while (n < 2) {
    n++;
    switch (n) { case 1: continue; default: break; }
    print('while', n);
}
let d = 0;
do {
    d++;
    switch (d) { case 1: continue; default: break; }
    print('do', d);
} while (d < 2);
"#,
    );
    assert_eq!(
        success(p.both()),
        "loop exit\n111\ninner switch exit\n112\nfor default\n113\nwhile 2\ndo 2\n"
    );
}

#[test]
fn typed_return_paths_and_tail_calls_in_switch_and_do_while() {
    let p = Project::new("control-return");
    p.write(
        "main.jx",
        r#"
fn choose(x: i32): i32 {
    switch (x) {
        case 1:
        default:
            if (x == 7) return 7;
        case 2:
            return 22;
        case 3:
            return 33;
    }
}
fn unused_condition(): bool { print('wrong'); return false; }
fn advance(n: i32, acc: i32): i32 {
    do { return count(n - 1, acc + 1); } while (unused_condition());
}
fn count(n: i32, acc: i32 = 0): i32 {
    switch (n) { case 0: return acc; default: return advance(n, acc); }
}
print(choose(1), choose(2), choose(3), choose(7), choose(9));
print(count(100000));
"#,
    );
    assert_eq!(success(p.both()), "22 22 33 7 22\n100000\n");
}

#[test]
fn switch_tail_recursion_with_struct_parameters_does_not_grow_the_stack() {
    let p = Project::new("control-tail-struct");
    p.write(
        "main.jx",
        r#"
        struct P { x: i32 }
        fn f(p: P, n: i32): i32 {
            switch (n) {
                case 0: return p.x;
                default: return f(p, n - 1);
            }
        }
        print(f(P { x: 42 }, 200000));
        "#,
    );
    assert_eq!(success(p.both()), "42\n");
}

#[test]
fn rejects_invalid_control_and_checks_source_positions() {
    let p = Project::new("control-errors");
    for (source, diagnostic) in [
        (
            "switch (0) {\n default:\n default:\n}",
            "3:2: duplicate default",
        ),
        (
            "switch (0) {\n default: continue;\n}",
            "2:11: continue outside a loop",
        ),
        ("break;", "1:1: break outside a loop or switch"),
        ("switch (0) {\n print(1);\n}", "2:2: expected 'case'"),
        (
            "switch (0) { case 0: let x = 1; case 1: print(x); }",
            "unknown variable 'x'",
        ),
        (
            "fn f(x: i32): i32 { switch (x) { case 0: return 1; } }",
            "typed function must return on all paths",
        ),
        (
            "fn f(): i32 { switch (0) { default: break; return 1; } }",
            "typed function must return on all paths",
        ),
        (
            "fn f(): i32 { do { continue; return 1; } while (false); }",
            "typed function must return on all paths",
        ),
    ] {
        p.write("main.jx", source);
        failure(p.jx(&["main.jx"]), diagnostic);
        p.rejects_build(diagnostic);
    }
    p.write("main.jx", "do { print('once'); } while (\n  42\n);");
    let vm = p.jx(&["main.jx"]);
    assert_eq!(vm.stdout, b"once\n");
    failure(vm, "2:3: expected bool");
    p.rejects_build("2:3: strict AOT expected Bool");

    p.write("main.jx", "switch (0) {\n case 2147483647 + 1: break;\n}");
    failure(p.both(), "2:18: i32 overflow");
}

#[test]
fn control_statements_obey_the_statement_nesting_limit() {
    let p = Project::new("control-depth");
    let nested = |depth| {
        format!(
            "{}print(1);{}",
            "switch (1) { default: do { ".repeat(depth),
            " } while (false); }".repeat(depth),
        )
    };
    p.write("main.jx", &nested(31));
    assert_eq!(success(p.both()), "1\n");
    p.write("main.jx", &nested(32));
    failure(p.jx(&["main.jx"]), "statement nesting limit exceeded");
    p.rejects_build("statement nesting limit exceeded");
}

#[test]
fn repl_accepts_multiline_do_while_and_switch() {
    let p = Project::new("control-repl");
    p.write(
        "main.jx",
        "let x = 0;\ndo {\n switch (x) {\n case 0: x++; continue;\n default: x++; break;\n }\n}\nwhile (x < 2);\nprint(x);\n",
    );
    let output = Command::new(JX)
        .arg("repl")
        .current_dir(&p.0)
        .stdin(File::open(p.0.join("main.jx")).unwrap())
        .output()
        .unwrap();
    assert_eq!(success(output), "2\n");
}
