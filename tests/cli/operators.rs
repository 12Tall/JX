//! Operator and field syntax tested through the public CLI.
use super::{Project, success};
use std::process::Output;

fn failure(output: Output, expected: &str) {
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(err.contains(expected), "expected {expected:?}, got {err:?}");
    assert!(output.stdout.is_empty(), "unexpected output: {output:?}");
}

#[test]
fn arithmetic_methods_dispatch_once_in_order_and_preserve_builtin_semantics() {
    let p = Project::new("arithmetic-methods");
    let source = r#"
        class Num(x: i32) {
            operator +(n: i32): Num { print("+"); return Num(x + n) }
            operator -(other: Num) => Num(x - other.x)
            operator *(k) => Num(x * k)
            operator /(k: i32): string => `${x}/${k}`
            operator %(k: i32): i32 => x % k
            operator() => 42
        }
        let current = Num(11)
        fn left(): Num { print("left"); return current }
        fn right(): i32 { print("right"); current = Num(100); return 2 }
        fn pair(a: Num, b: i32) => a * b
        fn literal(a: Num) => a % 4
        const n = left() + right()
        print(n.x, current.x, pair(n, 2).x, literal(n), n / 0, n.operator())
        print((n - Num(2) * 3).x, n == n, n != Num(13), "a" + "b", 7 % 2)
        print(false ? (n + 1).x : 5)
    "#;
    let expected = "left\nright\n+\n13 100 26 1 13/0 42\n7 true true ab 1\n5\n";
    assert_eq!(success(p.run(source)), expected);
    assert_eq!(success(p.native()), expected);
    for jit in ["--jit", "--jit-hot=1"] {
        let out = p.jx(&["run", "main.jx", jit, "--jit-stats"]);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, expected.as_bytes());
        assert!(String::from_utf8_lossy(&out.stderr).contains("compiled=0 calls=0"));
    }
    failure(
        p.jx(&["build", "main.jx", "--backend=jx", "-o", "app"]),
        "JX backend",
    );
    assert!(!p.0.join("app").exists());
    assert_eq!(
        success(p.run(include_str!("../../examples/operators.jx"))),
        "7 10\n1 3\n"
    );
    assert_eq!(success(p.native()), "7 10\n1 3\n");
}

#[test]
fn arithmetic_methods_inherit_override_and_tail_call_across_modules() {
    let p = Project::new("arithmetic-inheritance");
    p.write(
        "base.jx",
        r#"
        const scale = 3
        export class Base(x: i32) {
            operator +(n: i32): i32 => x + n
            operator *(n: i32): i32 => x * n * scale
        }
    "#,
    );
    p.write(
        "main.jx",
        r#"
        import { Base } from "./base"
        class Twice : Base { override operator +(n: i32): i32 => x + n * 2 }
        fn apply(y: bool): i32 { let v: Base = y ? Twice(4) : Base(4); return v + 1 }
        class Count { operator +(n: i32): i32 => n == 0 ? 42 : this + (n - 1) }
        print(Twice(8) * 2, apply(true), apply(false), Count() + 50000)
    "#,
    );
    assert_eq!(success(p.both()), "48 6 5 42\n");
    success(p.jx(&["check", "main.jx"]));
    p.write(
        "main.jx",
        "class A(x:i32){operator+(n:i32):i32=>x+n}\nprint(A(1)+2)\n",
    );
    success(p.jx(&["fmt", "main.jx", "--all", "--write"]));
    let text = std::fs::read_to_string(p.0.join("main.jx")).unwrap();
    assert!(text.contains("operator +(n: i32): i32 => x + n"), "{text}");
    assert_eq!(success(p.both()), "3\n");
}

#[test]
fn arithmetic_errors_identify_declaration_operand_or_method_body() {
    let p = Project::new("arithmetic-errors");
    for (decl, message) in [
        ("operator ==(a) => true", "cannot overload '=='"),
        ("operator !=(a) => false", "cannot overload '!='"),
        ("operator &(a) => a", "cannot overload '&'"),
        ("operator +() => 1", "exactly one required parameter"),
        ("operator +(a, b) => a", "exactly one required parameter"),
        ("operator +(a = 1) => a", "exactly one required parameter"),
        ("operator +(a) {}", "must return a value"),
        (
            "operator +(a) => a; operator +(b) => b",
            "duplicate method 'operator +'",
        ),
    ] {
        let src = format!("print(0)\nclass A {{ {decl} }}");
        failure(p.run(&src), message);
        failure(p.build(), message);
        failure(p.jx(&["--diagnostic=json", "check", "main.jx"]), "JX2008");
    }
    for (decl, rhs, code) in [
        ("add(n: i32) => n", "2", "JX2007"),
        ("operator +(n: i32) => n", "false", "JX2010"),
    ] {
        p.write(
            "main.jx",
            &format!("class A {{ {decl} }}\nprint(A() + {rhs})"),
        );
        for args in [
            &["--diagnostic=json", "run", "main.jx"][..],
            &[
                "--diagnostic=json",
                "build",
                "main.jx",
                "--aot=strict",
                "-o",
                "app",
            ],
        ] {
            failure(
                p.jx(args),
                &format!(r#""line":2,"column":11,"code":"{code}""#),
            );
        }
        assert!(!p.0.join("app").exists());
    }
    failure(
        p.run("class A { operator +(n:i32) => n } print(2 + A())"),
        "expected a number",
    );
    assert!(!p.build().status.success());
    p.write(
        "dep.jx",
        "export class A {\n    operator +(n:i32):i32 { print(7); return 1 % n }\n}",
    );
    p.write("main.jx", "import { A } from './dep'\nprint(A() + 0)");
    let out = p.both();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"7\n");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("dep.jx:2:48: remainder by zero"),
        "{out:?}"
    );
}

#[test]
fn arithmetic_effects_are_checked_and_cannot_escape_borrow_restrictions() {
    let p = Project::new("arithmetic-effects");
    let class =
        "class A { operator +(n:i32):i32 { print(99); return n } operator -(n:i32):i32 => n }";
    for body in [
        "let x=A(); x+=1",
        "let x=A(); x++",
        "const a=[A()]; a[0]+=1",
        "class Cell(x:A)\nconst c=Cell(A()); c.x+=1",
        "const x=A(); let z:i32=0; {const p=&z; print(x + 1,raw p[0])}",
        "fn f(a,b) => b + raw a[0]\n{let k=1; const p=&k; print(f(p,A()))}",
    ] {
        let src = format!("{class}\n{body}");
        failure(p.run(&src), "operator overloads are not allowed");
        failure(p.build(), "operator overloads are not allowed");
    }
    p.write(
        "main.jx",
        "class Link { operator +(v) { v.self = v; return 1 } }\nconst a = {}\nprint(Link() + a)",
    );
    failure(
        p.jx(&["check", "main.jx"]),
        "property assignment would create a cycle",
    );
}

#[test]
fn equality_is_strict_and_evaluates_left_to_right() {
    let project = Project::new("equality");
    for ty in [": i32", ""] {
        let source = format!(
            r#"
            function left(){ty} {{ print("left"); return 1; }}
            function right(){ty} {{ print("right"); return 1; }}
            print(left() == right(), left() != right());
            print(1 == "1", 1 != "1", 0 == false, 0 != false);
            print(1 + 2 == 3, 2 != 1 + 1, 1 < 2 == true, 1 == 1 == true);
            const a = [4];
            const alias = a;
            print(a == alias, a != alias, a == [4], a != [4]);
            "#
        );
        let expected = concat!(
            "left\nright\nleft\nright\ntrue false\n",
            "false true false true\n",
            "true false true true\n",
            "true false false true\n",
        );
        assert_eq!(success(project.run(&source)), expected);
        if !ty.is_empty() {
            assert_eq!(success(project.native()), expected);
        }
    }
}

#[test]
fn removed_equality_spellings_report_the_operator_before_execution() {
    let p = Project::new("removed-equality");
    for (old, new) in [("===", "=="), ("!==", "!=")] {
        let source = format!("print(123)\nprint('甲' {old} '乙')");
        let message = format!("unsupported operator '{old}'; use '{new}'");
        p.write("main.jx", &source);
        for args in [
            &["check", "main.jx"][..],
            &["run", "main.jx"],
            &["run", "main.jx", "--jit"],
            &["build", "main.jx", "--aot=strict", "-o", "app"],
            &["build", "main.jx", "--backend=jx", "-o", "app"],
        ] {
            failure(p.jx(args), &format!("main.jx:2:11: {message}"));
            assert!(!p.0.join("app").exists());
        }
        let json = p.jx(&["--diagnostic=json", "run", "main.jx"]);
        let text = String::from_utf8_lossy(&json.stderr);
        assert!(
            text.contains(r#""phase":"compile""#) && text.contains("--migrate"),
            "{text}"
        );
        failure(json, r#""line":2,"column":11,"code":"JX2006""#);
    }
}

#[test]
fn postfix_updates_evaluate_targets_once_and_follow_for_control_flow() {
    let project = Project::new("postfix");
    for (typed, setup, index_type, array_type) in [
        (
            true,
            "struct Cell { value: i32 }\nconst cell = Cell { value: 4 };\nfn receiver(): Cell",
            ": i32",
            ": [i32; 1]",
        ),
        (
            false,
            "const cell = { value: 4 };\nfunction receiver()",
            "",
            "",
        ),
    ] {
        let source = format!(
            r#"
            {setup} {{ print("property receiver"); return cell; }}
            const a = [7];
            function array(){array_type} {{ print("array receiver"); return a; }}
            function index(){index_type} {{ print("index"); return 0; }}
            receiver().value++;
            array()[index()]--;
            let i = 0;
            i++
            i--;
            for (let n = 0; n < 3; n++) i++;
            for (; i > 0; i--) {{
                if (i == 3) continue;
                if (i == 2) break;
            }}
            print(cell.value, a[0], i);
            "#
        );
        let expected = "property receiver\narray receiver\nindex\n5 6 2\n";
        assert_eq!(success(project.run(&source)), expected);
        if typed {
            assert_eq!(success(project.native()), expected);
        }
    }
}

#[test]
fn postfix_updates_use_numeric_types_and_check_i32_bounds() {
    let project = Project::new("numeric");
    let wide = "let wide = 2147483647.0; wide++; let frac = 0.5; frac--; print(wide, frac);";
    assert_eq!(success(project.run(wide)), "2147483648 -0.5\n");
    for source in [
        "let i = 2147483647; i++;",
        "const a = [-2147483648]; a[0]--;",
        "struct P { x: i32 } const p = P { x: 2147483647 }; p.x++;",
    ] {
        failure(project.run(source), "i32 overflow");
        failure(project.native(), "i32 overflow");
    }
    for source in [
        "let s = '3'; s++;",
        "const a = ['3']; a[0]++;",
        "struct P { x: string } const p = P { x: '3' }; p.x++;",
    ] {
        failure(project.run(source), "expected a number");
        project.rejects_build("strict AOT expected String, got I32");
    }
    failure(
        project.run("const p = { x: '3' }; p.x++;"),
        "expected a number",
    );
}

#[test]
fn postfix_updates_are_rejected_outside_their_statement_positions() {
    let project = Project::new("bad-postfix");
    for (source, expected) in [
        ("++i;", "prefix '++' is not allowed"),
        ("--i;", "prefix '--' is not allowed"),
        ("i\n++;", "same line as its target"),
        ("i\r\n--;", "same line as its target"),
        ("i /*\n*/ ++;", "same line as its target"),
        ("i // comment\r++;", "same line as its target"),
        ("i\u{2028}--;", "same line as its target"),
        ("for (;; i\n++) {}", "same line as its target"),
        (
            "let x = i++;",
            "only allowed as standalone statements or for steps",
        ),
        (
            "print(i--);",
            "only allowed as standalone statements or for steps",
        ),
        (
            "i = i++;",
            "only allowed as standalone statements or for steps",
        ),
        (
            "(i++);",
            "only allowed as standalone statements or for steps",
        ),
        (
            "i++ + 2;",
            "only allowed as standalone statements or for steps",
        ),
        (
            "i++++;",
            "only allowed as standalone statements or for steps",
        ),
        (
            "for (i++; false;) {}",
            "only allowed as standalone statements or for steps",
        ),
        (
            "for (let j = i++; false;) {}",
            "only allowed as standalone statements or for steps",
        ),
        (
            "for (; i++;) {}",
            "only allowed as standalone statements or for steps",
        ),
        (
            "for (;; i++ + 2) {}",
            "only allowed as standalone statements or for steps",
        ),
        ("1++;", "invalid update target for '++'"),
    ] {
        let source = format!("print('must not execute'); let i = 0; {source}");
        failure(project.run(&source), expected);
        project.rejects_build(expected);
    }
    failure(
        project.run("const i = 0; i++;"),
        "cannot assign to const 'i'",
    );
    project.rejects_build("cannot assign to const 'i'");
}

#[test]
fn shorthand_reads_lexical_bindings_in_source_order() {
    let project = Project::new("shorthand");
    let vm = project.run(
        r#"
        struct Point { x: i32, y: i32, z: i32, return: i32 }
        struct Pair { x: i32, y: i32 }
        let x = 10;
        fn bump(): i32 { x += 1; return x; }
        const p = Point { y: bump(), x, z: bump(), return: 9, };
        print(p.x, p.y, p.z, p.return, x);
        {
            const x = 40;
            const y = 2;
            const q = Pair {x, y};
            print(q.x, q.y);
        }
        "#,
    );
    let expected = "11 11 12 9 12\n40 2\n";
    assert_eq!(success(vm), expected);
    assert_eq!(success(project.native()), expected);
    let dynamic = project.run(
        r#"
        let x = 10;
        function bump() { x += 1; return x; }
        const p = { y: bump(), x, z: bump(), return: 9, };
        console.log(p, x);
        {
            const x = 40;
            const q = {x, y: 2};
            console.log(q.x, q.y);
        }
        "#,
    );
    assert_eq!(
        success(dynamic),
        "{y: 11, x: 11, z: 12, return: 9} 12\n40 2\n"
    );
}

#[test]
fn shorthand_checks_names_and_does_not_apply_to_struct_declarations() {
    let project = Project::new("bad-shorthand");
    for (typed, duplicate, reserved, unknown) in [
        (
            true,
            "struct P { x: i32 } let x = 1; const p = P { x, x: 2 };",
            "struct P { return: i32 } const p = P { return };",
            "struct P { x: i32 } const p = P { x };",
        ),
        (
            false,
            "let x = 1; const p = { x: 2, x };",
            "const p = { return };",
            "const p = { x };",
        ),
    ] {
        for (source, expected) in [
            (duplicate, "duplicate field 'x'"),
            (reserved, "reserved name 'return'"),
            (unknown, "unknown variable 'x'"),
        ] {
            failure(project.run(source), expected);
            if typed {
                project.rejects_build(expected);
            }
        }
    }
    failure(project.run("struct P { x }"), "expected ':'");
    project.rejects_build("expected ':'");
}
