//! Completion that adds an import, and corrections of misspelled names.
use super::argument_hints::ask;
use super::{Project, success};

/// The completion items called `name`.
fn items<'a>(result: &'a str, name: &str) -> Vec<&'a str> {
    result
        .split(r#"{"label":""#)
        .skip(1)
        .filter(|item| item.split('"').next() == Some(name))
        .collect()
}

fn unescape(text: &str) -> String {
    text.replace("\\u000d", "\r")
        .replace("\\u000a", "\n")
        .replace("\\\"", "\"")
}

/// Choose `name` from a module at the `|`, as an editor does.
fn choose(p: &Project, source: &str, name: &str, module: &str) -> String {
    let result = ask(p, "{}", "completion", &[source.to_owned()]).remove(0);
    let from = format!(r#""labelDetails":{{"description":"{module}"}}"#);
    let item = items(&result, name)
        .into_iter()
        .find(|item| item.contains(&from))
        .unwrap_or_else(|| panic!("{source}: no {name} from {module}"));
    let edit = item
        .split_once(r#""additionalTextEdits":[{"range":{"start":{"line":"#)
        .unwrap()
        .1;
    let number = |text: &str| {
        text.split(|c: char| !c.is_ascii_digit())
            .next()
            .unwrap()
            .parse::<usize>()
            .unwrap()
    };
    let line = number(edit);
    let column = number(edit.split_once(r#""character":"#).unwrap().1);
    let text = edit
        .split_once(r#""newText":""#)
        .unwrap()
        .1
        .split_once("\"}]")
        .unwrap()
        .0;
    // Replace the word before the cursor, which comes after the import.
    let (before, after) = source.split_once('|').unwrap();
    let kept = before.trim_end_matches(|c: char| c.is_alphanumeric());
    let whole = format!("{kept}{name}{after}");
    let start: usize = whole.split_inclusive('\n').take(line).map(str::len).sum();
    let mut units = 0;
    let offset = whole[start..]
        .char_indices()
        .find(|(_, c)| {
            units += c.len_utf16();
            units > column
        })
        .map_or(whole.len() - start, |(i, _)| i);
    let mut whole = whole;
    whole.insert_str(start + offset, &unescape(text));
    whole
}

#[test]
fn choosing_a_library_name_adds_an_import_that_works() {
    let p = Project::new("auto-import");
    let cases = [
        // No import yet, also below a comment.
        (
            "print(sq|(16.0))\n",
            "sqrt",
            "std.math",
            "import { sqrt } from \"std.math\"\nprint(sqrt(16.0))\n",
            "4",
        ),
        (
            "// Main.\nprint(sq|(16.0))\n",
            "sqrt",
            "std.math",
            "import { sqrt } from \"std.math\"\n// Main.\nprint(sqrt(16.0))\n",
            "4",
        ),
        // Another module, with code on the same line, and Windows line ends.
        (
            "// Note.\nimport { toUpper } from 'std.ascii'; print(toUpper(\"a\"))\nprint(sq|(16.0))",
            "sqrt",
            "std.math",
            "// Note.\nimport { sqrt } from \"std.math\"\nimport { toUpper } from 'std.ascii'; print(toUpper(\"a\"))\nprint(sqrt(16.0))",
            "A 4",
        ),
        (
            "print(\"é\")\r\nprint(sq|(16.0))\r\n",
            "sqrt",
            "std.math",
            "import { sqrt } from \"std.math\"\r\nprint(\"é\")\r\nprint(sqrt(16.0))\r\n",
            "é 4",
        ),
        // The same module: extend its list, whatever its form.
        (
            "import { min } from \"std.math\"\nprint(min(1, 2), sq|(16.0))",
            "sqrt",
            "std.math",
            "import { min, sqrt } from \"std.math\"\nprint(min(1, 2), sqrt(16.0))",
            "1 4",
        ),
        (
            "import {min} from 'std.math'\nprint(min(1, 2), sq|(16.0))",
            "sqrt",
            "std.math",
            "import {min, sqrt} from 'std.math'\nprint(min(1, 2), sqrt(16.0))",
            "1 4",
        ),
        (
            "import {\n  min, // smaller\n} from 'std.math'\nprint(min(1, 2), sq|(16.0))",
            "sqrt",
            "std.math",
            "import {\n  min, sqrt // smaller\n} from 'std.math'\nprint(min(1, 2), sqrt(16.0))",
            "1 4",
        ),
        (
            "import { } from 'std.math'\nprint(sq|(16.0))",
            "sqrt",
            "std.math",
            "import { sqrt } from 'std.math'\nprint(sqrt(16.0))",
            "4",
        ),
        (
            "import {} from 'std.math'\nprint(sq|(16.0))",
            "sqrt",
            "std.math",
            "import { sqrt } from 'std.math'\nprint(sqrt(16.0))",
            "4",
        ),
        // An alias does not make the original name available.
        (
            "import { sqrt as root } from 'std.math'\nprint(root(4.0), sq|(16.0))",
            "sqrt",
            "std.math",
            "import { sqrt as root, sqrt } from 'std.math'\nprint(root(4.0), sqrt(16.0))",
            "2 4",
        ),
        // Two modules with the same name.
        (
            "print(fi|(\"abc\", \"c\"))",
            "find",
            "std.string",
            "import { find } from \"std.string\"\nprint(find(\"abc\", \"c\"))",
            "2",
        ),
        (
            "print(fi|(\"c\", \"abc\") == null)",
            "find",
            "std.regex",
            "import { find } from \"std.regex\"\nprint(find(\"c\", \"abc\") == null)",
            "false",
        ),
        (
            "const v: Vec|<i32> = Vector<i32>()\nprint(v.size())",
            "Vector",
            "std.collections",
            "import { Vector } from \"std.collections\"\nconst v: Vector<i32> = Vector<i32>()\nprint(v.size())",
            "0",
        ),
    ];
    for (source, name, module, expected, output) in cases {
        let edited = choose(&p, source, name, module);
        assert_eq!(edited, expected);
        p.write("main.jx", &edited);
        let printed = success(p.jx(&["run", "main.jx"]));
        assert_eq!(
            printed.split_whitespace().collect::<Vec<_>>().join(" "),
            output,
            "{edited}"
        );
    }
}

#[test]
fn names_that_are_taken_or_out_of_place_add_no_import() {
    let p = Project::new("auto-import-taken");
    // Nothing in the list adds an import of `min` here.
    let taken = [
        "import { min } from \"std.math\"\nmi|",
        "import { max as min } from \"std.math\"\nmi|",
        "import { min } from \"./other\"\nmi|",
        "fn min(a) => a\nmi|",
        "mi|\nfn min(a) => a\n",
        "fn f(min) {\n  mi|\n}",
        "const { min, low: [a] } = f()\nmi|",
        "const low, min = f()\nmi|",
    ];
    let sources = taken.map(String::from);
    for (source, result) in taken.iter().zip(ask(&p, "{}", "completion", &sources)) {
        let found = items(&result, "min");
        assert_eq!(
            found.len(),
            usize::from(!source.contains("const")),
            "{source}"
        );
        assert!(!found.concat().contains("additionalTextEdits"), "{source}");
        // Other names are still offered, after the local ones. Those that
        // cannot match the typed letter are left out.
        assert!(
            items(&result, "makeDir")[0].contains(r#""sortText":"~makeDir""#),
            "{source}"
        );
        assert!(items(&result, "sqrt").is_empty(), "{source}");
    }
    // A later part of a name matches too, and an empty word matches them all.
    let sources = ["print(tex|)", "print(|)"].map(String::from);
    let results = ask(&p, "{}", "completion", &sources);
    assert_eq!(items(&results[0], "readText").len(), 1);
    assert_eq!(results[1].matches("additionalTextEdits").count(), 188);
    let places = [
        "const o = { a: 1 }\no.|",
        "import { | } from \"std.math\"",
        "import { a } from \"|\"",
        "print(\"mi|\")",
        "// mi|",
        "const mi|",
        "fn mi|",
    ];
    let sources = places.map(String::from);
    for (source, result) in places.iter().zip(ask(&p, "{}", "completion", &sources)) {
        assert!(!result.contains("additionalTextEdits"), "{source}");
    }
}

#[test]
fn check_suggests_module_and_export_names_and_run_does_not() {
    let p = Project::new("check-suggestions");
    p.write("lib.jx", "export fn total(x) => x\nfn hidden() => 1\n");
    let missing = |name: &str| format!("module 'std.math' does not export '{name}'");
    let cases = [
        (
            "import { sqr } from 'std.math'",
            missing("sqr"),
            "  Did you mean sqrt?\n",
            r#"[{"name":"sqrt","from":null}]"#,
        ),
        (
            "import { SQRT } from 'std.math'",
            missing("SQRT"),
            "  Did you mean sqrt?\n",
            r#"[{"name":"sqrt","from":null}]"#,
        ),
        (
            "import { toUpper } from 'std.math'",
            missing("toUpper"),
            "  toUpper is in std.ascii:  import { toUpper } from \"std.ascii\"\n",
            r#"[{"name":"toUpper","from":"std.ascii"}]"#,
        ),
        (
            "import { sqrt } from 'std.maths'",
            "unknown standard module 'std.maths'".into(),
            "  Did you mean std.math?\n",
            r#"[{"name":"std.math","from":null}]"#,
        ),
        (
            "import { vector } from 'std.collections'",
            "module 'std.collections' does not export 'vector'".into(),
            "  Did you mean Vector?\n",
            r#"[{"name":"Vector","from":null}]"#,
        ),
        (
            "import { totl } from './lib'",
            "does not export 'totl'".into(),
            "  Did you mean total?\n",
            r#"[{"name":"total","from":null}]"#,
        ),
        (
            "import { hiden } from './lib'",
            "does not export 'hiden'".into(),
            "",
            "[]",
        ),
        ("import { zzzz } from 'std.math'", missing("zzzz"), "", "[]"),
        ("print(1", "expected".into(), "", "[]"),
    ];
    for (source, message, lines, json) in cases {
        p.write("main.jx", source);
        let text = |args: &[&str]| {
            let output = p.jx(args);
            assert_eq!(output.status.code(), Some(1), "{source}");
            assert!(output.stdout.is_empty(), "{source}");
            String::from_utf8(output.stderr).unwrap()
        };
        // `run` shows the error alone, and `check` adds to it.
        let run = text(&["run", "main.jx"]);
        assert!(run.contains(&message) && run.lines().count() == 1, "{run}");
        assert_eq!(text(&["check", "main.jx"]), run + lines);
        let run = text(&["--diagnostic=json", "run", "main.jx"]);
        assert!(!run.contains("\"suggestions\""), "{run}");
        let check = text(&["--diagnostic=json", "check", "main.jx"]);
        let same = run.replace(r#""mode":"vm""#, r#""mode":"check""#);
        let same = same.replace(r#""run","main.jx""#, r#""check","main.jx""#);
        let same = same.trim_end().strip_suffix('}').unwrap();
        assert_eq!(check, format!("{same},\"suggestions\":{json}}}\n"));
    }
}

#[test]
fn redirected_sessions_and_programs_keep_their_output() {
    let p = Project::new("suggestions-redirected");
    p.write("main.jx", "sqr(2.0)\n");
    p.write("input.txt", "sqr(2.0)\nimport { sqr } from \"std.math\"\n");
    let error = |output: std::process::Output| String::from_utf8(output.stderr).unwrap();
    assert_eq!(
        error(p.jx(&["run", "main.jx"])),
        "main.jx:1:1: unknown function 'sqr'\n"
    );
    assert_eq!(
        error(p.jx(&["-e", "sqr(2.0)"])),
        "<eval>:1:1: unknown function 'sqr'\n"
    );
    let input = std::fs::File::open(p.0.join("input.txt")).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_jx"))
        .arg("repl")
        .stdin(input)
        .output()
        .unwrap();
    assert_eq!(
        error(output),
        "<repl>:1:1: unknown function 'sqr'\n<repl>:1:10: module 'std.math' does not export 'sqr'\n"
    );
}
