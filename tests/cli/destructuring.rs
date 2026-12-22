use super::{JX, Project, failure};
use std::fs;
use std::io::Write;
use std::process::{Command, Output, Stdio};

fn success(output: Output, stdout: &str) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    assert_eq!(String::from_utf8_lossy(&output.stdout), stdout);
}

#[test]
fn destructuring_dynamic_objects_and_arrays_preserves_assignment_order() {
    let project = Project::new("destructure-dynamic");
    project.write(
        "main.jx",
        r#"
        let calls = 0;
        function read() { calls += 1; return {x: calls, y: 'hi', const: 9}; }
        const {x, y: label, const: keyword, missing, x: again,} = read();
        print(x, label, keyword, missing, again, calls);
        function swap() {
            let [a, b,] = [2, 'world'];
            [a, b] = [b, a];
            { let [a] = [5]; print(a); }
            print(a, b);
            let x = 0;
            ({x, y: b} = read());
            print(x, b, calls);
            [a, a] = [7, 8];
            print(a);
        }
        swap();
        let a = 0;
        if (true) [a] = [6];
        [1, 2][0];
        ({x: 123});
        const {} = read();
        let [] = [];
        print(a, calls);
        "#,
    );
    success(
        project.jx(&["run", "main.jx"]),
        "1 hi 9 null 1 1\n5\nworld 2\n2 hi 2\n8\n6 3\n",
    );
}

#[test]
fn strict_aot_matches_vm_for_typed_fields_arrays_and_side_effects() {
    let project = Project::new("typed");
    project.write(
        "main.jx",
        r#"
        struct Pair { x: i32, y: string }
        let calls = 0;
        fn read(): Pair { calls += 1; return Pair {x: calls, y: 'tag'}; }
        const {x, y: label} = read();
        const [start, end] = [x, x + 2];
        const total = start + end;
        fn take(list: i32[]): i32 {
            let [a, b] = list;
            [a, b] = [b, a];
            print(a, b, list);
            { let {x: a, y} = read(); print(a, y); }
            return a + b;
        }
        let list: i32[] = [4, 7];
        let [p, q] = list;
        [p, q] = [q, p];
        let text = label + '!';
        ({x: p, y: text} = read());
        print(x, total, p, q, text, calls);
        print(take(list), calls);
        const {} = read();
        let [] = list;
        print(calls);
        "#,
    );
    let expected = "1 4 2 4 tag 2\n7 4 [4, 7]\n3 tag\n11 3\n4\n";
    success(project.jx(&["run", "main.jx"]), expected);
    success(project.build(), "");
    success(project.app(), expected);
}

#[test]
fn nested_typed_patterns_preserve_order_in_parameters_loops_and_assignments() {
    let p = Project::new("nested-typed");
    let source = r#"struct Row { pair: [i32;2], tag: string }
fn show({pair:[x,y],tag:t}:Row, n:i32=x+y):i32 {print(t,x,y,n);return n}
const row=Row{pair:[4,5],tag:"hi"}
show(row)
let [[first], [second]]=[[1,2],[3,4]]
print(first,second)
for {pair:[a,b]} in [row] {print(a,b)}
({pair:[second,first]}=row)
print(first,second)
"#;
    success(p.run(source), "hi 4 5 9\n1 3\n4 5\n5 4\n");
    success(p.build(), "");
    success(p.app(), "hi 4 5 9\n1 3\n4 5\n5 4\n");
}

#[test]
fn patterns_respect_imports_and_block_shadowing() {
    let project = Project::new("imports");
    project.write(
        "lib.jx",
        "export struct Point {x: i32} export let point = Point {x: 4}; export let n = 9;",
    );
    project.write(
        "main.jx",
        r#"
        import {Point, point, n} from './lib';
        const {x} = point;
        { let [n] = [x]; [n] = [n + 1]; print(n); }
        let p: Point = Point {x: 0};
        [p] = [point];
        print(p.x, n);
        "#,
    );
    success(project.jx(&["run", "main.jx"]), "5\n4 9\n");
    success(project.build(), "");
    success(project.app(), "5\n4 9\n");
    fs::remove_file(project.0.join("app")).unwrap();

    for (source, expected) in [
        (
            "import {n} from './lib'; [n] = [1];",
            "cannot assign to read-only import 'n'",
        ),
        (
            "import {point, n} from './lib'; ({x: n} = point);",
            "cannot assign to read-only import 'n'",
        ),
        (
            "import {n} from './lib'; let [a,n] = [1,2];",
            "'n' is already defined",
        ),
        (
            "let [n] = [1]; import {n} from './lib';",
            "'n' is already defined",
        ),
        (
            "import {n} from './lib'; { let [a,n] = [n,2]; }",
            "cannot access 'n' before initialization",
        ),
    ] {
        project.write("main.jx", source);
        failure(project.jx(&["run", "main.jx"]), expected);
        failure(project.build(), expected);
        assert!(!project.0.join("app").exists());
    }
}

#[test]
fn invalid_patterns_values_and_writes() {
    let project = Project::new("errors");
    for (source, expected) in [
        ("let [a,a] = [1,2];", "'a' is already defined"),
        ("let a = 0; let [a] = [1];", "'a' is already defined"),
        (
            "fn f(a: i32): i32 { let [a] = [1]; return a; }",
            "'a' is already defined",
        ),
        ("{ let {x:a,y:a} = 0; }", "'a' is already defined"),
        (
            "let a = 0; { let [a] = [a]; }",
            "cannot access 'a' before initialization",
        ),
        ("let [a] = 'abc';", "array destructuring requires an array"),
        (
            "let {length} = [1];",
            "object destructuring requires an object or struct",
        ),
        (
            "let {} = 3;",
            "object destructuring requires an object or struct",
        ),
        (
            "struct P {x: i32} const {y} = P {x: 1};",
            "property 'y' not found",
        ),
        ("const [a] = [0]; [a] = [1];", "cannot assign to const 'a'"),
        (
            "{ const [a] = [0]; [a] = [1]; }",
            "cannot assign to const 'a'",
        ),
        ("[a] = [1];", "unknown variable 'a'"),
        ("let [[a],a] = [[1],2];", "'a' is already defined"),
        ("let [...a,b] = [1];", "rest binding must be last"),
        ("let [a,...b = 1] = [2];", "rest binding must be last"),
        ("let {...a,b} = {};", "rest binding must be last"),
        ("let a = [0]; [a[0]] = [1];", "invalid assignment target"),
        ("let a = 0; [a] += [1];", "invalid assignment target"),
        ("let a = 0; [a] = [1] print(a);", "expected ';' or newline"),
        ("fn f([a, a]) { return a; }", "duplicate parameter 'a'"),
        ("export let [a] = [1];", "expected identifier"),
        ("for (let [a] = [1]; false;) {}", "expected identifier"),
        (
            "let a = 0; for (; false; [a] = [1]) {}",
            "invalid assignment target",
        ),
    ] {
        project.write("main.jx", source);
        failure(project.jx(&["run", "main.jx"]), expected);
        failure(project.build(), expected);
    }
    assert!(!project.0.join("app").exists());
}

#[test]
fn strict_aot_preserves_assignment_types_and_read_errors() {
    let project = Project::new("static");
    for (source, expected) in [
        (
            "let [a] = [1]; [a] = ['no'];",
            "strict AOT expected I32, got String",
        ),
        (
            "struct P {x: bool} let a: i32 = 0; ({x: a} = P {x: true});",
            "strict AOT expected I32, got Bool",
        ),
        ("let [a,b] = [b,b];", "cannot infer the type of 'a'"),
    ] {
        project.write("main.jx", source);
        failure(project.build(), expected);
        assert!(!project.0.join("app").exists());
    }
    for (source, expected) in [
        (
            "let a: i32 = 0; let b = 1;\n[a,b] = [2];",
            "index out of bounds",
        ),
        (
            "print(a); let [a,b] = [1,2];",
            "cannot access 'a' before initialization",
        ),
    ] {
        project.write("main.jx", source);
        failure(project.backends(), expected);
    }
}

#[test]
fn repl_keeps_bindings_but_runs_all_reads_before_writes() {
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
let [a,
     b] = [1,2];
[a,b] = [b,a];
print(a,b);
[a,b] = [99];
print(a,b);
let [fresh,a] = [3,4];
fresh;
let [newOne,newTwo] = [3];
newOne;
let [newOne,newTwo] = [3,4];
struct P {x:i32,y:i32}
({x:a,
  y:b} = P {x:newOne,y:newTwo});
print(a,b);
const obj = {a,b};
const {a: kept, missing} = obj;
print(kept, missing, obj.missing);
.exit
"#,
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"2 1\n2 1\n3 4\n3 null null\n");
    let stderr = String::from_utf8(out.stderr).unwrap();
    let errors: Vec<_> = stderr.lines().collect();
    let expected = [
        "index out of bounds",
        "'a' is already defined",
        "unknown variable 'fresh'",
        "index out of bounds",
        "unknown variable 'newOne'",
    ];
    assert_eq!(errors.len(), expected.len(), "{stderr}");
    for (error, expected) in errors.into_iter().zip(expected) {
        assert!(
            error.contains(expected),
            "expected {expected:?}, got {error:?}"
        );
    }
}
