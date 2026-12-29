//! `jx check` warns about names and argument counts that fail when they run.
use super::{Project, success};

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

/// The warnings without their suggestions.
fn warnings(p: &Project) -> Vec<String> {
    let output = p.jx(&["check", "main.jx"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stdout.starts_with(b"safety: "), "{output:?}");
    let text = stderr(&output);
    let lines = text.lines().filter(|line| !line.starts_with("  "));
    lines.map(String::from).collect()
}

#[test]
fn each_mistake_is_a_warning_with_the_words_and_place_of_the_error() {
    let p = Project::new("name-mistakes");
    p.write("lib.jx", "export fn two(a, b) => a\n");
    let head = "import { sqrt } from 'std.math'; import { two } from './lib.jx'\n\
                fn add(a, b = 1) => a + b\nfn many(a, ...xs) => a\nclass P(x: i32) {}\n";
    let cases = [
        ("sqr(2.0)", "5:1: unknown function 'sqr'"),
        ("print(totl)", "5:7: unknown variable 'totl'"),
        ("x = 3", "5:1: unknown variable 'x'"),
        ("print(add)", "5:7: unknown variable 'add'"),
        ("const n = 1; n()", "5:14: unknown function 'n'"),
        ("{ let n = 1 } print(n)", "5:21: unknown variable 'n'"),
        ("add()", "5:1: 'add' expects 1 to 2 arguments, got 0"),
        ("add(1, 2, 3)", "5:1: 'add' expects 1 to 2 arguments, got 3"),
        ("add(1, c: 1)", "5:8: unknown argument 'c' for 'add'"),
        ("add(1, a: 1)", "5:8: duplicate argument 'a' for 'add'"),
        ("add(b: 1)", "5:1: missing required argument 'a' for 'add'"),
        ("many()", "5:1: wrong argument count for 'many'"),
        ("two(1)", "5:1: 'two' expects 2 arguments, got 1"),
        ("sqrt()", "5:1: sqrt expects one argument"),
        ("sqrt(x: 1)", "5:1: sqrt does not accept named arguments"),
        ("P()", "5:1: 'P' expects 1 argument, got 0"),
        ("String()", "5:1: String expects one argument"),
        ("i64(1, 2)", "5:1: i64 expects one argument"),
        (
            "fn f() { defer sqr(1) } f()",
            "5:16: unknown function 'sqr'",
        ),
        (
            "fn f() { defer add() } f()",
            "5:16: 'add' expects 1 to 2 arguments, got 0",
        ),
        ("fn f(a = nope) => a; f()", "5:10: unknown variable 'nope'"),
    ];
    for (code, expected) in cases {
        p.write("main.jx", &format!("{head}{code}\n"));
        let run = p.jx(&["run", "main.jx"]);
        assert_eq!(run.status.code(), Some(1), "{code}");
        assert_eq!(stderr(&run), format!("main.jx:{expected}\n"), "{code}");
        let (line, rest) = expected.split_once(": ").unwrap();
        let warning = format!("main.jx:{line}: warning: {rest}");
        assert_eq!(warnings(&p), [warning], "{code}");
        // Functions do not nest, and calling a local has its own error.
        if code.starts_with("fn ") || code.ends_with("n()") {
            continue;
        }
        // The same code in a function that is never called.
        p.write("main.jx", &format!("{head}fn never() {{\n{code}\n}}\n"));
        let expected = warnings(&p);
        assert!(expected.len() == 1 && expected[0].ends_with(rest), "{code}");
        success(p.jx(&["run", "main.jx"]));
    }
}

#[test]
fn correct_programs_have_no_warnings() {
    let p = Project::new("name-checks-correct");
    p.write(
        "lib.jx",
        "const base = 10\nexport fn plus(a, b = base) => a + b\n\
         export class Shape(name: string) { label() => tag(this.name) }\nfn tag(s) => `<${s}>`\n",
    );
    let cases = [
        // A forward reference, and a parameter that hides a function.
        (
            "print(later(2))\nfn later(n) => twice(n) + limit()\nfn twice(later) => later * 2\nfn limit() => 1",
            "5\n",
        ),
        // Defaults and named, rest and spread arguments.
        (
            "import { plus as sum } from './lib.jx'\nfn all(a, ...xs) => a + xs.length\n\
             print(sum(1), sum(1, 2), sum(b: 1, a: 2), all(1), all(1, 2, 3), sum(...[3, 4]))",
            "11 3 3 1 3 7\n",
        ),
        // Inheritance and composition.
        (
            "import { Shape } from './lib.jx'\nclass Dot(name: string, x = 1) : Shape(name) { at() => this.x }\n\
             class Engine { start() => 'on' }\nclass Car(...Engine())\n\
             print(Dot('d').label(), Dot('d').at(), Car().start())",
            "<d> 1 on\n",
        ),
        (
            "class Box<T>(v: T) { get() => wrap(this.v) }\nfn wrap(v) => [v]\n\
             const a: Box<i32> = Box<i32>(1)\nprint(a.get(), Box('s').get())",
            "[1] [s]\n",
        ),
        (
            "fn counter(n) { const step = 2; return () => n + step }\nprint(counter(1)())\n\
             fn apply(f, x) => f(x)\nprint(apply(x => x + 1, 1))",
            "3\n2\n",
        ),
        (
            "import { plus } from './lib.jx'\nfn f(n) { defer show(plus(n), n); print('in') }\n\
             fn show(a, b) { print(a, b) }\nf(1)",
            "in\n11 1\n",
        ),
        (
            "const {a, b: [c, d = a]} = {a: 1, b: [2]}\nfn f({x, y = x}) => x + y\nprint(a, c, d, f({x: 3}))",
            "1 2 1 6\n",
        ),
        (
            "print(JSON.stringify([1]), String(2), i64(3))\nlet n = 0; for i in 0..3 { n += i } print(n)",
            "[1] 2 3\n3\n",
        ),
        (
            "fn JSON() => 1\nfn String(a, b) => a\nprint(JSON(), String(1, 2))",
            "1 1\n",
        ),
    ];
    for (code, expected) in cases {
        p.write("main.jx", code);
        assert_eq!(success(p.jx(&["run", "main.jx"])), expected, "{code}");
        success(p.jx(&["check", "main.jx", "--strict"]));
    }
    // Only --coroutines provides these, so the check cannot rule them out.
    p.write(
        "main.jx",
        "fn a() { sleepMs(1); yieldNow() }\nfn b() { awaitTask(0) }\n",
    );
    success(p.jx(&["check", "main.jx", "--strict"]));
    success(p.jx(&["run", "main.jx", "--coroutines", "a", "b"]));
}

#[test]
fn warnings_are_sorted_unique_and_name_the_file_with_suggestions() {
    let p = Project::new("name-checks-files");
    p.write(
        "lib.jx",
        "export class Base(x) { go() => tottal(this.x) }\n",
    );
    p.write(
        "main.jx",
        "import { Base } from './lib.jx'\nclass One() : Base(1) {}\nclass Two() : Base(2) {}\n\
         const count = 1\nprint(One, cuont)\nsqr(2.0)\n\
         class Box<T>(v: T) { get() => mising(this.v) }\nBox(1).get(); Box('s').get()\n",
    );
    let output = p.jx(&["check", "main.jx"]);
    let text = stderr(&output).replace(p.0.canonicalize().unwrap().to_str().unwrap(), "DIR");
    let expected = "DIR/lib.jx:1:32: warning: unknown function 'tottal'\n\
                    main.jx:5:7: warning: unknown variable 'One'\n\
                    main.jx:5:12: warning: unknown variable 'cuont'\n  Did you mean count?\n\
                    main.jx:6:1: warning: unknown function 'sqr'\n  \
                    Did you mean sqrt?  import { sqrt } from \"std.math\"\n\
                    main.jx:7:31: warning: unknown function 'mising'\n";
    assert_eq!(text, expected);
}

#[test]
fn strict_json_and_errors_have_the_documented_exit_codes_and_fields() {
    let p = Project::new("name-checks-strict");
    let code = |args: &[&str]| p.jx(args).status.code();
    p.write("main.jx", "print(1)\n");
    success(p.jx(&["check", "main.jx", "--strict"]));
    for args in [
        &["check", "main.jx", "--strict", "--strict"][..],
        &["check", "main.jx", "--other"],
        &["check"],
    ] {
        assert_eq!(code(args), Some(1));
    }
    p.write("main.jx", "try { sqr(2.0) } catch (e) { print(e) }\n");
    let normal = p.jx(&["check", "main.jx"]);
    let strict = p.jx(&["check", "main.jx", "--explain", "--strict"]);
    assert_eq!(normal.status.code(), Some(0));
    assert_eq!(strict.status.code(), Some(1));
    assert_eq!(normal.stderr, strict.stderr);
    let safety = String::from_utf8(normal.stdout).unwrap();
    assert!(String::from_utf8(strict.stdout).unwrap().ends_with(&safety));
    // Running and building say nothing about it.
    success(p.jx(&["run", "main.jx"]));
    success(p.jx(&["run", "main.jx", "--check-safety"]));

    let json = p.jx(&["--diagnostic=json", "check", "main.jx", "--strict"]);
    assert_eq!(json.status.code(), Some(1));
    let expected = format!(
        "{{\"version\":\"{}\",\"mode\":\"check\",\"phase\":\"compile\",\"repro\":[[\"jx\",\"--diagnostic=json\",\
         \"check\",\"main.jx\",\"--strict\"]],\"source\":\"main.jx\",\"line\":1,\"column\":7,\"code\":\"JX0000\",\
         \"message\":\"unknown function 'sqr'\",\"hint\":null,\
         \"suggestions\":[{{\"name\":\"sqrt\",\"from\":\"std.math\"}}],\"severity\":\"warning\"}}\n",
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(stderr(&json), expected);

    // Long lists are cut, and errors come alone.
    p.write("main.jx", &"missing()\n".repeat(60));
    let text = stderr(&p.jx(&["check", "main.jx"]));
    assert_eq!(text.lines().count(), 51);
    assert!(text.ends_with("10 more warnings are not shown\n"), "{text}");
    let text = stderr(&p.jx(&["--diagnostic=json", "check", "main.jx"]));
    assert_eq!(text.lines().count(), 51);
    let last = text.lines().last().unwrap();
    assert!(
        last.contains(r#""line":null"#) && last.contains("10 more warnings"),
        "{last}"
    );
    p.write("main.jx", "missing()\nlet a = [0]\na[0] = a\n");
    let text = stderr(&p.jx(&["check", "main.jx"]));
    assert!(
        text.lines().count() == 1 && text.starts_with("main.jx:3:"),
        "{text}"
    );
}

#[test]
fn suggestions_follow_every_kind_of_line_end() {
    let p = Project::new("name-checks-lines");
    for end in ["\n", "\r\n", "\r", "\u{2028}"] {
        p.write(
            "main.jx",
            &format!("const s = 'é'{end}let count = 1{end}print(s, cuont)"),
        );
        assert_eq!(
            stderr(&p.jx(&["check", "main.jx"])),
            "main.jx:3:10: warning: unknown variable 'cuont'\n  Did you mean count?\n",
            "{end:?}"
        );
    }
}

#[test]
fn proto_code_has_no_warnings() {
    let p = Project::new("name-checks-proto");
    p.write(
        "point.proto",
        "syntax = \"proto3\";\nmessage Point { int32 x = 1; repeated string tags = 2; }\n",
    );
    p.write(
        "main.jx",
        "import { Point } from './point.proto'\nprint(Point().x)\n",
    );
    success(p.jx(&["run", "main.jx"]));
    success(p.jx(&["check", "main.jx", "--strict"]));
}
