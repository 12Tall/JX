//! Black-box checks of the public CLI. No interpreter internals are used.
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

// Keep language suites under one test binary: release.py verifies its complete result.
#[cfg(unix)]
#[path = "cli/argument_hints.rs"]
mod argument_hints;
#[path = "cli/audit.rs"]
mod audit;
#[path = "cli/bitwise.rs"]
mod bitwise;
#[path = "cli/bootstrap.rs"]
mod bootstrap;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "cli/build_backend.rs"]
mod build_backend;
#[path = "cli/c_abi.rs"]
mod c_abi;
#[path = "cli/c_classes.rs"]
mod c_classes;
#[cfg(unix)]
#[path = "cli/c_export.rs"]
mod c_export;
#[path = "cli/c_structs.rs"]
mod c_structs;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "cli/checks.rs"]
mod checks;
#[path = "cli/classes.rs"]
mod classes;
#[path = "cli/cleanup.rs"]
mod cleanup;
#[path = "cli/closures.rs"]
mod closures;
#[path = "cli/collections.rs"]
mod collections;
#[path = "cli/composition.rs"]
mod composition;
#[path = "cli/concise.rs"]
mod concise;
#[path = "cli/control.rs"]
mod control;
#[path = "cli/coroutines.rs"]
mod coroutines;
#[path = "cli/deadline.rs"]
mod deadline;
#[path = "cli/defaults.rs"]
mod defaults;
#[path = "cli/destructuring.rs"]
mod destructuring;
#[path = "cli/diagnostics.rs"]
mod diagnostics;
#[path = "cli/elementary.rs"]
mod elementary;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "cli/file_tools.rs"]
mod file_tools;
#[path = "cli/float_fields.rs"]
mod float_fields;
#[path = "cli/formatter.rs"]
mod formatter;
#[path = "cli/frontend.rs"]
mod frontend;
#[path = "cli/generics.rs"]
mod generics;
#[path = "cli/handoff.rs"]
mod handoff;
#[path = "cli/industrial.rs"]
mod industrial;
#[path = "cli/inference.rs"]
mod inference;
#[path = "cli/inheritance.rs"]
mod inheritance;
#[path = "cli/int64.rs"]
mod int64;
#[path = "cli/interfaces.rs"]
mod interfaces;
#[path = "cli/interloan.rs"]
mod interloan;
#[path = "cli/iteration.rs"]
mod iteration;
#[path = "cli/json.rs"]
mod json;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "cli/jx_formatter.rs"]
mod jx_formatter;
#[path = "cli/kernels.rs"]
mod kernels;
#[path = "fixtures/lexer.rs"]
mod lexer_fixtures;
#[cfg(unix)]
#[path = "cli/library_help.rs"]
mod library_help;
#[cfg(unix)]
#[path = "cli/library_suggestions.rs"]
mod library_suggestions;
#[path = "cli/loans.rs"]
mod loans;
#[path = "cli/lsp.rs"]
mod lsp;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "cli/machine.rs"]
mod machine;
#[path = "cli/math.rs"]
mod math;
#[path = "cli/methods.rs"]
mod methods;
#[path = "cli/moduleloan.rs"]
mod moduleloan;
#[path = "cli/name_checks.rs"]
mod name_checks;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[path = "cli/network.rs"]
mod network;
#[path = "cli/numeric.rs"]
mod numeric;
#[path = "cli/operators.rs"]
mod operators;
#[path = "cli/ownership.rs"]
mod ownership;
#[path = "cli/parallel.rs"]
mod parallel;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "cli/platform.rs"]
mod platform;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "cli/process_io.rs"]
mod process_io;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "cli/protobuf.rs"]
mod protobuf;
#[path = "cli/rangeloan.rs"]
mod rangeloan;
#[path = "cli/read_text.rs"]
mod read_text;
#[path = "cli/regex.rs"]
mod regex;
#[path = "cli/resources.rs"]
mod resources;
#[path = "cli/safety.rs"]
mod safety;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "cli/source_stats.rs"]
mod source_stats;
#[path = "cli/stdlib.rs"]
mod stdlib;
#[path = "cli/text_bytes.rs"]
mod text_bytes;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "cli/time_random.rs"]
mod time_random;
#[path = "cli/trust.rs"]
mod trust;
#[path = "cli/tui.rs"]
mod tui;
#[path = "cli/u64.rs"]
mod u64;
#[path = "cli/unsigned.rs"]
mod unsigned;
#[path = "cli/vm_regression.rs"]
mod vm_regression;
#[path = "cli/waits.rs"]
mod waits;
#[path = "cli/workers.rs"]
mod workers;

const JX: &str = env!("CARGO_BIN_EXE_jx");

fn jx(args: &[&str]) -> Output {
    jx_in(Path::new("."), args)
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "unexpected stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn failure(output: Output, expected: &str) {
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{err}");
    assert!(err.contains(expected), "expected {expected:?}, got {err:?}");
    assert!(!err.contains("panicked"));
}

fn workspace(name: &str) -> PathBuf {
    let path =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    path
}

struct Project(PathBuf);

impl Project {
    fn new(case: &str) -> Self {
        Self(workspace(&format!("language-{case}")))
    }

    fn write(&self, file: &str, source: &str) {
        fs::write(self.0.join(file), source).unwrap();
    }

    fn jx(&self, args: &[&str]) -> Output {
        jx_in(&self.0, args)
    }

    fn run(&self, source: &str) -> Output {
        self.write("main.jx", source);
        self.jx(&["run", "main.jx"])
    }

    fn build(&self) -> Output {
        self.jx(&["build", "main.jx", "--aot=strict", "-o", "app"])
    }

    fn app(&self) -> Output {
        Command::new(self.0.join("app"))
            .env_clear()
            .output()
            .unwrap()
    }

    fn native(&self) -> Output {
        success(self.build());
        let output = self.app();
        fs::remove_file(self.0.join("app")).unwrap();
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        self.probe_strict(Some(&output));
        output
    }

    // Optional coverage census, separate from the mandatory backends() gate.
    // Only compare programs that the reference actually runs. In particular,
    // never run an ELF produced for a reference compiler rejection.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn probe_strict(&self, reference: Option<&Output>) {
        if std::env::var_os("JX_STRICT_PROBE").as_deref() != Some(std::ffi::OsStr::new("1")) {
            return;
        }
        let build = machine::compile(self);
        let outcome = if build.status.success() {
            assert!(success(build).is_empty());
            let result = reference.map(|_| self.app());
            fs::remove_file(self.0.join("app")).unwrap();
            if let (Some(expected), Some(actual)) = (reference, result) {
                assert_eq!(actual.status, expected.status, "{actual:?}");
                assert_eq!(actual.stdout, expected.stdout);
                assert_eq!(actual.stderr, expected.stderr);
                "match"
            } else {
                "jx-only"
            }
        } else {
            assert!(build.stdout.is_empty() && !build.stderr.is_empty());
            assert!(!self.0.join("app").exists());
            failure(build, "");
            if reference.is_some() {
                "rust-only"
            } else {
                "both-reject"
            }
        };
        eprintln!(
            "strict-probe {outcome} {}",
            std::thread::current().name().unwrap_or("unnamed")
        );
    }

    fn both(&self) -> Output {
        let vm = self.jx(&["main.jx"]);
        let native = self.native();
        assert_eq!(vm.status, native.status);
        assert_eq!(vm.stdout, native.stdout);
        assert_eq!(vm.stderr, native.stderr);
        native
    }

    // Opt specific strict-AOT contracts into the independent ELF rehearsal.
    fn backends(&self) -> Output {
        let reference = self.both();
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            success(machine::compile(self));
            let output = self.app();
            fs::remove_file(self.0.join("app")).unwrap();
            assert_eq!(output.status, reference.status, "{output:?}");
            assert_eq!(output.stdout, reference.stdout);
            assert_eq!(output.stderr, reference.stderr);
        }
        reference
    }

    fn rejects_build(&self, expected: &str) {
        failure(self.build(), expected);
        assert!(!self.0.join("app").exists());
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        self.probe_strict(None);
    }
}

// Explicit runtime contracts for programs outside the Rust AOT subset.
// Keep both original probes intact. Only these fixtures execute a separate
// ELF after checking the expected rejection of the reference build.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn check_float_elf(dir: &Path, expected: &str) {
    check_elf_only(dir, "main.jx", expected, "float");
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn check_elf_only(dir: &Path, input: &str, expected: &str, category: &str) {
    let vm = jx_in(dir, &["run", input]);
    assert_eq!(success(vm), expected);
    let build = Command::new(JX)
        .current_dir(dir)
        .env_clear()
        .env("PATH", "/nonexistent")
        .args(["build", input, "--backend=jx", "-o", "independent-app"])
        .output()
        .unwrap();
    assert!(success(build).is_empty());
    let app = dir.join("independent-app");
    assert_eq!(
        success(Command::new(&app).env_clear().output().unwrap()),
        expected
    );
    fs::remove_file(app).unwrap();
    if std::env::var_os("JX_STRICT_PROBE").as_deref() == Some(std::ffi::OsStr::new("1")) {
        eprintln!(
            "strict-{category} match {}",
            std::thread::current().name().unwrap()
        );
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn bash_completions_are_valid_and_offer_contextual_candidates() {
    let script = success(jx(&["completions", "bash"]));
    for item in [
        "_jx",
        "repl",
        "run",
        "build",
        "update",
        "completions",
        "-e",
        "--help",
        "-h",
        "--version",
        "-V",
        "--aot=strict",
        "--backend=jx",
        "--backend=rust",
        "-o",
        "--check",
        "bash",
    ] {
        assert!(script.contains(item), "missing {item:?} in {script}");
    }
    assert!(success(jx(&["--help"])).contains("jx completions bash"));
    let mut bash = Command::new("bash")
        .arg("-n")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    bash.stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    success(bash.wait_with_output().unwrap());

    let dir = workspace("bash-completions");
    for file in ["some file.js", "source.jx", "source.txt"] {
        fs::write(dir.join(file), "").unwrap();
    }
    let output = Command::new("bash")
        .args([
            "-ec",
            r#"
source <("$1" completions bash)
complete -p jx >/dev/null
check() {
    local expected=$1
    shift
    COMP_WORDS=(jx "$@")
    COMP_CWORD=$#
    _jx
    if [[ ${#COMPREPLY[@]} != 1 || ${COMPREPLY[0]} != "$expected" ]]; then
        printf 'Expected %s for %s; got: %s\n' "$expected" "$*" "${COMPREPLY[*]}" >&2
        return 1
    fi
}
check_none() {
    COMP_WORDS=(jx "$@")
    COMP_CWORD=$#
    _jx
    if (( ${#COMPREPLY[@]} != 0 )); then
        printf 'Unexpected candidates for %s: %s\n' "$*" "${COMPREPLY[*]}" >&2
        return 1
    fi
}
check repl re
check --version --v
check source.jx sour
check source.jx run sour
check source.jx check sour
check --explain check source.jx --ex
check --check-safety run source.jx --ch
check --check-safety build source.jx --check-s
check --check-report= build source.jx --check-r
check source.jx build s
check fmt fm
check lsp ls
check --stdio lsp --st
check source.jx fmt sour
check source.jx fmt --write sour
check_none fmt some
check_none fmt source.jx sour
check --interactive fmt source.jx --int
check --migrate fmt --mig
check --types fmt --ty
check --all fmt --al
check --fix fmt --fi
check --write fmt --wr
check_none some
check_none run some
check_none build some
check --aot=strict build source.jx --a
check --aot=strict build source.jx --aot=str
check strict build source.jx --aot =
check strict build source.jx --aot = str
check --backend=jx build source.jx --backend=j
check --backend=rust build source.jx --backend=ru
check --backend=llvm build source.jx --backend=ll
check --backend=c build source.jx --backend=c
check --header= build source.jx --he
check llvm build source.jx --backend = l
check llvm-ir build source.jx --emit = l
check jx build source.jx --backend = j
check rust build source.jx --backend = r
check -o build source.jx -o
check source.txt build source.jx -o source.t
check 'some file.js' build source.jx -o some
check --check update --
check bash completions b
"#,
            "bash",
            JX,
        ])
        .current_dir(&dir)
        .output()
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
    success(output);
}

#[test]
fn completions_reject_invalid_arguments() {
    failure(jx(&["completions"]), "missing shell");
    failure(
        jx(&["completions", "zsh"]),
        "unsupported completion shell 'zsh'; expected bash",
    );
    failure(
        jx(&["completions", "bash", "extra"]),
        "completions expects exactly one shell",
    );
}

// Only run self-updates against a copy. The isolated PATH has no real curl.
fn update_fixture(name: &str) -> PathBuf {
    let dir = workspace(name).canonicalize().unwrap();
    symlink("installed", dir.join("jx")).unwrap();
    symlink("/usr/bin/sha256sum", dir.join("sha256sum")).unwrap();
    let curl = dir.join("curl");
    fs::write(
        &curl,
        r#"#!/bin/sh
set -eu
for url do :; done
case "$url" in
  https://github.com/12Tall/JX/releases/latest/download/SHA256SUMS)
    exec /bin/cat SHA256SUMS ;;
  https://github.com/12Tall/JX/releases/download/v99.0.0/jx-v99.0.0-linux-x86_64-musl)
    echo fetched >> requests
    test -f payload || exit 22
    exec /bin/cat payload ;;
  *) exit 2 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(curl, fs::Permissions::from_mode(0o700)).unwrap();
    // Copy in a separate process: a parallel test's fork must not inherit a
    // writable descriptor to the executable and cause ETXTBSY at launch.
    success(
        Command::new("cp")
            .arg(JX)
            .arg(dir.join("installed"))
            .output()
            .unwrap(),
    );
    dir
}

fn update(dir: &Path, args: &[&str]) -> Output {
    Command::new(dir.join("jx"))
        .current_dir(dir)
        .env_clear()
        .env("PATH", dir)
        .env("XDG_DATA_HOME", dir.join("data"))
        .arg("update")
        .args(args)
        .output()
        .unwrap()
}

fn manifest(dir: &Path, version: &str, digest: &str) {
    fs::write(
        dir.join("SHA256SUMS"),
        format!("{digest}  jx-v{version}-linux-x86_64-musl\n"),
    )
    .unwrap();
}

fn payload_digest(dir: &Path) -> String {
    let result = Command::new("sha256sum")
        .current_dir(dir)
        .arg("payload")
        .output()
        .unwrap();
    success(result)[..64].to_owned()
}

#[test]
fn update_check_is_read_only_and_never_downgrades() {
    let dir = update_fixture("update-check");
    assert!(success(update(&dir, &["--help"])).contains("--check"));
    failure(update(&dir, &["--force"]), "jx update [--check]");
    for version in ["0.0.0", env!("CARGO_PKG_VERSION")] {
        manifest(&dir, version, &"a".repeat(64));
        assert!(success(update(&dir, &[])).contains("up to date"));
    }
    manifest(&dir, "99.0.0", &"a".repeat(64));
    assert!(success(update(&dir, &["--check"])).contains("Update available"));
    assert!(!dir.join("requests").exists());
    assert!(!dir.join(".jx-update").exists());
    assert_eq!(
        fs::read(dir.join("installed")).unwrap(),
        fs::read(JX).unwrap()
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn update_refreshes_only_managed_completions_and_check_is_read_only() {
    let dir = update_fixture("update-completion");
    let path = dir.join("data/bash-completion/completions/jx");
    manifest(&dir, env!("CARGO_PKG_VERSION"), &"a".repeat(64));
    success(update(&dir, &["--check"]));
    assert!(!dir.join("data").exists());
    assert!(success(update(&dir, &[])).contains("source <(jx completions bash)"));
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        success(jx(&["completions", "bash"]))
    );
    fs::write(&path, "# custom\n").unwrap();
    let out = update(&dir, &[]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("keeping custom"));
    assert_eq!(fs::read_to_string(&path).unwrap(), "# custom\n");
    fs::remove_file(&path).unwrap();
    symlink(dir.join("SHA256SUMS"), &path).unwrap();
    assert!(update(&dir, &[]).status.success());
    assert!(path.is_symlink());
    success(
        Command::new(dir.join("jx"))
            .current_dir(&dir)
            .env_clear()
            .env("PATH", &dir)
            .env("HOME", &dir)
            .arg("update")
            .output()
            .unwrap(),
    );
    assert!(
        dir.join(".local/share/bash-completion/completions/jx")
            .is_file()
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn failed_update_preserves_the_existing_installation() {
    let dir = update_fixture("update-failure");
    manifest(&dir, "99.0.0", &"0".repeat(64));
    failure(update(&dir, &[]), "download failed");
    fs::write(dir.join("payload"), b"not a binary").unwrap();
    failure(update(&dir, &[]), "SHA256 mismatch");
    manifest(&dir, "99.0.0", &payload_digest(&dir));
    failure(update(&dir, &[]), "ELF");
    // A small valid ELF that reports another version. The jx under test can
    // exceed the 64 MiB download limit in debug builds.
    fs::write(
        dir.join("fixture.rs"),
        r#"fn main() { println!("jx 1.0.0") }"#,
    )
    .unwrap();
    success(
        Command::new("rustc")
            .current_dir(&dir)
            .args(["fixture.rs", "-o", "payload"])
            .output()
            .unwrap(),
    );
    manifest(&dir, "99.0.0", &payload_digest(&dir));
    failure(update(&dir, &[]), "version check");
    assert!(!dir.join("jx-lsp").is_symlink());
    assert!(!dir.join(".jx-update").exists());
    fs::create_dir(dir.join(".jx-update")).unwrap();
    failure(update(&dir, &[]), "cannot create");
    assert!(dir.join(".jx-update").is_dir());
    assert!(!dir.join("data").exists());
    assert_eq!(
        fs::read(dir.join("installed")).unwrap(),
        fs::read(JX).unwrap()
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn update_replaces_the_verified_binary_behind_a_symlink() {
    let dir = update_fixture("update-install");
    fs::write(
        dir.join("fixture.rs"),
        r##"fn main() {
            match std::env::args().nth(1).as_deref() {
                Some("--version") => println!("jx 99.0.0"),
                Some("completions") if std::env::args().nth(2).as_deref() == Some("bash") =>
                    println!("# Bash completion for jx\n# new version\ncomplete -F _jx jx"),
                _ => std::process::exit(1),
            }
        }"##,
    )
    .unwrap();
    success(
        Command::new("rustc")
            .current_dir(&dir)
            .args(["fixture.rs", "-o", "payload"])
            .output()
            .unwrap(),
    );
    manifest(&dir, "99.0.0", &payload_digest(&dir));
    let path = dir.join("data/bash-completion/completions/jx");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "# Bash completion for jx\n# old version\n").unwrap();
    success(update(&dir, &["--check"]));
    assert!(fs::read_to_string(&path).unwrap().contains("old version"));
    assert!(success(update(&dir, &[])).contains("-> 99.0.0"));
    assert_eq!(
        fs::read_link(dir.join("jx-lsp")).unwrap(),
        Path::new("installed")
    );
    assert!(fs::read_to_string(path).unwrap().contains("new version"));
    // An unwritable completion destination must not undo a valid binary upgrade.
    let blocked = update_fixture("update-completion-blocked");
    fs::copy(dir.join("payload"), blocked.join("payload")).unwrap();
    manifest(&blocked, "99.0.0", &payload_digest(&blocked));
    fs::write(blocked.join("data"), "not a directory").unwrap();
    let out = update(&blocked, &[]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("skipping Bash completion"));
    assert_eq!(
        fs::read(blocked.join("installed")).unwrap(),
        fs::read(blocked.join("payload")).unwrap()
    );
    fs::remove_dir_all(blocked).unwrap();
    assert!(dir.join("jx").is_symlink());
    assert!(!dir.join(".jx-update").exists());
    assert_eq!(
        success(
            Command::new(dir.join("jx"))
                .arg("--version")
                .output()
                .unwrap()
        ),
        "jx 99.0.0\n"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn run_jx_files_directly_and_with_run() {
    assert_eq!(success(jx(&["examples/hello.jx"])), "你好，世界！\n42\n");
    assert_eq!(success(jx(&["run", "examples/answer.jx"])), "JX 42\n");
    failure(
        jx(&["run", "examples/no-such-file.jx"]),
        "examples/no-such-file.jx",
    );
}

#[test]
fn rejects_non_jx_source_paths() {
    let project = Project::new("source-extension");
    project.write("legacy.js", "export const n = 42; print(n);");
    symlink("legacy.js", project.0.join("alias.jx")).unwrap();
    for path in ["legacy.js", "alias.jx"] {
        for args in [&[path][..], &["run", path], &["build", path, "-o", "app"]] {
            let output = project.jx(args);
            assert!(output.stdout.is_empty());
            failure(output, "expected a .jx file");
            assert!(!project.0.join("app").exists());
        }
    }
    for (spec, expected) in [
        ("./legacy.js", "must use the .jx extension"),
        ("./legacy", "legacy.jx"),
        ("./alias", "expected a .jx file"),
    ] {
        let source = format!("import {{n}} from '{spec}'; print(n);");
        let vm = project.run(&source);
        assert!(vm.stdout.is_empty());
        failure(vm, expected);
        project.rejects_build(expected);
        failure(project.jx(&["-e", &source]), expected);
    }
}

#[test]
fn checks_integer_overflow_and_retains_f64_arithmetic() {
    let project = Project::new("numbers");
    for source in [
        "print(2147483647 + 1);",
        "let n = -2147483648; print(n - 1);",
    ] {
        failure(project.run(source), "i32 overflow");
        failure(jx(&["-e", source]), "i32 overflow");
    }
    assert_eq!(
        success(jx(&["-e", "print(9007199254740993);"])),
        "9007199254740993\n"
    );
    assert_eq!(
        success(
            project
                .run("let n: f64 = 2147483647; print(n + 1, 2147483647.0 + 1, 1 / -0.0, 0 / 0);")
        ),
        "2147483648 2147483648 -Infinity NaN\n"
    );
}

#[test]
fn array_and_string_lengths_use_checked_i32_arithmetic() {
    for (source, expected) in [
        ("print([1].length % [].length);", "remainder by zero"),
        (r#"print("a".length % "".length);"#, "remainder by zero"),
        ("print([1].length + 2147483647);", "i32 overflow"),
        (r#"print("a".length + 2147483647);"#, "i32 overflow"),
    ] {
        failure(jx(&["-e", source]), expected);
    }
}

#[test]
fn precedence_unicode_and_lazy_branches() {
    let source = r#"
        /* Unicode */ let 数: int32 = 8
        数 = 数 - 3 - 1; // left associative
        print('结果:' + String(数), (2 + 3) * 4, 3 + 2 * 4, !false);
        print(数 == 4 ? 42 : missing(), false ? 1 % 0 : 7);
        print(3.0 / 2, 1e-3, 'a\tb');
    "#;
    assert_eq!(
        success(jx(&["-e", source])),
        "结果:4 20 11 true\n42 7\n1.5 0.001 a\tb\n"
    );
}

#[test]
fn function_calls_preserve_earlier_values_and_check_returns() {
    let source = "function f(x) { return x + 1; } function g(a, b) { return a * b; } print(2 + g(f(3), f(4)));";
    assert_eq!(success(jx(&["-e", source])), "22\n");
    failure(
        jx(&["-e", "function f(x: i32) { return x; } f(2.5);"]),
        "i32",
    );
    failure(
        jx(&[
            "-e",
            "function f() {return false;} function g(): i32 {return f();} g();",
        ]),
        "i32",
    );
    failure(
        jx(&["-e", "function f(x) {return x;} f();"]),
        "'f' expects 1 argument, got 0",
    );
}

#[test]
fn function_bodies_support_locals_and_blocks() {
    let source = r#"
        let x: i32 = 50;
        function scale(x: i32): i32 {
            const step: i32 = 3;
            let y = x;
            { let x = step; y = y * x; }
            x = x + 1;
            return y + x;
        }
        { let x = 2; print(scale(x)); }
        print(scale(3), scale(4), x);
    "#;
    assert_eq!(success(jx(&["-e", source])), "9\n13 17 50\n");
    for (source, message) in [
        ("{let inner = 1;} print(inner);", "unknown variable"),
        ("function f(n){let n = 1; return n;}", "already defined"),
        ("{let x = 2; let x = 3;}", "already defined"),
        ("let x = 1; {let x = x;}", "before initialization"),
        (
            "let x = 1; { {print(x);} let x = 2; }",
            "before initialization",
        ),
        ("{const x = 1; x = 2;}", "cannot assign to const"),
        (
            "function f(){return 3;} {const f = 4; f();}",
            "not callable",
        ),
        ("function f(n: i32){n = false; return n;} f(1);", "i32"),
        ("{let x: bool = true; x = 1;}", "bool"),
        (
            "function outer(){function inner(){return 0;} return 0;}",
            "top level",
        ),
    ] {
        failure(jx(&["-e", source]), message);
    }
}

#[test]
fn conditionals_and_early_return() {
    let source = r#"
        let hits = 0;
        function mark(x) { hits += 1; return x; }
        function classify(x) {
            if (x < 0) return mark(-1);
            else if (x == 0) { return 0; }
            else { print("positive"); return mark(1); }
            print("unreachable");
        }
        print(classify(-8), classify(0), classify(9), hits);
        if (false) { missing(); } else { print(hits); }
        function log(x) { if (x == 0) return; print(x); }
        print(log(7) == null, log(0) == null);
        if (true) if (false) print(1); else print(2);
    "#;
    assert_eq!(
        success(jx(&["-e", source])),
        "positive\n-1 0 1 2\n2\n7\ntrue true\n2\n"
    );
    failure(jx(&["-e", "function f(): i32 {return;}"]), "return a value");
    failure(
        jx(&["-e", "function f(x): i32 { if(x) return 2; }"]),
        "return on all paths",
    );
    failure(
        jx(&[
            "-e",
            "function f(n): bool { if(n != 0) return 3; return true; } f(1);",
        ]),
        "bool",
    );
    let recursive = "function f(n: i32): i32 { if(n == 0) return 8; let k = n - 1; return f(k); } print(2 + f(20000));";
    assert_eq!(success(jx(&["-e", recursive])), "10\n");
}

#[test]
fn loops_break_and_continue() {
    assert_eq!(success(jx(&["examples/tail_loop.jx"])), "true\n");
    let source = r#"
        let sum = 0;
        let i = 0;
        while (i < 4) {
            let j = 0;
            i += 1;
            if (i == 2) continue;
            while (j < 6) {
                let n = i * 10 + j;
                j += 1;
                if (j == 2) { let skip = 3; continue; }
                if (j == 4) { let stop = 5; break; }
                sum += n;
            }
            print(i, j);
        }
        while (false) { missing(); }
        print(sum);
        { let x = 5; x *= 3; x %= 8; x /= 2; print(x); }
    "#;
    assert_eq!(success(jx(&["-e", source])), "1 4\n3 4\n4 4\n166\n3.5\n");
    for invalid in ["break;", "continue;", "return 1;", "if(true) {break;}"] {
        let result = jx(&["-e", &format!("print(1); {invalid}")]);
        assert!(result.stdout.is_empty());
        failure(result, "outside");
    }
    failure(jx(&["-e", &"{".repeat(10000)]), "nesting limit");
}

#[test]
fn native_and_vm_agree_on_control_flow() {
    let dir = workspace("control");
    let path = dir.join("control.jx");
    let exe = dir.join("control");
    let input = path.to_str().unwrap();
    let build = ["build", input, "-o", exe.to_str().unwrap()];
    // Rust diagnoses the unreachable null and uses Rust type names.
    let rust = [
        "build",
        input,
        "--backend=rust",
        "-o",
        exe.to_str().unwrap(),
    ];
    for (invalid, expected, command) in [
        ("if (1) {print(1);}", "expected Bool", &rust[..]),
        ("while (2) {break;}", "expected Bool", &rust),
        (
            "function f(): i32 {return missing();}",
            "unknown function 'missing'",
            &build,
        ),
        ("if (false) {print(null);}", "null", &rust),
        (
            "function f(n: i32): i32 { if (n > 0) return false; return 0; }",
            "expected I32",
            &rust,
        ),
        ("{const n = 1; n += 1;}", "cannot assign to const", &build),
        ("let x = 1; {let x = x;}", "before initialization", &build),
        ("{let x = 1;} print(x);", "unknown", &build),
    ] {
        fs::write(&path, invalid).unwrap();
        failure(jx(command), expected);
        assert!(!exe.exists());
    }
    let source = r#"
        function sum(n: i32): i32 {
            let total: i32 = 0;
            while (n > 0) {
                let v = n;
                n -= 1;
                if (v == 6) continue;
                if (v < 3) break;
                { const n = v; total += n; }
            }
            if (total == 0) { return -1; } else { return total; }
        }
        const n = 7;
        function readN(): i32 { return n; }
        if (n > 0) {print(sum(n), sum(0), readN());} else {print(2147483647 + 1);}
        print(even(0), even(1), even(17), even(100));
    "#;
    fs::write(
        &path,
        format!("{}\n{source}", include_str!("../examples/loop.jx")),
    )
    .unwrap();
    success(jx(&build));
    for result in [
        jx(&[input]),
        Command::new(&exe).env_clear().output().unwrap(),
    ] {
        assert_eq!(success(result), "true\n19 -1 7\ntrue false false true\n");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn native_and_vm_agree_on_for_loops() {
    let dir = workspace("for-loops");
    let path = dir.join("for.jx");
    let exe = dir.join("for");
    let input = path.to_str().unwrap();
    let build = ["build", input, "--aot=strict", "-o", exe.to_str().unwrap()];
    fs::write(
        &path,
        r#"
        function find(a: [[i32; 3]; 2], wanted: i32): i32 {
            for (let i = 0; i < a.length; i += 1) {
                for (let j = 0; j < a[i].length; j += 1) {
                    if (a[i][j] == wanted) return i * 10 + j;
                }
            }
            return -1;
        }
        function tick(a: [i32; 1], n: i32): bool {
            a[0] += n;
            return a[0] < 5;
        }

        let total = 0;
        let i = 99;
        for (let i = 0; i < 5; i += 1) total += i;
        print(total, i);

        let a = [0];
        let visits = 0;
        for (; a[0] < 10; a[0] += 1) {
            visits += 1;
            if (visits > 5) break;
            if (a[0] == 1) { let a = [42]; continue; }
            if (a[0] == 3) { let stop = 5; break; }
            total += a[0];
        }
        print(a, visits, total);

        for (i = 0; ; ) { i += 1; if (i < 3) continue; break; }
        for (; i < 5;) i += 1;
        for (;;) break;
        let skipped = 0;
        for (const dead = 1; false; i += dead) skipped += 1;
        let dead = 7;
        print(i, skipped, dead);

        let trace = [0];
        for (tick(trace, 1); tick(trace, 1); tick(trace, 2)) print(trace[0]);
        print(trace[0]);
        let matrix = [[1, 2, 3], [4, 5, 6]];
        print(find(matrix, 5), find(matrix, 0));
        "#,
    )
    .unwrap();
    success(jx(&build));
    let vm = success(jx(&[input]));
    assert_eq!(vm, "10 99\n[3] 4 12\n5 0 7\n2\n5\n11 -1\n");
    assert_eq!(success(Command::new(&exe).output().unwrap()), vm);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn for_loop_scope_and_validation() {
    let dir = workspace("for-errors");
    let path = dir.join("for.jx");
    let exe = dir.join("for");
    let input = path.to_str().unwrap();
    let build = ["build", input, "--aot=strict", "-o", exe.to_str().unwrap()];
    for (source, vm_error, native_error) in [
        (
            "for (let i = 0; i < 1; i += 1) {} print(i);",
            "unknown variable 'i'",
            "unknown variable 'i'",
        ),
        (
            "let i = 3; for (let i = i; false;) {}",
            "before initialization",
            "before initialization",
        ),
        (
            "for (;; i += 1) { let i = 0; }",
            "unknown variable 'i'",
            "unknown variable 'i'",
        ),
        (
            "function f(): i32 { for (;;) return 1; }",
            "return on all paths",
            "return on all paths",
        ),
        (
            "for (let i = 0\ni < 1; i += 1) {}",
            "expected ';'",
            "expected ';'",
        ),
    ] {
        fs::write(&path, source).unwrap();
        failure(jx(&[input]), vm_error);
        failure(jx(&build), native_error);
        assert!(!exe.exists());
    }
    fs::write(&path, "for (; 1;) break;").unwrap();
    failure(jx(&[input]), "expected bool");
    failure(jx(&build), "expected Bool");
    assert!(!exe.exists());
    failure(
        jx(&["-e", &format!("{};", "for (;;) ".repeat(100))]),
        "statement nesting limit exceeded",
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn native_and_vm_agree_on_recursive_calls() {
    let dir = workspace("recursive");
    let path = dir.join("recursive.jx");
    let exe = dir.join("recursive");
    let input = path.to_str().unwrap();
    let build = ["build", input, "-o", exe.to_str().unwrap()];
    let rust = [
        "build",
        input,
        "--backend=rust",
        "-o",
        exe.to_str().unwrap(),
    ];
    for (invalid, expected, command) in [
        (
            "function f(n: i32): i32 { return f(n, 1); }",
            "'f' expects 1 argument, got 2",
            &rust[..],
        ),
        (
            "function f(n: i32): i32 { return f(false); }",
            "strict AOT expected I32, got Bool",
            &rust,
        ),
        (
            "function f(): i32 { return missing(); }",
            "unknown function 'missing'",
            &build,
        ),
        (
            "function f(): i32 { const g = 1; return g(); }",
            "'g' is not callable",
            &build,
        ),
    ] {
        fs::write(&path, invalid).unwrap();
        failure(jx(command), expected);
        assert!(!exe.exists());
    }
    let source = r#"
        function fib(n: i32): i32 {
            if (n <= 1) return n;
            return fib(n - 1) + fib(n - 2);
        }
        function gcd(a: i32, b: i32): i32 {
            if (b == 0) return a;
            return gcd(b, a % b);
        }
        function even(n: i32): bool {
            if (n == 0) return true;
            return odd(n - 1);
        }
        function odd(n: i32): bool {
            if (n == 0) return false;
            return even(n - 1);
        }
        print(fib(0), fib(1), fib(2), fib(7), fib(12));
        print(gcd(48, 18), gcd(101, 10));
        print(even(0), even(1), even(42), odd(42), even(100), odd(100));
    "#;
    fs::write(&path, source).unwrap();
    success(jx(&build));
    for result in [
        jx(&[input]),
        Command::new(&exe).env_clear().output().unwrap(),
    ] {
        assert_eq!(
            success(result),
            "0 1 1 13 144\n6 1\ntrue false true false true false\n"
        );
    }
    let overflow_source = r#"
        function boom(n: i32): i32 {
            return boom(n + 1);
        }
        print(boom(2147483647));
    "#;
    let overflow_exe = dir.join("overflow");
    fs::write(&path, overflow_source).unwrap();
    success(jx(&["build", input, "-o", overflow_exe.to_str().unwrap()]));
    for result in [
        jx(&[input]),
        Command::new(&overflow_exe).env_clear().output().unwrap(),
    ] {
        failure(result, "i32 overflow");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn tail_calls_reuse_frames_but_non_tail_calls_are_bounded() {
    assert_eq!(success(jx(&["examples/tail.jx"])), "true\n");
    let source = "function f(x) { return x > 0 ? 1 + f(x - 1) : 0; } print(f(2000));";
    failure(jx(&["-e", source]), "call depth exceeded");
}

#[test]
fn repl_keeps_bindings_across_multiline_functions_and_errors() {
    let mut child = Command::new(JX)
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let script = b"let n: i32 = 21\n\
        function twice(x: i32): i32 {\nlet result = x;\nresult += x;\nreturn result;\n}\n\
        n = 'bad'\ntwice(n)\n\
        while (n < 23) {\nlet tmp = n;\nn += 1;\nprint(tmp);\n}\n\
        tmp\n{ let n = 0; missing(); }\ntwice(n)\n.exit\n99\n";
    child.stdin.take().unwrap().write_all(script).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"42\n21\n22\n46\n");
    let errors = String::from_utf8_lossy(&out.stderr);
    assert!(errors.contains("i32"));
    assert!(errors.contains("unknown variable 'tmp'"));
    assert!(errors.contains("unknown function 'missing'"));
}

#[test]
fn repl_help_lists_topics_looks_up_names_and_preserves_the_session() {
    let mut child = Command::new(JX)
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let script = b"let n: i32 = 21\n?\n\
        function twice(x: i32): i32 {\nreturn x + x;\n}\n\
        twice(n)\n.help\n(true\n?\nn + 1 : 0)\n.help all\n.help twice\n.exit\n99\n";
    child.stdin.take().unwrap().write_all(script).unwrap();
    let stdout = success(child.wait_with_output().unwrap());
    let (head, rest) = stdout.split_once("\n22\n").unwrap();
    let (first, second) = head.split_once("42\n").unwrap();
    assert_eq!(
        first,
        format!("{second}\n"),
        "both aliases print the topic index"
    );
    let title = concat!("JX ", env!("CARGO_PKG_VERSION"), " REPL help\n");
    assert!(
        first.starts_with(title) && first.contains(".help syntax"),
        "{first}"
    );
    let (manual, lookup) = rest.split_once("Help for twice\n").unwrap();
    assert!(manual.starts_with(title));
    assert!(lookup.contains("function twice(x: i32): i32"), "{lookup}");
    let first = manual;
    for expected in [
        "Syntax",
        "let n: i32",
        "struct Point",
        "a missing property is null",
        "import { name }",
        "loads .jx",
        "Keyboard shortcuts",
        "PageUp",
        "q (or Ctrl+C)",
    ] {
        assert!(first.contains(expected), "missing {expected:?}");
    }
    assert!(!stdout.contains('\x1b'));
    assert!(
        !stdout
            .lines()
            .any(|line| line.starts_with("> ") || line.starts_with("... "))
    );
}

#[test]
fn repl_long_pipe_output_is_not_paged() {
    let mut child = Command::new(JX)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let script = b"for (let i = 0; i < 100; i += 1) { print(i); }\n.exit\n99\n";
    child.stdin.take().unwrap().write_all(script).unwrap();
    let stdout = success(child.wait_with_output().unwrap());
    let expected: Vec<_> = (0..100).map(|i| i.to_string()).collect();
    assert_eq!(stdout, expected.join("\n") + "\n");
}

#[test]
fn syntax_errors_precede_execution_and_report_source_positions() {
    let result = jx(&["-e", "print(42);\nconst 数 = ;"]);
    assert!(result.stdout.is_empty());
    failure(result, "<eval>:2:11:");
    for duplicate in [
        "if(false){let x = 1; const x = 2;}",
        "function f(x) {let x = 2;}",
        "let x = 1; function x() {}",
    ] {
        let result = jx(&["-e", &format!("print(42); {duplicate}")]);
        assert!(result.stdout.is_empty());
        failure(result, "already defined");
    }
    for (expr, expected) in [
        ("const n = 1; n = 2", "cannot assign to const"),
        ("function f(n,n) {return n;}", "duplicate parameter"),
        ("const n: banana = 2", "unknown type"),
        ("print('abc)", "unterminated string"),
        ("/*", "unterminated block comment"),
        ("print(1 % 0)", "remainder by zero"),
        ("let x = 5 -- 2", "standalone statements or for steps"),
        ("function f() { return\n1; }", "same line"),
        (
            "function f(){return 1;} function g(f){return f();} g(0);",
            "not callable",
        ),
    ] {
        failure(jx(&["-e", expr]), expected);
    }
    failure(jx(&["-e", &"(".repeat(10000)]), "nesting limit");
}

#[test]
fn strict_build_rejects_dynamic_code_without_publishing_an_output() {
    let dir = workspace("reject");
    let path = dir.join("test.jx");
    let out = dir.join("app");
    let input = path.to_str().unwrap();
    let output = out.to_str().unwrap();
    let build = ["build", input, "-o", output];
    let rust = ["build", input, "--backend=rust", "-o", output];
    for (source, expected, command) in [
        ("function id(x) { return x; }", "signature", &build[..]),
        ("const n: i32 = true;", "expected", &build),
        (
            "function id(n: i32): i32 { return n; } id(false);",
            "expected",
            &build,
        ),
        ("print(2.5);", "explicit numeric conversion", &rust),
    ] {
        fs::write(&path, source).unwrap();
        failure(jx(command), expected);
        assert!(!out.exists());
    }
    failure(
        jx(&[
            "build",
            "examples/answer.jx",
            "--aot=hybrid",
            "-o",
            out.to_str().unwrap(),
        ]),
        "unsupported build option",
    );
    assert!(!out.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn native_and_vm_both_check_arithmetic_only_on_the_selected_branch() {
    let dir = workspace("overflow");
    let path = dir.join("test.jx");
    let out = dir.join("checked");
    let source = "function inc(n: i32, yes: bool): i32 {return yes ? n + 1 : n;}\n\
        print(inc(2147483647, false));\n\
        print(inc(2147483647, true));";
    fs::write(&path, source).unwrap();
    let input = path.to_str().unwrap();
    success(jx(&["build", input, "-o", out.to_str().unwrap()]));
    for result in [jx(&[input]), Command::new(&out).output().unwrap()] {
        assert_eq!(result.stdout, b"2147483647\n");
        failure(result, "i32 overflow");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn native_and_vm_agree_without_source_or_jx_at_runtime() {
    let dir = workspace("native");
    let path = dir.join("test.jx");
    let out = dir.join("standalone");
    let source = format!(
        "{}\n{}",
        include_str!("../examples/answer.jx"),
        r#"
        function double(x: i32): i32 {return x * 2;}
        let n = double(3);
        n = largerInt(1, n);
        print(n, false ? 0 : -2147483648, n != 6, "{}\"\\");
    "#
    );
    fs::write(&path, source).unwrap();
    let interpreted = success(jx(&[path.to_str().unwrap()]));
    assert_eq!(interpreted, "JX 42\n6 -2147483648 false {}\"\\\n");
    let build = [
        "build",
        path.to_str().unwrap(),
        "--aot=strict",
        "-o",
        out.to_str().unwrap(),
    ];
    success(jx(&build));
    assert_eq!(&fs::read(&out).unwrap()[..4], b"\x7fELF");
    failure(jx(&build), "exists");
    fs::remove_file(path).unwrap();
    let native = Command::new(&out)
        .env_clear()
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(success(native), interpreted);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn array_aliases_mutation_and_length_side_effects_agree() {
    let dir = workspace("array-alias");
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    fs::write(
        &path,
        r#"
        function change(a: [i32; 2]): [i32; 2] {
            a[0] = 9;
            print("changed");
            return a;
        }
        function id(a: [i32; 2]): [i32; 2] {
            return a;
        }
        const a = [1, 2];
        const b = id(a);
        a[0] = 3;
        b[1] = 7;
        print(a, a == b, a == [3, 7]);
        print(change(a).length);
        print(a);
        let matrix = [a, b];
        matrix[0][1] = 8;
        print(matrix, b);
        print(["hello", "world"]);
    "#,
    )
    .unwrap();
    success(jx(&[
        "build",
        path.to_str().unwrap(),
        "--aot=strict",
        "-o",
        exe.to_str().unwrap(),
    ]));
    for output in [
        jx(&[path.to_str().unwrap()]),
        Command::new(&exe).output().unwrap(),
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        Command::new(standalone_fixture(&path))
            .env_clear()
            .output()
            .unwrap(),
    ] {
        assert_eq!(
            success(output),
            "[3, 7] true false\nchanged\n2\n[9, 7]\n[[9, 8], [9, 8]] [9, 8]\n[hello, world]\n"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dynamic_arrays_and_method_chains_agree() {
    let dir = workspace("dynamic-arrays");
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    let input = path.to_str().unwrap();
    fs::write(
        &path,
        r#"
        function empty(yes: bool): i32[] { return yes ? [] : [99]; }
        function id(a: i32[]): i32[] { return a; }
        function receiver(a: i32[]): i32[] { print("receiver", a.length); return a; }
        function argument(a: i32[]): i32 { print("argument"); return a.pop(); }
        function push(n: i32): i32 { return n + 10; }

        let a: i32[] = [1, 2];
        const alias = a;
        let grown: i32 = alias.push(3);
        print(grown, a, a == alias, a == id([1, 2, 3]));
        print(a.push(a.pop()), a);
        print(receiver(alias).push(argument(a)), a, push(3));
        a[0] += a.pop();
        print(a);

        let matrix: i32[][] = [[]];
        print(matrix[0].push(8), matrix.push([]), matrix);
        matrix[1] = [];
        print(matrix[1].push(9), matrix.pop().pop(), matrix);
        let rows: [i32; 2][] = [[3, 4]];
        print(rows.push([5, 6]), rows.pop()[1], rows);
        let cols: [i32[]; 2] = [[], [7]];
        cols[0] = [];
        cols[0].push(6);
        print(cols[0].length, cols);

        let blank: i32[] = [];
        let zero: [i32; 0] = [];
        print(blank, id([]), empty(true), empty(false), zero);
        blank = false ? [42] : [];
        print(blank.push(5), blank.pop(), blank.length);
        "#,
    )
    .unwrap();
    success(jx(&[
        "build",
        input,
        "--aot=strict",
        "-o",
        exe.to_str().unwrap(),
    ]));
    let expected = concat!(
        "3 [1, 2, 3] true false\n",
        "3 [1, 2, 3]\nreceiver 3\nargument\n3 [1, 2, 3] 13\n[4, 2]\n",
        "1 2 [[8], []]\n1 9 [[8]]\n2 6 [[3, 4]]\n1 [[6], [7]]\n",
        "[] [] [] [99] []\n1 5 0\n",
    );
    for output in [
        jx(&[input]),
        Command::new(&exe).output().unwrap(),
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        Command::new(standalone_fixture(&path))
            .env_clear()
            .output()
            .unwrap(),
    ] {
        assert_eq!(success(output), expected);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dynamic_array_runtime_errors_agree() {
    let dir = workspace("dynamic-array-runtime-errors");
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    let input = path.to_str().unwrap();
    let build = ["build", input, "--aot=strict", "-o", exe.to_str().unwrap()];
    for (source, error) in [
        (
            "let a: i32[] = [];\na.pop();",
            "2:3: cannot pop an empty array",
        ),
        (
            "let a: i32[] = [1];\na[0] += a.pop();",
            "2:1: index out of bounds",
        ),
        (
            "let a: i32[] = [1];\na[0] = a.pop();",
            "2:1: index out of bounds",
        ),
    ] {
        fs::write(&path, source).unwrap();
        success(jx(&build));
        for output in [jx(&[input]), Command::new(&exe).output().unwrap()] {
            failure(output, error);
        }
        fs::remove_file(&exe).unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dynamic_array_methods_and_constraints_reject_invalid_programs() {
    let dir = workspace("dynamic-array-type-errors");
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    let input = path.to_str().unwrap();
    let build = ["build", input, "--aot=strict", "-o", exe.to_str().unwrap()];
    for (source, vm_error, aot_error) in [
        (
            "let a: [i32; 1] = [1]; let alias = a; alias.push(2);",
            "cannot call 'push' on a fixed-length array",
            "cannot call 'push' on a fixed-length array",
        ),
        (
            "let a: [i32; 1] = [1]; let alias = a; alias.pop();",
            "cannot call 'pop' on a fixed-length array",
            "cannot call 'pop' on a fixed-length array",
        ),
        (
            "let a = [1]; a.push(2);",
            "requires a dynamic array (T[])",
            "cannot call 'push' on a fixed-length array",
        ),
        (
            "let a: i32[] = [1]; let b: [i32; 1] = a;",
            "incompatible array kind",
            "expected Array",
        ),
        (
            "let a: [i32; 1] = [1]; let b: i32[] = a;",
            "incompatible array kind",
            "expected DynArray",
        ),
        (
            "let a: i32[] = []; let b: bool[] = a;",
            "incompatible array element type",
            "expected DynArray(Bool)",
        ),
        (
            "let a: i32[] = [1]; let alias = a; alias.pop(); alias.push(false);",
            "expected an in-range i32 integer",
            "expected I32, got Bool",
        ),
        (
            "let a: i32[] = [1]; let alias = a; alias[0] = false;",
            "expected an in-range i32 integer",
            "expected I32, got Bool",
        ),
        (
            "let a: [i32; 1][] = []; let row: i32[] = [1]; a.push(row);",
            "incompatible array kind",
            "expected Array",
        ),
        (
            "let a: i32[][] = []; a.push(a);",
            "array push would create a cycle",
            "expected DynArray(I32), got DynArray(DynArray(I32))",
        ),
        (
            "let a: i32[] = []; a.push();",
            "'push' expects 1 arguments, got 0",
            "'push' expects 1 arguments, got 0",
        ),
        (
            "let a: i32[] = []; a.pop(1);",
            "'pop' expects 0 arguments, got 1",
            "'pop' expects 0 arguments, got 1",
        ),
        (
            "let a: i32[] = []; a.missing();",
            "method 'missing' not found",
            "method 'missing' not found",
        ),
        (
            "'text'.pop();",
            "method 'pop' requires an array",
            "method 'pop' requires an array",
        ),
    ] {
        fs::write(&path, source).unwrap();
        failure(jx(&[input]), vm_error);
        failure(jx(&build), aot_error);
        assert!(!exe.exists());
    }
    fs::write(&path, "let a = [];").unwrap();
    failure(
        jx(&build),
        "requires an element type for an empty array literal",
    );
    assert!(!exe.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn strict_aot_requires_explicit_array_types_for_empty_reassignments() {
    let dir = workspace("empty-array-reassignment");
    let input = dir.join("test.jx");
    let input = input.to_str().unwrap();
    let exe = dir.join("app");
    let build = ["build", input, "--aot=strict", "-o", exe.to_str().unwrap()];
    for source in [
        "struct Bag { items: i32[] } let a = Bag { items: [] }.items; a = []; print(a.push(1));",
        "struct Bag { items: i32[][] }
         { let a = Bag { items: [] }.items; { a = [[]]; print(a[0].push(1)); } }",
        "let a = [1]; a = []; print(a.push(1));",
    ] {
        fs::write(input, source).unwrap();
        failure(jx(&[input]), "requires a dynamic array (T[])");
        failure(
            jx(&build),
            "requires an element type for an empty array literal",
        );
        assert!(!exe.exists());
    }

    fs::write(
        input,
        "let a: i32[] = [1]; a = []; print(a.push(2));
         { let a: i32[][] = [[1]]; { a = [[]]; print(a[0].push(3)); } }
         fn reset(a: i32[]): i32 { a = []; return a.push(4); }
         print(reset(a));",
    )
    .unwrap();
    success(jx(&build));
    for output in [jx(&[input]), Command::new(&exe).output().unwrap()] {
        assert_eq!(success(output), "1\n1\n1\n");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn vm_dynamic_array_kind_constraints_are_atomic() {
    let mut child = Command::new(JX)
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let script = br#"
        let row = [2147483647]
        let matrix = [row]
        function conflict(a: f64[][], b: [f64; 1]) { print("entered"); }
        conflict(matrix, row)
        print(row[0] + 1)
        let fixed: [[i32; 1]; 1] = matrix
        row[0] = 3
        print(fixed)
        let dynamic: i32[] = []
        let child = [dynamic]
        dynamic.push(child)
        print(dynamic)
        .exit
    "#;
    child.stdin.take().unwrap().write_all(script).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let errors = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.stdout, b"[[3]]\n[]\n", "{errors}");
    let errors: Vec<_> = errors.lines().collect();
    let expected = [
        "incompatible array kind",
        "i32 overflow",
        "array push would create a cycle",
    ];
    assert_eq!(errors.len(), expected.len(), "{errors:?}");
    for (err, expected) in errors.iter().zip(expected) {
        assert!(err.contains(expected), "expected {expected:?}, got {err:?}");
    }
}

#[test]
fn dynamic_array_methods_share_aliases_and_reject_cycles() {
    let dir = workspace("array-method-aliases");
    let path = dir.join("test.jx");
    let input = path.to_str().unwrap();
    fs::write(
        &path,
        "let a: i32[] = []; const alias = a; print(alias.push(12), a.push(a.pop()), a.length, a.pop(), a);"
    )
    .unwrap();
    assert_eq!(success(jx(&[input])), "1 1 1 12 []\n");
    for (source, error) in [
        (
            "let a: i32[] = []; a.push(a);",
            "array push would create a cycle",
        ),
        (
            "let a: i32[] = []; a.push([[a]]);",
            "array push would create a cycle",
        ),
        ("let a: i32[] = []; a.pop();", "cannot pop an empty array"),
        (
            "let a = []; const alias = a; alias.push(1);",
            "requires a dynamic array (T[])",
        ),
        ("let a = [1]; a.pop();", "requires a dynamic array (T[])"),
    ] {
        fs::write(&path, source).unwrap();
        failure(jx(&[input]), error);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dynamic_object_literals_share_nested_references_and_allow_new_properties() {
    let dir = workspace("dynamic-objects");
    let path = dir.join("test.jx");
    let input = path.to_str().unwrap();
    fs::write(
        &path,
        r#"
        const saved = { value: 4 };
        const obj = { fn: [saved], length: 1, };
        let calls = 0;
        function target() { calls += 1; return obj; }
        function index() { calls += 10; return 0; }
        function rhs() {
            saved.value = 50;
            obj.fn[0] = { value: 100 };
            calls += 100;
            return 2;
        }
        target().fn[index()].value += rhs();
        obj.length *= 3;
        obj.added = { old: saved, empty: {} };
        console.log(calls, saved.value, obj.length, obj.missing, obj.missing == null);
        console.log(obj, obj.added.old == saved, obj.added.old == { value: 6 });
        "#,
    )
    .unwrap();
    assert_eq!(
        success(jx(&["run", input])),
        concat!(
            "111 6 3 null true\n",
            "{fn: [{value: 100}], length: 3, added: {old: {value: 6}, empty: {}}} true false\n",
        )
    );
    let exe = dir.join("app");
    let source =
        "const x = 1; const obj = { x }; const {x: alias, missing} = obj; print(alias, missing);";
    assert_eq!(success(jx(&["-e", source])), "1 null\n");
    fs::write(&path, source).unwrap();
    failure(
        jx(&["build", input, "--aot=strict", "-o", exe.to_str().unwrap()]),
        "strict AOT does not support dynamic object literals",
    );
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    check_elf_only(&dir, "test.jx", "1 null\n", "object");
    assert!(!exe.exists());
    for (source, expected) in [
        ("const o = { x: 1, x: 2 };", "duplicate field 'x'"),
        ("const o = {'x': 1};", "expected property name"),
        ("const o = {}; print(o['x']);", "cannot index non-array"),
        ("const o = {}; o = {};", "cannot assign to const 'o'"),
        (
            "const o = { a: [] }; o.a.length += 1;",
            "cannot assign to read-only property 'length'",
        ),
        (
            "let a: i32[] = []; let o = { a: a }; a.push(o);",
            "array push would create a cycle",
        ),
        (
            "let a = [0]; let o = { a: a }; a[0] = o;",
            "array assignment would create a cycle",
        ),
        (
            "let o = {}; o.child = { objects: [o] };",
            "property assignment would create a cycle",
        ),
        (
            "struct P {} const p = P {}; print(p.missing);",
            "property 'missing' not found",
        ),
        (
            "struct P {} const p = P {}; p.missing = 1;",
            "property 'missing' not found",
        ),
    ] {
        fs::write(&path, source).unwrap();
        failure(jx(&["run", input]), expected);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn standalone_fixture(path: &Path) -> PathBuf {
    let exe = path.with_extension("standalone");
    let build = Command::new(JX)
        .env_clear()
        .env("PATH", "/nonexistent")
        .arg("build")
        .arg(path)
        .args(["--backend=jx", "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    assert!(success(build).is_empty());
    exe
}

fn compare_struct_program(dir: &Path, source: &str) -> (Output, Output) {
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    let input = path.to_str().unwrap();
    fs::write(&path, source).unwrap();
    let vm = jx(&["run", input]);
    success(jx(&[
        "build",
        input,
        "--aot=strict",
        "-o",
        exe.to_str().unwrap(),
    ]));
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    let standalone = standalone_fixture(&path);
    // The generated ELF needs neither JX nor the input file to run.
    fs::remove_file(&path).unwrap();
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        let actual = Command::new(&standalone).env_clear().output().unwrap();
        fs::remove_file(standalone).unwrap();
        assert_eq!(actual.status, vm.status, "{:?}", actual.stderr);
        assert_eq!(actual.stderr, vm.stderr);
        assert!(
            actual.stdout == vm.stdout,
            "standalone graph output mismatch"
        );
    }
    let native = Command::new(&exe).env_clear().output().unwrap();
    fs::remove_file(exe).unwrap();
    assert_eq!(native.status.code(), vm.status.code());
    assert_eq!(native.stdout, vm.stdout);
    assert_eq!(native.stderr, vm.stderr);
    (vm, native)
}

#[test]
fn strict_aot_builds_and_runs_at_the_inferred_type_depth_limit() {
    let dir = workspace("jx-inferred-type-depth");
    let mut source = String::from("struct Point {}\nconst a0 = Point {};\n");
    for i in 1..64 {
        source.push_str(&format!("const a{i} = [a{}];\n", i - 1));
    }
    source.push_str("print(a63.length);\n");
    let (vm, native) = compare_struct_program(&dir, &source);
    assert_eq!(success(vm), "1\n");
    assert_eq!(success(native), "1\n");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn jx_global_initializer_types_do_not_depend_on_constructor_fields_or_call_arguments() {
    let dir = workspace("jx-global-initializer-types");
    let (vm, native) = compare_struct_program(
        &dir,
        "struct Point { x: i32 }\n\
         fn id(x: i32): i32 { return x; }\n\
         const p = Point { x: true ? 1 : p.x };\n\
         const n = id(false ? n : 2);\n\
         const points = [Point { x: id(true ? 3 : points[0].x) }];\n\
         print(p.x, n, points[0].x);",
    );
    assert_eq!(success(vm), "1 2 3\n");
    success(native);

    for (source, error) in [
        (
            "struct Point { x: i32 }\nconst p = Point {\n    x: false ? 1 : p.x\n};",
            "3:20: cannot access 'p' before initialization",
        ),
        (
            "fn id(x: i32): i32 { return x; }\nconst n = id(n);",
            "2:14: cannot access 'n' before initialization",
        ),
    ] {
        let (vm, native) = compare_struct_program(&dir, source);
        failure(vm, error);
        failure(native, error);
    }

    let path = dir.join("test.jx");
    let exe = dir.join("app");
    let input = path.to_str().unwrap();
    for (source, error) in [
        (
            "struct Point { x: i32 }\n\
             const p = Point { x: true ? 1 : (Point { x: p.x == 0 }).x };",
            "expected an in-range i32 integer",
        ),
        (
            "fn id(x: i32): i32 { return x; }\n\
             const n = id(true ? 2 : id(n == 0));",
            "expected I32, got Bool",
        ),
    ] {
        fs::write(&path, source).unwrap();
        success(jx(&["run", input]));
        failure(
            jx(&["build", input, "--aot=strict", "-o", exe.to_str().unwrap()]),
            error,
        );
        assert!(!exe.exists());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn jx_structs_preserve_source_evaluation_order_and_nominal_reference_identity() {
    let dir = workspace("jx-structs");
    let source = r#"
        fn next(counter: Counter): i32 {
            counter.length += 1;
            return counter.length;
        }
        fn pass(p: Point): Point { let alias: Point = p; return alias; }
        fn pointList(p: Point): Point[] { return [p]; }
        struct Shape { name: string, origin: Point, points: Point[], fixed: [Point; 2] }
        struct Counter { length: i32 }
        const count = Counter { length: 0 };
        const p: Point = Point { y: next(count), x: next(count), };
        struct Point { x: i32, y: i32 }
        struct Other { x: i32, y: i32 }
        struct Empty {}
        const shape: Shape = Shape { fixed: [p, pass(p)], points: pointList(p), origin: p, name: "test" };
        print(shape, count.length);
        shape.origin.x += 7;
        shape.fixed[1].y = 5;
        const fresh = Point { x: 9, y: 5 };
        print(p, shape.points[0] == p, shape.fixed[1] == p, p == fresh, p != fresh);
        print(p != Other { x: 9, y: 5 }, Empty {}, Empty {} == Empty {});

        struct A { b: B }
        struct B { links: A[], empty: [B; 0] }
        struct Node { children: Node[] }
        const a: A = A { b: B { empty: [], links: [] } };
        const n = Node { children: (true ? [] : [Node { children: [] }]) };
        print(a, n.children.length);
        n.children.push(Node { children: [] });
        print(n);
    "#;
    let (vm, native) = compare_struct_program(&dir, source);
    assert_eq!(
        success(vm),
        concat!(
            "Shape {name: test, origin: Point {x: 2, y: 1}, points: [Point {x: 2, y: 1}], ",
            "fixed: [Point {x: 2, y: 1}, Point {x: 2, y: 1}]} 2\n",
            "Point {x: 9, y: 5} true true false true\n",
            "true Empty {} false\n",
            "A {b: B {links: [], empty: []}} 0\n",
            "Node {children: [Node {children: []}]}\n",
        )
    );
    success(native);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn jx_struct_updates_keep_the_original_target_and_read_the_old_field_before_rhs() {
    let dir = workspace("jx-struct-updates");
    let (vm, native) = compare_struct_program(
        &dir,
        r#"
        struct Point { x: i32, label: string }
        fn target(rows: [Point; 1]): [Point; 1] { print("target"); return rows; }
        fn index(): i32 { print("index"); return 0; }
        fn rhs(p: Point, rows: [Point; 1]): i32 {
            print("rhs");
            p.x = 99;
            rows[0] = Point { x: 100, label: "new" };
            return 2;
        }
        const p = Point { x: 10, label: "old" };
        const rows: [Point; 1] = [p];
        target(rows)[index()].x += rhs(p, rows);
        p.x *= 3;
        p.x %= 5;
        p.label += "!";
        print(p, rows[0]);
        "#,
    );
    assert_eq!(
        success(vm),
        "target\nindex\nrhs\nPoint {x: 1, label: old!} Point {x: 100, label: new}\n"
    );
    success(native);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn jx_struct_runtime_errors_match_for_mixed_cycles_and_failed_updates() {
    let dir = workspace("jx-struct-runtime-errors");
    let setup = concat!(
        "struct Node { children: Node[] }\n",
        "const leaf = Node { children: [] };\n",
        "const root = Node { children: [leaf] };\n",
        "print(root.children.length, root.children[0] == leaf);\n",
    );
    for (stmt, error) in [
        (
            "leaf.children.push(root);",
            "5:15: array push would create a cycle",
        ),
        (
            "root.children[0] = root;",
            "5:1: array assignment would create a cycle",
        ),
        (
            "leaf.children = [root];",
            "5:6: property assignment would create a cycle",
        ),
    ] {
        let (vm, native) = compare_struct_program(&dir, &format!("{setup}{stmt}"));
        assert_eq!(vm.stdout, b"1 true\n");
        failure(vm, error);
        failure(native, error);
    }
    let (vm, native) = compare_struct_program(
        &dir,
        "struct Branch { rows: [Branch; 1][] }\n\
         const leaf = Branch { rows: [] };\n\
         const fixed: [Branch; 1] = [leaf];\n\
         const root = Branch { rows: [fixed] };\n\
         fixed[0] = root;",
    );
    failure(vm, "5:1: array assignment would create a cycle");
    failure(native, "5:1: array assignment would create a cycle");

    for (op, rhs, error) in [("+=", 1, "i32 overflow"), ("%=", 0, "remainder by zero")] {
        let (vm, native) = compare_struct_program(
            &dir,
            &format!(
                "struct P {{ x: i32 }}\n\
                 fn rhs(): i32 {{ print(\"rhs\"); return {rhs}; }}\n\
                 const p = P {{ x: 2147483647 }};\n\
                 p.x {op} rhs();"
            ),
        );
        assert_eq!(vm.stdout, b"rhs\n");
        failure(vm, &format!("4:5: {error}"));
        failure(native, &format!("4:5: {error}"));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn jx_struct_graphs_format_check_and_release_deep_mixed_containers_iteratively() {
    let dir = workspace("jx-struct-deep");
    let (vm, native) = compare_struct_program(
        &dir,
        r#"
        struct Node { children: Node[] }
        const leaf = Node { children: [] };
        {
            let head = leaf;
            for (let i = 0; i < 50000; i += 1) {
                head = Node { children: [head] };
            }
            // Traverse the deep graph on write, then print and release it.
            const outer = Node { children: [] };
            outer.children.push(head);
            print(outer);
        }
        print(leaf);
        {
            // A deep shared graph has exponentially many paths, but few nodes.
            let head = leaf;
            for (let i = 0; i < 1000; i += 1) {
                head = Node { children: [head, head] };
            }
            const outer = Node { children: [] };
            print(outer.children.push(head));
        }
        print("done");
        "#,
    );
    let expected = format!(
        "{}Node {{children: []}}{}\nNode {{children: []}}\n1\ndone\n",
        "Node {children: [".repeat(50001),
        "]}".repeat(50001),
    );
    assert!(success(vm) == expected, "unexpected deep graph output");
    success(native);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn jx_struct_diagnostics_match_and_strict_aot_never_publishes_invalid_programs() {
    let dir = workspace("jx-struct-errors");
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    let input = path.to_str().unwrap();
    let build = ["build", input, "--aot=strict", "-o", exe.to_str().unwrap()];
    for (source, error) in [
        ("struct P {} struct P {}", "struct 'P' is already defined"),
        ("struct P { x: i32, x: i32 }", "duplicate field 'x'"),
        ("struct P { x: Missing[] }", "unknown type 'Missing'"),
        ("const p: Missing = 1;", "unknown type 'Missing'"),
        (
            "fn f(p: [Missing; 0]): i32 { return 1; }",
            "unknown type 'Missing'",
        ),
        ("fn f(): Missing { return 1; }", "unknown type 'Missing'"),
        (
            "struct A { b: [B; 1] } struct B { a: A }",
            "struct 'A' has a required field cycle",
        ),
        (
            "if (false) { struct P {} }",
            "structs must be declared at the top level",
        ),
        ("let p = Missing {};", "unknown struct 'Missing'"),
        (
            "struct P { x: i32 } let p = P { x: 1, x: 2 };",
            "duplicate field 'x'",
        ),
        (
            "struct P { x: i32 } if (false) { P { y: 1 }; }",
            "unknown field 'y' in struct 'P'",
        ),
        (
            "struct P { x: i32 } let p = P {};",
            "missing field 'x' in struct 'P'",
        ),
        (
            "struct P { x: i32 } let p = P { x: false };",
            "expected an in-range i32 integer",
        ),
        (
            "struct P { x: i32 } let p = P { x: 1 }; p.x = false;",
            "expected an in-range i32 integer",
        ),
        (
            "struct P { x: [i32; 2] } let p = P { x: [1] };",
            "expected array of length 2, got 1",
        ),
        (
            "struct P { x: [i32; 1][] } let p = P { x: [] }; p.x = [[false]];",
            "expected an in-range i32 integer",
        ),
        (
            "struct P {}\nstruct Q {}\nlet xs: P[] = [P {}];\nxs.push(Q {});",
            "4:4: expected matching struct type",
        ),
        (
            "struct P {}\nstruct Q {}\nlet xs: P[] = [P {}];\nxs[0] = Q {};",
            "4:1: expected matching struct type",
        ),
        (
            "struct P {}\nstruct Q {}\nlet rows: [P; 1][] = [];\nrows.push([Q {}]);",
            "4:6: expected matching struct type",
        ),
        (
            "struct P {}\nstruct Q {}\nstruct Box { xs: [P; 1] }\n\
             const wrong = [Q {}];\nconst box = Box { xs: wrong };",
            "5:19: expected matching struct type",
        ),
        (
            "struct P {}\nstruct Q {}\nstruct Box { xs: [P; 1][] }\n\
             const wrong = [[Q {}]];\nconst box = Box { xs: wrong };",
            "5:19: expected matching struct type",
        ),
        (
            "struct P {} struct Q {} const p: P = Q {};",
            "expected matching struct type",
        ),
        (
            "struct P {} struct Q {} fn id(p: P): P { return p; } id(Q {});",
            "expected matching struct type",
        ),
        (
            "struct P {} struct Q {} fn bad(): P { return Q {}; } bad();",
            "expected matching struct type",
        ),
        (
            "struct P {} const p = P {}; print(p.x);",
            "property 'x' not found",
        ),
        (
            "struct P {} const p = P {}; p.x = 1;",
            "property 'x' not found",
        ),
        (
            "struct P {} const p = P {}; p.x += 1;",
            "property 'x' not found",
        ),
        (
            "struct P {} const p = P {}; p.push(1);",
            "method 'push' requires an array",
        ),
        (
            "struct P {} let a: P[] = []; a.length = 1;",
            "cannot assign to read-only property 'length'",
        ),
        (
            "struct P {} const p = P {}; p = P {};",
            "cannot assign to const 'p'",
        ),
    ] {
        fs::write(&path, source).unwrap();
        let vm = jx(&["run", input]);
        let native = jx(&build);
        assert_eq!(native.stderr, vm.stderr, "{source}");
        assert!(!String::from_utf8_lossy(&native.stderr).contains("StructId"));
        failure(vm, error);
        failure(native, error);
        assert!(!exe.exists());
    }
    for (source, expected) in [
        (
            "struct P {} fn id(p) { return p; } print(id(true ? P {} : false));",
            "expected matching struct type",
        ),
        ("struct P { x: f64 } print(P { x: 1 });", "signature"),
        (
            "struct P {} let p = P {}; p = false; print(p);",
            "expected matching struct type",
        ),
    ] {
        fs::write(&path, source).unwrap();
        success(jx(&["run", input]));
        failure(jx(&build), expected);
        assert!(!exe.exists());
    }
    fs::remove_dir_all(dir).unwrap();
}

fn jx_in(dir: &Path, args: &[&str]) -> Output {
    let output = Command::new(JX)
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    if let ["build", input, "--aot=strict", "-o", exe] = args
        && std::env::var_os("JX_STRICT_PROBE").as_deref() == Some(std::ffi::OsStr::new("1"))
        // An existing destination tests publication, not language acceptance.
        && (output.status.success() || !dir.join(exe).exists())
    {
        probe_build(dir, input, &output);
    }
    output
}

// Wider than Project::native: include direct compiler calls and cases where
// the test moves, deletes or inspects the ELF. Never execute this extra build.
// This census overlaps the execution probe; the two counts are not additive.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn probe_build(dir: &Path, input: &str, reference: &Output) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let scratch = Project(workspace(&format!(
        "strict-build-{}",
        NEXT.fetch_add(1, Ordering::Relaxed)
    )));
    let exe = scratch.0.join("app");
    let build = Command::new(JX)
        .current_dir(dir)
        .env_clear()
        .env("PATH", "/nonexistent")
        .args(["build", input, "--backend=jx", "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    let accepted = reference.status.success();
    let compiled = build.status.success();
    assert_eq!(exe.is_file(), compiled);
    if accepted != compiled {
        let rejected = if accepted { &build } else { reference };
        let message = String::from_utf8_lossy(&rejected.stderr);
        eprintln!(
            "strict-build-detail {}",
            message.lines().next().unwrap_or_default()
        );
    }
    if compiled {
        assert!(success(build).is_empty());
    } else {
        assert!(build.stdout.is_empty() && !build.stderr.is_empty());
        failure(build, "");
    }
    let outcome = match (accepted, compiled) {
        (true, true) => "both-accept",
        (false, false) => "both-reject",
        (true, false) => "rust-only",
        (false, true) => "jx-only",
    };
    eprintln!(
        "strict-build {outcome} {}",
        std::thread::current().name().unwrap_or("unnamed")
    );
}

#[test]
fn import_aliases_preserve_live_bindings_types_and_read_only_access() {
    let dir = workspace("import-aliases");
    let imports = "import {total as n, total as alias, add as inc} from './lib';\nlet total = 99;";
    let extra = "print(n, inc(4).x, alias, total);";
    fs::write(
        dir.join("lib.jx"),
        "export let total = 0; export function add(x = 2) { total += x; return {x}; }",
    )
    .unwrap();
    fs::write(
        dir.join("test.jx"),
        format!("{imports}\nconst p = inc(); print(p.x);\n{extra}"),
    )
    .unwrap();
    assert_eq!(success(jx_in(&dir, &["test.jx"])), "2\n2 4 6 99\n");

    fs::write(dir.join("lib.jx"), "export let total = 0; export struct Point { x: i32 }\nexport fn add(x: i32 = 2): Point { total += x; return Point { x }; }").unwrap();
    let main = format!(
        "{imports}\nimport {{Point as P, Point}} from './lib';\nconst p: P = inc(); const copy: Point = p; print(copy == p, P {{x: 3}}.x);\n{extra}"
    );
    let (vm, _) = compare_struct_program(&dir, &main);
    assert_eq!(success(vm), "true 3\n2 4 6 99\n");
    for (decl, err) in [
        (
            "import {total as t} from './lib'; t++;",
            "read-only import 't'",
        ),
        (
            "import {missing as t} from './lib';",
            "does not export 'missing'",
        ),
        (
            "import {total as t, add as t} from './lib';",
            "duplicate import name 't'",
        ),
        (
            "import {total as t} from './lib'; let t = 1;",
            "'t' is already defined",
        ),
        (
            "import {Point as i32} from './lib';",
            "'i32' is a built-in type",
        ),
    ] {
        fs::write(dir.join("test.jx"), decl).unwrap();
        failure(jx_in(&dir, &["test.jx"]), err);
        failure(jx_in(&dir, &["build", "test.jx", "-o", "app"]), err);
        assert!(!dir.join("app").exists());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn jx_module_diamond_matches_standalone_strict_aot() {
    let dir = workspace("jx-module-diamond");
    let project = dir.join("project");
    fs::create_dir_all(project.join("sub")).unwrap();
    fs::write(
        project.join("common.jx"),
        r#"
        print("common");
        export struct Point { x: i32 }
        export const SCALE: i32 = 2;
        export const anchor: Point = Point { x: 4 };
        export let current = anchor;
        export let count = 0;
        let offset = 10;
        export fn bump(by: i32): i32 { count += by * SCALE; return count + offset; }
        export fn replace(p: Point): Point { current = p; return current; }
        "#,
    )
    .unwrap();
    symlink("common.jx", project.join("alias.jx")).unwrap();
    fs::write(
        project.join("sub/left.jx"),
        r#"
        import {Point, anchor, count, bump} from '../common';
        print("left", bump(1), count);
        export struct Box { point: Point, list: Point[] }
        export fn fromLeft(): Box { return Box { point: anchor, list: [anchor] }; }
        export fn left(): i32 { return read(); }
        let offset = 100;
        fn read(): i32 { return offset; }
        "#,
    )
    .unwrap();
    fs::write(
        project.join("right.jx"),
        r#"
        import {count, bump} from './alias.jx';
        print("right", bump(1), count);
        struct Point { x: i32 }
        export fn fromRight(): Point { print("other Point"); return Point { x: 4 }; }
        export fn right(): i32 { return read(); }
        let offset = 200;
        fn read(): i32 { return offset; }
        "#,
    )
    .unwrap();
    fs::write(
        project.join("main.jx"),
        r#"
        import {Box, fromLeft, left} from './sub/left';
        import {fromRight, right} from './right';
        import {Point, SCALE, anchor, current, count, bump, replace} from './common.jx';
        let offset = 300;
        print("entry", count, left(), right(), offset, SCALE);
        let box: Box = fromLeft();
        print(anchor == box.point, current == box.list[0], anchor == fromRight(),
              anchor == Point { x: 4 }, SCALE == true);
        anchor.x += 1;
        const before = current;
        print(count, bump(2), count, anchor.x, before.x);
        const next: Point = Point { x: 9 };
        print(current == anchor, replace(next) == next, current == next,
              before == current, before == anchor);
        { let count = 8; count += 1; print(count); }
        print(count);
        "#,
    )
    .unwrap();
    let vm = success(jx_in(&dir, &["run", "project/main.jx"]));
    assert_eq!(
        vm,
        concat!(
            "common\nleft 12 2\nright 14 4\nentry 4 100 200 300 2\nother Point\n",
            "true true false false false\n4 18 8 5 5\ntrue true true false true\n9\n8\n",
        )
    );
    success(jx_in(
        &dir,
        &["build", "project/main.jx", "--aot=strict", "-o", "app"],
    ));
    let binary = dir.join("app");
    assert_eq!(&fs::read(&binary).unwrap()[..4], b"\x7fELF");
    fs::remove_dir_all(project).unwrap();
    let elf = Command::new(&binary)
        .env_clear()
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(success(elf), vm);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn module_diamond_shares_dynamic_objects_and_live_bindings() {
    let dir = workspace("dynamic-module-diamond");
    fs::create_dir(dir.join("sub")).unwrap();
    fs::write(
        dir.join("store.jx"),
        r#"
        print("store");
        export const original = { value: 1 };
        export let current = original;
        export function replace(next) { current = next; return current; }
        "#,
    )
    .unwrap();
    fs::write(
        dir.join("sub/left.jx"),
        r#"
        import {original} from '../store';
        print("left");
        export function getOriginal() { return original; }
        "#,
    )
    .unwrap();
    fs::write(
        dir.join("right.jx"),
        r#"
        import {current, replace} from './sub/../store.jx';
        print("right");
        export function swap() { return replace({ previous: current }); }
        "#,
    )
    .unwrap();
    fs::write(
        dir.join("main.jx"),
        r#"
        import {getOriginal} from './sub/left';
        import {swap} from './right';
        import {current, original} from './store';
        original.value += 2;
        original.extra = true;
        console.log(current == getOriginal(), swap() == current,
                    current == original, current.previous == original, original);
        "#,
    )
    .unwrap();
    assert_eq!(
        success(jx_in(&dir, &["run", "main.jx"])),
        "store\nleft\nright\ntrue true false true {value: 3, extra: true}\n"
    );
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    check_elf_only(
        &dir,
        "main.jx",
        "store\nleft\nright\ntrue true false true {value: 3, extra: true}\n",
        "object",
    );
    failure(
        jx_in(&dir, &["build", "main.jx", "--aot=strict", "-o", "app"]),
        "strict AOT",
    );
    assert!(!dir.join("app").exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn module_graph_and_read_only_import_errors_match() {
    let dir = workspace("module-errors").canonicalize().unwrap();
    let absolute_dep = dir.join("dep.jx");
    fs::write(
        &absolute_dep,
        "print('dependency'); export let n = 1; export const c = 2; const hidden = 3;",
    )
    .unwrap();
    fs::write(dir.join("cycle.jx"), "import {} from './main';").unwrap();
    let entry = "main.jx";
    for (source, expected) in [
        (
            "import {n} from 'dep';".into(),
            "must start with './' or '../'",
        ),
        (
            format!(
                "import {{n}} from {:?};",
                absolute_dep.display().to_string()
            ),
            "must start with './' or '../'",
        ),
        (
            "import {n} from './absent';".into(),
            "cannot resolve import './absent'",
        ),
        (
            "import {} from './cycle';".into(),
            "circular import detected",
        ),
        (
            "import {hidden} from './dep';".into(),
            "does not export 'hidden'",
        ),
        (
            "import {n, n} from './dep';".into(),
            "duplicate import name 'n'",
        ),
        (
            "import {n} from './dep'; let n = 2;".into(),
            "'n' is already defined",
        ),
        (
            "{ import {n} from './dep'; }".into(),
            "only allowed at the top level",
        ),
        (
            "{ export let n = 0; }".into(),
            "only allowed at the top level",
        ),
        (
            "import {n} from './dep'; n = 3;".into(),
            "cannot assign to read-only import 'n'",
        ),
        (
            "import {n} from './dep'; function f(): i32 { n += 1; return 0; }".into(),
            "cannot assign to read-only import 'n'",
        ),
        (
            "import {c} from './dep'; c = 3;".into(),
            "cannot assign to read-only import 'c'",
        ),
    ] {
        fs::write(dir.join(entry), source).unwrap();
        let vm = jx_in(&dir, &["run", entry]);
        assert!(vm.stdout.is_empty());
        let aot = jx_in(&dir, &["build", entry, "--aot=strict", "-o", "app"]);
        assert_eq!(aot.stderr, vm.stderr);
        failure(aot, expected);
        assert!(!dir.join("app").exists());
        failure(vm, expected);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn strict_aot_checks_all_modules_before_publishing() {
    let dir = workspace("module-strict-errors");
    fs::write(
        dir.join("main.jx"),
        "import {run} from './lib'; print(run());",
    )
    .unwrap();
    fs::write(dir.join("p.jx"), "export struct Point { x: i32 }").unwrap();
    fs::write(
        dir.join("q.jx"),
        "struct Point { x: i32 } export fn other(): Point { return Point { x: 1 }; }",
    )
    .unwrap();
    let build = ["build", "main.jx", "--aot=strict", "-o", "app"];
    let app = dir.join("app");
    for (source, expected) in [
        (
            "export fn run() { if true { return 5; } }",
            "strict AOT requires",
        ),
        (
            "const a = b; const b = a; export fn run(): i32 { return a; }",
            "add a type annotation",
        ),
        (
            "export fn run(): f64 { return 5.0; }",
            "strict AOT requires an i32, i64, bool, string, array or struct signature",
        ),
        (
            "if (false) { fn nested(): i32 { return 1; } }",
            "functions must be declared at the top level",
        ),
        (
            "import {Point} from './p'; import {other} from './q';\nexport fn run(): i32 { const p: Point = other(); return p.x; }",
            "expected matching struct type",
        ),
    ] {
        fs::write(dir.join("lib.jx"), source).unwrap();
        for existing in [false, true] {
            if existing {
                fs::write(&app, b"existing output").unwrap();
            }
            let aot = jx_in(&dir, &build);
            let error = String::from_utf8_lossy(&aot.stderr);
            assert!(
                error.starts_with(&format!(
                    "{}:",
                    dir.join("lib.jx").canonicalize().unwrap().display()
                )),
                "{error}"
            );
            if expected == "expected matching struct type" {
                let vm = jx_in(&dir, &["run", "main.jx"]);
                assert_eq!(aot.stderr, vm.stderr);
                failure(vm, expected);
            }
            failure(aot, expected);
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            if !existing && source == "export fn run(): f64 { return 5.0; }" {
                check_float_elf(&dir, "5\n");
            }
            if existing {
                assert_eq!(fs::read(&app).unwrap(), b"existing output");
                fs::remove_file(&app).unwrap();
            } else {
                assert!(!app.exists());
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn aot_module_runtime_errors_match_defining_paths_and_init_checks() {
    let dir = workspace("module-runtime-errors");
    let lib = dir.join("quoted \"lib\".jx");
    fs::write(
        dir.join("main.jx"),
        "import {fault} from './quoted \"lib\"'; print('entry'); print(fault());",
    )
    .unwrap();
    let app = dir.join("app");
    for (source, stdout, expected) in [
        (
            "print('dep');\nexport fn fault(): i32 { return 5 % 0; }",
            "dep\nentry\n",
            "2:35: remainder by zero",
        ),
        (
            "print('dep');\nexport fn fault(): i32 { return value; }\nprint(fault());\nlet value = 7;",
            "dep\n",
            "2:33: cannot access 'value' before initialization",
        ),
        (
            "print('dep');\nexport fn fault(): i32 { value = rhs(); return value; }\nprint(fault());\nlet value: i32 = 7;\nfn rhs(): i32 { print('rhs'); return 3; }",
            "dep\nrhs\n",
            "2:26: cannot access 'value' before initialization",
        ),
        (
            "print('dep');\nconst early = late;\nconst late = 3;\nexport fn fault(): i32 { return early; }",
            "dep\n",
            "2:15: cannot access 'late' before initialization",
        ),
    ] {
        fs::write(&lib, source).unwrap();
        let vm = jx_in(&dir, &["run", "main.jx"]);
        success(jx_in(
            &dir,
            &["build", "main.jx", "--aot=strict", "-o", "app"],
        ));
        fs::remove_file(&lib).unwrap();
        let aot = Command::new(&app).env_clear().output().unwrap();
        assert_eq!(aot.stdout, vm.stdout);
        assert_eq!(aot.stderr, vm.stderr);
        let located = format!(
            "{}:{expected}",
            dir.canonicalize()
                .unwrap()
                .join(lib.file_name().unwrap())
                .display()
        );
        assert_eq!(vm.stdout, stdout.as_bytes());
        failure(vm, &located);
        failure(aot, &located);
        fs::remove_file(&app).unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn repl_module_cache_survives_failed_imports_without_publishing_names() {
    let dir = workspace("repl-modules");
    fs::create_dir(dir.join("sub")).unwrap();
    fs::write(
        dir.join("counter.jx"),
        "print('init'); 99; export let n = 0; export const spare = 42; const hidden = 9;\n\
         export fn bump(): i32 { n += 1; return n; }",
    )
    .unwrap();
    fs::write(
        dir.join("sub/wrapper.jx"),
        "import {bump} from '../counter'; export fn step(): i32 { return bump(); }",
    )
    .unwrap();
    fs::write(dir.join("bad.jx"), "export let bad = 1; missing();").unwrap();
    assert_eq!(
        success(jx_in(
            &dir,
            &["-e", "import {step} from './sub/wrapper'; print(step());"]
        )),
        "init\n1\n"
    );
    let mut child = Command::new(JX)
        .arg("repl")
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            br#"
let saved = 7
import {step} from './sub/wrapper';
import {n} from './sub/../counter.jx';
print(step(), n, saved)
import {spare, hidden} from './counter';
spare
import {spare} from './counter'; import {bad} from './bad';
spare
bad
print(step(), n, saved)
import {spare} from './counter'; let temp = 1; missing();
temp
import {spare} from './counter';
print(n, spare, saved)
.exit
"#,
        )
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    assert_eq!(result.stdout, b"init\n1 1 7\n2 2 7\n2 42 7\n");
    let errors = String::from_utf8(result.stderr).unwrap();
    let messages = [
        "does not export 'hidden'",
        "unknown variable 'spare'",
        "bad.jx:1:21: unknown function 'missing'",
        "unknown variable 'spare'",
        "unknown variable 'bad'",
        "unknown function 'missing'",
        "unknown variable 'temp'",
    ];
    assert_eq!(errors.lines().count(), messages.len(), "{errors}");
    for (line, message) in errors.lines().zip(messages) {
        assert!(line.contains(message), "expected {message:?}, got {line:?}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn repl_can_retry_a_module_that_constrained_a_cached_array_then_failed() {
    let dir = workspace("repl-array-constraint-retry");
    fs::write(
        dir.join("shared.jx"),
        "print('shared init'); export const cache = [];",
    )
    .unwrap();
    let bad = dir.join("bad.jx");
    let init = "import {cache} from './shared';
                struct Item { x: i32 }
                const typed: Item[] = cache;";
    fs::write(&bad, format!("{init} missing();")).unwrap();
    let mut child = Command::new(JX)
        .arg("repl")
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut errors = String::new();
    for _ in 0..2 {
        writeln!(input, "import {{}} from './bad';").unwrap();
        // Synchronize on the diagnostic so neither attempt races the rewrite.
        stderr.read_line(&mut errors).unwrap();
    }
    fs::write(&bad, format!("{init} print(typed.push(Item {{x: 1}}));")).unwrap();
    writeln!(input, "import {{}} from './bad';\n.exit").unwrap();
    drop(input);
    stderr.read_to_string(&mut errors).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    assert_eq!(result.stdout, b"shared init\n1\n", "{errors}");
    assert_eq!(errors.lines().count(), 2, "{errors}");
    assert!(
        errors
            .lines()
            .all(|line| line.contains("unknown function 'missing'")),
        "{errors}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn explicit_string_conversion_and_templates_agree_in_evaluation_order() {
    let dir = workspace("templates");
    let src = r#"
        const list = [1];
        function bump(): i32 { list[0]++; return list[0]; }
        const msg = `前${list} ${bump()} ${list} ${`嵌套${bump()}`} ${true ? '}' : 'x'}`;
        print(msg, String(list), String(true), 'n=' + String(42));
        print(`\${literal} \` {a} ${ /* } */ 1 + 2 }`, `one
two`, ``.length);
        struct Point { x: i32 }
        print(`${Point { x: 9 }.x}`, String('🙂'));
    "#;
    let (vm, _) = compare_struct_program(&dir, src);
    assert_eq!(
        success(vm),
        "前[1] 2 [2] 嵌套3 } [3] true n=42\n${literal} ` {a} 3 one\ntwo 0\n9 🙂\n"
    );
    let (vm, _) = compare_struct_program(
        &dir,
        "fn String(n: i32): i32 { return n + 1; } print(String(1), `${1}`);",
    );
    assert_eq!(success(vm), "2 1\n");
    fs::write(
        dir.join("test.jx"),
        "print(`${{x: 7}.x} ${String(null)} ${1.5}`);",
    )
    .unwrap();
    assert_eq!(success(jx_in(&dir, &["test.jx"])), "7 null 1.5\n");
    for (source, err) in [
        ("String();", "String expects one argument"),
        ("String(1,2);", "String expects one argument"),
        ("print(`a${1}", "unterminated template"),
        ("print(`a${}`)", "expected expression"),
    ] {
        failure(jx(&["-e", source]), err);
    }
    failure(
        jx(&[
            "-e",
            &format!("{}1{}", "`${".repeat(1000), "}`".repeat(1000)),
        ]),
        "nesting limit",
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn requires_boolean_conditions_and_explicit_string_conversion() {
    let dir = workspace("strict-conditions");
    for (source, err) in [
        ("if (1) { print(42); }", "expected bool"),
        ("while ('x') break;", "expected bool"),
        ("for (; 0;) print(42);", "expected bool"),
        ("print([] ? 1 : 0);", "expected bool"),
        ("print(!0);", "expected bool"),
        ("print('a' + 1);", "string concatenation"),
        ("print(false + 'a');", "string concatenation"),
        ("let s = ''; s += 2;", "string concatenation"),
    ] {
        fs::write(dir.join("case.jx"), source).unwrap();
        let result = jx_in(&dir, &["case.jx"]);
        assert!(result.stdout.is_empty());
        failure(result, err);
        let build = jx_in(&dir, &["build", "case.jx", "-o", "app"]);
        assert_eq!(build.status.code(), Some(1));
        assert!(!dir.join("app").exists());
    }
    assert_eq!(
        success(jx(&[
            "-e",
            "function yes() {return true;} if(yes()) print(!false); print(false ? !0 : 42);"
        ])),
        "true\n42\n"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn native_and_vm_agree_on_unicode_string_operations() {
    let dir = workspace("unicode-strings");
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    let input = path.to_str().unwrap();
    fs::write(
        &path,
        r#"
        function join(parts: string[]): string { return parts[0] + parts[1]; }
        function receiver(s: string): string { print("receiver"); return s; }
        function bound(i: i32): i32 { print(i); return i; }

        let s: string = "中😀abc";
        print(s.length, s[0], s[1], s[4], s.slice(0, 2), s.slice(1, 4)[0]);
        print(s.slice(0, 0) == "", s.slice(1, 1) == "", s.slice(s.length, s.length) == "");
        print("".length, "".slice(0, 0) == "", "".indexOf(""), "".indexOf("x"));
        print(s.indexOf("a"), s.indexOf("😀a"), (s + s).indexOf("bc"), s.indexOf("x"), s.indexOf(""));
        let combined: string = join([s[0] + s[1], s.slice(2, s.length)]);
        print(combined, combined == s, combined != s, combined != "中😀ab");
        combined += "!";
        let parts: [string; 1] = ["中"];
        parts[0] += "😀";
        print(combined, parts, parts[0] == s.slice(0, 2));

        let decomposed = "é";
        print(decomposed.length, decomposed.indexOf("́"), decomposed == "é");
        print(receiver(s).slice(bound(1), bound(3)));
        "#,
    )
    .unwrap();
    success(jx(&[
        "build",
        input,
        "--aot=strict",
        "-o",
        exe.to_str().unwrap(),
    ]));
    let expected = concat!(
        "5 中 😀 c 中😀 😀\ntrue true true\n0 true 0 -1\n2 1 3 -1 0\n",
        "中😀abc true false true\n中😀abc! [中😀] true\n",
        "2 1 false\nreceiver\n1\n3\n😀a\n",
    );
    for output in [jx(&[input]), Command::new(&exe).output().unwrap()] {
        assert_eq!(success(output), expected);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn string_bounds_errors_agree() {
    let dir = workspace("string-bounds");
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    let input = path.to_str().unwrap();
    let build = ["build", input, "--aot=strict", "-o", exe.to_str().unwrap()];
    for (expr, error) in [
        ("s[-1]", "2:11: index out of bounds"),
        ("s[s.length]", "2:17: index out of bounds"),
        ("s.slice(-1, 2)", "2:9: slice bounds out of range"),
        ("s.slice(0, 6)", "2:9: slice bounds out of range"),
        ("s.slice(6, 6)", "2:9: slice bounds out of range"),
        ("s.slice(2, 1)", "2:9: slice bounds out of range"),
    ] {
        fs::write(&path, format!("let s = '中😀abc';\nprint({expr});")).unwrap();
        success(jx(&build));
        for output in [jx(&[input]), Command::new(&exe).output().unwrap()] {
            failure(output, error);
        }
        fs::remove_file(&exe).unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn string_operations_reject_invalid_types_arity_and_writes() {
    let dir = workspace("string-type-errors");
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    let input = path.to_str().unwrap();
    let build = ["build", input, "--aot=strict", "-o", exe.to_str().unwrap()];
    for (stmt, vm_error, aot_error) in [
        (
            "print(s[true]);",
            "string index must be an integer",
            "expected I32, got Bool",
        ),
        (
            "s.slice(false, 1);",
            "slice bounds must be integers",
            "expected I32, got Bool",
        ),
        (
            "s.slice(0, '1');",
            "slice bounds must be integers",
            "expected I32, got String",
        ),
        (
            "s.indexOf(1);",
            "indexOf expects a string",
            "expected String, got I32",
        ),
        (
            "s.slice(1);",
            "'slice' expects 2 arguments, got 1",
            "'slice' expects 2 arguments, got 1",
        ),
        (
            "s.indexOf('a', 0);",
            "'indexOf' expects 1 arguments, got 2",
            "'indexOf' expects 1 arguments, got 2",
        ),
        (
            "[1].slice(0, 1);",
            "method 'slice' requires a string",
            "method 'slice' requires a string",
        ),
        (
            "s.missing();",
            "method 'missing' not found",
            "method 'missing' not found",
        ),
        (
            "s[0] = 'x';",
            "cannot assign to string index",
            "cannot assign to string index",
        ),
        (
            "s[0] -= 1;",
            "cannot assign to string index",
            "cannot assign to string index",
        ),
    ] {
        fs::write(&path, format!("let s = '中😀abc'; {stmt}")).unwrap();
        failure(jx(&[input]), vm_error);
        failure(jx(&build), aot_error);
        assert!(!exe.exists());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn string_indices_accept_integral_f64_and_index_of_returns_i32() {
    let dir = workspace("string-indices");
    let path = dir.join("test.jx");
    let input = path.to_str().unwrap();
    fs::write(
        &path,
        r#"
        let s = "中😀abc";
        print(s[-0.0], s[2 / 2], s.slice(-0.0, 4 / 2), s.slice(0, -0.0) == "", s.indexOf("😀"));
        let big = "中";
        for (let i = 0; i < 16; i += 1) big = big + big;
        let offset = (big + "😀").indexOf("😀");
        let as_float: f64 = offset;
        print(offset, as_float * offset, big.indexOf("x"), big.indexOf(""));
        "#,
    )
    .unwrap();
    assert_eq!(
        success(jx(&[input])),
        "中 😀 中😀 true 1\n65536 4294967296 -1 0\n"
    );
    failure(
        jx(&["-e", "print('x'.indexOf('x') + 2147483647 + 1);"]),
        "i32 overflow",
    );
    for arg in ["1.5", "-0.5", "0 / 0", "1 / 0", "-1 / 0"] {
        for (expr, error) in [
            (format!("s[{arg}]"), "string index must be an integer"),
            (
                format!("s.slice({arg}, 2)"),
                "slice bounds must be integers",
            ),
            (
                format!("s.slice(0, {arg})"),
                "slice bounds must be integers",
            ),
        ] {
            fs::write(&path, format!("let s = '中😀'; console.log({expr});")).unwrap();
            failure(jx(&[input]), error);
        }
    }
    for (expr, error) in [
        ("s[1e100]", "index out of bounds"),
        ("s.slice(0, 1e100)", "slice bounds out of range"),
    ] {
        fs::write(&path, format!("let s = '中😀'; console.log({expr});")).unwrap();
        failure(jx(&[input]), error);
    }
    fs::write(&path, "let s = '中😀'; s[-0] = 'x';").unwrap();
    failure(jx(&[input]), "cannot assign to string index");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn compound_index_assignment_saves_destination_and_old_value() {
    let dir = workspace("compound-index");
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    fs::write(
        &path,
        r#"
        function target(a: [i32; 2]): [i32; 2] {
            print("target");
            return a;
        }
        function next(counter: [i32; 1]): i32 {
            print("index", counter[0]);
            let i = counter[0];
            counter[0] = i + 1;
            return i;
        }
        function change(a: [i32; 2]): i32 {
            print("rhs");
            a[0] = 99;
            return 5;
        }
        function replace(matrix: [[i32; 2]; 1]): i32 {
            print("replace");
            matrix[0] = [8, 9];
            return 3;
        }
        let a = [10, 20];
        let counter = [0];
        target(a)[next(counter)] += change(a);
        print(a, counter);
        let matrix = [a];
        matrix[0][next(counter)] -= replace(matrix);
        print(matrix, a, counter);
    "#,
    )
    .unwrap();
    let input = path.to_str().unwrap();
    success(jx(&["build", input, "-o", exe.to_str().unwrap()]));
    for output in [jx(&[input]), Command::new(&exe).output().unwrap()] {
        assert_eq!(
            success(output),
            "target\nindex 0\nrhs\n[15, 20] [1]\nindex 1\nreplace\n[[8, 9]] [15, 17] [2]\n"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn compound_index_assignment_checks_bounds_before_rhs() {
    let dir = workspace("compound-index-bounds");
    let path = dir.join("test.jx");
    let exe = dir.join("app");
    fs::write(
        &path,
        r#"
        function index(): i32 {
            print("index");
            return 2;
        }
        function rhs(): i32 {
            print("rhs");
            return 1;
        }
        let a = [10, 20];
        a[index()] += rhs();
    "#,
    )
    .unwrap();
    let input = path.to_str().unwrap();
    success(jx(&["build", input, "-o", exe.to_str().unwrap()]));
    for output in [jx(&[input]), Command::new(&exe).output().unwrap()] {
        assert_eq!(output.stdout, b"index\n");
        failure(output, "index out of bounds");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn array_constraints_follow_aliases_parameters_and_returns() {
    for source in [
        "const a: [i32; 1] = [1]; let alias = a; alias[0] = 'bad';",
        "function write(a) { a[0] = false; } let a: [i32; 1] = [1]; write(a);",
        "function write(a: [i32; 1]) { a[0] = false; } let a = [1]; write(a);",
        "function check(a: [i32; 1]) {} let a = [1]; check(a); a[0] = false;",
        "function check(a): [i32; 1] { return a; } let a = [1]; check(a); a[0] = false;",
        "let row = [1]; let m: [[i32; 1]; 1] = [row]; row[0] = false;",
        "let row = [2]; let m: [[i32; 1]; 1] = [[1]]; m[0] = row; row[0] = false;",
    ] {
        failure(jx(&["-e", source]), "expected an in-range i32 integer");
    }
    failure(
        jx(&["-e", "let m: [[i32; 2]; 1] = [[1, 2]]; m[0] = [9];"]),
        "expected array of length 2",
    );
}

#[test]
fn array_casts_keep_identity_and_store_converted_elements() {
    let source = r#"
        let row = [2147483647];
        let raw = [row, row];
        function widen(a: [[f64; 1]; 2]): [[f64; 1]; 2] { return a; }
        let wide = widen(raw);
        print(wide == raw, wide[0] == row, wide[1] == row, row[0] + 1);
        row[0] = 2147483647;
        print(wide[1][0] + 1);
        let incoming = [2147483647];
        wide[0] = incoming;
        print(wide[0] == incoming, incoming[0] + 1);
    "#;
    assert_eq!(
        success(jx(&["-e", source])),
        "true true true 2147483648\n2147483648\ntrue 2147483648\n"
    );
    for source in [
        "let a = [2147483647.0]; let typed: [i32; 1] = a; print(a[0] + 1);",
        "let a: [i32; 1] = [0]; a[0] = 2147483647.0; print(a[0] + 1);",
    ] {
        failure(jx(&["-e", source]), "i32 overflow");
    }
    failure(
        jx(&["-e", "let a: [i32; 1] = [1]; a[0] = 2.5;"]),
        "expected an in-range i32 integer",
    );
}

#[test]
fn array_casts_reject_incompatible_constraints() {
    for source in [
        "let a: [i32; 1] = [1]; let b: [f64; 1] = a;",
        "let a: [f64; 1] = [1]; let b: [i32; 1] = a;",
        "let a: [i32; 0] = []; let b: [f64; 0] = a;",
        "let a: [i32; 1] = [1]; let m: [[f64; 1]; 1] = [a];",
    ] {
        failure(jx(&["-e", source]), "incompatible array element type");
    }
}

#[test]
fn failed_array_conversions_leave_no_changes_in_repl() {
    let mut child = Command::new(JX)
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let script = br#"
        let row = [2147483647]
        let raw = [row, row, [false]]
        let bad: [[f64; 1]; 3] = raw
        print(row[0] + 1)
        row[0] = false
        raw[0] = false
        print(raw)
        let arg = [2147483647]
        function conflict(a: [f64; 1], b: [i32; 1]) { print("entered"); }
        conflict(arg, arg)
        print(arg[0] + 1)
        arg[0] = false
        print(arg)
        let leaf = [2147483647]
        let middle = [leaf]
        let matrix = [middle]
        function nestedConflict(a: [[[f64; 1]; 1]; 1], b: [i32; 1]) { print("entered"); }
        nestedConflict(matrix, leaf)
        print(leaf[0] + 1)
        leaf[0] = false
        middle[0] = false
        matrix[0] = false
        print(leaf, middle, matrix)
        let returnRow = [2147483647]
        let returnData = [returnRow, [false]]
        function widenReturn(a): [[f64; 1]; 2] { return a; }
        widenReturn(returnData)
        print(returnRow[0] + 1)
        returnRow[0] = false
        returnData[1] = false
        print(returnData)
        let initial: [i32; 1] = [1]
        let target: [[[i32; 1]; 2]; 1] = [[initial, initial]]
        let incoming = [2147483647.0]
        target[0] = [incoming, [false]]
        print(target, incoming[0] + 1)
        incoming[0] = false
        print(incoming)
        .exit
    "#;
    child.stdin.take().unwrap().write_all(script).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let errors = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.stdout,
        b"[false, [false], [false]]\n[false]\n[false] [false] [false]\n[[false], false]\n[[[1], [1]]] 2147483648\n[false]\n",
        "{errors}"
    );
    let errors: Vec<_> = errors.lines().collect();
    let expected = [
        "expected a number",
        "i32 overflow",
        "incompatible array element type",
        "i32 overflow",
        "incompatible array element type",
        "i32 overflow",
        "expected a number",
        "i32 overflow",
        "expected an in-range i32 integer",
    ];
    assert_eq!(errors.len(), expected.len(), "{errors:?}");
    for (err, expected) in errors.iter().zip(expected) {
        assert!(err.contains(expected), "expected {expected:?}, got {err:?}");
    }
}

#[test]
fn integral_f64_array_indices_support_read_write_and_loops() {
    let dir = workspace("f64-array-indices");
    let path = dir.join("array.jx");
    let input = path.to_str().unwrap();
    fs::write(
        &path,
        r#"
        const a = [10, 20, 30];
        a[-0.0] = 11;
        let i = 0.0;
        while (i < a.length) {
            a[i] += i;
            console.log(a[i]);
            i += 1;
        }
        print(a[-0.0], a);
    "#,
    )
    .unwrap();
    let out = jx(&[input]);
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(success(out), "11\n21\n32\n11 [11, 21, 32]\n");
    assert_eq!(
        success(jx(&["-e", "let a = [10, 20]; print(a[2 / 2]);"])),
        "20\n"
    );
}

#[test]
fn f64_array_indices_distinguish_invalid_numbers_from_bounds() {
    let dir = workspace("f64-array-index-errors");
    let path = dir.join("array.jx");
    let input = path.to_str().unwrap();
    for (index, expected) in [
        ("1.5", "array index must be an integer"),
        ("-0.5", "array index must be an integer"),
        ("0 / 0", "array index must be an integer"),
        ("1 / 0", "array index must be an integer"),
        ("-1 / 0", "array index must be an integer"),
        ("-1.0", "index out of bounds"),
        ("2.0", "index out of bounds"),
        ("1e100", "index out of bounds"),
    ] {
        for stmt in [
            format!("console.log(a[{index}]);"),
            format!("a[{index}] = 9;"),
        ] {
            fs::write(&path, format!("let a = [1, 2]; {stmt}")).unwrap();
            failure(jx(&[input]), expected);
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn arrays_indexing_and_bounds_checking() {
    let basic = r#"
        let a = [10, 20, 30];
        print(a[0], a[1], a[2], a.length);
        a[1] = 99;
        a[2] += 5;
        print(a[0], a[1], a[2]);
        print(a);
        const s = "hello";
        print(s.length);
    "#;
    assert_eq!(
        success(jx(&["-e", basic])),
        "10 20 30 3\n10 99 35\n[10, 99, 35]\n5\n"
    );

    for (invalid, expected) in [
        ("let a = [1, 2]; print(a[2]);", "index out of bounds"),
        ("let a = [1, 2]; print(a[-1]);", "index out of bounds"),
        ("let a = [1, 2]; a[2] = 9;", "index out of bounds"),
        ("let a = [1, 2]; a[-1] = 9;", "index out of bounds"),
        ("let a = 42; print(a[0]);", "cannot index non-array"),
        (
            "let a = [1, 2]; print(a[false]);",
            "array index must be an integer",
        ),
        ("(1 + 2) = 3;", "invalid assignment target"),
        ("let a: [i32; 3] = [1, 2];", "expected array of length 3"),
    ] {
        failure(jx(&["-e", invalid]), expected);
    }

    let dir = workspace("array");
    let path = dir.join("array.jx");
    let exe = dir.join("array_bin");
    let input = path.to_str().unwrap();
    let build = ["build", input, "-o", exe.to_str().unwrap()];

    let rust = [
        "build",
        input,
        "--backend=rust",
        "-o",
        exe.to_str().unwrap(),
    ];
    for (invalid, expected, command) in [
        (
            "let a = [1, false];",
            "strict AOT expected I32, got Bool",
            &rust[..],
        ),
        ("let a = 1; print(a[0]);", "cannot index non-array", &build),
    ] {
        fs::write(&path, invalid).unwrap();
        failure(jx(command), expected);
        assert!(!exe.exists());
    }

    // Verify runtime out-of-bounds in native executable
    fs::write(&path, "let a: [i32; 2] = [1, 2]; print(a[5]);").unwrap();
    success(jx(&build));
    failure(
        Command::new(&exe).env_clear().output().unwrap(),
        "index out of bounds",
    );
    fs::remove_file(&exe).unwrap();

    let source = r#"
        function sum(arr: [i32; 4]): i32 {
            let total = 0;
            let i = 0;
            while (i < arr.length) {
                total += arr[i];
                i += 1;
            }
            return total;
        }

        function reverse(arr: [i32; 4]): [i32; 4] {
            let out: [i32; 4] = [0, 0, 0, 0];
            let i = 0;
            while (i < 4) {
                out[i] = arr[3 - i];
                i += 1;
            }
            return out;
        }

        let nums: [i32; 4] = [5, 12, 19, 26];
        print(sum(nums), nums.length);
        nums[1] += 8;
        print(nums[0], nums[1], nums[2], nums[3]);
        let rev = reverse(nums);
        print(rev);
        print(sum(rev));
    "#;
    fs::write(&path, source).unwrap();
    success(jx(&build));
    for result in [
        jx(&[input]),
        Command::new(&exe).env_clear().output().unwrap(),
    ] {
        assert_eq!(success(result), "62 4\n5 20 19 26\n[26, 19, 20, 5]\n70\n");
    }
    fs::remove_dir_all(dir).unwrap();
}
