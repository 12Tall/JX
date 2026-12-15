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
fn short_and_long_equality_are_strict_and_evaluate_left_to_right() {
    let project = Project::new("equality");
    for ty in [": i32", ""] {
        let source = format!(
            r#"
            function left(){ty} {{ print("left"); return 1; }}
            function right(){ty} {{ print("right"); return 1; }}
            print(left() == right(), left() != right());
            print(left() === right(), left() !== right());
            print(1 == "1", 1 != "1", 1 === "1", 1 !== "1");
            print(1 + 2 == 3, 2 != 1 + 1, 1 < 2 == true, 1 == 1 == true);
            print(1 + 2 === 3, 2 !== 1 + 1, 1 < 2 === true, 1 === 1 === true);
            const a = [4];
            const alias = a;
            print(a == alias, a != alias, a == [4], a != [4]);
            "#
        );
        let expected = concat!(
            "left\nright\nleft\nright\ntrue false\n",
            "left\nright\nleft\nright\ntrue false\n",
            "false true false true\n",
            "true false true true\ntrue false true true\n",
            "true false false true\n",
        );
        assert_eq!(success(project.run(&source)), expected);
        if !ty.is_empty() {
            assert_eq!(success(project.native()), expected);
        }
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
