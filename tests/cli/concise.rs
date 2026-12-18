use super::*;

#[test]
fn expression_functions_export_defaults_and_tail_calls_without_semicolons() {
    let p = Project::new("concise-functions");
    p.write(
        "math.jx",
        r#"const offset = 2
export struct Pair { x: i32, y: i32 }
export fn pair(x: i32, y: i32 = x + offset): Pair => Pair { x, y }
export function show(p: Pair): string =>
    `${p.x},${p.y}`
export fn even(n: i32): bool => n == 0 ? true : odd(n - 1)
fn odd(n: i32): bool => n == 0 ? false : even(n - 1);
"#,
    );
    p.write(
        "main.jx",
        r#"import { pair as make, show } from "./math" // newline ends this import
import { even } from "./math.jx"
const offset = 100
fn choose(n: i32): string => even(n) ? show(make(5)) : show(make(1, 2))
print(choose(200000), choose(3))"#,
    );
    assert_eq!(success(p.both()), "5,7 1,2\n");
    p.write("main.jx", "import { even } from './math'");
    assert_eq!(success(p.both()), "");
}

#[test]
fn bare_conditions_distinguish_blocks_from_struct_values() {
    let p = Project::new("concise-conditions");
    p.write(
        "main.jx",
        r#"struct Flag { on: bool }
fn enabled(f: Flag): bool => f.on
let count = 0
fn test(): bool { count++; return count < 4 }
let ready = true
if ready { print(1) }
if !ready {} else if (count + 1) > 0 { print(2) }
if ready == ready { print(3) }
if true ? false : ready {} else { print(4) }
if enabled(Flag { on: true }) { print(5) }
if (Flag { on: ready }.on) { print(6) }
if [Flag { on: true }][0].on { print(7) }
while test() {
    if count == 2 { continue }
    print(count)
}
while ready { ready = false }
if ready {} else { print(count, ready) }
"#,
    );
    assert_eq!(success(p.both()), "1\n2\n3\n4\n5\n6\n7\n1\n3\n4 false\n");
}

#[test]
fn parenthesized_conditions_preserve_single_statement_bodies() {
    let p = Project::new("concise-compat");
    p.write(
        "main.jx",
        r#"let a = 1; let b = 2;
if (true) [a, b] = [b, a];
if (false) -2147483647 - 2;
if (true) if (false) print(0); else print(a, b);
while (b < 3) b++;
if (true) print(b);
if (false) [0]
{ print(4) }
while (false) -1
{ print(5) }
if ([true])[0] { print(6) }"#,
    );
    assert_eq!(success(p.backends()), "2 1\n3\n4\n5\n6\n");
}

#[test]
fn expression_bodies_keep_vm_dynamic_and_strict_build_checks() {
    let p = Project::new("concise-vm");
    let source = r#"fn add(a, b) => a + b
function user(name, age = 18) => { name, age }
const { name, age } = user("Li")
print(add(2, 3), add("a", "b"), name, age)"#;
    assert_eq!(success(jx(&["-e", source])), "5 ab Li 18\n");
    p.write("main.jx", source);
    p.rejects_build("strict AOT");
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    check_elf_only(&p.0, "main.jx", "5 ab Li 18\n", "object");
    for source in ["if 1 {}", "while 0 { break }"] {
        failure(p.run(source), "expected bool");
        p.rejects_build("expected Bool");
    }
    p.write(
        "main.jx",
        "fn bad(): i32 =>\n    2147483647 + 1\nprint(bad())",
    );
    failure(p.both(), "2:16: i32 overflow");
}

#[test]
fn concise_forms_require_statement_boundaries_and_one_expression() {
    let p = Project::new("concise-errors");
    p.write("dep.jx", "export const x = 1");
    for source in [
        "import {x} from './dep' print(x)",
        "fn f() => 1 print(f())",
        "fn f() => ;",
        "fn f() => { return 1; }",
        "fn f() => 1++",
        "if true print(1)",
        "while false break",
        "do {} while false",
        "switch 1 {}",
        "fn outer() { fn inner() => 1 }",
    ] {
        let vm = p.run(source);
        assert!(vm.stdout.is_empty(), "unexpected output: {source}");
        failure(vm, "main.jx:1:");
        p.rejects_build("main.jx:1:");
    }
}

#[test]
fn template_internal_newlines_do_not_separate_statements() {
    let p = Project::new("template-boundaries");
    for prefix in ["fn f() => ", "let s = "] {
        for template in ["`a\nb`", "`a${1}\r\nb`", "`a\u{2028}b`"] {
            let bad = format!("{prefix}{template}print(7)");
            let out = p.run(&bad);
            assert!(out.stdout.is_empty());
            failure(out, "2:3: expected ';' or newline");
            p.rejects_build("2:3: expected ';' or newline");
        }
    }
    p.write(
        "main.jx",
        "fn f(): string => `a\nb`\nlet s = `c\nd`; print(f(), s)",
    );
    assert_eq!(success(p.both()), "a\nb c\nd\n");
}

#[test]
fn repl_continues_expression_bodies_and_bare_conditions() {
    let p = Project::new("concise-repl");
    p.write("math.jx", "export fn double(n) => n * 2");
    let mut child = Command::new(JX)
        .arg("repl")
        .current_dir(&p.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(
        b"import {double} from './math'\nfn answer(n = 20) =>\n double(n) +\n 2\nlet ok = true\nif ok\n{\n print(answer())\n}\nwhile ok {\n ok = false\n}\nok\n.exit\n",
    ).unwrap();
    assert_eq!(success(child.wait_with_output().unwrap()), "42\nfalse\n");
}
