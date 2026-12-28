//! Interactive input and paged output for the JX REPL.
use crate::module::ModuleError;
use crate::tty::{self, Size};
use crate::vm::Vm;
use std::io::{self, BufRead, IsTerminal, Write};

mod help;

impl Size {
    fn page_height(self) -> usize {
        self.rows.saturating_sub(1).max(1) // Reserve a row for the status or prompt.
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    Char(char),
    Left,
    Right,
    Home,
    End,
    Backspace,
    Delete,
    Up,
    Down,
    PageUp,
    PageDown,
    Enter,
    Tab,
    Cancel,
    CtrlD,
    Eof,
    Ignore,
}

fn peek_byte(input: &mut impl BufRead) -> io::Result<Option<u8>> {
    loop {
        match input.fill_buf() {
            Ok(buf) => return Ok(buf.first().copied()),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

fn escape_key(input: &mut impl BufRead) -> io::Result<Key> {
    if !matches!(peek_byte(input)?, Some(b'[' | b'O')) {
        return Ok(Key::Ignore); // Leave the next ordinary key untouched after Escape.
    }
    input.consume(1);
    let mut params = [0; 8];
    let mut len = 0;
    // CSI/SS3: parameters and intermediates, followed by a final byte.
    while let Some(byte @ 0x20..=0x3f) = peek_byte(input)? {
        input.consume(1);
        if let Some(slot) = params.get_mut(len) {
            *slot = byte;
        }
        len = (len + 1).min(params.len() + 1);
    }
    let Some(final_byte @ 0x40..=0x7e) = peek_byte(input)? else {
        return Ok(Key::Ignore);
    };
    input.consume(1);
    let Some(params) = params.get(..len) else {
        return Ok(Key::Ignore);
    };
    Ok(match (params, final_byte) {
        ([], b'A') => Key::Up,
        ([], b'B') => Key::Down,
        ([], b'C') => Key::Right,
        ([], b'D') => Key::Left,
        ([], b'H') | (b"1" | b"7", b'~') => Key::Home,
        ([], b'F') | (b"4" | b"8", b'~') => Key::End,
        (b"3", b'~') => Key::Delete,
        (b"5", b'~') => Key::PageUp,
        (b"6", b'~') => Key::PageDown,
        _ => Key::Ignore,
    })
}

fn read_key(input: &mut impl BufRead) -> io::Result<Key> {
    let Some(first) = peek_byte(input)? else {
        return Ok(Key::Eof);
    };
    input.consume(1);
    Ok(match first {
        0x1b => return escape_key(input),
        b'\r' | b'\n' => Key::Enter,
        0x03 => Key::Cancel,
        0x04 => Key::CtrlD,
        0x01 => Key::Home,
        0x05 => Key::End,
        0x08 | 0x7f => Key::Backspace,
        b'\t' => Key::Tab,
        b' '..=b'~' => Key::Char(char::from(first)),
        0xc2..=0xf4 => {
            let len = match first {
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                _ => 4,
            };
            let mut bytes = [first, 0, 0, 0];
            for slot in &mut bytes[1..len] {
                let Some(byte @ 0x80..=0xbf) = peek_byte(input)? else {
                    return Ok(Key::Ignore);
                };
                *slot = byte;
                input.consume(1);
            }
            match std::str::from_utf8(&bytes[..len]) {
                Ok(text) => match text.chars().next() {
                    Some(ch) if !ch.is_control() => Key::Char(ch),
                    _ => Key::Ignore,
                },
                Err(_) => Key::Ignore,
            }
        }
        _ => Key::Ignore,
    })
}

// Cell widths for common wide and combining characters; editing itself uses
// Unicode scalar boundaries, regardless of the terminal's glyph widths.
fn cell_width(ch: char) -> usize {
    match ch {
        '\u{0300}'..='\u{036f}' | '\u{200d}' | '\u{fe00}'..='\u{fe0f}' => 0,
        '\u{1100}'..='\u{115f}'
        | '\u{2329}'..='\u{232a}'
        | '\u{2e80}'..='\u{a4cf}'
        | '\u{ac00}'..='\u{d7a3}'
        | '\u{f900}'..='\u{faff}'
        | '\u{fe10}'..='\u{fe19}'
        | '\u{fe30}'..='\u{fe6f}'
        | '\u{ff01}'..='\u{ff60}'
        | '\u{ffe0}'..='\u{ffe6}'
        | '\u{1f300}'..='\u{1faff}'
        | '\u{20000}'..='\u{3fffd}' => 2,
        _ => 1,
    }
}

#[derive(Default)]
struct Edit {
    text: String,
    cursor: usize, // Byte offset at a UTF-8 boundary.
}

#[derive(Default)]
struct LineEditor {
    edit: Edit,
    history: Vec<String>,
    // Some only while browsing; `draft` holds the original text and cursor.
    index: Option<usize>,
    draft: Edit,
    // The previous key was a Tab that completed nothing: a second one lists.
    tabbed: bool,
    color: bool,
    // A parameter hint is shown on the line under the prompt.
    hinted: bool,
    // Predicted text shown dimmed after a cursor at the end of the line.
    ghost: String,
}

/// What a Tab press did to the line.
#[derive(Debug, PartialEq, Eq)]
enum Tab {
    Inserted,
    Ambiguous,
    List(Vec<String>),
    None,
}

// jx-lsp token types to SGR colours: keyword, type, function, variable,
// property, string, number, comment, operator.
const COLORS: [&str; 9] = ["35", "36", "34", "", "", "32", "33", "90", ""];

/// The start of `text` that fits in `width` cells.
fn fit(text: &str, width: usize) -> &str {
    let mut cells = 0;
    let end = text.char_indices().find(|&(_, ch)| {
        cells += if ch == '\t' { 8 } else { cell_width(ch) };
        cells > width
    });
    &text[..end.map_or(text.len(), |(i, _)| i)]
}

fn identifier(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '$'
}

/// NO_COLOR (https://no-color.org) disables colour when set and not empty.
fn color_enabled() -> bool {
    std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
}

impl LineEditor {
    fn navigate(&mut self, delta: isize) {
        let end = self.history.len();
        let index = self.index.unwrap_or(end);
        let next = index.saturating_add_signed(delta).min(end);
        if next == index {
            return;
        }
        if next == end {
            self.index = None;
            self.edit = std::mem::take(&mut self.draft);
        } else {
            if self.index.is_none() {
                self.draft = std::mem::take(&mut self.edit);
            }
            self.index = Some(next);
            self.edit.text.clone_from(&self.history[next]);
            self.edit.cursor = self.edit.text.len();
        }
    }

    fn clear(&mut self) -> String {
        self.index = None;
        self.draft = Edit::default();
        std::mem::take(&mut self.edit).text
    }

    fn submit(&mut self) -> String {
        let mut text = self.clear();
        if !text.trim().is_empty() && self.history.last() != Some(&text) {
            self.history.push(text.clone());
        }
        text.push('\n');
        text
    }

    fn apply(&mut self, key: Key, page: usize) {
        let Edit { text, cursor } = &mut self.edit;
        match key {
            Key::Char(ch) => {
                text.insert(*cursor, ch);
                *cursor += ch.len_utf8();
            }
            Key::Left | Key::Backspace => {
                if let Some((prev, _)) = text[..*cursor].char_indices().next_back() {
                    if key == Key::Backspace {
                        text.drain(prev..*cursor);
                    }
                    *cursor = prev;
                }
            }
            Key::Right | Key::Delete | Key::CtrlD => {
                if let Some(ch) = text[*cursor..].chars().next() {
                    if key == Key::Right {
                        *cursor += ch.len_utf8();
                    } else {
                        text.remove(*cursor);
                    }
                }
            }
            Key::Home => *cursor = 0,
            Key::End => *cursor = text.len(),
            Key::Up => self.navigate(-1),
            Key::Down => self.navigate(1),
            Key::PageUp => self.navigate(-(page as isize)),
            Key::PageDown => self.navigate(page as isize),
            _ => {}
        }
    }

    /// Complete the word before the cursor. `context` is the session and any
    /// unfinished multiline input that precedes this line.
    fn tab(&mut self, context: &str) -> Tab {
        let Edit { text, cursor } = &self.edit;
        let before = &text[..*cursor];
        if before.trim().is_empty() {
            self.tabbed = false;
            self.apply(Key::Char('\t'), 1);
            return Tab::Inserted;
        }
        let start = before
            .char_indices()
            .rev()
            .take_while(|&(_, ch)| identifier(ch))
            .last()
            .map_or(*cursor, |(i, _)| i);
        let mut prefix = before[start..].to_owned();
        let source = format!("{context}{text}");
        let at = context.len() + *cursor;
        let names: Vec<String> =
            if let Some((typed, modules)) = crate::lsp::assist::modules(&source, at) {
                prefix = typed;
                modules
            } else if crate::lsp::assist::in_literal(&source, at) {
                // No other names inside a string or comment, even an open one.
                vec![]
            } else {
                crate::lsp::assist::complete(&source, at)
                    .into_iter()
                    .filter(|n| n.starts_with(&prefix))
                    .collect()
            };
        let Some(first) = names.first() else {
            self.tabbed = false;
            return Tab::None;
        };
        let common = names.iter().fold(first.as_str(), |common, name| {
            let n = common
                .char_indices()
                .zip(name.chars())
                .find(|((_, a), b)| a != b)
                .map_or(common.len().min(name.len()), |((i, _), _)| i);
            &common[..n]
        });
        if common.len() > prefix.len() {
            let rest = common[prefix.len()..].to_string();
            for ch in rest.chars() {
                self.apply(Key::Char(ch), 1);
            }
            self.tabbed = false;
            return Tab::Inserted;
        }
        if names.len() == 1 {
            self.tabbed = false;
            return Tab::None;
        }
        if std::mem::replace(&mut self.tabbed, true) {
            self.tabbed = false;
            return Tab::List(names);
        }
        Tab::Ambiguous
    }

    /// Suggest names for the word being typed and predict the rest of the
    /// line. A prediction needs colour to look different from typed text.
    fn suggest(&mut self, context: &str, fresh: bool) -> Vec<String> {
        self.ghost.clear();
        let Edit { text, cursor } = &self.edit;
        let at_end = *cursor == text.len() && self.color;
        if text.trim().is_empty() {
            return vec![];
        }
        // REPL commands are not JX and never continue the previous input.
        if fresh && text.starts_with('.') {
            if at_end
                && let Some(command) = [".exit", ".help"]
                    .iter()
                    .find(|c| c.starts_with(text.as_str()))
            {
                self.ghost = command[text.len()..].into();
            }
            return vec![];
        }
        let source = format!("{context}{text}");
        let at = context.len() + cursor;
        if let Some((typed, mut names)) = crate::lsp::assist::modules(&source, at) {
            names.retain(|name| *name != typed);
            return names;
        }
        if crate::lsp::assist::in_literal(&source, at) {
            return vec![];
        }
        if at_end {
            let recalled = self.history.iter().rev().find_map(|line| {
                line.strip_prefix(text.as_str())
                    .filter(|rest| !rest.is_empty())
            });
            self.ghost = match recalled {
                Some(rest) => rest.into(),
                None => crate::lsp::assist::predict(&source).unwrap_or_default(),
            };
        }
        let mut names = crate::lsp::assist::matching(&source, at);
        // The word is already complete.
        if let [name] = names.as_slice()
            && text[..*cursor].ends_with(name.as_str())
        {
            names.clear();
        }
        names
    }

    fn accept(&mut self) {
        self.edit.text.push_str(&std::mem::take(&mut self.ghost));
        self.edit.cursor = self.edit.text.len();
    }

    /// The visible part of the line, coloured when enabled. `pending` is the
    /// unfinished multiline input, so strings and comments span lines.
    fn render(&self, pending: &str, width: usize) -> (String, usize) {
        let (start, end, before) = self.view_range(width);
        let text = &self.edit.text;
        let spans = if self.color {
            crate::lsp::assist::colors(&format!("{pending}{text}"))
        } else {
            vec![]
        };
        let mut out = String::new();
        let mut current = "";
        for (i, ch) in text[start..end].char_indices() {
            let at = pending.len() + start + i;
            let code = spans
                .iter()
                .find(|&&(s, e, _)| s <= at && at < e)
                .map_or("", |&(_, _, c)| COLORS[usize::from(c)]);
            if code != current {
                out.push_str(if code.is_empty() { "\x1b[0m" } else { "\x1b[" });
                if !code.is_empty() {
                    out.push_str(code);
                    out.push('m');
                }
                current = code;
            }
            if ch == '\t' {
                out.push_str("    ");
            } else {
                out.push(ch);
            }
        }
        if !current.is_empty() {
            out.push_str("\x1b[0m");
        }
        (out, before)
    }

    #[cfg(test)]
    fn view(&self, width: usize) -> (&str, usize) {
        let (start, end, before) = self.view_range(width);
        (&self.edit.text[start..end], before)
    }

    fn view_range(&self, width: usize) -> (usize, usize, usize) {
        let Edit { text, cursor } = &self.edit;
        let width_of = |ch| if ch == '\t' { 4 } else { cell_width(ch) };
        let mut start = *cursor;
        let mut before = 0;
        for (idx, ch) in text[..*cursor].char_indices().rev() {
            if before + width_of(ch) > width {
                break;
            }
            before += width_of(ch);
            start = idx;
        }
        let mut end = *cursor;
        let mut cells = before;
        for ch in text[*cursor..].chars() {
            if cells + width_of(ch) > width {
                break;
            }
            cells += width_of(ch);
            end += ch.len_utf8();
        }
        (start, end, before)
    }

    fn redraw(
        &mut self,
        prompt: &str,
        pending: &str,
        hint: Option<&str>,
        cols: usize,
        output: &mut impl Write,
    ) -> io::Result<()> {
        // Use a horizontal viewport rather than letting a long line wrap. The
        // final column stays unused, avoiding the terminal's pending autowrap.
        let width = cols.saturating_sub(1);
        let prompt = &prompt[..prompt.len().min(width)];
        let (visible, before) = self.render(pending, width - prompt.len());
        write!(output, "\r\x1b[2K{prompt}{visible}")?;
        if !self.ghost.is_empty() {
            let shown = fit(&self.ghost, width - prompt.len() - before);
            write!(output, "\x1b[90m{shown}\x1b[0m")?;
        }
        // The hint occupies the next row; clear it once there is none.
        if let Some(hint) = hint {
            let shown = fit(hint, width);
            let (dim, reset) = if self.color {
                ("\x1b[90m", "\x1b[0m")
            } else {
                ("", "")
            };
            write!(output, "\r\n\x1b[2K{dim}{shown}{reset}\x1b[1A")?;
            self.hinted = true;
        } else if std::mem::take(&mut self.hinted) {
            write!(output, "\r\n\x1b[2K\x1b[1A")?;
        }
        write!(output, "\r")?;
        let cursor = prompt.len() + before;
        if cursor != 0 {
            write!(output, "\x1b[{cursor}C")?;
        }
        output.flush()
    }

    fn read_line(
        &mut self,
        term: &tty::Terminal,
        prompt: &str,
        (session, pending): (&str, &str),
        input: &mut impl BufRead,
        output: &mut impl Write,
    ) -> io::Result<Line> {
        let _raw = term.raw()?;
        loop {
            let size = term.size();
            let context = format!("{session}{pending}");
            let names = self.suggest(&context, pending.is_empty());
            let Edit { text, cursor } = &self.edit;
            let hint = help::hint(&context, text, *cursor, &names, size.cols.saturating_sub(1));
            self.redraw(prompt, pending, hint.as_deref(), size.cols, output)?;
            let key = read_key(input)?;
            // The cursor is where the prediction starts.
            if !self.ghost.is_empty() {
                output.write_all(b"\x1b[K")?;
            }
            if key != Key::Tab {
                self.tabbed = false;
            }
            match key {
                Key::Tab => match self.tab(&context) {
                    Tab::List(names) => {
                        output.write_all(b"\r\n\x1b[2K")?;
                        self.hinted = false;
                        output.write_all(columns(&names, size.cols).as_bytes())?;
                    }
                    Tab::None | Tab::Ambiguous => output.write_all(b"\x07")?,
                    Tab::Inserted => {}
                },
                // Moving down also clears a parameter hint on the next row.
                Key::Enter => {
                    self.hinted = false;
                    output.write_all(b"\r\n\x1b[2K")?;
                    output.flush()?;
                    return Ok(Line::Submit(self.submit()));
                }
                Key::Cancel => {
                    self.clear();
                    self.hinted = false;
                    output.write_all(b"\r\x1b[2K^C\r\n\x1b[2K")?;
                    output.flush()?;
                    return Ok(Line::Cancel);
                }
                Key::Eof | Key::CtrlD if self.edit.text.is_empty() => {
                    self.hinted = false;
                    output.write_all(b"\r\n\x1b[2K")?;
                    output.flush()?;
                    return Ok(Line::Eof);
                }
                Key::Eof => return Ok(Line::Eof),
                Key::Right if !self.ghost.is_empty() => self.accept(),
                key => self.apply(key, size.page_height()),
            }
        }
    }
}

enum Line {
    Submit(String),
    Cancel,
    Eof,
}

/// Candidates in columns, row by row, each line ending in CR LF for raw mode.
fn columns(names: &[String], cols: usize) -> String {
    let width = names.iter().map(|n| n.chars().count()).max().unwrap_or(0) + 2;
    let per_row = (cols.saturating_sub(1) / width).max(1);
    let mut out = String::new();
    for row in names.chunks(per_row) {
        for name in row {
            out.push_str(&format!("{name:width$}"));
        }
        let trimmed = out.trim_end_matches(' ').len();
        out.truncate(trimmed);
        out.push_str("\r\n");
    }
    out
}

fn display_rows(text: &str, cols: usize) -> Vec<String> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let mut row = String::new();
        let mut cells = 0;
        for ch in line.chars() {
            let (ch, repeat) = match ch {
                '\t' => (' ', 8 - cells % 8),
                ch if ch.is_control() => ('\u{fffd}', 1),
                ch => (ch, 1),
            };
            let (ch, width) = match cell_width(ch) {
                width if width <= cols => (ch, width),
                _ => ('\u{fffd}', 1), // A wide glyph cannot fit in a one-column terminal.
            };
            for _ in 0..repeat {
                if width != 0 && cells != 0 && cells + width > cols {
                    rows.push(std::mem::take(&mut row));
                    cells = 0;
                }
                row.push(ch);
                cells += width;
            }
        }
        rows.push(row);
    }
    rows
}

struct Pager {
    rows: Vec<String>,
    size: Size,
    top: usize,
}

impl Pager {
    fn new(text: &str, size: Size) -> Self {
        Self {
            rows: display_rows(text, size.cols),
            size,
            top: 0,
        }
    }

    fn page(&self) -> &[String] {
        &self.rows[self.top..(self.top + self.size.page_height()).min(self.rows.len())]
    }

    // Return false when the pager should close.
    fn navigate(&mut self, key: Key) -> bool {
        let height = self.size.page_height();
        let last = self.rows.len().saturating_sub(height);
        self.top = match key {
            Key::PageUp => self.top.saturating_sub(height),
            Key::PageDown | Key::Char(' ') => (self.top + height).min(last),
            Key::Up => self.top.saturating_sub(1),
            Key::Down => (self.top + 1).min(last),
            Key::Char('q') | Key::Cancel | Key::CtrlD | Key::Eof => return false,
            _ => self.top,
        };
        true
    }

    fn browse(&mut self, input: &mut impl BufRead, output: &mut impl Write) -> io::Result<()> {
        loop {
            output.write_all(b"\x1b[H\x1b[2J")?;
            for (i, row) in self.page().iter().enumerate() {
                if i > 0 {
                    output.write_all(b"\r\n")?;
                }
                output.write_all(row.as_bytes())?;
            }
            if self.size.rows > 1 {
                let status = format!(
                    "q quit | rows {}-{}/{}",
                    self.top + 1,
                    self.top + self.page().len(),
                    self.rows.len()
                );
                write!(
                    output,
                    "\r\n{}",
                    &status[..status.len().min(self.size.cols)]
                )?;
            }
            output.flush()?;
            if !self.navigate(read_key(input)?) {
                return Ok(());
            }
        }
    }

    fn show(
        text: &str,
        terminal: Option<&tty::Terminal>,
        input: &mut impl BufRead,
        output: &mut impl Write,
    ) -> io::Result<()> {
        if let Some(term) = terminal {
            let mut pager = Self::new(text, term.size());
            if pager.rows.len() > pager.size.page_height() {
                let _raw = term.raw()?;
                let screen = PagerScreen::enter(output)?;
                return pager.browse(input, screen.output);
            }
        }
        output.write_all(text.as_bytes())?;
        output.flush()
    }
}

struct PagerScreen<'a, W: Write> {
    output: &'a mut W,
}

impl<'a, W: Write> PagerScreen<'a, W> {
    fn enter(output: &'a mut W) -> io::Result<Self> {
        let screen = Self { output };
        screen.output.write_all(b"\x1b[?1049h")?;
        Ok(screen)
    }
}

impl<W: Write> Drop for PagerScreen<'_, W> {
    fn drop(&mut self) {
        let _ = self.output.write_all(b"\x1b[?1049l");
        let _ = self.output.flush();
    }
}

/// Corrections of a name in this submission. The error can also come from an
/// imported file or a function submitted earlier: leave those alone.
fn suggestions(error: &ModuleError, session: &str, source: &str) -> String {
    if error.source != "<repl>" {
        return String::new();
    }
    let pos = error.error.pos;
    let Some(line) = source.split_inclusive('\n').nth(pos.line - 1) else {
        return String::new();
    };
    let column = line
        .char_indices()
        .nth(pos.col - 1)
        .map_or(line.len(), |c| c.0);
    let message = error.error.message.as_str();
    let unknown = ["unknown function '", "unknown variable '"]
        .iter()
        .find_map(|start| message.strip_prefix(start)?.strip_suffix('\''));
    let found = match unknown {
        Some(name)
            if line[column..]
                .strip_prefix(name)
                .is_some_and(|rest| !rest.starts_with(identifier)) =>
        {
            let before: usize = source
                .split_inclusive('\n')
                .take(pos.line - 1)
                .map(str::len)
                .sum();
            let at = session.len() + before + column;
            let scope = crate::lsp::assist::in_scope(&format!("{session}{source}"), at);
            crate::suggest::names(name, scope)
        }
        Some(_) => vec![],
        None => crate::suggest::imports(error),
    };
    crate::suggest::lines(&found)
}

pub(crate) fn run() -> io::Result<()> {
    let base = std::env::current_dir()?;
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let interactive = input.is_terminal();
    let terminal = tty::Terminal::detect(&input, &output);
    let color = color_enabled();
    let mut editor = LineEditor {
        color,
        ..LineEditor::default()
    };
    let mut vm = Vm::default();
    let mut source = String::new();
    // Successful submissions, for completion of names defined earlier.
    let mut session = String::new();
    loop {
        let prompt = if source.is_empty() { "> " } else { "... " };
        let line = if let Some(term) = &terminal {
            editor.read_line(term, prompt, (&session, &source), &mut input, &mut output)?
        } else {
            if interactive {
                write!(output, "{prompt}")?;
                output.flush()?;
            }
            let mut line = String::new();
            if input.read_line(&mut line)? == 0 {
                Line::Eof
            } else {
                Line::Submit(line)
            }
        };
        let eof = match line {
            Line::Eof if source.is_empty() => break,
            Line::Eof => true,
            Line::Cancel => {
                source.clear();
                continue;
            }
            Line::Submit(line) => {
                if source.is_empty() {
                    match line.trim() {
                        ".exit" => break,
                        "?" => {
                            Pager::show(help::INDEX, terminal.as_ref(), &mut input, &mut output)?;
                            continue;
                        }
                        command
                            if command == ".help"
                                || command.starts_with(".help ")
                                || command.starts_with(".help\t") =>
                        {
                            let text = help::lookup(command[5..].trim(), &session);
                            Pager::show(&text, terminal.as_ref(), &mut input, &mut output)?;
                            continue;
                        }
                        _ => {}
                    }
                }
                source.push_str(&line);
                false
            }
        };
        let result = match vm.parse_submission(&source) {
            Err(e) if e.incomplete && !eof => continue,
            Err(e) => Err(ModuleError::new("<repl>", e)),
            Ok(program) if terminal.is_some() => {
                // Capture one submission so the pager can also scroll backwards.
                // VM output is UTF-8: it writes formatted JX values via writeln!.
                let mut text = Vec::new();
                let result = vm.execute_submission(program, "<repl>", &base, true, &mut text);
                crate::stdlib::tui::close();
                let text = std::str::from_utf8(&text).map_err(io::Error::other)?;
                Pager::show(text, terminal.as_ref(), &mut input, &mut output)?;
                result
            }
            Ok(program) => vm.execute_submission(program, "<repl>", &base, true, &mut output),
        };
        match result {
            Err(e) => {
                if color && io::stderr().is_terminal() {
                    eprintln!("\x1b[31m{e}\x1b[0m");
                } else {
                    eprintln!("{e}");
                }
                // Redirected sessions keep their exact output.
                if terminal.is_some() {
                    eprint!("{}", suggestions(&e, &session, &source));
                }
            }
            Ok(()) => session.push_str(&source),
        }
        if eof {
            break;
        }
        source.clear();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_text(editor: &mut LineEditor, text: &str) {
        for ch in text.chars() {
            editor.apply(Key::Char(ch), 3);
        }
    }

    #[test]
    fn tab_completes_keywords_session_names_and_members() {
        let mut editor = LineEditor::default();
        type_text(&mut editor, "pri");
        assert_eq!(editor.tab(""), Tab::Inserted);
        assert_eq!(editor.edit.text, "print");

        // The common prefix first, then a list on the second Tab.
        let session = "const total = 1\nconst totem = 2\n";
        let mut editor = LineEditor::default();
        type_text(&mut editor, "to");
        assert_eq!(editor.tab(session), Tab::Inserted);
        assert_eq!(editor.edit.text, "tot");
        assert_eq!(editor.tab(session), Tab::Ambiguous);
        assert_eq!(
            editor.tab(session),
            Tab::List(vec!["total".into(), "totem".into()])
        );

        let session = "class Counter(n = 0) { add(x) { n += x; return this } get() => n }\nconst c = Counter()\n";
        let mut editor = LineEditor::default();
        type_text(&mut editor, "c.ad");
        assert_eq!(editor.tab(session), Tab::Inserted);
        assert_eq!(editor.edit.text, "c.add");

        // Nothing matches inside a string, and only whitespace indents.
        let mut editor = LineEditor::default();
        type_text(&mut editor, "'pri");
        assert_eq!(editor.tab(""), Tab::None);
        let mut editor = LineEditor::default();
        type_text(&mut editor, "pri // x");
        editor.apply(Key::Home, 1);
        for _ in 0..3 {
            editor.apply(Key::Right, 1);
        }
        assert_eq!(editor.tab(""), Tab::Inserted);
        assert_eq!(editor.edit.text, "print // x");
        let mut editor = LineEditor::default();
        type_text(&mut editor, "  ");
        assert_eq!(editor.tab(""), Tab::Inserted);
        assert_eq!(editor.edit.text, "  \t");
    }

    #[test]
    fn tab_completes_the_module_in_an_import() {
        let mut editor = LineEditor {
            color: true,
            ..LineEditor::default()
        };
        type_text(&mut editor, "import { sqrt } from \"");
        assert_eq!(editor.suggest("", true).len(), 27);
        assert_eq!(editor.tab(""), Tab::Inserted);
        type_text(&mut editor, "ma");
        assert_eq!(editor.suggest("", true), ["std.math"]);
        assert_eq!(editor.tab(""), Tab::Inserted);
        assert_eq!(editor.edit.text, "import { sqrt } from \"std.math");
        assert!(editor.suggest("", true).is_empty());
        assert_eq!(editor.tab(""), Tab::None);
        // Only at the end of the path, and never in other strings.
        editor.apply(Key::Left, 1);
        assert_eq!(editor.tab(""), Tab::None);
        editor.clear();
        type_text(&mut editor, "print(\"std.");
        assert_eq!(editor.tab(""), Tab::None);
    }

    #[test]
    fn suggests_names_only_for_errors_in_this_submission() {
        let at = |message: &str, line, col| {
            ModuleError::new("<repl>", crate::lexer::Pos { line, col }.error(message))
        };
        let sqrt = "  Did you mean sqrt?  import { sqrt } from \"std.math\"\n";
        let error = at("unknown function 'sqr'", 1, 1);
        assert_eq!(suggestions(&error, "", "sqr(2.0)\n"), sqrt);
        // Defined by an earlier submission, whose text is not here.
        assert_eq!(suggestions(&error, "", "g()\n"), "");
        let mut other = at("unknown function 'sqr'", 1, 1);
        other.source = "lib.jx".into();
        assert_eq!(suggestions(&other, "", "sqr(2.0)\n"), "");
        // Names of the session, of this submission and of the enclosing block.
        let source = "fn f(count) {\n  const 甲 = 1; return cuont\n}\nprint(f(1))\n";
        let error = at("unknown variable 'cuont'", 2, 23);
        assert_eq!(suggestions(&error, "", source), "  Did you mean count?\n");
        let error = at("unknown variable 'totl'", 1, 7);
        assert_eq!(
            suggestions(&error, "const total = 1\n", "print(totl)\n"),
            "  Did you mean total?\n"
        );
        let error = at("module 'std.math' does not export 'sqr'", 1, 10);
        assert_eq!(
            suggestions(&error, "", "import { sqr } from \"std.math\"\n"),
            "  Did you mean sqrt?\n"
        );
    }

    #[test]
    fn suggests_while_typing_and_accepts_a_prediction() {
        let mut editor = LineEditor {
            color: true,
            history: vec!["print(total)".into()],
            ..LineEditor::default()
        };
        let session = "const total = 1\nconst totem = 2\n";
        type_text(&mut editor, "to");
        assert_eq!(editor.suggest(session, true), ["totem", "total"]);
        assert_eq!(editor.ghost, "tem");
        editor.accept();
        assert_eq!(
            (editor.edit.text.as_str(), editor.edit.cursor),
            ("totem", 5)
        );
        assert!(editor.suggest(session, true).is_empty() && editor.ghost.is_empty());
        editor.clear();
        type_text(&mut editor, "p");
        editor.suggest(session, true);
        assert_eq!(editor.ghost, "rint(total)");
        let mut out = vec![];
        editor.redraw("> ", "", None, 8, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(text, "\r\x1b[2K> p\x1b[90mrint\x1b[0m\r\x1b[3C");
        // Nothing in the middle of a line, inside a string or without colour.
        editor.apply(Key::Home, 1);
        editor.suggest(session, true);
        assert!(editor.ghost.is_empty());
        editor.clear();
        type_text(&mut editor, "'to");
        assert!(editor.suggest(session, true).is_empty() && editor.ghost.is_empty());
        editor.clear();
        type_text(&mut editor, ".e");
        assert!(editor.suggest(session, true).is_empty());
        assert_eq!(editor.ghost, "xit");
        editor.color = false;
        editor.suggest(session, true);
        assert!(editor.ghost.is_empty());
    }

    #[test]
    fn render_colours_tokens_only_when_enabled() {
        let mut editor = LineEditor::default();
        type_text(&mut editor, "let s = 'a' // n");
        assert_eq!(editor.render("", 80), ("let s = 'a' // n".into(), 16));
        editor.color = true;
        let (text, before) = editor.render("", 80);
        assert_eq!(before, 16);
        assert_eq!(
            text,
            "\x1b[35mlet\x1b[0m s = \x1b[32m'a'\x1b[0m \x1b[90m// n\x1b[0m"
        );
        // A string opened on an earlier line continues on this one.
        let mut editor = LineEditor {
            color: true,
            ..LineEditor::default()
        };
        type_text(&mut editor, "b`");
        let (text, _) = editor.render("const t = `a\n", 80);
        assert_eq!(text, "\x1b[32mb`\x1b[0m");
    }

    #[test]
    fn candidate_columns_fit_the_terminal_width() {
        let names: Vec<String> = ["alpha", "beta", "gamma", "delta"].map(String::from).into();
        assert_eq!(columns(&names, 16), "alpha  beta\r\ngamma  delta\r\n");
        assert_eq!(columns(&names, 4), "alpha\r\nbeta\r\ngamma\r\ndelta\r\n");
    }

    #[test]
    fn cursor_moves_and_clamps_with_home_and_end() {
        let mut editor = LineEditor::default();
        type_text(&mut editor, "abc");
        editor.apply(Key::Right, 3);
        assert_eq!(editor.edit.cursor, 3);
        editor.apply(Key::Left, 3);
        assert_eq!(editor.edit.cursor, 2);
        editor.apply(Key::Home, 3);
        editor.apply(Key::Left, 3);
        editor.apply(Key::Backspace, 3);
        assert_eq!(editor.edit.cursor, 0);
        editor.apply(Key::Right, 3);
        type_text(&mut editor, "X");
        assert_eq!(editor.edit.text, "aXbc");
        editor.apply(Key::End, 3);
        editor.apply(Key::Delete, 3);
        assert_eq!(editor.edit.cursor, 4);
        assert_eq!(editor.submit(), "aXbc\n");
    }

    #[test]
    fn edits_chinese_at_utf8_boundaries() {
        let mut editor = LineEditor::default();
        type_text(&mut editor, "a中文z");
        editor.apply(Key::Left, 3);
        editor.apply(Key::Left, 3);
        type_text(&mut editor, "字");
        assert_eq!(editor.edit.text, "a中字文z");
        assert_eq!(&editor.edit.text[..editor.edit.cursor], "a中字");
        assert_eq!(editor.view(4), ("中字", 4));
        editor.apply(Key::Delete, 3);
        editor.apply(Key::Backspace, 3);
        assert_eq!(editor.edit.text, "a中z");
        assert_eq!(editor.edit.cursor, "a中".len());
        editor.apply(Key::Left, 3);
        assert_eq!(editor.edit.cursor, 1);
        editor.apply(Key::Right, 3);
        assert_eq!(editor.edit.cursor, "a中".len());
    }

    #[test]
    fn history_restores_draft_and_cursor_without_changing_saved_entries() {
        let mut editor = LineEditor::default();
        editor.apply(Key::Up, 3);
        for line in ["one", "two", "two", " "] {
            type_text(&mut editor, line);
            editor.submit();
        }
        assert_eq!(editor.history, ["one", "two"]);
        type_text(&mut editor, "draft");
        editor.apply(Key::Left, 3);
        editor.apply(Key::Down, 3);
        assert_eq!(editor.edit.cursor, 4);
        editor.apply(Key::Up, 3);
        assert_eq!(editor.edit.text, "two");
        type_text(&mut editor, "!");
        editor.apply(Key::Up, 3);
        editor.apply(Key::Up, 3);
        assert_eq!(editor.edit.text, "one");
        editor.apply(Key::Down, 3);
        assert_eq!(editor.edit.text, "two");
        editor.apply(Key::Down, 3);
        assert_eq!(editor.edit.text, "draft");
        assert_eq!(editor.edit.cursor, 4);
    }

    #[test]
    fn history_pages_clamp_and_page_down_restores_draft() {
        let mut editor = LineEditor::default();
        for line in ["0", "1", "2", "3", "4", "5", "6"] {
            type_text(&mut editor, line);
            editor.submit();
        }
        type_text(&mut editor, "draft");
        let page = Size { rows: 4, cols: 80 }.page_height();
        for (key, expected) in [
            (Key::PageUp, "4"),
            (Key::PageUp, "1"),
            (Key::PageUp, "0"),
            (Key::PageDown, "3"),
            (Key::PageDown, "6"),
            (Key::PageDown, "draft"),
            (Key::PageDown, "draft"),
        ] {
            editor.apply(key, page);
            assert_eq!(editor.edit.text, expected);
        }
    }

    #[test]
    fn reads_terminal_keys_and_fragmented_utf8() {
        let bytes = b"\x1b[D\x1b[C\x1bOA\x1b[B\x1b[1~\x1bOF\x7f\x1b[3~\x1b[5~\x1b[6~";
        let mut stream = bytes.to_vec();
        stream.extend_from_slice("中🙂".as_bytes());
        stream.extend_from_slice(b"\xe4\r\x1b\x03\x04\x1b[99~q");
        let mut input = io::BufReader::with_capacity(1, stream.as_slice());
        for expected in [
            Key::Left,
            Key::Right,
            Key::Up,
            Key::Down,
            Key::Home,
            Key::End,
            Key::Backspace,
            Key::Delete,
            Key::PageUp,
            Key::PageDown,
            Key::Char('中'),
            Key::Char('🙂'),
            Key::Ignore,
            Key::Enter,
            Key::Ignore,
            Key::Cancel,
            Key::CtrlD,
            Key::Ignore,
            Key::Char('q'),
            Key::Eof,
        ] {
            assert_eq!(read_key(&mut input).unwrap(), expected);
        }
    }

    #[test]
    fn pager_wraps_long_lines_and_preserves_blank_rows() {
        assert!(display_rows("", 4).is_empty());
        assert_eq!(
            display_rows("12中文a\n\nlast!\n", 4),
            ["12中", "文a", "", "last", "!"]
        );
        assert_eq!(display_rows("界a\n", 2), ["界", "a"]);
        assert_eq!(display_rows("界a\n", 1), ["\u{fffd}", "a"]);
        assert_eq!(display_rows("a\r\nb\n", 4), ["a", "b"]);
        assert_eq!(display_rows("a\tb", 8), ["a       ", "b"]);
        let small = Pager::new("one", Size { rows: 1, cols: 80 });
        assert_eq!(small.page(), ["one"]);
    }

    #[test]
    fn pager_slices_scrolls_and_stops_on_quit() {
        let mut pager = Pager::new("0\n1\n2\n3\n4\n5\n6\n", Size { rows: 4, cols: 80 });
        assert_eq!(pager.page(), ["0", "1", "2"]);
        for (key, expected) in [
            (Key::Down, ["1", "2", "3"]),
            (Key::PageDown, ["4", "5", "6"]),
            (Key::Char(' '), ["4", "5", "6"]),
            (Key::Up, ["3", "4", "5"]),
            (Key::PageUp, ["0", "1", "2"]),
            (Key::Up, ["0", "1", "2"]),
        ] {
            assert!(pager.navigate(key));
            assert_eq!(pager.page(), expected);
        }
        assert!(!pager.navigate(Key::Eof));
        assert!(!pager.navigate(Key::Cancel));
        let mut keys = b" qtail".as_slice();
        let mut display = Vec::new();
        {
            let screen = PagerScreen::enter(&mut display).unwrap();
            pager.browse(&mut keys, screen.output).unwrap();
        }
        let display = String::from_utf8(display).unwrap();
        assert!(display.starts_with("\x1b[?1049h"));
        assert!(display.ends_with("\x1b[?1049l"));
        assert!(display.contains("0\r\n1\r\n2"));
        assert!(display.contains("3\r\n4\r\n5"));
        assert_eq!(keys, b"tail");
    }
}
