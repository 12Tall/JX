use super::*;

#[test]
fn standard_modules_work_in_scripts_eval_and_native_programs() {
    let p = Project::new("standard-modules");
    let source = include_str!("../../examples/stdlib.jx");
    let expected = "100 true true\nJX-42 jx-42 74 X\nfalse\n";
    assert_eq!(success(jx(&["-e", source])), expected);
    p.write("main.jx", source);
    assert_eq!(success(p.backends()), expected);
    let hints = success(p.jx(&["fmt", "main.jx", "--types"]));
    assert!(
        hints.contains("fn clamp(value: i32, low: i32, high: i32): i32"),
        "{hints}"
    );
    assert_eq!(fs::read_to_string(p.0.join("main.jx")).unwrap(), source);
}

#[test]
fn standard_imports_are_distinct_from_files_and_keep_lexical_bindings() {
    let p = Project::new("standard-shadow");
    p.write("std.math.jx", "export fn min(a,b) => a+b");
    p.write(
        "base.jx",
        r#"
        import { min as pick } from "std.math"
        import { toUpper as convert } from "std.ascii"
        export class Base(n: i32 = pick(8, 4), tag: string = convert('jx'))
        export fn read(x) => pick(x, 42)
    "#,
    );
    p.write(
        "main.jx",
        r#"
        import { Base, read } from "./base"
        import { min } from "./std.math.jx"
        import { max as pick, min as least } from "std.math"
        import { toLower as convert, toUpper as String } from "std.ascii"
        class Item : Base
        const item = Item()
        print(item.n, item.tag, pick(8,4), convert('AB'), String('ab'))
        print(min(3, 4), least(3, 4), read(50))
    "#,
    );
    assert_eq!(success(p.backends()), "4 JX 8 ab AB\n7 3 42\n");
}

#[test]
fn standalone_links_math_and_ascii_by_module_not_local_spelling() {
    let p = Project::new("standard-standalone");
    p.write("std.math.jx", "export fn min(a,b) => a+b");
    p.write(
        "dep.jx",
        "import {min as pick} from 'std.math'\nexport fn least(x:i32,y:i32):i32 => pick(x,y)",
    );
    p.write(
        "main.jx",
        r#"
        import {least} from './dep'
        import {min} from './std.math.jx'
        import {max as pick,isEven,isOdd} from 'std.math'
        import {toUpper as String, toLower} from 'std.ascii'
        fn note(n:i32):i32 {print(n);return n}
        print(min(3,4),least(8,4),pick(8,4),String('ab'),toLower('')=='')
        print(least(2147483647,-2147483648),pick(-2147483648,2147483647))
        print(isEven(-2147483648),isOdd(-3),isEven(-1),isOdd(0))
        print(pick(note(-1),note(-2)))
    "#,
    );
    let expected = "7 4 8 AB true\n-2147483648 2147483647\ntrue true false false\n-1\n-2\n-1\n";
    assert_eq!(success(p.backends()), expected);
}

#[test]
fn math_preserves_i32_boundaries_parity_and_argument_order() {
    let p = Project::new("standard-math");
    p.write(
        "main.jx",
        r#"
        import { min, max, isEven, isOdd } from 'std.math'
        let calls = 0
        fn next() { calls += 1; print(calls); return -calls }
        fn small(a: i32, b: i32): i32 => min(a, b)
        const low = -2147483648
        const high = 2147483647
        print(small(high, low), max(low, high), min(next(), next()), calls)
        print(isEven(low), isOdd(high), isEven(0), isOdd(-3), isOdd(-4))
        print(min(2, 2) << 1, max(-5, -7) + 5)
    "#,
    );
    assert_eq!(
        success(p.both()),
        "1\n2\n-2147483648 2147483647 -2 2\ntrue true true true false\n4 0\n"
    );
}

#[test]
fn floating_overloads_are_dynamic_and_never_truncated() {
    let p = Project::new("standard-floats");
    let source = r#"import { min, max } from 'std.math'
        fn bound(x) => min(x, 4)
        print(bound(7), bound(2.5), max(-3.25, -4), min(1.0, 2.0))
        print(min(0/0, 1), max(2, 0/0), 1/min(0, -0.0), 1/max(-0.0, 0))
    "#;
    assert_eq!(
        success(p.run(source)),
        "4 2.5 -3.25 1\nNaN NaN -Infinity Infinity\n"
    );
    p.rejects_build("strict AOT");
    for args in ["1.0, 2.0", "1, 2.5", "2.5, 1"] {
        failure(
            p.run(&format!(
                "import {{min}} from 'std.math'; print(min({args}) & 1)"
            )),
            "bitwise operators require integer operands",
        );
        p.rejects_build("strict AOT");
    }
    failure(
        p.run("import {isOdd} from 'std.math'; print(isOdd(3.0))"),
        "isOdd expects an i32",
    );
}

#[test]
fn ascii_round_trips_every_code_without_changing_unicode_strings() {
    let p = Project::new("standard-ascii");
    p.write(
        "main.jx",
        r#"
        import { isAscii, toUpper, toLower, codeAt, fromCode } from 'std.ascii'
        print(isAscii(''), isAscii('a😀'), isAscii('é'), '中文😀'.length, '中文😀'[2])
        let s = ''
        for i in 0..128 { s += fromCode(i) }
        print(s.length, isAscii(s), codeAt(s, 0), codeAt(s, 127))
        for i in 0..128 { print(codeAt(s,i), codeAt(toUpper(s),i), codeAt(toLower(s),i)) }
    "#,
    );
    let mut expected = String::from("true false false 3 😀\n128 true 0 127\n");
    for i in 0u8..=127 {
        expected.push_str(&format!(
            "{i} {} {}\n",
            i.to_ascii_uppercase(),
            i.to_ascii_lowercase()
        ));
    }
    assert_eq!(success(p.backends()), expected);
}

#[test]
fn ascii_errors_are_lazy_and_match_native_source_positions() {
    let p = Project::new("standard-ascii-errors");
    for (expr, message) in [
        ("toUpper('café')", "expected an ASCII string"),
        ("toLower('😀')", "expected an ASCII string"),
        ("codeAt('a中', 0)", "expected an ASCII string"),
        ("codeAt('', 0)", "ASCII index out of bounds"),
        ("codeAt('A', -1)", "ASCII index out of bounds"),
        ("fromCode(-1)", "ASCII code must be in 0..127"),
        ("fromCode(128)", "ASCII code must be in 0..127"),
    ] {
        p.write("main.jx", &format!("import {{toUpper,toLower,codeAt,fromCode}} from 'std.ascii'\nif false {{ print({expr}) }}\nprint('before')\nprint({expr})"));
        let output = p.backends();
        assert_eq!(output.stdout, b"before\n");
        failure(output, &format!("main.jx:4:7: {message}"));
    }
}

#[test]
fn standard_modules_reject_bad_names_writes_labels_and_arguments() {
    let p = Project::new("standard-reject");
    for (source, message) in [
        (
            "import {} from 'std.math.jx'",
            "unknown standard module 'std.math.jx'",
        ),
        (
            "import {min} from 'std.math/else'",
            "unknown standard module",
        ),
        (
            "import {missing} from 'std.math'",
            "module 'std.math' does not export 'missing'",
        ),
        (
            "import {max as f} from 'std.ascii'",
            "module 'std.ascii' does not export 'max'",
        ),
        (
            "import {min} from 'std.math'; let min=0",
            "'min' is already defined",
        ),
        (
            "import {min} from 'std.math'; min = 2",
            "read-only import 'min'",
        ),
        (
            "import {deepEqual as eq} from 'std.compare'; print(eq(1))",
            "deepEqual expects two arguments",
        ),
        (
            "import {deepEqual} from 'std.compare'; deepEqual(a:1,b:1)",
            "deepEqual does not accept named arguments",
        ),
        (
            "import {min} from 'std.math'; print(min(3))",
            "min expects two arguments",
        ),
        (
            "import {max} from 'std.math'; max(a:1, b:2)",
            "max does not accept named arguments",
        ),
        (
            "import {min} from 'std.math'; print(min('x','y'))",
            "min expects two numbers",
        ),
        (
            "import {isEven} from 'std.math'; print(isEven(true))",
            "isEven expects an i32",
        ),
        (
            "import {codeAt} from 'std.ascii'; print(codeAt(1,0))",
            "codeAt expects a string and an i32 index",
        ),
        (
            "import {isAscii} from 'std.ascii'; print(isAscii(3))",
            "isAscii expects a string",
        ),
        (
            "import {toUpper} from 'std.ascii'; fn f(toUpper:i32)=>toUpper('x'); f(2)",
            "'toUpper' is not callable",
        ),
    ] {
        failure(p.run(source), message);
        p.rejects_build(message);
    }
}

#[test]
fn shadowed_standard_calls_in_defaults_trap_only_when_evaluated() {
    let p = Project::new("standard-tdz");
    let source = r#"import { toUpper, isAscii } from 'std.ascii'
        fn len(b:bool, x:i32 = b ? toUpper('a').length : 42, toUpper:i32 = 0):i32 => x
        fn check(b:bool, x:bool = b ? isAscii(toUpper('a')) : true, toUpper:i32 = 0):bool => x
        fn inner(x:string = toUpper(later()), later:i32 = 0):string => x
        print(len(false), check(false), len(true, 7), check(true, false), inner('ok'))
    "#;
    for (call, shadow) in [
        ("len(true)", "toUpper"),
        ("check(true)", "toUpper"),
        ("inner()", "later"),
    ] {
        p.write("main.jx", &format!("{source}\nprint({call})"));
        let out = p.backends();
        assert_eq!(out.stdout, b"42 true 7 false ok\n");
        failure(
            out,
            &format!("cannot access '{shadow}' before initialization"),
        );
    }
}

#[test]
fn repl_rolls_back_imports_and_relinks_existing_calls() {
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
            br#"fn late(x) => f(x)
import {toUpper as f} from 'std.ascii'; print(late('abc')); missing()
import {isOdd as f} from 'std.math'
late(-3)
import {min} from 'std.math'
min(4,-1)
import {fromCode} from 'std.ascii'
fromCode(88)
.exit
"#,
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"ABC\ntrue\n-1\nX\n");
    let errors = String::from_utf8(out.stderr).unwrap();
    assert_eq!(errors.lines().count(), 1);
    assert!(errors.contains("unknown function 'missing'"));
}
