mod lexer;
mod native;
mod scope;
mod syntax;
mod update;
mod value;
mod vm;

use lexer::Error;
use std::io::{self, BufRead, IsTerminal, Write};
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
  jx --version";

fn report(name: &str, e: Error) -> String {
    format!("{name}:{}: {}", e.pos, e.message)
}

fn run(source: &str, name: &str, mode: Mode) -> Result<(), String> {
    parse(source, mode)
        .and_then(|p| Vm::default().execute(p, false, &mut io::stdout().lock()))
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

fn repl() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let interactive = input.is_terminal();
    let mut vm = Vm::default();
    let mut source = String::new();
    loop {
        if interactive {
            write!(output, "{}", if source.is_empty() { "> " } else { "... " })?;
            output.flush()?;
        }
        let eof = input.read_line(&mut source)? == 0;
        if source.trim() == ".exit" || (eof && source.is_empty()) {
            break;
        }
        match parse(&source, Mode::Jx) {
            Err(e) if e.incomplete && !eof => continue,
            Err(e) => eprintln!("{}", report("<repl>", e)),
            Ok(stmts) => {
                if let Err(e) = vm.execute(stmts, true, &mut output) {
                    eprintln!("{}", report("<repl>", e));
                }
            }
        }
        if eof {
            break;
        }
        source.clear();
    }
    Ok(())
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

fn cli(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        None | Some("repl") if args.len() <= 1 => repl().map_err(|e| e.to_string()),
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
