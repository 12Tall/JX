use crate::diagnostic::{detail, quote, source};
use crate::module::{ModuleError, Origin};
use std::fmt;

pub enum CliError {
    Source(ModuleError),
    Driver(String),
}

impl From<ModuleError> for CliError {
    fn from(error: ModuleError) -> Self {
        Self::Source(error)
    }
}
impl From<String> for CliError {
    fn from(message: String) -> Self {
        Self::Driver(message)
    }
}
impl From<&str> for CliError {
    fn from(message: &str) -> Self {
        Self::Driver(message.into())
    }
}
impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Source(e) => e.fmt(f),
            Self::Driver(s) => f.write_str(s),
        }
    }
}

pub const JSON: &str = "--diagnostic=json";

// Reproduction instructions are argv arrays, not commands to feed to a shell.
// Never embed the inline source of -e, environment or output path in an AOT file.
fn header(mode: &str, phase: &str, args: &[String], artifact: bool) -> String {
    let mut repro = Vec::new();
    if !args.is_empty() && args[0] != "-e" {
        let mut argv = vec![quote("jx"), quote(JSON)];
        argv.extend(args.iter().map(|a| quote(a)));
        repro.push(format!("[{}]", argv.join(",")));
    }
    if artifact {
        repro.push("[\"./jx-repro\"]".into());
    }
    format!(
        "{{\"version\":\"{}\",\"mode\":\"{mode}\",\"phase\":\"{phase}\",\"repro\":[{}],",
        env!("CARGO_PKG_VERSION"),
        repro.join(",")
    )
}

pub fn artifact_header(path: &str, machine: bool, target: Option<&str>, check: bool) -> String {
    let mut args = vec![
        "build".into(),
        path.into(),
        if machine {
            "--backend=jx"
        } else {
            "--aot=strict"
        }
        .into(),
    ];
    if let Some(name) = target {
        args.push(format!("--target={name}"));
    }
    if check {
        args.push("--check-safety".into());
    }
    args.extend(["-o".into(), "./jx-repro".into()]);
    header(
        if machine { "jx-aot" } else { "rust-aot" },
        "runtime",
        &args,
        true,
    )
}

impl CliError {
    pub fn json(&self, args: &[String]) -> String {
        let mode = match args.first().map(String::as_str) {
            Some("build") => {
                let mut opts = args.iter().skip(2);
                let mut mode = "rust-aot";
                while let Some(opt) = opts.next() {
                    match opt.as_str() {
                        "-o" => {
                            opts.next();
                        }
                        "--backend=jx" => mode = "jx-aot",
                        _ => (),
                    }
                }
                mode
            }
            Some("check") => "check",
            Some("run") => match args.get(2).map(String::as_str) {
                Some("--jit") => "jit",
                Some(s) if s.starts_with("--jit-hot=") => "jit-hot",
                Some("--coroutines") => "coroutines",
                Some(s) if s.starts_with("--isolated=") => "isolated",
                _ => "vm",
            },
            Some("-e") => "vm",
            Some(s) if s.ends_with(".jx") => "vm",
            _ => "driver",
        };
        let (phase, file, pos, message) = match self {
            Self::Source(e) => {
                let p = e.error.pos;
                (
                    match e.origin {
                        Origin::Runtime => "runtime",
                        Origin::File => "file",
                        Origin::Compile => "compile",
                    },
                    Some(e.source.as_str()),
                    (e.origin != Origin::File).then_some((p.line, p.col)),
                    &e.error.message,
                )
            }
            Self::Driver(msg) => ("driver", None, None, msg),
        };
        let replay =
            if mode == "driver" || (phase == "driver" && !matches!(mode, "rust-aot" | "jx-aot")) {
                &[][..]
            } else {
                args
            };
        header(mode, phase, replay, false) + &source(file) + &detail(pos, message)
    }
}
