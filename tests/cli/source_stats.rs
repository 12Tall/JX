//! End-to-end checks for the JX source statistics tool.
use super::lexer_fixtures::{INVALID, VALID};
use super::*;

const SAMPLE: &str = "print(\"甲\")\nprint(\"乙\")\n";
const REPORT: &str = "lines=2\ntokens=8\nwords=2\nnumbers=0\ntexts=2\nsymbols=4\n";

fn compare(case: &str, test: impl Fn(&Path, Command)) {
    let p = Project::new(case);
    fs::create_dir(p.0.join("modules")).unwrap();
    p.write(
        "modules/lexer.jx",
        include_str!("../../examples/modules/lexer.jx"),
    );
    p.write("main.jx", include_str!("../../examples/source_stats.jx"));
    // Build before creating any input, then run the ELF with no sources.
    success(p.jx(&["check", "main.jx"]));
    success(p.jx(&["build", "main.jx", "-o", "stats"]));
    let source = p.0.join("main.jx");
    for backend in ["vm", "elf"] {
        let cwd = p.0.join(backend);
        fs::create_dir(&cwd).unwrap();
        let mut cmd = if backend == "vm" {
            let mut vm = Command::new(JX);
            vm.arg("run").arg(&source).args(["--check-safety", "--"]);
            vm
        } else {
            fs::remove_file(&source).unwrap();
            fs::remove_file(p.0.join("modules/lexer.jx")).unwrap();
            Command::new(p.0.join("stats"))
        };
        cmd.current_dir(&cwd).env_clear();
        test(&cwd, cmd);
    }
}

fn expect(cmd: &mut Command, status: i32, stdout: &str, stderr: &str) {
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(status), "{cmd:?}: {out:?}");
    assert_eq!(out.stdout, stdout.as_bytes(), "{cmd:?}");
    assert_eq!(out.stderr, stderr.as_bytes(), "{cmd:?}");
}

#[test]
fn counts_match_lexer_and_line_rules() {
    compare("stats-counts", |cwd, mut cmd| {
        cmd.args(["输入 文件.jx", "report"]);
        let check = |cmd: &mut Command, text: &str, expected: &str| {
            fs::write(cwd.join("输入 文件.jx"), text).unwrap();
            expect(cmd, 0, expected, "");
            assert_eq!(fs::read(cwd.join("report")).unwrap(), expected.as_bytes());
            fs::remove_file(cwd.join("report")).unwrap();
        };
        // All D1 success cases that fit the tool's byte budget, including
        // empty input, the 26-byte sample and 1..3 without a final LF.
        for &(source, rows) in VALID {
            if source.len() > 26 {
                continue;
            }
            let count = |kind: &str| rows.iter().filter(|r| r.0 == kind).count();
            let report = format!(
                "lines={}\ntokens={}\nwords={}\nnumbers={}\ntexts={}\nsymbols={}\n",
                source.split_terminator('\n').count(),
                rows.len() - 1,
                count("Word"),
                count("Number"),
                count("Text"),
                count("Symbol")
            );
            check(&mut cmd, source, &report);
        }
        check(
            &mut cmd,
            "x=1//甲\r\n'🙂'",
            "lines=2\ntokens=4\nwords=1\nnumbers=1\ntexts=1\nsymbols=1\n",
        );
    });
}

#[test]
fn rejects_invalid_input_before_publication() {
    compare("stats-errors", |cwd, mut cmd| {
        expect(&mut cmd, 2, "", "usage INPUT OUTPUT\n");
        cmd.args(["input", "report"]);
        expect(&mut cmd, 1, "", "read NotFound\n");
        assert_eq!(fs::read_dir(cwd).unwrap().count(), 0);
        let mut reject = |bytes: &[u8], error: &str| {
            fs::write(cwd.join("input"), bytes).unwrap();
            expect(&mut cmd, 1, "", error);
            assert_eq!(fs::read_dir(cwd).unwrap().count(), 1);
            assert_eq!(fs::read(cwd.join("input")).unwrap(), bytes);
        };
        reject(b"\xff", "read InvalidUtf8\n");
        reject(&[b'x'; 27], "read TooLarge\n");
        reject(&[SAMPLE.as_bytes(), b"\xff"].concat(), "read TooLarge\n");
        reject("x\n 甲".as_bytes(), "lex 2:2 outside lexer subset\n");
        for &(source, line, col, message, _) in INVALID {
            reject(source.as_bytes(), &format!("lex {line}:{col} {message}\n"));
        }
    });
}

#[test]
fn reports_permission_failures() {
    compare("stats-permissions", |cwd, mut cmd| {
        cmd.args(["input", "report"]);
        let input = cwd.join("input");
        fs::write(&input, SAMPLE).unwrap();
        // A privileged test process may bypass Unix permission bits.
        fs::set_permissions(&input, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::File::open(&input).is_err() {
            expect(&mut cmd, 1, "", "read PermissionDenied\n");
        }
        fs::set_permissions(&input, fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(cwd, fs::Permissions::from_mode(0o555)).unwrap();
        let probe = cwd.join("probe");
        if fs::File::create_new(&probe).is_err() {
            expect(&mut cmd, 1, "", "write PermissionDenied\n");
        } else {
            fs::remove_file(probe).unwrap();
        }
        fs::set_permissions(cwd, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(fs::read_dir(cwd).unwrap().count(), 1);
    });
}

#[test]
fn preserves_reports_and_cleans_up() {
    compare("stats-publish", |cwd, mut cmd| {
        let input = cwd.join("input");
        let report = cwd.join("report");
        cmd.args(["input", "report"]);
        fs::write(&input, SAMPLE).unwrap();
        expect(&mut cmd, 0, REPORT, "");
        for (text, error) in [
            ("", "write AlreadyExists\n"),
            (
                "x = 1__0",
                "lex 1:6 numeric separator must be between digits\n",
            ),
        ] {
            fs::write(&input, text).unwrap();
            expect(&mut cmd, 1, "", error);
            assert_eq!(fs::read(&report).unwrap(), REPORT.as_bytes());
            assert_eq!(fs::read_dir(cwd).unwrap().count(), 2);
        }
        // A failed stdout write must leave the already published file intact.
        fs::remove_file(&report).unwrap();
        fs::write(&input, SAMPLE).unwrap();
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        expect(cmd.stdout(writer), 1, "", "stdout BrokenPipe\n");
        assert_eq!(fs::read(&report).unwrap(), REPORT.as_bytes());
        assert_eq!(fs::read_dir(cwd).unwrap().count(), 2);
    });
}
