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
