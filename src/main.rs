mod lexer;
mod native;
mod repl;
mod scope;
mod syntax;
mod update;
mod value;
mod vm;

use lexer::Error;
use std::io;
use std::path::Path;
use std::process::ExitCode;
use std::{env, fs};
use syntax::{Mode, parse};
use vm::Vm;

const USAGE: &str = "JX — Linux x86-64 MVP
  jx [repl]                       interactive JX, .exit to quit
  jx [run] FILE                   run a .js or .jx source file
  jx -e SOURCE                    evaluate JX source
  jx build FILE -o OUT [--aot=strict]  compile a static .jx subset (rustc + musl)
  jx update [--check]             update this executable or just check for updates
  jx completions bash             print the Bash completion script
  jx --version";

const BASH_COMPLETIONS: &str = r#"# Bash completion for jx
_jx() {
    local cur="${COMP_WORDS[COMP_CWORD]}"
    local prev="${COMP_WORDS[COMP_CWORD-1]}"
    local words= files= candidate
    COMPREPLY=()

    if (( COMP_CWORD == 1 )); then
        words='repl run build update completions -e --help -h --version -V'
        files=source
    else
        case "${COMP_WORDS[1]}" in
            build)
                if [[ $prev == -o ]]; then
                    files=any
                # Bash normally treats '=' as a word break.
                elif [[ $prev == = && ${COMP_WORDS[COMP_CWORD-2]} == --aot ]]; then
                    words=strict
                elif [[ $cur == =* && $prev == --aot ]]; then
                    words=strict
                    cur=${cur#=}
                else
                    words='--aot=strict -o'
                    if (( COMP_CWORD == 2 )); then files=jx; fi
                fi
                ;;
            run)
                if (( COMP_CWORD == 2 )); then files=source; fi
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
            if [[ $files == any || -d $candidate || $candidate == *.jx ||
                  ( $files == source && $candidate == *.js ) ]]; then
                COMPREPLY+=("$candidate")
            fi
        done < <(compgen -f -- "$cur")
        compopt -o filenames 2>/dev/null || :
    fi
}
complete -F _jx jx
"#;

fn report(name: &str, e: Error) -> String {
    format!("{name}:{}: {}", e.pos, e.message)
}

fn run(source: &str, name: &str, mode: Mode) -> Result<(), String> {
    parse(source, mode)
        .and_then(|p| Vm::new(mode).execute(p, false, &mut io::stdout().lock()))
        .map_err(|e| report(name, e))
}

fn read(path: &str) -> Result<(String, Mode), String> {
    let mode = match Path::new(path).extension().and_then(|s| s.to_str()) {
        Some("js") => Mode::Js,
        Some("jx") => Mode::Jx,
        _ => return Err(format!("{path}: expected a .js or .jx file")),
    };
    let source = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    Ok((source, mode))
}

fn build(args: &[String]) -> Result<(), String> {
    let mut args = args.iter();
    let path = args.next().ok_or(USAGE)?;
    let mut output = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--aot=strict" => {}
            "-o" if output.is_none() => {
                output = Some(args.next().ok_or("missing output path after -o")?)
            }
            _ => return Err(format!("unsupported build option '{arg}'\n{USAGE}")),
        }
    }
    let output = output.ok_or("build requires -o OUT")?;
    let (source, mode) = read(path)?;
    if mode != Mode::Jx {
        return Err("strict AOT requires a .jx file".into());
    }
    let code = parse(&source, mode)
        .and_then(|p| native::generate(&p))
        .map_err(|e| report(path, e))?;
    native::build(&code, Path::new(output)).map_err(|e| format!("{output}: {e}"))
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

fn cli(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        None | Some("repl") if args.len() <= 1 => repl::run().map_err(|e| e.to_string()),
        Some("--help" | "-h") => {
            println!("{USAGE}");
            Ok(())
        }
        Some("--version" | "-V") => {
            println!("jx {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("build") => build(&args[1..]),
        Some("update") => update::run(&args[1..]),
        Some("completions") => completions(&args[1..]),
        Some("-e") if args.len() == 2 => run(&args[1], "<eval>", Mode::Jx),
        Some("run") if args.len() == 2 => {
            let (source, mode) = read(&args[1])?;
            run(&source, &args[1], mode)
        }
        Some(path) if args.len() == 1 && !path.starts_with('-') => {
            let (source, mode) = read(path)?;
            run(&source, path, mode)
        }
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    match cli(&env::args().skip(1).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
