use super::*;

#[test]
fn stdio_checks_unsaved_imports_completions_highlights_and_utf16_edits() {
    success(
        Command::new("python3")
            .args(["-B", "tools/lsp_probe.py", JX, "lsp", "--stdio"])
            .output()
            .unwrap(),
    );
}

// Cached dependencies may change speed, never results: every edit, including
// a dependency changed on disk behind the server, must match a fresh server.
#[test]
fn incremental_diagnostics_match_a_fresh_server() {
    success(
        Command::new("python3")
            .args([
                "-B",
                "tools/lsp_latency.py",
                "--jx",
                JX,
                "--rounds",
                "2",
                "--compare",
                "--sizes",
                "10",
                "examples",
                "synthetic",
            ])
            .output()
            .unwrap(),
    );
}

#[test]
fn editor_warnings_have_quick_fixes_that_work() {
    success(
        Command::new("python3")
            .args(["-B", "tools/lsp_fixes.py", JX])
            .output()
            .unwrap(),
    );
}

// Reused functions of the edited file must follow edits to what they call,
// both a free function and a class method that call an edited function.
#[test]
fn reused_functions_follow_edits_to_their_callees() {
    let p = Project::new("lsp-reuse");
    let base = "fn link(a, b) {\n    a.child = {}\n}\nfn caller() {\n    const a = {}\n    link(a, a)\n    return a\n}\nclass Box(v: i32) {\n    fill() {\n        const a = {}\n        link(a, a)\n    }\n}\nprint(caller() != null)\n";
    let cycle = base.replace("a.child = {}", "a.child = b");
    p.write("main.jx", base);
    p.write("v2.txt", &cycle);
    p.write("v3.txt", base);
    p.write(
        "v4.txt",
        &cycle.replace("    link(a, a)\n    return a", "    print(1)\n    return a"),
    );
    p.write("v5.txt", base);
    let paths: Vec<_> = ["main.jx", "v2.txt", "v3.txt", "v4.txt", "v5.txt"]
        .iter()
        .map(|f| p.0.join(f).display().to_string())
        .collect();
    let mut args = vec!["-B", "tools/lsp_latency.py", "--jx", JX, "--replay"];
    args.extend(paths.iter().map(String::as_str));
    let out = success(Command::new("python3").args(&args).output().unwrap());
    let lines: Vec<_> = out.lines().collect();
    let cycle = |line: &str, at: &str| {
        line.contains("would create a cycle") && line.contains(&format!("(target at {at})"))
    };
    assert_eq!(lines[0], "version 1: []");
    assert!(cycle(lines[1], "5:15"), "{out}");
    assert_eq!(lines[2], "version 3: []");
    assert!(cycle(lines[3], "11:19"), "{out}");
    assert_eq!(lines[4], "version 5: []");
    assert_eq!(lines[5], "mismatches: 0");
}

#[test]
fn rejects_invalid_frames_and_requires_shutdown_before_exit() {
    failure(jx(&["lsp", "--tcp"]), "usage: jx-lsp");
    for input in [
        "Content-Length: 16777217\r\n\r\n",
        "Content-Length: 3\r\nContent-Length: 1\r\n\r\n123",
        "X-Test: no-size\r\n\r\n",
        &"x".repeat(8193),
    ] {
        failure(jx_stdin(input), "invalid or oversized LSP frame");
    }
    let body = r#"{"jsonrpc":"2.0","method":"exit"}"#;
    failure(
        jx_stdin(&format!("Content-Length: {}\r\n\r\n{body}", body.len())),
        "exit before shutdown",
    );
}

fn jx_stdin(input: &str) -> Output {
    let mut server = Command::new(JX)
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    server
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    server.wait_with_output().unwrap()
}

#[test]
fn update_repairs_missing_launcher_without_overwriting_custom_files() {
    let dir = update_fixture("lsp-repair");
    let launcher = dir.join("jx-lsp");
    manifest(&dir, env!("CARGO_PKG_VERSION"), &"a".repeat(64));
    success(update(&dir, &["--check"]));
    assert!(!launcher.is_symlink());
    success(update(&dir, &[]));
    assert_eq!(fs::read_link(&launcher).unwrap(), Path::new("installed"));
    success(update(&dir, &[]));
    assert_eq!(
        success(Command::new(&launcher).arg("--version").output().unwrap()),
        format!("jx-lsp {}\n", env!("CARGO_PKG_VERSION"))
    );
    fs::remove_file(&launcher).unwrap();
    fs::write(&launcher, "custom").unwrap();
    let output = update(&dir, &[]);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("jx lsp"));
    assert_eq!(fs::read_to_string(&launcher).unwrap(), "custom");
    fs::remove_dir_all(dir).unwrap();
}
