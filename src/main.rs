mod call_graph;
mod cli_error;
mod diagnostic;
mod formatter;
mod inheritance;
mod lexer;
mod machine;
mod module;
mod native;
mod repl;
mod safety;
mod scope;
mod stdlib;
mod syntax;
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
  jx [run] FILE                   run a .jx source file
  jx --diagnostic=json run|check|build ...  JSON errors, including in the built program
  jx check FILE [--explain]      inspect container aliases without executing
  jx run FILE --check-safety     check before running; also available on build
  jx -e SOURCE                    evaluate JX source
  jx build FILE -o OUT [--aot=strict]  compile a static .jx subset (rustc + musl)
  jx build FILE -o OUT --backend=jx [--target=x86_64-linux|x86_64-windows|aarch64-linux|aarch64-none-virt]
                                  experimental ELF without rustc or libc (AArch64: scalar subset)
  jx run FILE --jit [--jit-stats]      compile supported scalar call graphs in memory
  jx run FILE --jit-hot=N [--jit-stats]  compile each eligible function on call N
  jx run FILE --coroutines FN...       schedule named zero-argument VM functions
  jx run FILE --isolated=N [--task-stats] FN...  isolated VM workers (experimental)
  jx fmt FILE [--write] [--interactive] [--fix] [--types] [--migrate] [--all]
                                  preview changes unless --write is given
  jx update [--check]             update JX and Bash completion, or only check for updates
  jx completions bash             print the Bash completion script
  jx --version";

const BASH_COMPLETIONS: &str = r#"# Bash completion for jx
_jx() {
    local cur="${COMP_WORDS[COMP_CWORD]}"
    local prev="${COMP_WORDS[COMP_CWORD-1]}"
    local words= files= candidate
    COMPREPLY=()

    if (( COMP_CWORD == 1 )); then
        words='repl run build check fmt update completions -e --help -h --version -V --diagnostic=json'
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
                        --backend) words=jx ;;
                        --target) words='x86_64-linux x86_64-windows aarch64-linux aarch64-none-virt' ;;
                    esac
                    cur=${cur#=}
                else
                    words='--aot=strict --backend=jx --target=x86_64-linux --target=x86_64-windows --target=aarch64-linux --target=aarch64-none-virt --check-safety -o'
                    if (( COMP_CWORD == 2 )); then files=source; fi
                fi
                ;;
            run|check)
                if (( COMP_CWORD == 2 )); then files=source
                elif (( COMP_CWORD == 3 )); then
                    if [[ ${COMP_WORDS[1]} == check ]]; then words=--explain; else words='--check-safety --jit --jit-hot= --coroutines --isolated='; fi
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

fn run(path: &str) -> Result<(), CliError> {
    let graph = ModuleGraph::from_file(Path::new(path))?;
    Vm::default().execute_graph(graph, false, &mut io::stdout().lock())?;
    Ok(())
}

fn build(args: &[String], json: bool) -> Result<(), CliError> {
    let mut args = args.iter();
    let path = args.next().ok_or(USAGE)?;
    let mut output = None;
    let mut check = false;
    let mut machine = false;
    let mut target_name = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--aot=strict" => {}
            "--backend=jx" if !machine => machine = true,
            "--target" | "--target=" => return Err("--target requires a target name".into()),
            option if option.starts_with("--target=") => {
                if target_name.is_some() {
                    return Err("duplicate --target".into());
                }
                target_name = option.strip_prefix("--target=");
            }
            "--check-safety" if !check => check = true,
            "-o" if output.is_none() => {
                output = Some(args.next().ok_or("missing output path after -o")?)
            }
            _ => return Err(format!("unsupported build option '{arg}'\n{USAGE}").into()),
        }
    }
    let output = output.ok_or("build requires -o OUT")?;
    let target = match (machine, target_name) {
        (false, Some(_)) => return Err("--target requires --backend=jx".into()),
        (false, None) => None,
        (true, Some(name)) => Some(machine::Target::parse(name)?),
        (true, None) => Some(machine::Target::default()),
    };
    let mut graph = ModuleGraph::from_file(Path::new(path))?;
    inheritance::link_graph(&mut graph)?;
    if check {
        safety::Analysis::new(false).analyze(&graph)?;
    }
    let header = json.then(|| cli_error::artifact_header(path, machine, target_name, check));
    if let Some(target) = target {
        return machine::build(&graph, Path::new(output), header.as_deref(), target);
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
        Some("check") => safety::check(&args[1..]),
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
            let result =
                Vm::with_jit(stats.clone()).execute_graph(graph, false, &mut io::stdout().lock());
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
                .process_graph(
                    graph,
                    false,
                    Some(&mut io::stdout().lock()),
                    Some(&mut safety::Analysis::new(false)),
                )
                .map_err(Into::into)
        }
        Some("fmt") => formatter::run(&args[1..]).map_err(Into::into),
        Some("update") => update::run(&args[1..]).map_err(Into::into),
        Some("completions") => completions(&args[1..]).map_err(Into::into),
        Some("-e") if args.len() == 2 => Vm::default()
            .eval(&args[1], false, &mut io::stdout().lock())
            .map_err(Into::into),
        Some("run") if args.len() == 2 => run(&args[1]),
        Some(path) if args.len() == 1 && !path.starts_with('-') => run(path),
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let json = args.first().is_some_and(|s| s == cli_error::JSON);
    let args = &args[usize::from(json)..];
    match cli(args, json) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            if json {
                eprintln!("{}", message.json(args));
            } else {
                eprintln!("{message}");
            }
            ExitCode::FAILURE
        }
    }
}
