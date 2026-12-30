// Static musl builds replace musl's allocator for small objects.
#[cfg_attr(not(target_env = "musl"), allow(dead_code))]
mod alloc;
#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOC: alloc::Cache = alloc::Cache;
mod call_graph;
mod cli_error;
mod diagnostic;
mod formatter;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
mod host;
mod inheritance;
mod lexer;
mod lsp;
mod machine;
mod module;
mod native;
mod proto;
mod recover;
mod repl;
mod safety;
mod scope;
mod stdlib;
mod suggest;
mod syntax;
mod tty;
mod unsigned;
mod update;
mod value;
mod vm;

use cli_error::CliError;
use module::ModuleGraph;
use std::env;
use std::io;
use std::path::Path;
use std::process::ExitCode;
use vm::Vm;

const USAGE: &str = "JX — Linux x86-64 MVP
  jx [repl]                       interactive JX, .exit to quit
  jx [run] FILE [-- ARG...]       run a .jx source file with program arguments
  jx --diagnostic=json run|check|build ...  JSON errors, including in the built program
  jx check NEW.proto [--against OLD.proto]  check schema and field compatibility
  jx check FILE [--explain] [--strict]  find mistakes without executing
  jx run FILE --check-safety [-- ARG...]  check before running; also available on build
  jx -e SOURCE                    evaluate JX source
  jx build FILE -o OUT [--check-safety]  default JX backend (Linux x86-64, no rustc or libc)
  jx build FILE -o OUT --backend=rust    strict Rust AOT (rustc + musl)
                                  --aot=strict selects Rust unless --backend is given
  jx build FILE -o OUT --backend=llvm [--emit=llvm-ir | -O3]
                                  Linux x86-64 scalar AOT (Python 3, libLLVM 19, cc) or textual IR
  jx build FILE -o OUT.c --backend=c [--header=OUT.h]
                                  export C11 source: numbers, booleans, strings and arrays
  jx build FILE -o OUT.so --emit=shared [--target=x86_64-linux|x86_64-windows] [--header=OUT.h]
                                  shared library of the exported functions, through the C
                                  export and a C compiler (cc, or MinGW-w64 for a .dll)
  jx build FILE -o OUT --backend=jx [--target=x86_64-linux|x86_64-windows|aarch64-linux|aarch64-none-virt]
                                  --target requires explicit --backend=jx (AArch64: scalar subset)
  jx build FILE -o OUT --trust-report=REPORT  JX backend: also write services and linked inputs as JSON
  jx build FILE -o OUT --check-report=REPORT  JX backend: also write which array bounds checks were removed, and why others stay, as JSON
  jx build FILE -o OUT --keep-checks  keep array bounds checks that are proven redundant (Linux x86-64)
  jx build FILE -o OUT --no-alloc  JX backend: reject code that can allocate managed memory
  jx run FILE --jit [--jit-stats]      compile supported scalar call graphs in memory
  jx run FILE --jit-hot=N [--jit-stats]  compile each eligible function on call N
  jx run FILE --coroutines FN...       schedule named zero-argument VM functions
  jx run FILE --isolated=N [--task-stats] FN...  isolated VM workers (experimental)
  jx fmt FILE [--write] [--interactive] [--fix] [--types] [--migrate] [--all]
                                  preview changes unless --write is given
  jx lsp [--stdio]                start the JX language server (also jx-lsp)
  jx update [--check]             update JX, jx-lsp and Bash completion, or only check for updates
  jx completions bash             print the Bash completion script
  jx --version";

const BASH_COMPLETIONS: &str = r#"# Bash completion for jx
_jx() {
    local cur="${COMP_WORDS[COMP_CWORD]}"
    local prev="${COMP_WORDS[COMP_CWORD-1]}"
    local words= files= candidate
    COMPREPLY=()

    if (( COMP_CWORD == 1 )); then
        words='repl run build check fmt lsp update completions -e --help -h --version -V --diagnostic=json'
        files=source
    else
        case "${COMP_WORDS[1]}" in
            build)
                if [[ $prev == -o ]]; then
                    files=any
                # Bash normally treats '=' as a word break.
                elif [[ $prev == = || $cur == =* ]]; then
                    local option=$prev
                    if [[ $prev == = ]]; then option=${COMP_WORDS[COMP_CWORD-2]}; fi
                    case "$option" in
                        --aot) words=strict ;;
                        --backend) words='jx rust llvm c' ;;
                        --emit) words=llvm-ir ;;
                        --target) words='x86_64-linux x86_64-windows aarch64-linux aarch64-none-virt' ;;
                    esac
                    cur=${cur#=}
                else
                    words='--aot=strict --backend=jx --backend=rust --backend=llvm --backend=c --emit=llvm-ir --emit=shared -O3 --header= --target=x86_64-linux --target=x86_64-windows --target=aarch64-linux --target=aarch64-none-virt --check-safety --trust-report= --check-report= --keep-checks --no-alloc -o'
                    if (( COMP_CWORD == 2 )); then files=source; fi
                fi
                ;;
            run|check)
                if (( COMP_CWORD == 2 )); then files=source
                elif (( COMP_CWORD == 3 )); then
                    if [[ ${COMP_WORDS[1]} == check ]]; then words='--explain --strict'; else words='--check-safety --jit --jit-hot= --coroutines --isolated= --'; fi
                elif (( COMP_CWORD == 4 )) && [[ $prev == --check-safety ]]; then words=--
                elif [[ $prev == --jit || $prev == --jit-hot=* ]]; then words=--jit-stats
                fi
                ;;
            fmt)
                words='--write --interactive --fix --types --migrate --all --help'
                files=source
                local arg
                for arg in "${COMP_WORDS[@]:2:COMP_CWORD-2}"; do
                    if [[ $arg != -* ]]; then files=; break; fi
                done
                ;;
            lsp)
                if (( COMP_CWORD == 2 )); then words='--stdio --help --version'; fi
                ;;
            update)
                if (( COMP_CWORD == 2 )); then words=--check; fi
                ;;
            completions)
                if (( COMP_CWORD == 2 )); then words=bash; fi
                ;;
        esac
    fi

    if [[ -n $words ]]; then
        mapfile -t COMPREPLY < <(compgen -W "$words" -- "$cur")
    fi
    if [[ -n $files ]]; then
        while IFS= read -r candidate; do
            if [[ $files == any || -d $candidate || $candidate == *.jx ]]; then
                COMPREPLY+=("$candidate")
            fi
        done < <(compgen -f -- "$cur")
        compopt -o filenames 2>/dev/null || :
    fi
}
complete -F _jx jx
"#;

fn run(path: &str, json: bool) -> Result<(), CliError> {
    let graph = ModuleGraph::from_file(Path::new(path))?;
    Vm::default()
        .with_json(json)
        .execute_graph(graph, false, &mut io::stdout().lock())?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Backend {
    Jx,
    Rust,
    Llvm,
    C,
}

impl Backend {
    fn mode(self) -> &'static str {
        match self {
            Self::Jx => "jx-aot",
            Self::Rust => "rust-aot",
            Self::Llvm => "llvm-aot",
            Self::C => "c-export",
        }
    }
}

struct BuildOptions<'a> {
    backend: Backend,
    emit_ir: bool,
    shared: bool,
    output: Option<&'a str>,
    target_name: Option<&'a str>,
    link: Option<&'a str>,
    report: Option<&'a str>,
    checks: Option<&'a str>,
    c_header: Option<&'a str>,
    keep_checks: bool,
    no_alloc: bool,
    check: bool,
    error: Option<String>,
}

impl<'a> BuildOptions<'a> {
    // Scan past the first error so JSON diagnostics still identify the
    // selected backend. Every -o consumes a path, even on invalid commands.
    fn parse(args: &'a [String]) -> Self {
        let mut args = args.iter().skip(1).map(String::as_str);
        let mut explicit = None;
        let mut fallback = Backend::Jx;
        let mut emit_ir = false;
        let mut shared = false;
        let mut optimize = false;
        let mut output = None;
        let mut target_name = None;
        let mut link = None;
        let mut report = None;
        let mut checks = None;
        let mut c_header = None;
        let mut keep_checks = false;
        let mut no_alloc = false;
        let mut check = false;
        let mut error = None;
        while let Some(arg) = args.next() {
            match arg {
                "--aot=strict" => fallback = Backend::Rust,
                "--emit=llvm-ir" if !emit_ir => emit_ir = true,
                "--emit=shared" if !shared => shared = true,
                "-O3" if !optimize => optimize = true,
                "--backend=jx" | "--backend=rust" | "--backend=llvm" | "--backend=c" => {
                    let backend = match arg {
                        "--backend=jx" => Backend::Jx,
                        "--backend=llvm" => Backend::Llvm,
                        "--backend=c" => Backend::C,
                        _ => Backend::Rust,
                    };
                    match explicit {
                        None => explicit = Some(backend),
                        Some(first) if first == backend => {
                            error.get_or_insert_with(|| "duplicate --backend".into());
                        }
                        Some(_) => {
                            error.get_or_insert_with(|| "conflicting --backend options".into());
                        }
                    }
                }
                option
                    if option.starts_with("--link-static=")
                        || option.starts_with("--link-shared=") =>
                {
                    if !cfg!(feature = "c-abi-probe") {
                        error.get_or_insert_with(|| {
                            "external linking requires the c-abi-probe feature".into()
                        });
                    } else if option
                        .split_once('=')
                        .is_some_and(|(_, path)| path.is_empty())
                    {
                        error.get_or_insert_with(|| "link option requires a library path".into());
                    } else if link.replace(option).is_some() {
                        error.get_or_insert_with(|| "specify only one link input".into());
                    }
                }
                "--trust-report" | "--trust-report=" => {
                    error.get_or_insert_with(|| "--trust-report requires a file path".into());
                }
                option if option.starts_with("--trust-report=") => {
                    if report.replace(&option["--trust-report=".len()..]).is_some() {
                        error.get_or_insert_with(|| "duplicate --trust-report".into());
                    }
                }
                "--check-report" | "--check-report=" => {
                    error.get_or_insert_with(|| "--check-report requires a file path".into());
                }
                option if option.starts_with("--check-report=") => {
                    if checks.replace(&option["--check-report=".len()..]).is_some() {
                        error.get_or_insert_with(|| "duplicate --check-report".into());
                    }
                }
                "--header" | "--header=" => {
                    error.get_or_insert_with(|| "--header requires a file path".into());
                }
                option if option.starts_with("--header=") => {
                    if c_header.replace(&option["--header=".len()..]).is_some() {
                        error.get_or_insert_with(|| "duplicate --header".into());
                    }
                }
                "--target" | "--target=" => {
                    error.get_or_insert_with(|| "--target requires a target name".into());
                }
                option if option.starts_with("--target=") => {
                    if target_name.is_some() {
                        error.get_or_insert_with(|| "duplicate --target".into());
                    }
                    target_name = option.strip_prefix("--target=");
                }
                "--check-safety" if !check => check = true,
                "--keep-checks" if !keep_checks => keep_checks = true,
                "--no-alloc" if !no_alloc => no_alloc = true,
                "-o" => {
                    let path = args.next();
                    if output.is_some() {
                        error.get_or_insert_with(|| {
                            format!("unsupported build option '-o'\n{USAGE}")
                        });
                    } else if path.is_none() {
                        error.get_or_insert_with(|| "missing output path after -o".into());
                    }
                    output = path;
                }
                _ => {
                    error.get_or_insert_with(|| {
                        format!("unsupported build option '{arg}'\n{USAGE}")
                    });
                }
            }
        }
        if shared {
            if explicit.is_none() && fallback == Backend::Jx {
                fallback = Backend::C;
            }
            if explicit.unwrap_or(fallback) != Backend::C {
                error.get_or_insert_with(|| "--emit=shared requires --backend=c".into());
            }
        }
        if output.is_some() && target_name.is_some() && explicit != Some(Backend::Jx) && !shared {
            error.get_or_insert_with(|| "--target requires --backend=jx".into());
        }
        if (emit_ir || optimize) && explicit != Some(Backend::Llvm) {
            error.get_or_insert_with(|| "--emit=llvm-ir and -O3 require --backend=llvm".into());
        }
        if report.is_some() && explicit.unwrap_or(fallback) != Backend::Jx {
            error.get_or_insert_with(|| "--trust-report requires the JX backend".into());
        }
        if checks.is_some() && explicit.unwrap_or(fallback) != Backend::Jx {
            error.get_or_insert_with(|| "--check-report requires the JX backend".into());
        }
        if keep_checks && explicit.unwrap_or(fallback) != Backend::Jx {
            error.get_or_insert_with(|| "--keep-checks requires the JX backend".into());
        }
        if no_alloc && explicit.unwrap_or(fallback) != Backend::Jx {
            error.get_or_insert_with(|| "--no-alloc requires the JX backend".into());
        }
        if c_header.is_some() && explicit != Some(Backend::C) && !shared {
            error.get_or_insert_with(|| "--header requires --backend=c".into());
        }
        if emit_ir && optimize {
            error.get_or_insert_with(|| "textual LLVM IR is emitted before optimization".into());
        }
        Self {
            backend: explicit.unwrap_or(fallback),
            emit_ir,
            shared,
            output,
            target_name,
            link,
            report,
            checks,
            c_header,
            keep_checks,
            no_alloc,
            check,
            error,
        }
    }
}

fn build(args: &[String], json: bool) -> Result<(), CliError> {
    let path = args.first().ok_or(USAGE)?;
    let BuildOptions {
        backend,
        emit_ir,
        shared,
        output,
        target_name,
        link,
        report,
        checks,
        c_header,
        keep_checks,
        no_alloc,
        check,
        error,
    } = BuildOptions::parse(args);
    if let Some(error) = error {
        return Err(error.into());
    }
    let output = output.ok_or("build requires -o OUT")?;
    let target = match backend {
        Backend::Rust | Backend::Llvm | Backend::C => None,
        Backend::Jx => Some(
            target_name
                .map(machine::Target::parse)
                .transpose()?
                .unwrap_or_default(),
        ),
    };
    let library = match (shared, target_name.unwrap_or("x86_64-linux")) {
        (false, _) => None,
        (true, "x86_64-linux") => Some(machine::c::Library::Elf),
        (true, "x86_64-windows") => Some(machine::c::Library::Dll),
        (true, name) => {
            return Err(format!(
                "unsupported shared library target '{name}' (available: x86_64-linux, x86_64-windows)"
            )
            .into());
        }
    };
    if link.is_some() && !matches!(target, Some(machine::Target::LinuxX86_64)) {
        return Err("external linking requires the JX backend and target x86_64-linux".into());
    }
    let mut graph = ModuleGraph::from_file(Path::new(path))?;
    inheritance::link_graph(&mut graph)?;
    // The VM, C and the JX backend for x86-64 Linux run u64. Every other
    // backend rejects it before any output.
    if backend == Backend::C || matches!(target, Some(machine::Target::LinuxX86_64)) {
        unsigned::check_literals(&graph)?;
    } else {
        unsigned::require_none(&mut graph)?;
    }
    if check {
        safety::Analysis::new(false).analyze(&graph)?;
    }
    let header =
        json.then(|| cli_error::artifact_header(path, backend, shared, target_name, link, check));
    if backend == Backend::Llvm {
        return machine::llvm::build(&graph, output, header.as_deref(), emit_ir);
    }
    if backend == Backend::C {
        return machine::c::build(&graph, output, header.as_deref(), c_header, library);
    }
    if let Some(target) = target {
        if no_alloc {
            target.check_no_alloc(&graph)?;
        }
        let reports = machine::Reports {
            source: path,
            trust: report.map(Path::new),
            checks: checks.map(Path::new),
        };
        return machine::build(
            &graph,
            Path::new(output),
            header.as_deref(),
            target,
            link,
            keep_checks,
            reports,
        );
    }
    let code = native::generate_with_diagnostics(&graph, header.as_deref())?;
    native::build(&code, Path::new(output)).map_err(|e| format!("{output}: {e}"))?;
    Ok(())
}

fn completions(args: &[String]) -> Result<(), String> {
    match args {
        [shell] if shell == "bash" => {
            print!("{BASH_COMPLETIONS}");
            Ok(())
        }
        [] => Err("missing shell for completions; usage: jx completions bash".into()),
        [shell] => Err(format!(
            "unsupported completion shell '{shell}'; expected bash"
        )),
        _ => Err("completions expects exactly one shell; usage: jx completions bash".into()),
    }
}

fn cli(args: &[String], json: bool) -> Result<(), CliError> {
    let command = args.first().map(String::as_str);
    if json
        && !matches!(command, Some("run" | "build" | "check" | "-e"))
        && !matches!(args, [path] if path.ends_with(".jx") && !path.starts_with('-'))
    {
        return Err("--diagnostic=json expects run, build, check, -e or a .jx file".into());
    }
    match command {
        None | Some("repl") if args.len() <= 1 => repl::run().map_err(|e| e.to_string().into()),
        Some("--help" | "-h") => {
            println!("{USAGE}");
            #[cfg(feature = "c-abi-probe")]
            println!(
                "  jx build FILE -o OUT [--link-static=OBJECT_OR_ARCHIVE | --link-shared=LIBRARY]  Linux x86-64 ABI probe"
            );
            Ok(())
        }
        Some("--version" | "-V") => {
            println!("jx {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("build") => build(&args[1..], json),
        Some("run") if args.get(2).is_some_and(|s| s == "--coroutines") => {
            Vm::run_coroutines(Path::new(&args[1]), &args[3..], &mut io::stdout().lock())
                .map_err(Into::into)
        }
        Some("run") if args.get(2).is_some_and(|s| s.starts_with("--isolated=")) => {
            let workers = args[2]["--isolated=".len()..]
                .parse::<usize>()
                .map_err(|_| "expected 1 to 32 isolated workers")?;
            let stats = args.get(3).is_some_and(|s| s == "--task-stats");
            let names = &args[3 + usize::from(stats)..];
            let steals = Vm::run_isolated(Path::new(&args[1]), names, workers)?;
            if stats {
                eprintln!(
                    "isolated: workers={workers} completed={} steals={steals}",
                    names.len()
                );
            }
            Ok(())
        }
        Some("check") if args.get(1).is_some_and(|s| s.ends_with(".proto")) => {
            proto::check(&args[1..])
        }
        Some("check") => safety::check(&args[1..], json),
        Some("run")
            if args
                .get(2)
                .is_some_and(|s| s == "--jit" || s.starts_with("--jit-hot="))
                && (args.len() == 3 || (args.len() == 4 && args[3] == "--jit-stats")) =>
        {
            let threshold = match args[2].strip_prefix("--jit-hot=") {
                None => 0,
                Some(s) => s
                    .parse::<std::num::NonZeroUsize>()
                    .map_err(|_| "--jit-hot expects a positive call count")?
                    .get(),
            };
            let graph = ModuleGraph::from_file(Path::new(&args[1]))?;
            let stats = std::rc::Rc::new(machine::Jit::new(threshold));
            let result = Vm::with_jit(stats.clone()).with_json(json).execute_graph(
                graph,
                false,
                &mut io::stdout().lock(),
            );
            if args.len() == 4 && (!json || result.is_ok()) {
                let compiled = stats.compiled.get();
                let calls = stats.calls.get();
                if threshold == 0 {
                    eprintln!("jit: compiled={compiled} calls={calls}");
                } else {
                    eprintln!(
                        "jit: compiled={compiled} calls={calls} cold={} declined={} bytes={}",
                        stats.cold.get(),
                        stats.declined.get(),
                        stats.bytes.get()
                    );
                }
            }
            result.map_err(Into::into)
        }
        Some("run") if args.len() == 3 && args[2] == "--check-safety" => {
            let graph = ModuleGraph::from_file(Path::new(&args[1]))?;
            Vm::default()
                .with_json(json)
                .process_graph(
                    graph,
                    false,
                    Some(&mut io::stdout().lock()),
                    Some(&mut safety::Analysis::new(false)),
                )
                .map_err(Into::into)
        }
        Some("fmt") => formatter::run(&args[1..]).map_err(Into::into),
        Some("lsp") => lsp::run(&args[1..]).map_err(Into::into),
        Some("update") => update::run(&args[1..]).map_err(Into::into),
        Some("completions") => completions(&args[1..]).map_err(Into::into),
        Some("-e") if args.len() == 2 => Vm::default()
            .with_json(json)
            .eval(&args[1], false, &mut io::stdout().lock())
            .map_err(Into::into),
        Some("run") if args.len() == 2 => run(&args[1], json),
        Some(path) if args.len() == 1 && !path.starts_with('-') => run(path, json),
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    let mut raw = env::args_os();
    let server = raw
        .next()
        .is_some_and(|name| Path::new(&name).file_name().is_some_and(|n| n == "jx-lsp"));
    let mut raw = raw.peekable();
    let json = raw.next_if(|s| s == cli_error::JSON).is_some();
    let mut args = Vec::<String>::new();
    if server {
        args.push("lsp".into());
    }
    // Only ordinary file runs take a program argument tail. Keep it out of
    // both driver UTF-8 decoding and diagnostic reproduction instructions.
    let result = (|| {
        for arg in raw.by_ref() {
            if arg == "--"
                && match args.as_slice() {
                    [path] => path.ends_with(".jx") && !path.starts_with('-'),
                    [cmd, _] => cmd == "run",
                    [cmd, _, flag] => cmd == "run" && flag == "--check-safety",
                    _ => false,
                }
            {
                break;
            }
            args.push(
                arg.into_string()
                    .map_err(|_| "invalid UTF-8 in driver argument")?,
            );
        }
        stdlib::fs::set_args(raw.collect());
        cli(&args, json)
    })();
    stdlib::tui::close();
    stdlib::process::close_all();
    match result {
        Ok(()) => ExitCode::from(stdlib::fs::exit_code()),
        Err(message) => {
            if json {
                stdlib::fs::ensure_diagnostic_line();
                eprintln!("{}", message.json(&args));
            } else {
                eprintln!("{message}");
                eprint!("{}", suggest::lines(&message.suggestions(&args)));
            }
            ExitCode::FAILURE
        }
    }
}
