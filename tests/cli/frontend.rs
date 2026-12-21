//! The bootstrap front end is itself a JX program, using only public APIs.
use super::*;

fn frontend(case: &str) -> Project {
    let p = Project::new(case);
    p.write("lexer.jx", include_str!("../../compiler/lexer.jx"));
    p.write("parser.jx", include_str!("../../compiler/parser.jx"));
    p.write("main.jx", include_str!("../../compiler/main.jx"));
    p
}

#[test]
fn parses_own_sources_and_language_examples() {
    let files = [
        "compiler/main.jx",
        "compiler/formatter.jx",
        "compiler/fmt.jx",
        "compiler/lexer.jx",
        "compiler/parser.jx",
        "examples/modules/unpack.jx",
        "examples/operators.jx",
        "examples/inheritance.jx",
        "examples/closures.jx",
        "examples/generic_stack.jx",
        "examples/collections.jx",
        "examples/iteration.jx",
        "examples/borrow_calls.jx",
        "examples/network.jx",
        "examples/control_flow.jx",
        "examples/interfaces.jx",
        "examples/composition.jx",
    ];
    let mut args = vec!["run", "compiler/main.jx", "--"];
    args.extend(files);
    let text = success(jx(&args));
    assert_eq!(text.lines().count(), files.len());
    for (line, path) in text.lines().zip(files) {
        let parts: Vec<_> = line.split_whitespace().collect();
        assert_eq!([parts[0], parts[2], parts[4]], [path, "tokens", "nodes"]);
        assert!(parts[1].parse::<usize>().unwrap() > 0);
        assert!(parts[3].parse::<usize>().unwrap() > 1);
    }
}

#[test]
fn parses_without_loading_or_executing_input() {
    let p = frontend("frontend-data");
    p.write(
        "input.jx",
        "import {missing} from './absent'\nprint(1 / 0)\n",
    );
    p.write("empty.jx", "");
    p.write("bad.jx", "// comment\r\nconst 名 = '\\q'");
    let args = ["run", "main.jx", "--", "input.jx", "empty.jx"];
    let text = success(p.jx(&args));
    assert_eq!(text, success(p.jx(&args)));
    assert_eq!(
        text,
        "input.jx 12 tokens 9 nodes\nempty.jx 0 tokens 1 nodes\n"
    );
    let out = p.jx(&["run", "main.jx", "--", "bad.jx", "empty.jx"]);
    assert_eq!(out.stdout, b"empty.jx 0 tokens 1 nodes\n");
    failure(out, "bad.jx:2:11: invalid string escape");
    failure(p.jx(&["run", "main.jx"]), "usage:");
    failure(p.jx(&["run", "main.jx", "--", "absent.jx"]), "absent.jx");
}

#[test]
fn ordered_arena_has_one_parent_and_enclosing_spans() {
    let p = frontend("frontend-tree");
    let output = p.run(
        r#"
import {parse} from "./parser"
import {readText} from "std.fs"
fn inspect(source: string) {
    const t = parse(source)
    if t.message != "" { print(t.message); return }
    const refs: i32[] = []
    for n, id in t.nodes {
        refs.push(0)
        if n.start > n.at { print("start",id) }
        if n.end > t.tokens.length - 1 { print("end",id) }
        for child in n.children {
            if child >= id { print("order",id) }
            refs[child]++
            if t.nodes[child].start < n.start { print("left",id) }
            if t.nodes[child].end > n.end { print("right",id) }
        }
    }
    for count, id in refs {
        if count != (id == t.root ? 0 : 1) { print("parents",id,count) }
    }
    print(t.nodes[t.root].kind)
}
for path in ["lexer.jx", "parser.jx"] {
    const text, err = readText(path, 1048576)
    if err == null { inspect(text) }
}
inspect("const {a, b:c} = foo(1, flag: true)\n({x:a,y:c} = pair())")
inspect("fn f(x: [i32; 3]):i32 { for (let i=0; i<3; i++) { x[i]+=1 }; return x[0] }")
inspect("print(')', ';', 'if', '}', '++', `a${{x:1}.x}`)")
"#,
    );
    assert_eq!(success(output), "Program\n".repeat(5));
}

#[test]
fn first_error_discards_partial_nodes_and_preserves_continuation() {
    let p = frontend("frontend-errors");
    let output=p.run(r#"
import {parse} from "./parser"
for s in ["fn f() {", "print(1,", "print(1,)", "a\r\n  0b102", "`a${1}x${", "let x = 1\n错 = 1__2"] {
    const t = parse(s)
    print(t.root, t.nodes.length, t.tokens.length, t.line, t.col, t.incomplete, t.message)
}
"#);
    assert_eq!(
        success(output),
        "-1 0 0 1 9 true expected '}'\n-1 0 0 1 9 true expected expression\n-1 0 0 1 9 false expected expression\n-1 0 0 2 7 false invalid digit '2' in base-2 integer literal\n-1 0 0 1 7 true unterminated template literal\n-1 0 0 2 6 false numeric separator must be between digits\n"
    );
}

#[test]
fn unicode_properties_match_on_vm_and_rust_backend() {
    let p = Project::new("frontend-unicode");
    p.write(
        "main.jx",
        r#"
import {isAlphabetic,isAlphanumeric,isWhitespace,quoteChar,utf8Length} from "std.unicode"
print(utf8Length("A甲🙂"),utf8Length(""))
print(isAlphabetic("甲π"), isAlphabetic("a1"), isAlphanumeric("甲２"), isAlphanumeric(""))
print(isWhitespace("　\t"),isWhitespace(""),isWhitespace(" x"),quoteChar("🙂"),quoteChar("\n"))
"#,
    );
    assert_eq!(
        success(p.both()),
        "8 0\ntrue false true false\ntrue false false '🙂' '\\n'\n"
    );
    failure(
        p.run("import {quoteChar} from 'std.unicode'\nprint(quoteChar('ab'))"),
        "expected a single Unicode scalar",
    );
}

#[test]
fn utf8_bytes_and_scalar_indices_agree_across_backends() {
    let p = Project::new("utf8-byte-read");
    p.write(
        "main.jx",
        r#"
import {utf8ByteAt, utf8Length} from "std.unicode"
fn inspect(s:string):i32 {
    print(s.length, utf8Length(s))
    for i in 0..utf8Length(s) {print(utf8ByteAt(s,i))}
    return utf8Length(s)
}
inspect("")
inspect("甲" + "🙂")
"#,
    );
    assert_eq!(
        success(p.backends()),
        "0 0\n2 7\n231\n148\n178\n240\n159\n153\n130\n"
    );
    for index in [-1, 3] {
        p.write(
            "main.jx",
            &format!("import {{utf8ByteAt}} from 'std.unicode'\nprint(utf8ByteAt('甲',{index}))"),
        );
        failure(p.backends(), "byte index out of bounds");
    }
}

#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn selfhost_rebuilds_and_runs_without_the_seed() {
    let project = Project::new("selfhost");
    let output = Command::new("/usr/bin/python3")
        .args(["-IB", "tools/selfhost.py", "--seed", JX, "--out"])
        .arg(project.0.join("stages"))
        .output()
        .unwrap();
    let report = success(output);
    assert!(report.contains("Stage 1/2/3 identical"));
    assert!(report.contains("Native 1/2/3 identical"));
    assert!(report.contains("Native and bytecode compilers agree"));
    assert!(report.contains("Resource leases, transfers and synchronous task slots verified"));
    assert!(
        report.contains("Lexical handle aliases, temporary consumption and tail cleanup verified")
    );
    assert!(report.contains("Replaced leases, shared aliases and task slot cleanup verified"));
    assert!(report.contains("Live handle imports and shared callback cells verified"));
    assert!(report.contains("Returned handle arrays and callback cleanup verified"));
    assert!(report.contains("Branch return cleanup and borrowed alternatives verified"));
    assert!(report.contains("Forwarded factory values, aliases and escaping callers verified"));
    assert!(report.contains("Lambda syntax, captures, higher-order calls and cleanup verified"));
    assert!(
        report.contains("Background scan, timed join, cancellation and group cleanup verified")
    );
    assert!(
        report.contains(
            "Closed map kernels, fast failure, deadlines and group cancellation verified"
        )
    );
    assert!(report.contains(
        "Plan batches, dependency diagnostics, shared reads and range writeback verified"
    ));
    assert!(report.contains(
        "Native paths, directory operations, environment, PID and child status verified"
    ));
    assert!(report.contains(
        "Three native and bytecode compiler generations agree on Linux platform services"
    ));
    assert!(report.contains("Native image boundary verified"));
    assert!(report.contains("Native array growth and template scratch reuse match the seed"));
    assert!(report.contains("Native arena growth, live aliases and failed expansion verified"));
    assert!(report.contains("Native cycle traversal restores 90000 nodes and reuses scratch"));
    assert!(report.contains("Native parser matches the seed"));
    assert!(report.contains("Native f64 arithmetic, JSON and process arguments verified"));
    assert!(report.contains(
        "Native std.math widths, signed zeros, rounding, NaN and caught errors verified"
    ));
    assert!(report.contains(
        "Three native and bytecode compiler generations agree on all 32 std.math functions"
    ));
    assert!(report.contains(
        "Native UTF-8 validation, Unicode search, byte order and unsigned bounds verified"
    ));
    assert!(report.contains(
        "Three native and bytecode compiler generations agree on std.bytes, find and u8/u16/u32"
    ));
    assert!(report.contains(
        "Native regex captures, replacements, stable statistics, matrix and FFT results verified"
    ));
    assert!(report.contains(
        "Three native and bytecode compiler generations agree on std.regex and std.numeric"
    ));
    assert!(
        report.contains("Native std.tui layout, controls, charts and rotated wireframes verified")
    );
    assert!(report.contains(
        "Three native and bytecode compiler generations agree on all six std.tui renderers"
    ));
    assert!(
        report.contains(
            "Native std.tui keyboard, mouse, dashboard and terminal restoration verified"
        )
    );
    assert!(
        report.contains(
            "Three native and bytecode compiler generations agree on interactive std.tui"
        )
    );
    assert!(
        report.contains(
            "Native UTC, clocks, RandomV1, secureI32 and bounded deep comparison verified"
        )
    );
    assert!(report.contains(
        "Three native and bytecode compiler generations verified std.time, std.random and std.compare"
    ));
    assert!(report.contains("Native structs, nested typed arrays and JSON binding match the seed"));
    assert!(report.contains("Native scoped borrows and borrow-call helpers verified"));
    assert!(
        report.contains("Native borrow admission, relative bounds and dynamic overlap verified")
    );
    assert!(report.contains(
        "Three native and bytecode compiler generations agree on scoped borrows and ranges"
    ));
    assert!(report.contains("Native loop borrows and array resize guards verified"));
    assert!(report.contains(
        "Three native and bytecode compiler generations agree on loop borrows and array resizing"
    ));
    assert!(report.contains("Native imported borrow helpers, aliases and projections verified"));
    assert!(report.contains(
        "Three native and bytecode compiler generations agree on imported borrow helpers"
    ));
    assert!(report.contains("Native nominal field and array projections verified"));
    assert!(report.contains(
        "Three native and bytecode compiler generations agree on nominal field and array projections"
    ));
    assert!(report.contains("Native dynamic borrow checks and pattern bindings verified"));
    assert!(report.contains(
        "Three native and bytecode compiler generations agree on dynamic borrows and pattern bindings"
    ));
    assert!(report.contains(
        "Native loop and parameter patterns, named arguments and defaults match the seed"
    ));
    assert!(report.contains("Explicit argument and default evaluation order verified"));
    assert!(report.contains("Named method dispatch, receiver order and tail calls match the seed"));
    assert!(report.contains("Native class literals, field order and member scopes match the seed"));
    assert!(
        report.contains("Native inheritance, lexical super and dynamic dispatch match the seed")
    );
    assert!(
        report.contains(
            "Interfaces, live iteration, mixed tail calls and shared graphs match the seed"
        )
    );
    assert!(
        report.contains(
            "Native cleanup captures, lexical exits and recursive returns match the seed"
        )
    );
    assert!(report.contains(
        "Cleanup failure order, first error, depth, exit code and failed output verified"
    ));
    assert!(
        report.contains(
            "Private components, constructor order and forwarded tail calls match the seed"
        )
    );
    assert!(report.contains(
        "Closures, shared cells, lexical shadowing and tail call isolation match the seed"
    ));
    assert!(report.contains(
        "Generic class specialization, scalar inference and named arguments match the seed"
    ));
    assert!(report.contains(
        "Collection aliases, hash growth, UTF-8 keys and guarded paired results match the seed"
    ));
    assert!(
        report.contains("Exceptions, rethrows, cleanup precedence and handler lifetimes verified")
    );
    assert!(report.contains("class and local initialization failures verified"));
    assert!(report.contains("named method diagnostics and side effects verified"));
    assert!(report.contains("typed failures confirmed on seed, bytecode and native"));
    assert!(report.contains("Native i64 arithmetic and typed assignments match the seed"));
    assert!(report.contains("Native JSON.parse matches the seed and Python"));
    assert!(report.contains("Native JSON.stringify matches the seed and Python"));
    assert!(report.contains("Native formatter and guarded replacement verified"));
    assert!(report.contains("Dynamic objects, destructuring and JSON.has match the seed"));
    assert!(report.contains("native executions match the seed"));
    assert!(report.contains("Native runtime failures and unsupported features checked"));
    assert!(report.contains("Modified JX compiler changes the generated program"));
}
