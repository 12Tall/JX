//! Library help as the REPL and the language server show it.
use super::{Project, success};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;

const MODULES: [&str; 27] = [
    "ascii",
    "bytes",
    "collections",
    "compare",
    "compress",
    "crypto",
    "db",
    "device",
    "fs",
    "io",
    "json",
    "log",
    "math",
    "modbus",
    "net",
    "numeric",
    "os",
    "path",
    "process",
    "random",
    "regex",
    "resource",
    "string",
    "task",
    "time",
    "tui",
    "unicode",
];

// The rest of the examples show their exact output.
const VARIES: [&str; 21] = [
    "chart",
    "closeScreen",
    "currentDir",
    "drawFrame",
    "drawStyled",
    "getEnv",
    "kill",
    "openScreen",
    "panel",
    "pollStdinByte",
    "quoteChar",
    "readErrorOutput",
    "readEvent",
    "readOutput",
    "readStdin",
    "secureI32",
    "terminalInfo",
    "tryWait",
    "unixMillis",
    "wireframe",
    "writeStderr",
];
const NEEDS_SERVER: [&str; 5] = [
    "httpGet",
    "wsClose",
    "wsConnect",
    "wsReadText",
    "wsSendText",
];

fn jx(p: &Project, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_jx"));
    command.args(args).current_dir(&p.0);
    command
}

fn feed(command: &mut Command, input: &str) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    // Write from another thread, or both pipes can fill up. The program may
    // also end without reading everything.
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
        child.wait_with_output().unwrap()
    })
}

struct Shown {
    module: String,
    name: String,
    usage: String,
    text: String,
    example: String,
}

/// Ask the REPL for every module, and then for every name in it.
fn help(p: &Project) -> Vec<Shown> {
    let ask = |topics: &[String]| {
        let input: String = topics.iter().map(|t| format!(".help {t}\n")).collect();
        success(feed(&mut jx(p, &["repl"]), &input))
    };
    let modules = MODULES.map(|m| format!("std.{m}"));
    let listed = ask(&modules);
    let mut names = vec![];
    for line in listed.lines().filter(|l| l.starts_with("  ")) {
        let call = line.trim().rsplit(" = ").next().unwrap();
        let end = call.find(['(', '<']).unwrap();
        names.push(call[..end].to_owned());
    }
    assert_eq!(names.len(), 195);
    names.sort();
    names.dedup();
    let mut found = vec![];
    for topic in ask(&names).split("Help for ").skip(1) {
        let name = topic.lines().next().unwrap();
        for section in topic.split("\nStandard library\n").skip(1) {
            let mut lines = section.lines();
            let import = lines.next().unwrap().trim();
            let (_, module) = import.split_once(" from ").unwrap();
            let usage = lines.next().unwrap().trim().to_owned();
            let text = lines.next().unwrap().trim().to_owned();
            assert_eq!((lines.next(), lines.next()), (Some(""), Some("  Example")));
            let code: Vec<_> = lines.map_while(|l| l.strip_prefix("    ")).collect();
            found.push(Shown {
                module: module.trim_matches('"').into(),
                name: name.into(),
                usage,
                text,
                example: format!("{import}\n{}\n", code.join("\n")),
            });
        }
    }
    assert_eq!(found.len(), 195);
    found
}

#[test]
fn every_example_in_the_library_help_works() {
    let p = Project::new("library-help");
    let shown = help(&p);
    let next = Mutex::new(shown.iter().enumerate());
    let failures = Mutex::new(vec![]);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let Some((i, help)) = next.lock().unwrap().next() else {
                        break;
                    };
                    // Each example has its own directory and the files it names.
                    let dir = p.0.join(i.to_string());
                    fs::create_dir_all(dir.join("photos")).unwrap();
                    fs::write(dir.join("photos/a.png"), "").unwrap();
                    fs::write(dir.join("notes.txt"), "hello").unwrap();
                    fs::write(dir.join("main.jx"), &help.example).unwrap();
                    let server = NEEDS_SERVER.contains(&help.name.as_str());
                    let mode = if server { "check" } else { "run" };
                    let mut command = jx(&p, &[mode, "main.jx"]);
                    let output = feed(command.current_dir(&dir), "typed\n");
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    let expected: Vec<_> = help
                        .example
                        .lines()
                        .filter_map(|l| l.strip_prefix("// "))
                        .collect();
                    let varies = server || VARIES.contains(&help.name.as_str());
                    let same = varies && expected.is_empty()
                        || !expected.is_empty()
                            && expected == stdout.lines().map(str::trim_end).collect::<Vec<_>>();
                    let quiet = server || output.stderr.is_empty() || help.name == "writeStderr";
                    if !output.status.success() || !same || !quiet {
                        failures.lock().unwrap().push(format!(
                            "{}.{}\n{}--> {output:?}",
                            help.module, help.name, help.example
                        ));
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// Call the language server, and return the result of each request.
pub(super) fn serve(
    p: &Project,
    capabilities: &str,
    documents: &[String],
    requests: &[(usize, &str, usize, usize)],
) -> Vec<String> {
    let mut input = String::new();
    let mut send = |body: String| {
        input.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
    };
    send(format!(
        r#"{{"jsonrpc":"2.0","id":"start","method":"initialize","params":{{"capabilities":{capabilities}}}}}"#
    ));
    for (i, text) in documents.iter().enumerate() {
        let text = text
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\r', "\\r")
            .replace('\n', "\\n");
        send(format!(
            r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"untitled:{i}","languageId":"jx","version":1,"text":"{text}"}}}}}}"#
        ));
    }
    for (id, (document, method, line, character)) in requests.iter().enumerate() {
        send(format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"textDocument/{method}","params":{{"textDocument":{{"uri":"untitled:{document}"}},"position":{{"line":{line},"character":{character}}}}}}}"#
        ));
    }
    send(r#"{"jsonrpc":"2.0","id":"end","method":"shutdown","params":null}"#.into());
    send(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#.into());
    let output = success(feed(&mut jx(p, &["lsp", "--stdio"]), &input));
    let mut results = HashMap::new();
    for part in output.split("Content-Length: ").skip(1) {
        let body = part.split_once("\r\n\r\n").unwrap().1;
        if let Some(rest) = body.split_once(r#""id":"#)
            && let Some((id, _)) = rest.1.split_once(',')
            && let Ok(id) = id.parse::<usize>()
        {
            results.insert(id, body.to_owned());
        }
    }
    (0..requests.len())
        .map(|i| results.remove(&i).unwrap())
        .collect()
}

fn json(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

#[test]
fn hover_and_completion_show_the_same_library_help_as_the_repl() {
    let p = Project::new("library-help-lsp");
    let shown = help(&p);
    let documents: Vec<_> = shown
        .iter()
        .map(|h| {
            let (name, module) = (&h.name, &h.module);
            format!("import {{ {name} as chosen }} from \"{module}\"\nchosen\nimport {{ }} from \"{module}\"\n")
        })
        .collect();
    let requests: Vec<_> = (0..shown.len())
        .flat_map(|i| {
            [
                (i, "hover", 1, 2),
                (i, "completion", 1, 6),
                (i, "completion", 2, 9),
            ]
        })
        .collect();
    let results = serve(&p, "{}", &documents, &requests);
    for (h, results) in shown.iter().zip(results.chunks(3)) {
        let (usage, text) = (json(&h.usage), json(&h.text));
        let end = r"\u000a\u000a";
        assert!(
            results[0].contains(&format!("{usage}{end}{text}{end}import ")),
            "{}",
            results[0]
        );
        let details = format!(r#""detail":"{usage}","documentation":"{text}""#);
        for (label, result) in [("chosen", &results[1]), (h.name.as_str(), &results[2])] {
            let item = result
                .split(r#"{"label":"#)
                .find(|i| i.starts_with(&format!("\"{label}\"")));
            assert!(
                item.is_some_and(|i| i.contains(&details)),
                "{label}: {item:?}"
            );
        }
    }
}

#[test]
fn local_names_do_not_get_library_help() {
    let p = Project::new("library-help-local");
    let documents = [
        "import { min } from \"std.math\"\nfn f() {\n  let min = 3\n  min\n}\n".to_owned(),
        "import { min } from \"./other\"\nmin\n".to_owned(),
        "const o = { min: 1 }\no.\n".to_owned(),
    ];
    let results = serve(
        &p,
        "{}",
        &documents,
        &[
            (0, "hover", 3, 3),
            (0, "completion", 3, 5),
            (1, "hover", 1, 1),
            (1, "completion", 1, 3),
            (2, "completion", 1, 2),
        ],
    );
    for result in results {
        assert!(result.contains("min"), "{result}");
        assert!(!result.contains("smaller of two"), "{result}");
    }
}
