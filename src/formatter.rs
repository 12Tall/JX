//! `jx fmt`: plan and check before prompting, then validate the selected
//! subset again. Nothing here executes the user's program or invokes rustc.
mod layout;
mod save;
pub(crate) use save::replace as replace_text;

use crate::module::{ModuleError, ModuleGraph, diagnostic_text};
use crate::{inheritance, native};
use layout::{Parsed, Plan, line_break};
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::Path;

const HELP: &str =
    "usage: jx fmt FILE.jx [--write] [--interactive] [--fix] [--migrate] [--types] [--all]
  default         preview spacing, indentation and optional semicolon changes
  --fix           also remove ignored empty statements
  --migrate       migrate === / !== to == / != and function to fn; suggest class migrations
  --types         show inferred strict AOT types (alone: hints only; never inserts types)
  --all           include fix, migrate and types; does not imply --write
  --interactive   select changed lines (y/n/a/q); EOF or q cancels the entire plan
  --write         atomically replace the file after validation";

#[derive(Default)]
struct Options {
    fix: bool,
    migrate: bool,
    types: bool,
    interactive: bool,
    write: bool,
}

fn checked_plan(parsed: &Parsed, source: &str, opt: &Options, file: &str) -> Result<Plan, String> {
    let plan = parsed.render(source, opt);
    validate(parsed, &plan.text, file, Some(opt))?;
    Ok(plan)
}

fn validate(
    parsed: &Parsed,
    text: &str,
    file: &str,
    stable: Option<&Options>,
) -> Result<(), String> {
    let new = Parsed::new(text)
        .map_err(|e| format!("{}; no changes written", ModuleError::new(file, e)))?;
    if !parsed.equivalent(&new) {
        return Err(format!(
            "{}: formatting would change parsing; no changes written",
            diagnostic_text(file)
        ));
    }
    if let Some(opt) = stable
        && new.render(text, opt).text != text
    {
        return Err(format!(
            "{}: formatting did not stabilize; no changes written",
            diagnostic_text(file)
        ));
    }
    Ok(())
}

pub(crate) fn format_document(source: &str) -> Option<String> {
    let parsed = Parsed::new(source).ok()?;
    let plan = checked_plan(&parsed, source, &Options::default(), "buffer").ok()?;
    (plan.text != source).then_some(plan.text)
}

pub fn run(args: &[String]) -> Result<(), String> {
    if matches!(args,[arg] if matches!(arg.as_str(), "-h"|"--help")) {
        println!("{HELP}");
        return Ok(());
    }
    let mut opt = Options::default();
    let mut file = None;
    for arg in args {
        match arg.as_str() {
            "--fix" => opt.fix = true,
            "--migrate" => opt.migrate = true,
            "--types" => opt.types = true,
            "--all" => {
                opt.fix = true;
                opt.migrate = true;
                opt.types = true;
            }
            "--interactive" => opt.interactive = true,
            "--write" => opt.write = true,
            s if s.starts_with('-') => return Err(format!("unsupported fmt option {s:?}\n{HELP}")),
            s if file.is_none() => file = Some(s),
            _ => return Err(HELP.into()),
        }
    }
    let file = file.ok_or(HELP)?;
    let label = diagnostic_text(file);
    let path = Path::new(file);
    let io_error = |e: io::Error| format!("{label}: {e}");
    if !crate::module::is_source_path(path) {
        return Err(format!("{label}: expected a .jx file"));
    }
    let actual = fs::canonicalize(path).map_err(io_error)?;
    if !crate::module::is_source_path(&actual) || !actual.is_file() {
        return Err(format!("{label}: expected a regular .jx file"));
    }
    if opt.write && fs::symlink_metadata(path).map_err(io_error)?.is_symlink() {
        return Err(format!("{label}: refusing to replace a symlink"));
    }
    let original = fs::read_to_string(&actual).map_err(io_error)?;
    let report = |e: crate::lexer::Error| {
        let advice = match e.message.as_str() {
            "expected ';' or newline" => " (suggestion: separate statements with ';' or a newline)",
            "return needs an expression on the same line" => {
                " (suggestion: check the intended return value; not joined automatically)"
            }
            _ => "",
        };
        format!("{}{advice}", ModuleError::new(file, e))
    };
    let mut positions = Vec::new();
    let migrated = if opt.migrate && (original.contains("===") || original.contains("!==")) {
        Some(layout::migrate_equality(&original, &mut positions).map_err(report)?)
    } else {
        None
    };
    let source = migrated.as_deref().unwrap_or(&original);
    let parsed = Parsed::new(source).map_err(report)?;
    let mut out = io::stdout().lock();
    if opt.types {
        let hints = ModuleGraph::from_file_text(&actual, file, source).and_then(|mut graph| {
            inheritance::link_graph(&mut graph)?;
            native::type_hints(&graph)
        });
        match hints {
            Ok(hints) if hints.is_empty() => {
                writeln!(out, "{label}: no inferred types to show").map_err(io_error)?
            }
            Ok(hints) => {
                for (pos, hint) in hints {
                    writeln!(
                        out,
                        "{label}:{pos}: type (strict AOT, display only): {hint}"
                    )
                    .map_err(io_error)?;
                }
            }
            Err(e) => writeln!(out, "types unavailable: {e}").map_err(io_error)?,
        }
        if !opt.fix && !opt.migrate {
            return out.flush().map_err(io_error);
        }
    }
    let mut plan = checked_plan(&parsed, source, &opt, file)?;
    for pos in positions {
        let reasons = plan.reasons.entry(pos.line).or_default();
        let reason = "migrate: use == or != for strict comparison";
        if !reasons.contains(&reason) {
            reasons.push(reason);
        }
    }
    for (pos, hint) in &plan.suggestions {
        writeln!(out, "{label}:{pos}: suggestion only: {hint}").map_err(io_error)?;
    }
    let selected = select(
        &label,
        &original,
        &plan,
        &opt,
        &mut io::stdin().lock(),
        &mut out,
    )
    .map_err(io_error)?;
    let Some(text) = selected else {
        return Ok(());
    };
    if text == original {
        writeln!(out, "{label}: no changes").map_err(io_error)?;
    } else if opt.write {
        if text != plan.text {
            validate(&parsed, &text, file, None)?;
        }
        out.flush().map_err(io_error)?;
        save::replace(path, &original, &text).map_err(io_error)?;
        writeln!(out, "{label}: written").map_err(io_error)?;
    } else {
        writeln!(out, "{label}: preview only (use --write to apply)").map_err(io_error)?;
    }
    out.flush().map_err(io_error)
}

// Split like the lexer, retaining the exact separator and the last empty
// line. The latter matters if the last edit removes an isolated semicolon.
fn lines(mut text: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut done = false;
    std::iter::from_fn(move || {
        if done {
            return None;
        }
        let Some(i) = text.find(line_break) else {
            done = true;
            return Some((text, ""));
        };
        let (line, rest) = text.split_at(i);
        let len = if rest.starts_with("\r\n") {
            2
        } else {
            rest.chars().next().unwrap().len_utf8()
        };
        let (sep, next) = rest.split_at(len);
        text = next;
        Some((line, sep))
    })
}

fn select(
    label: &str,
    original: &str,
    plan: &Plan,
    opt: &Options,
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> io::Result<Option<String>> {
    let mut result = String::new();
    let mut ask = opt.interactive;
    let mut new = lines(&plan.text);
    for (i, (old, sep)) in lines(original).enumerate() {
        let Some((proposed, ending)) = new.next().filter(|(_, s)| *s == sep) else {
            return Err(io::Error::other("unexpected change to line breaks"));
        };
        let mut selected = proposed;
        if old != proposed {
            let line = i + 1;
            let col = 1 + old
                .chars()
                .zip(proposed.chars())
                .take_while(|(x, y)| x == y)
                .count();
            let mut reasons = plan.reasons.get(&line).cloned().unwrap_or_default();
            if reasons.is_empty()
                || old
                    .chars()
                    .filter(|c| c.is_whitespace())
                    .ne(proposed.chars().filter(|c| c.is_whitespace()))
            {
                reasons.push("format: spacing and indentation");
            }
            writeln!(
                out,
                "{label}:{line}:{col}: {}\n- {old:?}\n+ {proposed:?}",
                reasons.join("; ")
            )?;
            while ask {
                write!(out, "Select this line? [y/N/a/q] ")?;
                out.flush()?;
                let mut answer = String::new();
                let eof = input.read_line(&mut answer)? == 0;
                if eof || matches!(answer.trim(), "q" | "Q") {
                    writeln!(out, "cancelled; no changes written")?;
                    return Ok(None);
                }
                match answer.trim() {
                    "y" | "Y" => {
                        writeln!(out, "selected")?;
                        break;
                    }
                    "a" | "A" => {
                        writeln!(out, "selected this and remaining changes")?;
                        ask = false;
                    }
                    "" | "n" | "N" => {
                        writeln!(out, "skipped")?;
                        selected = old;
                        break;
                    }
                    _ => continue,
                }
            }
        }
        result.push_str(selected);
        result.push_str(ending);
    }
    if new.next().is_some() {
        return Err(io::Error::other("unexpected extra lines"));
    }
    Ok(Some(result))
}
