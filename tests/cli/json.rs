//! CLI contracts for the native JSON codec, using no VM internals.
use super::*;

#[test]
fn route_binds_nested_structs_and_preserves_integer_ids() {
    let p = Project::new("json-route");
    let source = include_str!("../../examples/json.jx");
    let expected = concat!(
        "{\"id\":9007199254740993,\"stops\":[{\"name\":\"京都\",\"minutes\":15},",
        "{\"name\":\"大阪\",\"minutes\":30}]}\n南口 true true\n"
    );
    p.write("main.jx", source);
    success(p.jx(&["check", "main.jx"]));
    success(p.jx(&["fmt", "--write", "main.jx"]));
    assert_eq!(success(p.jx(&["run", "main.jx"])), expected);
    assert_eq!(success(p.jx(&["run", "main.jx", "--jit"])), expected);
    p.rejects_build("dynamic JSON operations require the VM");
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        success(machine::compile(&p));
        assert_eq!(success(p.app()), expected);
    }
}

#[test]
fn dynamic_keys_escapes_and_null_round_trip() {
    let p = Project::new("json-round-trip");
    let source = r#"
import { deepEqual } from "std.compare"
import { parse as read, stringify as write, has } from "std.json"
const doc = read('{"a b":1,"":false,"中文":"\\uD83C\\uDFAF","n":null,"items":[1,2,3]}')
doc["a b"] += 1
doc["new-key"] = [doc.n, doc.items[2]]
print(doc.n == null, JSON.has(doc, "missing"), doc.missing == null, !has(doc, "n"))
print(doc[""], doc.中文, JSON.stringify(doc))
const escaped = JSON.parse('"\\b\\f\\n\\r\\t\\u0000\\u005c\\u0022\\/"')
print(escaped.length, deepEqual(read(write(escaped)), escaped))
print(deepEqual(doc, JSON.parse(JSON.stringify(doc))))
"#;
    let vm = success(p.run(source));
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        success(machine::compile(&p));
        assert_eq!(success(p.app()), vm);
    }
    assert_eq!(
        vm,
        concat!(
            "true false true false\n",
            "false 🎯 {\"a b\":2,\"\":false,\"中文\":\"🎯\",\"n\":null,\"items\":[1,2,3],\"new-key\":[null,3]}\n",
            "9 true\ntrue\n",
        )
    );
    // A heterogeneous source literal with an untyped empty array exercises
    // VM inference separately from decoding heterogeneous JSON text.
    assert_eq!(
        success(p.run(
            r#"import { stringify as write } from "std.json"
print(write([{}, [], true, false, null, ""]))"#
        )),
        "[{},[],true,false,null,\"\"]\n"
    );
}

#[test]
fn numeric_boundaries_keep_i64_and_finite_float_round_trips() {
    let p = Project::new("json-numbers");
    let source = r#"
const xs = JSON.parse('[-9223372036854775808,-2147483649,2147483648,9007199254740993,9223372036854775807]')
const numbers: i64[] = xs
print(JSON.stringify(numbers))
const floats: f64[] = JSON.parse('[-0,1.25,5e-324,1.7976931348623157e308,1E+3]')
const text = JSON.stringify(floats)
print(text, JSON.stringify(JSON.parse(text)) == text)
"#;
    assert_eq!(
        success(p.run(source)),
        concat!(
            "[-9223372036854775808,-2147483649,2147483648,9007199254740993,9223372036854775807]\n",
            "[-0.0,1.25,5e-324,1.7976931348623157e308,1000.0] true\n",
        )
    );
}

#[test]
fn rejects_malformed_json_at_a_byte_offset_without_echoing_input() {
    let p = Project::new("json-invalid");
    for (text, reason) in [
        ("", "expected a JSON value"),
        ("trux", "invalid literal"),
        ("null true", "trailing input"),
        ("[1,]", "expected a JSON value"),
        ("[true false]", "expected ',' or ']'"),
        ("{key:1}", "quoted object key"),
        (r#"{"a":1,}"#, "quoted object key"),
        (r#"{"a":1,"\u0061":2}"#, "duplicate object key"),
        (r#""\uD800""#, "missing low surrogate"),
        (r#""\uD800\u0041""#, "invalid low surrogate"),
        (r#""\uDC00""#, "unpaired low surrogate"),
        (r#""\u00Z9""#, "four hexadecimal digits"),
        (r#""\q""#, "invalid escape"),
        ("\"bad\nstring\"", "unescaped control character"),
        ("01", "leading zero"),
        ("1.", "expected digit"),
        ("1e+", "expected digit"),
        ("+1", "expected a JSON value"),
        ("NaN", "expected a JSON value"),
        ("-9223372036854775809", "outside i64 range"),
        ("9223372036854775808", "outside i64 range"),
        ("1e309", "outside f64 range"),
        ("1e-4000", "outside f64 range"),
    ] {
        let out = p.run(&format!("print(JSON.parse({text:?}))"));
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            success(machine::compile(&p));
            let app = p.app();
            assert_eq!(app.status, out.status, "{text:?}");
            assert_eq!(app.stderr, out.stderr, "{text:?}");
            assert!(app.stdout.is_empty());
            fs::remove_file(p.0.join("app")).unwrap();
        }
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("JSON.parse at byte "), "{text:?} {err}");
        assert!(out.stdout.is_empty());
        failure(out, reason);
    }
    let out = p.run(r#"print(JSON.parse('{"保密":}'))"#);
    assert!(!String::from_utf8_lossy(&out.stderr).contains("保密"));
    failure(out, "JSON.parse at byte 10");
}

#[test]
fn typed_arrays_validate_fields_and_keep_nominal_boundaries() {
    let p = Project::new("json-types");
    p.write("model.jx", "export struct Row { n: i32, enabled: bool }");
    let source = r#"
import {Row} from "./model"
fn rows(): Row[] => JSON.parse('[{"enabled":true,"n":5}]')
const list = rows()
list.push(Row { n: 9, enabled: false })
print(JSON.stringify(list))
"#;
    assert_eq!(
        success(p.run(source)),
        "[{\"n\":5,\"enabled\":true},{\"n\":9,\"enabled\":false}]\n"
    );
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        success(machine::compile(&p));
        assert_eq!(
            success(p.app()),
            "[{\"n\":5,\"enabled\":true},{\"n\":9,\"enabled\":false}]\n"
        );
        fs::remove_file(p.0.join("app")).unwrap();
    }
    for (body, reason) in [
        (
            r#"const x: Row = JSON.parse('{"n":2}')"#,
            "missing field 'Row.enabled'",
        ),
        (
            r#"const x: Row = JSON.parse('{"n":2,"enabled":false,"extra":1}')"#,
            "unexpected field",
        ),
        (
            r#"const x: Row = JSON.parse('{"n":2147483648,"enabled":true}')"#,
            "in-range i32",
        ),
        (
            r#"const x: Row[] = JSON.parse('[{"n":2,"enabled":1}]')"#,
            "expected bool",
        ),
        (
            r#"const x: Row = {n:1,enabled:false}"#,
            "matching struct type",
        ),
        (
            r#"class C(n: i32); const x: C = JSON.parse('{"n":1}')"#,
            "plain struct",
        ),
    ] {
        let out = p.run(&format!("import {{Row}} from './model'\n{body}"));
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        if body.contains("JSON.parse") && body.starts_with("const") {
            success(machine::compile(&p));
            let app = p.app();
            assert_eq!(app.status, out.status, "{body:?}");
            assert_eq!(app.stderr, out.stderr, "{body:?}");
            fs::remove_file(p.0.join("app")).unwrap();
        }
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        if body.starts_with("class") {
            failure(machine::compile(&p), reason);
            assert!(!p.0.join("app").exists());
        }
        failure(out, reason);
    }
}

#[test]
fn stringify_rejects_unsupported_values_and_cycle_writes() {
    let p = Project::new("json-bad-values");
    for (body, reason) in [
        ("JSON.parse(1)", "expects one string"),
        ("JSON.stringify()", "expects one value"),
        ("JSON.has({})", "expects an object and a string key"),
        ("JSON.has({}, 1)", "expects an object and a string key"),
        (
            r#"JSON.has(null, "x")"#,
            "expects an object and a string key",
        ),
        ("JSON.stringify(1 / 0)", "finite numbers"),
        ("JSON.stringify(0.0 / 0.0)", "finite numbers"),
        (
            "import {Vector} from 'std.collections'; JSON.stringify(Vector<i32>())",
            "private fields",
        ),
        (
            "const obj = JSON.parse('{}'); obj['child'] = obj",
            "would create a cycle",
        ),
    ] {
        failure(p.run(body), reason);
    }
    assert_eq!(
        success(p.run(
            r#"class Local { parse(text: string): string => text }
const JSON = Local()
print(JSON.parse("local"))"#
        )),
        "local\n"
    );
}

#[test]
fn depth_limits_apply_to_input_and_shared_output() {
    let p = Project::new("json-depth");
    for n in [64, 65] {
        let text = format!("{}0{}", "[".repeat(n), "]".repeat(n));
        let out = p.run(&format!("print(JSON.stringify(JSON.parse('{text}')))"));
        if n == 64 {
            assert_eq!(success(out), format!("{text}\n"));
        } else {
            failure(out, "JSON.parse at byte 64: nesting limit exceeded");
        }
    }
    failure(
        p.run("let a = [1]; for i in 0..64 { a = [a] }; JSON.stringify(a)"),
        "JSON.stringify nesting limit exceeded",
    );
    failure(
        p.run("let a = [1]; for i in 0..18 { a = [a, a] }; JSON.stringify(a)"),
        "JSON.stringify value limit exceeded",
    );
}

#[test]
fn only_null_represents_an_absent_value() {
    let p = Project::new("null-only");
    let source = r#"
fn end() {}
fn early() { return; }
const obj = {present: null}
print(end(), early(), obj.absent, JSON.has(obj, "absent"), JSON.has(obj, "present"))
print(JSON.stringify(obj))
obj.absent = end()
print(JSON.has(obj, "absent"), JSON.stringify(obj))
const data = JSON.parse('{"undefined":null,"":false}')
print(data.undefined, JSON.has(data, "undefined"), JSON.has(data, ""), data["missing"])
"#;
    let expected = concat!(
        "null null null false true\n",
        "{\"present\":null}\n",
        "true {\"present\":null,\"absent\":null}\n",
        "null true true null\n"
    );
    assert_eq!(success(p.run(source)), expected);
    assert_eq!(success(p.jx(&["run", "main.jx", "--jit"])), expected);
}

#[test]
fn removed_literal_is_rejected_before_execution_or_publication() {
    let p = Project::new("removed-literal");
    let message = "'undefined' was removed, use null";
    let out = p.run("print(1)\nif false { print(undefined) }");
    assert!(out.stdout.is_empty());
    failure(out, message);
    failure(p.jx(&["check", "main.jx"]), message);
    failure(p.build(), message);
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    failure(machine::compile(&p), message);
    assert!(!p.0.join("app").exists());
    failure(p.run("let undefined = 1"), "reserved name");
}
