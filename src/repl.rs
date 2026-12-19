//! Interactive input and paged output for the JX REPL.
use crate::module::ModuleError;
use crate::vm::Vm;
use std::io::{self, BufRead, IsTerminal, Write};

const HELP: &str = concat!(
    "JX ",
    env!("CARGO_PKG_VERSION"),
    " REPL help\n",
    "\nSyntax\n",
    "  let n: i32 = 21;  const label = 'answer';\n",
    "  Types: i32 (int32), i64 (int64), f64 (float64), bool, string; annotations are optional.\n",
    "  Arrays: [1, 2], i32[] (dynamic), [i32; 2] (fixed), a[0], a.length.\n",
    "  Only arrays constrained as T[] support push(value) and pop().\n",
    "  Strings support .length, .slice(start, end), and .indexOf(text).\n",
    "  Use String(n) or `answer: ${n}`; string + needs two strings.\n",
    "  Operators: + - * / %, < <= > >=, == != (strict), !, and test ? yes : no.\n",
    "  Conditions and ! require bool. Updates: += -= *= /= %= and postfix ++ --.\n",
    "  Integers: 0b1010, 0o755, 0xFF_FF, 1_000. Bitwise (i32): & | ^ ~ << >> >>>.\n",
    "  Shifts: 0 to 31; >> sign-extends, >>> zero-fills. Updates: &= |= ^= <<= >>= >>>=.\n",
    "  fn twice(x: i32): i32 => x + x   (one expression, returned automatically)\n",
    "  function twice(x: i32): i32 { return x + x; }   (equivalent block form)\n",
    "  class User(name, age = 18, active = true)   User('Li', active: false)\n",
    "  class Counter(n = 0) { add(x = 1) { n += x; return this } get() => n }\n",
    "  Counter().add(2).get()   Use this.n when a parameter or local shadows n.\n",
    "  Functions, constructors and instance methods: positional first, then name: value.\n",
    "  class Double : Counter { override get() => 2 * super.get() }   Double(3).get()\n",
    "  : Base inherits constructor parameters; : Base(x, age: 1) passes arguments explicitly.\n",
    "  interface Speaker { speak(): string }   class Dog : Speaker { speak() => 'woof' }\n",
    "  class Cat : Speaker { speak() => 'meow' }   const group: Speaker[] = [Dog(), Cat()]\n",
    "  for member in group { print(member.speak()) }   Dispatch on the actual object.\n",
    "  class Engine(power: i32) { start() => power }\n",
    "  class Car(power: i32, ...Engine(power))   Car(200).start()  // 200\n",
    "  ...Engine(200) as front   Private component; resolve method conflicts explicitly.\n",
    "  fn add(a, b) => a + b   add(2, 3) or add('J', 'X')\n",
    "  The VM stays dynamic. Strict AOT infers supported function types per call.\n",
    "  struct Point { x: i32 }  fn point(x: i32 = 0): Point { return Point { x }; }\n",
    "  Dynamic objects: const obj = { label, n };  obj.extra = point();\n",
    "  const { x: value } = point();  let [a, b] = [1, 2];  [a, b] = [b, a];\n",
    "  Objects: const obj = { n }; obj.extra = 1; a missing property is undefined.\n",
    "  import { name } from \"./module\"; loads .jx relative to the starting directory.\n",
    "  import { min, max, isEven, isOdd } from \"std.math\"  // isOdd(-3) is true\n",
    "  import { abs, clamp, floor, ceil, trunc, round, sqrt } from \"std.math\"\n",
    "  import { isNaN, isFinite, isInfinite, isNormal, isSubnormal, isNegativeZero } from \"std.math\"\n",
    "  import { isAscii, toUpper, toLower, codeAt, fromCode } from \"std.ascii\"\n",
    "  isAscii('JX') is true. ASCII codes: 0..127 inclusive. codeAt('JX', 0) is 74.\n",
    "  JSON.parse(text), JSON.stringify(value)  // dynamic JSON in the VM\n",
    "  import { find, split, replaceAll } from \"std.string\"  // find('甲乙', '乙') is 1\n",
    "  import { Map, Set, Queue, Stack, Vector } from \"std.collections\"  // const v = Vector<i32>()\n",
    "  HashMap and HashSet are aliases for Map and Set. Both preserve insertion order.\n",
    "  import { isValidUtf8, readU16BE, toU32LE } from \"std.bytes\"  // readU16BE([1, 2], 0) is 258\n",
    "  import { buffer, borrowRead, borrowWrite, read, write, release, close, tryClose, state } from \"std.resource\"\n",
    "  close(b) stops new leases. tryClose(b) leaves a busy buffer unchanged.\n",
    "  import { transfer, tryTransfer } from \"std.resource\"\n",
    "  transfer(b) moves an idle buffer. tryTransfer(b) returns b unchanged on rejection.\n",
    "  import { slot, submit, pending, receive, cancel, status, shutdown } from \"std.task\"\n",
    "  const q = slot(); const t = submit(q, b); print(status(t)); // synchronous, one pending buffer\n",
    "  import { startScan, startMap, requestStop, join, joined, resultBuffer } from \"std.task\"\n",
    "  parallel all { const w = startScan(q); print(join(w)); } // checked prefix sums on a worker\n",
    "  fn twice(x:i32):i32 => x*2; parallel { const w = startMap(q, twice); print(join(w)); }\n",
    "  startMap/planMap: closed i32 helpers, const locals and if/return; 64 expanded nodes, 8 call levels.\n",
    "  import { planScan, planReadScan, planMap, after, afterBoth, afterEither, runPlan } from \"std.task\"\n",
    "  planReadScan(buffer) borrows until confirmed join; the result uses separate storage.\n",
    "  import { planRangeScan, planWriteMap } from \"std.task\"\n",
    "  planRangeScan(buffer, lo, hi) scans [lo, hi); only reads may overlap.\n",
    "  planWriteMap(buffer, lo, hi, fn) stages [lo, hi); last range join applies successful writes.\n",
    "  parallel { const a = planScan(q); const b = planScan(r); after(b, a); runPlan(); }\n",
    "  import { joinFor, setDeadline, cancelGroup } from \"std.task\" // milliseconds; timeout does not cancel\n",
    "  Rename a live import with { name as alias }. Export fn, function, class, interface, struct, const or let.\n",
    "  A newline can end an import or a simple statement. Keep ; between statements on one line.\n",
    "  Control flow: if/else, while, do { ... } while (test); for, break, continue.\n",
    "  With braces you can omit parentheses: if ok { ... }  while n > 0 { ... }\n",
    "  for item in items { ... }  for n, i in 10..13 { print(i, n) }  (10, 11, 12)\n",
    "  Arrays, strings (Unicode scalars), i32 ranges: value first, optional index from 0.\n",
    "  for {x, y: height}, i in points { ... }  fn sum([a, b]) => a + b\n",
    "  switch (x) { case 1: print(x); break; default: print(0); } (falls through without break)\n",
    "  Comments: // to end of line or /* block comment */.\n",
    "  In your shell: jx check FILE.jx --explain inspects aliases without running.\n",
    "  Scoped borrow: { let x=1; const p=&x; raw p[0]++; print(x) }\n",
    "  In your shell: jx fmt FILE.jx previews changes; --write applies them.\n",
    "  Use jx fmt --help for --interactive, --fix, --types, --migrate and --all.\n",
    "  print(label, twice(n)) or console.log(label, twice(n)).\n",
    "  A bare expression displays its value. Bindings persist in this session.\n",
    "\nREPL manual\n",
    "  Enter submits a line. The ... prompt asks for more lines to finish it.\n",
    "  At the > prompt, ? or .help opens this manual; .exit quits.\n",
    "  Redirected input has no interactive editor; redirected output is not paged.\n",
    "\nKeyboard shortcuts\n",
    "  Left/Right move the cursor; Home/End jump to the start/end of the line.\n",
    "  Backspace/Delete remove the previous/next character.\n",
    "  Up/Down browse submitted lines, then return to your draft.\n",
    "  PageUp/PageDown move through history one screenful at a time.\n",
    "  Ctrl+C cancels input, including unfinished multiline input.\n",
    "  Ctrl+D exits input on an empty line, or deletes the next character.\n",
    "\nPager (help and long results)\n",
    "  PageUp/PageDown move a page; Space moves forward a page.\n",
    "  Up/Down scroll one row; q (or Ctrl+C) returns to the prompt.\n",
);

#[derive(Clone, Copy)]
struct Size {
    rows: usize,
    cols: usize,
}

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
        b'\t' | b' '..=b'~' => Key::Char(char::from(first)),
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

    fn view(&self, width: usize) -> (&str, usize) {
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
        (&text[start..end], before)
    }

    fn redraw(&self, prompt: &str, cols: usize, output: &mut impl Write) -> io::Result<()> {
        // Use a horizontal viewport rather than letting a long line wrap. The
        // final column stays unused, avoiding the terminal's pending autowrap.
        let width = cols.saturating_sub(1);
        let prompt = &prompt[..prompt.len().min(width)];
        let (visible, before) = self.view(width - prompt.len());
        write!(
            output,
            "\r\x1b[2K{prompt}{}\r",
            visible.replace('\t', "    ")
        )?;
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
        input: &mut impl BufRead,
        output: &mut impl Write,
    ) -> io::Result<Line> {
        let _raw = term.raw()?;
        loop {
            let size = term.size();
            self.redraw(prompt, size.cols, output)?;
            match read_key(input)? {
                Key::Enter => {
                    output.write_all(b"\r\n")?;
                    output.flush()?;
                    return Ok(Line::Submit(self.submit()));
                }
                Key::Cancel => {
                    self.clear();
                    output.write_all(b"\r\x1b[2K^C\r\n")?;
                    output.flush()?;
                    return Ok(Line::Cancel);
                }
                Key::Eof | Key::CtrlD if self.edit.text.is_empty() => {
                    output.write_all(b"\r\n")?;
                    output.flush()?;
                    return Ok(Line::Eof);
                }
                Key::Eof => return Ok(Line::Eof),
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

pub(crate) fn run() -> io::Result<()> {
    let base = std::env::current_dir()?;
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let interactive = input.is_terminal();
    let terminal = tty::Terminal::detect(&input, &output);
    let mut editor = LineEditor::default();
    let mut vm = Vm::default();
    let mut source = String::new();
    loop {
        let prompt = if source.is_empty() { "> " } else { "... " };
        let line = if let Some(term) = &terminal {
            editor.read_line(term, prompt, &mut input, &mut output)?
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
                        "?" | ".help" => {
                            Pager::show(HELP, terminal.as_ref(), &mut input, &mut output)?;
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
                let text = std::str::from_utf8(&text).map_err(io::Error::other)?;
                Pager::show(text, terminal.as_ref(), &mut input, &mut output)?;
                result
            }
            Ok(program) => vm.execute_submission(program, "<repl>", &base, true, &mut output),
        };
        if let Err(e) = result {
            eprintln!("{e}");
        }
        if eof {
            break;
        }
        source.clear();
    }
    Ok(())
}

mod tty {
    use super::Size;
    use std::io::{self, StdinLock, StdoutLock};

    // The layouts and constants below are for the Linux x86-64 libc ABI.
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    mod linux {
        use super::*;
        use std::ffi::{c_int, c_ulong};
        use std::io::IsTerminal;
        use std::os::fd::{AsRawFd, RawFd};

        #[repr(C)]
        #[derive(Clone, Copy, Default)]
        struct Termios {
            iflag: u32,
            oflag: u32,
            cflag: u32,
            lflag: u32,
            line: u8,
            cc: [u8; 32],
            ispeed: u32,
            ospeed: u32,
        }

        #[repr(C)]
        #[derive(Default)]
        struct Winsize {
            row: u16,
            col: u16,
            xpixel: u16,
            ypixel: u16,
        }

        const TCSANOW: c_int = 0;
        const TIOCGWINSZ: c_ulong = 0x5413;
        const VTIME: usize = 5;
        const VMIN: usize = 6;

        unsafe extern "C" {
            fn tcgetattr(fd: c_int, settings: *mut Termios) -> c_int;
            fn tcsetattr(fd: c_int, action: c_int, settings: *const Termios) -> c_int;
            fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
        }

        pub(crate) struct RawMode {
            fd: RawFd,
            original: Termios,
        }

        impl RawMode {
            fn set(&self, settings: &Termios) -> io::Result<()> {
                loop {
                    // SAFETY: settings points to a live libc-layout termios. The REPL
                    // holds stdin's lock for the lifetime of the guard and its fd.
                    if unsafe { tcsetattr(self.fd, TCSANOW, settings) } == 0 {
                        return Ok(());
                    }
                    let err = io::Error::last_os_error();
                    if err.kind() != io::ErrorKind::Interrupted {
                        return Err(err);
                    }
                }
            }
        }

        impl Drop for RawMode {
            fn drop(&mut self) {
                let _ = self.set(&self.original);
            }
        }

        pub(crate) struct Terminal {
            input: RawFd,
            output: RawFd,
        }

        impl Terminal {
            pub(crate) fn detect(input: &StdinLock<'_>, output: &StdoutLock<'_>) -> Option<Self> {
                (input.is_terminal() && output.is_terminal()).then(|| Self {
                    input: input.as_raw_fd(),
                    output: output.as_raw_fd(),
                })
            }

            pub(crate) fn raw(&self) -> io::Result<RawMode> {
                let mut original = Termios::default();
                loop {
                    // SAFETY: original is a writable libc-layout termios; tcgetattr
                    // returns an error if the REPL's stdin fd is no longer a tty.
                    if unsafe { tcgetattr(self.input, &mut original) } == 0 {
                        break;
                    }
                    let err = io::Error::last_os_error();
                    if err.kind() != io::ErrorKind::Interrupted {
                        return Err(err);
                    }
                }
                // Linux cfmakeraw flags. Handle Ctrl+C/Ctrl+D in the editor rather
                // than letting the line discipline signal/consume those bytes.
                let mut raw = original;
                raw.iflag &= !0o2753; // IGNBRK | BRKINT | PARMRK | ISTRIP | INLCR | IGNCR | ICRNL | IXON
                raw.oflag &= !0o1; // OPOST
                raw.lflag &= !0o100113; // ECHO | ECHONL | ICANON | ISIG | IEXTEN
                raw.cflag = (raw.cflag & !0o460) | 0o60; // Clear CSIZE | PARENB, set CS8.
                raw.cc[VMIN] = 1;
                raw.cc[VTIME] = 0;
                let guard = RawMode {
                    fd: self.input,
                    original,
                };
                guard.set(&raw)?;
                Ok(guard)
            }

            pub(crate) fn size(&self) -> Size {
                let mut size = Winsize::default();
                // SAFETY: TIOCGWINSZ takes a pointer to a writable winsize, and
                // output is the fd of the REPL's locked stdout.
                if unsafe { ioctl(self.output, TIOCGWINSZ, &mut size as *mut Winsize) } == 0
                    && size.row != 0
                    && size.col != 0
                {
                    Size {
                        rows: size.row.into(),
                        cols: size.col.into(),
                    }
                } else {
                    Size { rows: 24, cols: 80 }
                }
            }
        }
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) use linux::Terminal;

    #[cfg(not(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    )))]
    pub(super) enum Terminal {}

    #[cfg(not(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    )))]
    impl Terminal {
        pub(super) fn detect(_: &StdinLock<'_>, _: &StdoutLock<'_>) -> Option<Self> {
            None
        }

        pub(super) fn raw(&self) -> io::Result<Self> {
            match *self {}
        }

        pub(super) fn size(&self) -> Size {
            match *self {}
        }
    }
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
