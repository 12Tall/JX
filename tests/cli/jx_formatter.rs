//! Run the JX tools and the Rust formatter as separate CLI processes.
//! All write tests use fresh copies in the test workspace.
use super::*;
use std::os::unix::fs::MetadataExt;

fn tool(case: &str) -> Project {
    let p = Project::new(case);
    p.write("lexer.jx", include_str!("../../compiler/lexer.jx"));
    p.write("parser.jx", include_str!("../../compiler/parser.jx"));
    p.write("formatter.jx", include_str!("../../compiler/formatter.jx"));
    p.write("fmt.jx", include_str!("../../compiler/fmt.jx"));
    p
}

fn fmt(p: &Project, options: &[&str]) -> Output {
    let mut args = vec!["run", "fmt.jx", "--", "input.jx"];
    args.extend(options);
    p.jx(&args)
}

fn compare(p: &Project, source: &str, options: &[&str]) {
    p.write("input.jx", source);
    p.write("reference.jx", source);
    let mut args = vec!["fmt", "reference.jx", "--write"];
    args.extend(options);
    success(p.jx(&args));
    let expected = fs::read_to_string(p.0.join("reference.jx")).unwrap();
    assert_eq!(success(fmt(p, options)), expected, "{source:?}");
    assert_eq!(fs::read_to_string(p.0.join("input.jx")).unwrap(), source);
    p.write("input.jx", &expected);
    assert_eq!(success(fmt(p, options)), expected, "second pass");
}

#[test]
fn preview_matches_reference_and_stabilizes() {
    let p = tool("jx-fmt-source");
    success(p.jx(&["check", "fmt.jx"]));
    for source in [
        "",
        "  \t \r\n",
        "let 文=1_200;/*/ ;; { ' \n   } */print(文,0xF_F,2E+2);\u{2029}",
        "  // fn { ;  \r\nlet 文=`  raw  ${ 1==1 ? `nested ${ {x:1}.x }` : '!' }\r\n\t} // ;  `;\u{2028}let 字='\\t //  ; ${x}  ';\r",
        "class Box<T>(x:T){get():T=>x}\nlet n=Box<i32>(1)\nprint(n.get(),n.x<2?1:2)",
        "import {Map} from 'std.collections'\nconst m=Map<string,i32>()\nm.set('foo',42);",
        "fn f(x:[i32;2]):i32{\nreturn x[1]+x[0];\n}\nprint(f([2,1]));\n",
        "const x=1;/* keep */\n// prefix\nprint(x);",
        include_str!("../../examples/operators.jx"),
        include_str!("../../examples/borrow_calls.jx"),
        include_str!("../../examples/modules/unpack.jx"),
        include_str!("../../compiler/fmt.jx"),
    ] {
        compare(&p, source, &[]);
    }
}

#[test]
fn fix_preserves_control_bodies_and_line_boundaries() {
    let p = tool("jx-fmt-fix");
    for source in [
        "let a=1;let b=2;;\n[a,b]=[b,a];\nlet x=[a,b];\n[0];\nlet n=7;\n-1;\nif(false);\nwhile(false);\nfor(let i=0;i<2;i++){print(i);}\nfor(;;){break;}\n",
        "let n=1\nif ([1])[0] == n { ; }\n[0]\nwhile ([2])[0] == n { ; }\n[0]\nif (5) - 1 > n { n; }\nprint(n)\n",
        "let x=1;\r \nlet y=2;\r;\nprint(x+y);\r\n",
        "let a=2;\nif (false) [0]\n{print(1)}\nif(false) -1\n{print(2)}\nif false {print(1 .x,1. .x,1..x)}\nprint(- -a, a- -1,1_2>>1)\nfor i in 0 .. 2 {print(i)}\n",
        "fn f(){return;\nprint(1)}\n; ; ;",
    ] {
        compare(&p, source, &["--fix"]);
    }
}

#[test]
fn migrate_changes_only_declarations_and_comparisons() {
    let p = tool("jx-fmt-migrate");
    let src = "// ===\r\nfunction f(a){return `甲=== ${a===1} ${`!== ${2!==3}`}`;}\nprint(f(1), '!==', \"===\");; /* !== */\r\n";
    p.write("input.jx", src);
    failure(fmt(&p, &["--fix", "--write"]), "unsupported operator '==='");
    assert_eq!(fs::read_to_string(p.0.join("input.jx")).unwrap(), src);
    compare(&p, src, &["--migrate"]);
    compare(&p, src, &["--migrate", "--fix"]);
    compare(
        &p,
        "struct P{x:i32}\nfunction ok(p:P){return p.x===1 ? true : p.x!==2;}\nprint(ok(P{x:1}));;\n",
        &["--fix", "--migrate"],
    );
}

#[test]
fn check_and_write_preserve_mode_and_skip_unchanged_files() {
    let p = tool("jx-fmt-write");
    let original = "fn 加(x:i32,y:i32){\nreturn x+y;\n}\nprint(加(1,2));\n";
    let formatted = "fn 加(x: i32, y: i32) {\n    return x + y\n}\nprint(加(1, 2))\n";
    p.write("input.jx", original);
    let path = p.0.join("input.jx");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap();
    failure(fmt(&p, &["--check"]), "input.jx:1:8: needs formatting");
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    assert_eq!(success(fmt(&p, &["--write"])), "input.jx: written\n");
    assert_eq!(fs::read_to_string(&path).unwrap(), formatted);
    let meta = fs::metadata(&path).unwrap();
    assert_eq!(meta.mode() & 0o777, 0o750);
    assert_eq!(success(fmt(&p, &["--check"])), "");
    assert_eq!(success(fmt(&p, &["--write"])), "input.jx: no changes\n");
    assert_eq!(fs::metadata(&path).unwrap().ino(), meta.ino());
    assert_eq!(success(p.jx(&["run", "input.jx"])), "3\n");
}

#[test]
fn exclusive_output_and_failures_leave_inputs_intact() {
    let p = tool("jx-fmt-output");
    let src = "import {missing} from './absent'\nprint(1/0);";
    p.write("input.jx", src);
    let args = ["--out", "result.jx"];
    assert_eq!(success(fmt(&p, &args)), "result.jx: created\n");
    failure(fmt(&p, &args), "AlreadyExists");
    failure(fmt(&p, &["--out", "input.jx"]), "AlreadyExists");
    assert_eq!(fs::read_to_string(p.0.join("input.jx")).unwrap(), src);
    assert_eq!(
        fs::read_to_string(p.0.join("result.jx")).unwrap(),
        "import { missing } from './absent'\nprint(1 / 0)"
    );
    let bad = "let 变量 = 1;\r\nprint(变量===);";
    p.write("input.jx", bad);
    for opts in [
        &["--migrate", "--write"][..],
        &["--migrate", "--out", "bad.jx"],
    ] {
        let out = fmt(&p, opts);
        assert!(out.stdout.is_empty());
        failure(out, "input.jx:2:12: expected expression");
    }
    assert!(!p.0.join("bad.jx").exists());
    assert_eq!(fs::read_to_string(p.0.join("input.jx")).unwrap(), bad);
    for (bytes, message) in [
        (vec![255], "InvalidUtf8"),
        (vec![b' '; 1048577], "TooLarge"),
    ] {
        fs::write(p.0.join("input.jx"), &bytes).unwrap();
        failure(fmt(&p, &["--write"]), message);
        assert_eq!(fs::read(p.0.join("input.jx")).unwrap(), bytes);
    }
    for opts in [
        &["--check", "--write"][..],
        &["--out"],
        &["--out", "file.txt"],
        &["--unknown"],
    ] {
        let o = fmt(&p, opts);
        assert_eq!(o.status.code(), Some(2));
        assert!(o.stdout.is_empty());
    }
}

#[test]
fn guarded_replacement_rejects_stale_content_links_and_read_only_files() {
    let p = tool("jx-fmt-guard");
    let file = p.0.join("real.jx");
    p.write("real.jx", "let n=1");
    let input = p.0.join("input.jx");
    symlink("real.jx", &input).unwrap();
    failure(fmt(&p, &["--write"]), "expected a regular file");
    assert!(input.is_symlink());
    fs::remove_file(&input).unwrap();
    fs::hard_link(&file, &input).unwrap();
    failure(fmt(&p, &["--write"]), "one link");
    fs::remove_file(&input).unwrap();
    fs::rename(&file, &input).unwrap();
    fs::set_permissions(&input, fs::Permissions::from_mode(0o444)).unwrap();
    failure(fmt(&p, &["--write"]), "read-only");
    fs::set_permissions(&input, fs::Permissions::from_mode(0o600)).unwrap();
    let script = "import { replaceTextIfUnchanged } from 'std.fs'\nconst n,e = replaceTextIfUnchanged('input.jx','let n=2','new')\nif e != null { print(e) } else { print(n) }";
    assert!(success(p.run(script)).contains("source changed"));
    assert_eq!(fs::read_to_string(&input).unwrap(), "let n=1");
    for b in ["--backend=jx", "--backend=rust"] {
        failure(
            p.jx(&["build", "main.jx", b, "-o", "app"]),
            "replaceTextIfUnchanged",
        );
        assert!(!p.0.join("app").exists());
    }
    assert_eq!(
        success(
            p.run(
                &script
                    .replace("let n=2", "let n=1")
                    .replace("'new'", "'中文'")
            )
        ),
        "6\n"
    );
    assert_eq!(fs::read_to_string(input).unwrap(), "中文");
    for f in fs::read_dir(&p.0).unwrap() {
        assert!(!f.unwrap().file_name().to_string_lossy().starts_with(".jx-"));
    }
}
