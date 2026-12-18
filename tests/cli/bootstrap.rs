//! Match the in-memory JX lexer against the same rows as the Rust lexer.
use super::lexer_fixtures::{INVALID, VALID};
use super::*;
use std::fmt::Write as _;

// Pass source text as data so that even malformed strings and CRLF reach
// lex unchanged. Prefix values with a scalar count, since they may contain LF.
const DRIVER: &str = r#"
import { lex } from "./modules/lexer"
import { argCount, arg } from "std.process"
for i in 0..argCount() {
    const source, err = arg(i)
    if err == null {
        const scan = lex(source)
        if scan.message == "" {
            print("Tokens", scan.tokens.length)
            for t in scan.tokens {
                print(t.kind, t.line, t.col, t.endLine, t.endCol, t.value.length)
                print(t.value)
            }
        } else {
            print("Error", scan.tokens.length, scan.line, scan.col, scan.incomplete, scan.message)
        }
    }
}
"#;

fn compare(name: &str, main: &str, sources: &[&str], expected: &str) {
    let p = Project::new(name);
    fs::create_dir(p.0.join("modules")).unwrap();
    p.write(
        "modules/lexer.jx",
        include_str!("../../examples/modules/lexer.jx"),
    );
    p.write("main.jx", main);
    success(p.jx(&["check", "main.jx"]));
    let mut args = vec!["run", "main.jx", "--"];
    args.extend_from_slice(sources);
    assert_eq!(success(p.jx(&args)), expected, "VM");
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        success(p.jx(&["build", "main.jx", "-o", "app"]));
        let out = Command::new(p.0.join("app"))
            .env_clear()
            .args(sources)
            .output()
            .unwrap();
        assert_eq!(success(out), expected, "ELF");
    }
}

#[test]
fn tokens_match_reference() {
    let mut sources = Vec::new();
    let mut expected = String::new();
    for &(source, tokens) in VALID {
        sources.push(source);
        writeln!(expected, "Tokens {}", tokens.len()).unwrap();
        for &(kind, value, line, col, end_line, end_col) in tokens {
            let len = value.chars().count();
            writeln!(
                expected,
                "{kind} {line} {col} {end_line} {end_col} {len}\n{value}"
            )
            .unwrap();
        }
    }
    compare("bootstrap-tokens", DRIVER, &sources, &expected);
}

#[test]
fn first_error_matches_reference() {
    let mut sources = Vec::new();
    let mut expected = String::new();
    for &(source, line, col, message, incomplete) in INVALID {
        sources.push(source);
        writeln!(expected, "Error 0 {line} {col} {incomplete} {message}").unwrap();
    }
    compare("bootstrap-errors", DRIVER, &sources, &expected);
}

#[test]
fn rejects_outside_subset() {
    let mut sources = vec![
        "++", "--", "+=", "-=", "*=", "/=", "=>", "1.", "1e2", "0x1", "分数", "`a${1}`",
    ];
    let mut expected = "Error 0 1 1 false outside lexer subset\n".repeat(sources.len());
    for source in [
        "x\r\n y++",
        "x\r\n y\x0b",
        "x\r\n y\x0c",
        "x\r\n y\x1b",
        "x\r\n y\x7f",
    ] {
        sources.push(source);
        expected.push_str("Error 0 2 3 false outside lexer subset\n");
    }
    compare("bootstrap-subset", DRIVER, &sources, &expected);
}

#[test]
fn long_values_preserve_text_and_source_spans() {
    // Cross the split implementation's chunk boundary with odd-sized values.
    let word = "x".repeat(513);
    let digits = "9_".repeat(256) + "0";
    let literal = "'".to_owned() + &"甲\\n".repeat(171) + "'";
    let input = format!("{word} {digits} {literal}");
    let expected = format!(
        "Tokens 4\nWord 1 1 1 514 513\n{word}\nNumber 1 515 1 1028 257\n{}0\n\
         Text 1 1029 1 1544 342\n{}\nEnd 1 1544 1 1544 0\n\n",
        "9".repeat(256),
        "甲\n".repeat(171)
    );
    compare("bootstrap-long", DRIVER, &[&input], &expected);
}

#[test]
fn example_counts_tokens_and_reports_first_error() {
    let expected = concat!(
        "1:1-1:6 Word [print]\n1:6-1:7 Symbol [(]\n",
        "1:7-1:10 Text [甲]\n1:10-1:11 Symbol [)]\n",
        "2:1-2:6 Word [print]\n2:6-2:7 Symbol [(]\n",
        "2:7-2:10 Text [乙]\n2:10-2:11 Symbol [)]\n",
        "3:1-3:1 End []\ntokens 8\n",
        "error 1:6 numeric separator must be between digits\n",
    );
    compare(
        "bootstrap-example",
        include_str!("../../examples/lexer.jx"),
        &[],
        expected,
    );
}
