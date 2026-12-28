use crate::diagnostic::{detail, quote, source};
use crate::module::{ModuleError, Origin};
use crate::suggest::{self, Suggestion};
use crate::{Backend, BuildOptions};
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

pub fn artifact_header(
    path: &str,
    backend: Backend,
    shared: bool,
    target: Option<&str>,
    link: Option<&str>,
    check: bool,
) -> String {
    let mut args = vec![
        "build".into(),
        path.into(),
        match backend {
            Backend::Jx => "--backend=jx",
            Backend::Rust => "--aot=strict",
            Backend::Llvm => "--backend=llvm",
            Backend::C => "--backend=c",
        }
        .into(),
    ];
    if shared {
        args.push("--emit=shared".into());
    }
    if let Some(name) = target {
        args.push(format!("--target={name}"));
    }
    if let Some(link) = link {
        args.push(link.to_owned());
    }
    if check {
        args.push("--check-safety".into());
    }
    args.extend(["-o".into(), "./jx-repro".into()]);
    // A library has no entry to run afterwards.
    header(backend.mode(), "runtime", &args, !shared)
}

impl CliError {
    /// Only `check` suggests corrections: other output is for programs too.
    pub fn suggestions(&self, args: &[String]) -> Vec<Suggestion> {
        match self {
            Self::Source(e) if args.first().is_some_and(|a| a == "check") => suggest::imports(e),
            _ => vec![],
        }
    }

    pub fn json(&self, args: &[String]) -> String {
        let mode = match args.first().map(String::as_str) {
            Some("build") => BuildOptions::parse(&args[1..]).backend.mode(),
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
        let replay = if mode == "driver"
            || (phase == "driver"
                && !matches!(mode, "rust-aot" | "jx-aot" | "llvm-aot" | "c-export"))
        {
            &[][..]
        } else {
            args
        };
        let mut out = header(mode, phase, replay, false) + &source(file) + &detail(pos, message);
        if mode == "check" {
            out.pop();
            let found = suggest::json(&self.suggestions(args));
            out.push_str(&format!(",\"suggestions\":{found}}}"));
        }
        out
    }
}
