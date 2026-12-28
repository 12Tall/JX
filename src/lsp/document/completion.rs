use super::*;
use crate::stdlib::help::{self, Entry};
use std::collections::BTreeMap;

/// The LSP kind of a name, and its help if it is a standard export.
type Item = (u8, Option<(&'static str, &'static Entry)>);

#[derive(Default)]
struct Items(BTreeMap<String, Item>);

impl Items {
    fn add(&mut self, name: &str, kind: u8) {
        self.0.insert(name.to_owned(), (kind, None));
    }

    fn list(self) -> String {
        let items: Vec<_> = self
            .0
            .into_iter()
            .map(|(name, (kind, help))| {
                let help = help.map_or(String::new(), |(path, entry)| {
                    format!(
                        r#","detail":{},"documentation":{}"#,
                        quote(&entry.usage(path)),
                        quote(entry.text)
                    )
                });
                format!(r#"{{"label":{},"kind":{kind}{help}}}"#, quote(&name))
            })
            .collect();
        format!("[{}]", items.join(","))
    }

    fn standard(&mut self, module: &str) {
        for &(path, entries) in help::MODULES.iter().filter(|m| m.0 == module) {
            for entry in entries {
                // Classes start with a capital letter.
                let class = entry.name.starts_with(char::is_uppercase);
                let kind = if class { 7 } else { 3 };
                self.0
                    .insert(entry.name.to_owned(), (kind, Some((path, entry))));
            }
        }
    }
}

// Import lists are useful precisely when they are incomplete, before the
// parser can build a program. Use the compiler's registry for actual exports.
fn imports(tokens: &[Token], pos: Pos, names: &mut Items) -> Option<Items> {
    let mut i = 0;
    while i + 1 < tokens.len() {
        if spelling(&tokens[i]) != "import" || spelling(&tokens[i + 1]) != "{" {
            i += 1;
            continue;
        }
        let start = i + 1;
        let mut bound = vec![];
        i += 2;
        while i < tokens.len() && spelling(&tokens[i]) != "}" {
            if let Kind::Word(name) = &tokens[i].kind
                && name != "as"
                && tokens.get(i + 1).map(spelling) != Some("as")
            {
                names.add(name, 6);
                let original = match spelling(&tokens[i - 1]) {
                    "as" => spelling(&tokens[i - 2]),
                    _ => name,
                };
                bound.push((name, original));
            }
            i += 1;
        }
        // Describe imported functions by their original names.
        if let [from, module, ..] = tokens.get(i + 1..).unwrap_or(&[])
            && spelling(from) == "from"
            && let Kind::Text(module) = &module.kind
            && let Some((path, _)) = help::MODULES.iter().find(|m| m.0 == module)
        {
            for (name, original) in bound {
                let entry = help::find(path, original).map(|entry| (*path, entry));
                names.0.insert(name.clone(), (6, entry));
            }
        }
        if let Some(close) = tokens.get(i)
            && pos >= end(&tokens[start])
            && pos <= close.pos
            && tokens.get(i + 1).map(spelling) == Some("from")
            && let Some(Token {
                kind: Kind::Text(module),
                ..
            }) = tokens.get(i + 2)
            && module.starts_with("std.")
        {
            let mut exports = Items::default();
            exports.standard(module);
            return Some(exports);
        }
    }
    None
}

pub(crate) fn complete(
    source: &str,
    line: usize,
    character: usize,
    members: impl FnOnce(usize) -> Vec<(String, u8)>,
) -> Option<String> {
    let pos = Cursor::new(source).locate(line, character)?;
    Some(candidates(source, pos, members).list())
}

/// Completion candidates at `pos`, shared by jx-lsp and the REPL. `members`
/// receives the token index of the receiver before a '.'.
fn candidates(source: &str, pos: Pos, members: impl FnOnce(usize) -> Vec<(String, u8)>) -> Items {
    let mut tokens = editor_tokens(source);
    for token in &tokens {
        if token.pos < pos
            && pos < end(token)
            && (is_comment(token) || matches!(token.kind, Kind::Text(_) | Kind::Template { .. }))
        {
            return Items::default();
        }
    }
    tokens.retain(|token| !is_comment(token));
    let mut before = tokens.partition_point(|t| t.pos < pos);
    if before > 0
        && matches!(tokens[before - 1].kind, Kind::Word(_))
        && pos <= end(&tokens[before - 1])
    {
        before -= 1;
    }
    let mut items = Items::default();
    if before > 0 && matches!(spelling(&tokens[before - 1]), "." | "?.") {
        if before > 1 && spelling(&tokens[before - 2]) == "JSON" {
            items.standard("std.json");
        } else if before > 1 {
            for (name, kind) in members(before - 2) {
                items.add(&name, kind);
            }
        }
        return items;
    }
    if let Some(exports) = imports(&tokens, pos, &mut items) {
        return exports;
    }
    for word in KEYWORDS.split_whitespace() {
        items.add(word, 14);
    }
    for name in TYPES.split_whitespace() {
        items.add(name, 25);
    }
    items.add("JSON", 9);

    // Keep declarations from enclosing braces only. At file scope include
    // later declarations too, for forward references to functions and types.
    let mut scopes = vec![items];
    let mut params = Items::default();
    let mut in_params = false;
    for (i, token) in tokens.iter().enumerate() {
        if token.pos >= pos {
            break;
        }
        let word = spelling(token);
        match word {
            "(" if i >= 2
                && spelling(&tokens[i - 1]) == "catch"
                && spelling(&tokens[i - 2]) == "}" =>
            {
                in_params = true
            }
            "(" if i >= 2 && matches!(spelling(&tokens[i - 2]), "fn" | "function") => {
                in_params = true
            }
            ")" => in_params = false,
            "{" => scopes.push(std::mem::take(&mut params)),
            "}" if scopes.len() > 1 => {
                scopes.pop();
            }
            "=>" => params = Items::default(),
            _ => {}
        }
        if let Kind::Word(name) = &token.kind
            && i > 0
        {
            let prev = spelling(&tokens[i - 1]);
            if in_params && matches!(prev, "(" | "," | "...") {
                params.add(name, 6);
            } else if let Some((_, kind)) = declaration(prev) {
                scopes.last_mut().unwrap().add(name, kind);
            }
        }
    }
    let mut result = Items::default();
    let mut depth = 0usize;
    for pair in tokens.windows(2) {
        match spelling(&pair[0]) {
            "{" => depth += 1,
            "}" => depth = depth.saturating_sub(1),
            word if depth == 0 && pair[1].pos >= pos => {
                if let Some((_, kind)) = declaration(word)
                    && let Kind::Word(name) = &pair[1].kind
                {
                    result.add(name, kind);
                }
            }
            _ => {}
        }
    }
    for scope in scopes {
        result.0.extend(scope.0);
    }
    result
}

/// Candidate names at a byte offset, sorted, for the REPL.
pub(crate) fn names_at(
    source: &str,
    byte: usize,
    members: impl FnOnce(usize) -> Vec<(String, u8)>,
) -> Vec<String> {
    let mut cursor = Cursor::new(source);
    while cursor.byte < byte && cursor.step() {}
    candidates(source, cursor.pos, members)
        .0
        .into_keys()
        .collect()
}

/// The function name of the innermost call left open before `byte`, for the
/// REPL's parameter hint. Declarations such as `fn f(` are not calls.
pub(crate) fn call_at(source: &str, byte: usize) -> Option<String> {
    let mut cursor = Cursor::new(source);
    while cursor.byte < byte && cursor.step() {}
    let pos = cursor.pos;
    let tokens: Vec<_> = editor_tokens(source)
        .into_iter()
        .filter(|t| !is_comment(t) && t.pos < pos)
        .collect();
    let mut open: Vec<Option<String>> = vec![];
    for (i, token) in tokens.iter().enumerate() {
        match spelling(token) {
            "(" => {
                let callee = match tokens.get(i.wrapping_sub(1)).map(|t| &t.kind) {
                    Some(Kind::Word(name))
                        if i < 2 || !matches!(spelling(&tokens[i - 2]), "fn" | "function") =>
                    {
                        Some(name.clone())
                    }
                    _ => None,
                };
                open.push(callee);
            }
            ")" => {
                open.pop();
            }
            _ => {}
        }
    }
    open.pop().flatten()
}
