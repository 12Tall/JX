//! Parameter hints, and completion of module names and collection methods.
use super::library_help::serve;
use super::{Project, success};

/// Ask at each `|` of the cases, and return the results.
pub(super) fn ask(p: &Project, capabilities: &str, method: &str, cases: &[String]) -> Vec<String> {
    let mut documents = vec![];
    let mut requests = vec![];
    for (i, case) in cases.iter().enumerate() {
        let (before, after) = case.split_once('|').unwrap();
        documents.push(format!("{before}{after}"));
        let line = before.matches('\n').count();
        let column = before.rsplit('\n').next().unwrap().encode_utf16().count();
        requests.push((i, method, line, column));
    }
    serve(p, capabilities, &documents, &requests)
}

/// The label, and the current parameter or an empty string.
fn hints(p: &Project, header: &str, cases: &[&str]) -> Vec<Option<(String, String)>> {
    let cases: Vec<_> = cases.iter().map(|c| format!("{header}{c}")).collect();
    ask(p, "{}", "signatureHelp", &cases)
        .iter()
        .map(|result| {
            let (_, rest) = result.split_once(r#""signatures":[{"label":""#)?;
            let label = rest.split('"').next().unwrap().to_owned();
            let (params, active) = rest
                .split_once(r#""parameters":["#)
                .unwrap()
                .1
                .split_once(r#","activeSignature":0,"activeParameter":"#)
                .unwrap();
            let active: usize = active.split('}').next().unwrap().parse().unwrap();
            let current = params.split(r#"{"label":""#).nth(active + 1);
            let current = current.map_or("", |c| c.split('"').next().unwrap());
            Some((label, current.to_owned()))
        })
        .collect()
}

fn check(p: &Project, header: &str, cases: &[(&str, &str, &str)]) {
    let sources: Vec<_> = cases.iter().map(|c| c.0).collect();
    for ((source, label, current), got) in cases.iter().zip(hints(p, header, &sources)) {
        let (got_label, got_current) = got.unwrap_or_default();
        assert_eq!(
            (got_label.as_str(), got_current.as_str()),
            (*label, *current),
            "{source}"
        );
    }
}

#[test]
fn the_current_parameter_is_found_in_nested_and_unfinished_calls() {
    let p = Project::new("hints-position");
    let header = concat!(
        "import { clamp, min } from \"std.math\"\n",
        "import { Map } from \"std.collections\"\n",
        "fn join(parts: string[], by: string = ', ', limit: i32 = 9): string => by\n",
        "fn all(first: i32, ...rest: i32[]): i32 => first\n",
        "fn count(m: Map<string, i32>, start: i32): i32 => start\n",
        "class Point(x: i32, y: i32) {\n  move(by: i32, times: i32): i32 => x + by * times\n}\n",
        "class Box<T>(items: T[], size: i32) { add(value: T): i32 => items.push(value) }\n",
        "const area = (w: i32, h: i32) => w * h\nconst twice = x => x * 2\nconst at = Point(1, 2)\n",
    );
    const CLAMP: &str = "clamp(x: number, low: number, high: number): number";
    const MIN: &str = "min(a: number, b: number): number";
    const JOIN: &str = "join(parts: string[], by: string = ', ', limit: i32 = 9): string";
    const ALL: &str = "all(first: i32, ...rest: i32[]): i32";
    const COUNT: &str = "count(m: Map<string, i32>, start: i32): i32";
    check(
        &p,
        header,
        &[
            // Positions, before and after the cursor.
            ("clamp(|", CLAMP, "x: number"),
            ("clamp(1|, 2, 3)", CLAMP, "x: number"),
            ("clamp(1, |)", CLAMP, "low: number"),
            ("clamp(1, 2,\n  // a, b, c\n  thr|", CLAMP, "high: number"),
            ("clamp(1, 2, 3, |", CLAMP, ""),
            ("clamp(1, 2, 3)|", "", ""),
            ("cla|mp(1, 2, 3)", "", ""),
            // Nested brackets belong to the call; nested calls do not.
            ("clamp(min(1, |", MIN, "b: number"),
            ("clamp(min(1, 2), |", CLAMP, "low: number"),
            ("clamp([1, 2, 3][0], |", CLAMP, "low: number"),
            ("clamp((1 + 2), (3 + |", CLAMP, "low: number"),
            ("clamp({ a: 1, b: 2 }.a, |", CLAMP, "low: number"),
            ("clamp({ a: 1, b: |", CLAMP, "x: number"),
            ("join([\"a\", \"b\"|", JOIN, "parts: string[]"),
            // Text and templates.
            ("clamp(\"a, b\".length, |", CLAMP, "low: number"),
            ("clamp(1, \"a, (|\"", CLAMP, "low: number"),
            ("clamp(1, \"a, (|", CLAMP, "low: number"),
            ("print(`a, ${clamp(1, |)}, b`)", CLAMP, "low: number"),
            (
                "clamp(`a, ${min(1, 2)}, ${3}`.length, |",
                CLAMP,
                "low: number",
            ),
            ("print(\"clamp(|\")", "", ""),
            // Commas between type arguments.
            ("count(Map<string, i32>(), |", COUNT, "start: i32"),
            ("count(Map<string, |", COUNT, "m: Map<string, i32>"),
            ("Map<string, i32>(|", "Map<K, V>()", ""),
            ("clamp(1 < 2, 3 > (4), |", CLAMP, "high: number"),
            ("Box<i32>([1], |", "Box(items: T[], size: i32)", "size: i32"),
            // Methods, classes and lambdas.
            (
                "at.move(1, |",
                "move(by: i32, times: i32): i32",
                "times: i32",
            ),
            ("Point(1, |", "Point(x: i32, y: i32)", "y: i32"),
            ("area(1, |", "area(w: i32, h: i32)", "h: i32"),
            ("twice(|", "twice(x)", "x"),
            // The rest parameter takes every further argument.
            ("all(1, 2, 3, |", ALL, "...rest: i32[]"),
            ("clamp(...[1, 2], |", CLAMP, ""),
            // The body of a function argument is not an argument.
            ("clamp(x => { print(1)\n |", "", ""),
            ("clamp(x => min(x, |", MIN, "b: number"),
            // Declarations, keywords and unknown names.
            ("fn clamp(|", "", ""),
            ("class Other(a: i32, |", "", ""),
            ("if (|", "", ""),
            ("unknown(clamp, |", "", ""),
            ("clamp(unknown(1, |", "", ""),
            // Named arguments, only where they are allowed.
            ("Point(y: 1, |", "Point(x: i32, y: i32)", "x: i32"),
            ("Point(y: |", "Point(x: i32, y: i32)", "y: i32"),
            (
                "at.move(times: 2, by: |",
                "move(by: i32, times: i32): i32",
                "by: i32",
            ),
            ("clamp(high: |", CLAMP, ""),
        ],
    );
}

#[test]
fn hints_follow_the_import_and_the_nearest_definition() {
    let p = Project::new("hints-origin");
    let find = "find(text: string, needle: string): i32";
    check(
        &p,
        "",
        &[
            (
                "import { find } from \"std.string\"\nfind(\"a\", |",
                find,
                "needle: string",
            ),
            (
                "import { find as search } from \"std.string\"\nsearch(needle: |",
                find,
                "needle: string",
            ),
            (
                "import { find } from \"std.regex\"\nfind(|",
                "find(pattern: string | regex, text: string): object | null",
                "pattern: string | regex",
            ),
            ("import { min } from \"./other\"\nmin(|", "", ""),
            ("min(|", "", ""),
            // A method is not the library function with the same name.
            (
                "import { min } from \"std.math\"\nconst o = { min: 1 }\no.min(|",
                "",
                "",
            ),
            (
                "import { min } from \"std.math\"\nclass O(v: i32) { min(to: i32): i32 => v }\nO(1).min(|",
                "min(to: i32): i32",
                "to: i32",
            ),
            // Local definitions come first.
            (
                "import { min } from \"std.math\"\nfn f(min) {\n  min(|\n}",
                "",
                "",
            ),
            (
                "import { min } from \"std.math\"\nfn f() {\n  const min = (only) => only\n  min(|\n}",
                "min(only)",
                "only",
            ),
            // Declared below a call that has no closing bracket yet.
            (
                "fn main() {\n  later(1, |\n}\nfn later(a: i32, b: i32) {}\n",
                "later(a: i32, b: i32)",
                "b: i32",
            ),
            (
                "fn f(\n  a: i32, // first, or not\n  b: i32 // second\n) {}\nf(1, |",
                "f(a: i32, b: i32)",
                "b: i32",
            ),
            (
                "JSON.has({}, |",
                "has(obj, key: string): bool",
                "key: string",
            ),
            // A call in a short method is not that method's declaration.
            (
                "class S(n: i32) {\n  get(at: i32): i32 => n\n  or(at: i32): i32 => at < 0 ? 0 : get(at)\n}\nS(1).get(|",
                "get(at: i32): i32",
                "at: i32",
            ),
        ],
    );
}

#[test]
fn editors_that_take_ranges_get_utf16_ranges_and_descriptions() {
    let p = Project::new("hints-ranges");
    let capabilities = r#"{"textDocument":{"signatureHelp":{"signatureInformation":{"parameterInformation":{"labelOffsetSupport":true}}}}}"#;
    let cases = [
        "// Adds.\nfn 和(甲: i32, b: string = \"😀\", c: i32) {}\n和(1, |".to_owned(),
        "import { sqrt } from \"std.math\"\nsqrt(|)".to_owned(),
    ];
    let results = ask(&p, capabilities, "signatureHelp", &cases);
    assert!(
        results[0].contains(
            r#""documentation":"Adds.","parameters":[{"label":[2,8]},{"label":[10,26]},{"label":[28,34]}]}],"activeSignature":0,"activeParameter":1"#
        ),
        "{}",
        results[0]
    );
    assert!(results[1].contains(r#""documentation":"#), "{}", results[1]);
    assert!(
        results[1].contains(r#""parameters":[{"label":[5,"#),
        "{}",
        results[1]
    );
}

#[test]
fn module_names_replace_the_whole_path() {
    let p = Project::new("module-names");
    let cases = [
        ("import { sqrt } from \"|\"", 22, 22),
        ("import { sqrt } from \"|", 22, 22),
        ("import { sqrt } from \"std.|\"", 22, 26),
        ("import { sqrt } from 'std.|", 22, 26),
        ("import { sqrt } from \"st|d.fs\"; print(1)", 22, 28),
        (
            "print(1)\nimport { 甲, b } from \"std.m|\"\nprint(2)",
            22,
            27,
        ),
    ];
    let sources: Vec<_> = cases.iter().map(|c| c.0.to_owned()).collect();
    for ((source, start, end), result) in cases.iter().zip(ask(&p, "{}", "completion", &sources)) {
        assert_eq!(
            result.matches(r#""kind":9"#).count(),
            27,
            "{source}: {result}"
        );
        let line = source.split('|').next().unwrap().matches('\n').count();
        let edit = format!(
            r#"{{"label":"std.fs","kind":9,"textEdit":{{"range":{{"start":{{"line":{line},"character":{start}}},"end":{{"line":{line},"character":{end}}}}},"newText":"std.fs"}}}}"#
        );
        assert!(result.contains(&edit), "{source}: {result}");
    }
    // Local paths, finished paths and other text have no module names.
    let others = [
        "import { a } from \"./|\"",
        "import { a } from \"std.fs\"|",
        "const from = \"|\"",
        "print(\"from |\")",
        "// import { a } from \"|\"",
    ];
    let sources = others.map(String::from);
    for (source, result) in others.iter().zip(ask(&p, "{}", "completion", &sources)) {
        assert!(!result.contains("std."), "{source}: {result}");
    }
}

#[test]
fn collections_list_methods_that_work_and_no_internals() {
    let p = Project::new("collection-members");
    let cases = [
        (
            "Vector<i32>",
            "capacity clear get getOr insert isEmpty pop popOr push remove reserve set shrinkToFit size swapRemove values",
        ),
        (
            "Map<string, bool>",
            "clear delete get getOr has isEmpty keys set size values",
        ),
        (
            "HashMap<string, bool>",
            "clear delete get getOr has isEmpty keys set size values",
        ),
        ("Set<i32>", "add clear delete has isEmpty size values"),
        ("HashSet<i32>", "add clear delete has isEmpty size values"),
        (
            "Queue<i32>",
            "clear dequeue dequeueOr enqueue isEmpty peek peekOr size values",
        ),
        (
            "Stack<i32>",
            "clear isEmpty peek peekOr pop popOr push size values",
        ),
    ];
    let import = |class: &str| {
        let name = class.split('<').next().unwrap();
        format!("import {{ {name} }} from \"std.collections\"\n")
    };
    let sources: Vec<_> = cases
        .iter()
        .map(|(class, _)| format!("{}const v = {class}()\nv.|\n", import(class)))
        .collect();
    let labels = |result: &str| {
        let items = result.split(r#"{"label":""#).skip(1);
        items
            .map(|i| i.split('"').next().unwrap())
            .collect::<Vec<_>>()
            .join(" ")
    };
    for ((class, methods), result) in cases.iter().zip(ask(&p, "{}", "completion", &sources)) {
        assert_eq!(labels(&result), *methods, "{class}");
        // Calling each method with values of the shown types runs.
        let mut program = import(class);
        for (i, item) in result.split(r#""detail":""#).skip(1).enumerate() {
            let detail = item.split('"').next().unwrap();
            let (call, _) = detail.split_once("): ").unwrap();
            let (name, params) = call.split_once('(').unwrap();
            let args: Vec<_> = params
                .split(", ")
                .filter(|p| !p.is_empty())
                .map(|p| match p.split_once(": ").unwrap() {
                    (name, "string") => format!("{name}: \"a\""),
                    (name, "bool") => format!("{name}: true"),
                    (name, "i32") => format!("{name}: 0"),
                    other => panic!("{class}: {other:?}"),
                })
                .collect();
            let fill = match *methods {
                m if m.contains("push") => "push(0)",
                m if m.contains("enqueue") => "enqueue(0)",
                m if m.contains("add") => "add(0)",
                _ => "set(\"a\", true)",
            };
            program.push_str(&format!(
                "const v{i} = {class}()\nv{i}.{fill}\nprint(v{i}.{name}({}))\n",
                args.join(", ")
            ));
        }
        p.write("main.jx", &program);
        let output = success(p.jx(&["run", "main.jx"]));
        assert_eq!(
            output.lines().count(),
            methods.split(' ').count(),
            "{program}"
        );
    }
    let header = "import { Vector as List, Map } from \"std.collections\"\n";
    let cases = [
        // Aliases, annotations, results, fields and direct use.
        (
            "const v = List<string>()\nv.|",
            "set(index: i32, value: string): string",
        ),
        ("fn f(v: List<i64>) {\n  v.|\n}", "push(value: i64): i32"),
        (
            "fn make(): List<f64> => List<f64>()\nmake().|",
            "pop(): f64",
        ),
        (
            "class A(items: List<bool>) {\n  f() {\n    this.items.|\n  }\n}",
            "values(): bool[]",
        ),
        (
            "Map<i32, string>().|",
            "getOr(key: i32, fallback: string): string",
        ),
    ];
    let sources: Vec<_> = cases.iter().map(|c| format!("{header}{}", c.0)).collect();
    for ((source, detail), result) in cases.iter().zip(ask(&p, "{}", "completion", &sources)) {
        assert!(
            result.contains(&format!(r#""detail":"{detail}""#)),
            "{source}: {result}"
        );
    }
    check(
        &p,
        header,
        &[
            (
                "const v = List<string>()\nv.insert(0, |",
                "insert(index: i32, value: string): i32",
                "value: string",
            ),
            (
                "const m = Map<i32, string>()\nm.set(value: |",
                "set(key: i32, value: string): bool",
                "value: string",
            ),
            ("const v = List<string>()\nv._index(|", "", ""),
        ],
    );
    // A class of the same name in this file is not the library's.
    let own = ["class Vector(a: i32) { own() => a }\nconst v = Vector(1)\nv.|".to_owned()];
    assert_eq!(labels(&ask(&p, "{}", "completion", &own)[0]), "a own");
}
