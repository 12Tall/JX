use super::*;
use std::os::unix::fs::MetadataExt;

fn text(p: &Project) -> String {
    fs::read_to_string(p.0.join("main.jx")).unwrap()
}
fn interactive(p: &Project, write: bool) -> std::process::Child {
    let mut cmd = Command::new(JX);
    cmd.current_dir(&p.0)
        .args(["fmt", "--interactive", "main.jx"]);
    if write {
        cmd.arg("--write");
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

#[test]
fn preview_reports_locations_and_write_is_explicit_and_idempotent() {
    let p = Project::new("fmt-preview");
    let before = "fn 加(x:i32,y:i32){\nreturn x+y;\n}\nprint(加(1,2));\n";
    let after = "fn 加(x: i32, y: i32) {\n    return x + y\n}\nprint(加(1, 2))\n";
    p.write("main.jx", before);
    let path = p.0.join("main.jx");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap();
    let preview = success(p.jx(&["fmt", "main.jx"]));
    for part in [
        "main.jx:1:8:",
        "main.jx:2:1:",
        "- \"return x+y;\"",
        "+ \"    return x + y\"",
        "omit optional semicolon",
        "preview only",
    ] {
        assert!(preview.contains(part), "{preview}");
    }
    assert_eq!(text(&p), before);
    let report = success(p.jx(&["fmt", "main.jx", "--write"]));
    assert!(report.starts_with(preview.split("main.jx: preview").next().unwrap()));
    assert_eq!(text(&p), after);
    let meta = fs::metadata(&path).unwrap();
    assert_eq!(meta.mode() & 0o777, 0o750);
    assert!(success(p.jx(&["fmt", "--write", "main.jx"])).contains("no changes"));
    assert_eq!(fs::metadata(&path).unwrap().ino(), meta.ino());
    assert_eq!(success(p.both()), "3\n");
}

#[test]
fn preserves_multiline_literals_comments_numbers_and_line_endings() {
    let p = Project::new("fmt-trivia");
    let template = "`  raw  ${ 1==1 ? `nested ${ {x:1}.x }` : '!' }\r\n\t} // ;  `";
    let comment = "/*/ ;; { '  \n   } */";
    let raw = "'\\t //  ; ${x}  '";
    let before = format!(
        "  // fn {{  ;  \r\nlet 文={template};\u{2028}let 字={raw};\r{comment}print(文,字,0xF_F,1_000,2E+2);\u{2029}"
    );
    let expected = format!(
        "// fn {{  ;  \r\nlet 文 = {template}\u{2028}let 字 = {raw}\r{comment} print(文, 字, 0xF_F, 1_000, 2E+2)\u{2029}"
    );
    let output = success(p.run(&before));
    success(p.jx(&["fmt", "--all", "--write", "main.jx"]));
    assert_eq!(text(&p), expected);
    assert_eq!(success(p.jx(&["main.jx"])), output);
    assert!(success(p.jx(&["fmt", "main.jx", "--all"])).contains("no changes"));
}

#[test]
fn separators_distinguish_empty_bodies_for_headers_and_continuations() {
    let p = Project::new("fmt-boundaries");
    let src = "let a=1;let b=2;;\n[a,b]=[b,a];\nlet x=[a,b];\n[0];\nlet n=7;\n-1;\nif(false);\nprint(a,b,n,x[1]);\nwhile(false);\nfor(let i=0;i<2;i++){print(i);}\nfor(;;){break;}\n";
    let output = success(p.run(src));
    let report = success(p.jx(&["fmt", "main.jx", "--fix", "--write"]));
    assert!(report.contains("fix: remove ignored empty statement"));
    let result = text(&p);
    for part in [
        "let a = 1; let b = 2;\n[a, b]",
        "let x = [a, b];\n[0]",
        "let n = 7;\n-1",
        "if (false);",
        "while (false);",
        "for (let i = 0; i < 2; i++)",
        "for (;;) { break }",
    ] {
        assert!(result.contains(part), "{result}");
    }
    assert_eq!(success(p.both()), output);
}

#[test]
fn fix_and_migrate_are_distinct_and_class_conversion_is_only_advice() {
    let p = Project::new("fmt-migrate");
    let src = "struct P{x:i32}\nfunction ok(p:P){return p.x===1 ? true : p.x!==2;}\nprint(ok(P{x:1}));;\n";
    p.write("main.jx", src);
    let preview = success(p.jx(&["fmt", "--all", "main.jx"]));
    assert!(
        preview.contains("suggestion only")
            && preview.contains("class P(")
            && preview.contains("function -> fn")
    );
    assert_eq!(text(&p), src);
    assert!(!preview.contains("types unavailable"), "{preview}");
    failure(p.jx(&["fmt", "--fix", "--write", "main.jx"]), "use '=='");
    assert_eq!(text(&p), src);
    success(p.jx(&["fmt", "--migrate", "--write", "main.jx"]));
    assert!(text(&p).contains(";;"));
    success(p.jx(&["fmt", "--fix", "--write", "main.jx"]));
    assert_eq!(
        text(&p),
        "struct P { x: i32 }\nfn ok(p: P) { return p.x == 1 ? true : p.x != 2 }\nprint(ok(P { x: 1 }))\n"
    );
    assert_eq!(success(p.both()), "true\n");
}

#[test]
fn migration_changes_only_operators_even_inside_nested_interpolations() {
    let p = Project::new("fmt-equality");
    let before =
        "// ===\r\nprint(`甲=== ${1===1} ${`!== ${2!==3}`}`, '!==', \"===\") /* !== */\r\n";
    let after = "// ===\r\nprint(`甲=== ${1==1} ${`!== ${2!=3}`}`, '!==', \"===\") /* !== */\r\n";
    p.write("main.jx", before);
    let preview = success(p.jx(&["fmt", "main.jx", "--migrate"]));
    assert!(preview.contains("migrate: use == or !="));
    assert_eq!(text(&p), before);
    success(p.jx(&["fmt", "main.jx", "--migrate", "--write"]));
    assert_eq!(text(&p), after);
    assert_eq!(success(p.jx(&["main.jx"])), "甲=== true !== true !== ===\n");
    assert!(success(p.jx(&["fmt", "main.jx", "--migrate"])).contains("no changes"));
}

#[test]
fn interactive_selection_needs_write_and_quit_or_eof_discards_all() {
    let p = Project::new("fmt-selection");
    let src = "let a=1;\nlet b=2;\nprint(a+b);\n";
    p.write("main.jx", src);
    for (write, answers) in [
        (false, "a\n"),
        (true, "y\nq\n"),
        (true, "y\n"),
        (true, "\nn\nn\n"),
    ] {
        let mut child = interactive(&p, write);
        child
            .stdin
            .take()
            .unwrap()
            .write_all(answers.as_bytes())
            .unwrap();
        let out = success(child.wait_with_output().unwrap());
        assert!(out.contains("Select this line?"));
        assert_eq!(text(&p), src);
    }
    let mut child = interactive(&p, true);
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"maybe\ny\nn\na\n")
        .unwrap();
    assert!(success(child.wait_with_output().unwrap()).contains("written"));
    assert_eq!(text(&p), "let a = 1\nlet b=2;\nprint(a + b)\n");
}

#[test]
fn refuses_stale_source_after_confirmation() {
    let p = Project::new("fmt-stale");
    p.write("main.jx", "let a=1;\n");
    let mut child = interactive(&p, true);
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut message = String::new();
    out.read_line(&mut message).unwrap();
    assert!(message.contains("main.jx:1:"));
    p.write("main.jx", "let a=9;\n");
    child.stdin.take().unwrap().write_all(b"y\n").unwrap();
    failure(child.wait_with_output().unwrap(), "source changed");
    assert_eq!(text(&p), "let a=9;\n");
    assert_eq!(fs::read_dir(&p.0).unwrap().count(), 1);
}

#[test]
fn nested_pattern_hints_keep_aliases_and_empty_children() {
    let p = Project::new("fmt-nested-hints");
    let source = r#"struct Row {cells:[i32;2], tag:string}
fn total({cells:[x,y],tag:t}:Row, [[],[z]]:[[i32;1];2])=>x+y+z
print(total(Row{cells:[1,2],tag:"hi"},[[3],[4]]))
"#;
    p.write("main.jx", source);
    let out = success(p.jx(&["fmt", "main.jx", "--types"]));
    assert!(
        out.contains("fn total({cells: [x, y], tag: t}: Row, [[], [z]]: [[i32; 1]; 2]): i32"),
        "{out}"
    );
    assert_eq!(text(&p), source);
}

#[test]
fn type_hints_use_call_sites_without_running_or_narrowing_the_program() {
    let p = Project::new("fmt-hints");
    p.write("lib.jx", "export fn twice(x)=>x+x\n");
    let src = "import {twice} from './lib'\nfn add(a,b)=>a+b\nconst total=twice(add(1,2))\nprint(add('J','X'),total)\nprint(2147483647+1)\n";
    p.write("main.jx", src);
    let out = success(
        Command::new(JX)
            .current_dir(&p.0)
            .env("PATH", "")
            .args(["fmt", "main.jx", "--types", "--write"])
            .output()
            .unwrap(),
    );
    assert!(
        out.contains("main.jx:2:1:")
            && out.contains("fn add(a: i32, b: i32): i32")
            && out.contains("fn add(a: string, b: string): string")
            && out.contains("total: i32"),
        "{out}"
    );
    assert!(!out.contains("fn twice") && !out.contains("JX 6"));
    assert_eq!(text(&p), src);
    success(p.jx(&["fmt", "main.jx", "--all", "--write"]));
    assert!(text(&p).contains("fn add(a, b) => a + b"));
    assert_eq!(
        fs::read_to_string(p.0.join("lib.jx")).unwrap(),
        "export fn twice(x)=>x+x\n"
    );
    assert_eq!(fs::read_dir(&p.0).unwrap().count(), 2);
}

#[test]
fn rejects_invalid_input_links_and_wrong_extensions_without_writes() {
    let p = Project::new("fmt-errors");
    for (bad, msg) in [
        ("fn f(){return\n42}", "same line"),
        ("print(1) print(2)", "expected ';' or newline"),
        ("print(`raw ${1)", "template"),
        ("let x=1; /*", "block comment"),
    ] {
        p.write("main.jx", bad);
        failure(p.jx(&["fmt", "--all", "main.jx", "--write"]), msg);
        assert_eq!(text(&p), bad);
    }
    p.write("main.jx", "let x=1");
    p.write("bad.js", "let x=2");
    symlink("bad.js", p.0.join("wrong.jx")).unwrap();
    symlink("main.jx", p.0.join("link.jx")).unwrap();
    for (file, msg) in [
        ("bad.js", ".jx file"),
        ("wrong.jx", "regular .jx file"),
        ("link.jx", "symlink"),
    ] {
        failure(p.jx(&["fmt", "--write", file]), msg);
    }
    failure(
        p.jx(&["fmt", "--write", "main.jx", "bad.js"]),
        "usage: jx fmt",
    );
    failure(
        p.jx(&["fmt", "main.jx", "--write", "--bad"]),
        "unsupported fmt option",
    );
    assert_eq!(text(&p), "let x=1");
    assert_eq!(fs::read_to_string(p.0.join("bad.js")).unwrap(), "let x=2");
}

#[test]
fn ambiguous_conditions_keep_disambiguating_semicolons() {
    let p = Project::new("fmt-retry");
    let src = "let n=1\nif ([1])[0] == n { ; }\n[0]\nwhile ([2])[0] == n { ; }\n[0]\nif (5) - 1 > n { n; }\nprint(n)\n";
    p.write("main.jx", src);
    assert_eq!(success(p.both()), "1\n");
    let report = success(p.jx(&["fmt", "main.jx", "--all", "--write"]));
    assert!(report.contains("keep ';'"), "{report}");
    let result = text(&p);
    assert_eq!(result.matches("{ ; }").count(), 2);
    assert!(result.contains("if (5) - 1 > n { n; }"), "{result}");
    assert_eq!(success(p.both()), "1\n");
}

#[test]
fn removing_a_space_or_empty_statement_never_fuses_cr_and_lf() {
    let p = Project::new("fmt-cr");
    p.write("main.jx", "let x=1;\r \nlet y=2;\r;\nprint(x+y);\r\n");
    success(p.jx(&["fmt", "--fix", "--write", "main.jx"]));
    assert_eq!(text(&p), "let x = 1\r \nlet y = 2\r \nprint(x + y)\r\n");
    assert!(success(p.jx(&["fmt", "--fix", "main.jx"])).contains("no changes"));
}

#[test]
fn contextual_operators_and_legacy_branches_keep_their_meaning() {
    let p = Project::new("fmt-legacy");
    let src = "let a=2;\nif (false) [0]\n{print(1)}\nif(false) -1\n{print(2)}\nif false {print(1 .x,1. .x,1..x)}\nprint(- -a, a- -1,1_2>>1)\nfor i in 0 .. 2 {print(i)}\n";
    let expected = success(p.run(src));
    success(p.jx(&["fmt", "main.jx", "--write"]));
    let new = text(&p);
    assert!(
        new.contains("1 .x, 1. .x, 1..x") && new.contains("- -a, a - -1"),
        "{new}"
    );
    assert_eq!(success(p.jx(&["main.jx"])), expected);
}
