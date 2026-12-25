//! `jx build --check-report=FILE`: which array bounds checks were removed from
//! the program, which others are redundant, and why the rest stay.
use super::ir::{self, bounds};
use crate::diagnostic::write_quoted;
use crate::module::ModuleGraph;
use std::fmt::Write;

pub(super) struct Check {
    source: String,
    pos: crate::lexer::Pos,
    write: bool,
    verdict: bounds::Verdict,
    removed: bool,
}

/// Source files only, as in the trust boundary: a standard module is part of
/// the runtime.
pub(super) fn collect(graph: &ModuleGraph, program: &ir::Program<'_>, removes: bool) -> Vec<Check> {
    let sites = bounds::program(program, removes);
    let mut out = Vec::new();
    for m in &graph.modules {
        if m.path.as_ref().is_some_and(|p| !p.is_absolute()) {
            continue;
        }
        let mine = sites.iter().filter(|s| s.source == m.source);
        out.extend(mine.map(|s| Check {
            source: s.source.to_owned(),
            pos: s.pos,
            write: s.write,
            verdict: s.verdict,
            removed: s.removed,
        }));
    }
    out
}

pub(super) fn render(source: &str, platform: &str, checks: &[Check]) -> String {
    let removed = checks.iter().filter(|c| c.removed).count();
    let redundant = checks.iter().filter(|c| c.verdict.redundant()).count();
    let mut out = String::from("{\n  \"version\": 1,\n  \"source\": ");
    write_quoted(&mut out, source).unwrap();
    out.push_str(",\n  \"platform\": ");
    write_quoted(&mut out, platform).unwrap();
    write!(
        out,
        ",\n  \"removed\": {removed},\n  \"kept\": {},\n  \"redundant\": {redundant},\n  \"checks\": [",
        checks.len() - removed
    )
    .unwrap();
    for (i, c) in checks.iter().enumerate() {
        out.push_str(if i > 0 { ",\n    " } else { "\n    " });
        out.push_str("{\"file\": ");
        write_quoted(&mut out, &c.source).unwrap();
        write!(
            out,
            ", \"line\": {}, \"column\": {}, \"access\": \"{}\", \"removed\": {}, \"redundant\": {}, \"reason\": \"{}\"}}",
            c.pos.line,
            c.pos.col,
            if c.write { "write" } else { "read" },
            c.removed,
            c.verdict.redundant(),
            c.verdict.text()
        )
        .unwrap();
    }
    out.push_str(if checks.is_empty() {
        "]\n}\n"
    } else {
        "\n  ]\n}\n"
    });
    out
}
