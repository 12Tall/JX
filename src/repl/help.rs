//! The REPL manual by topic, `.help NAME` lookup and the parameter hint.
//! Names come from the same code as jx-lsp hover and completion.
use super::fit;
use crate::stdlib::help as std_help;

macro_rules! head {
    () => {
        concat!("JX ", env!("CARGO_PKG_VERSION"), " REPL help\n")
    };
}
macro_rules! syntax {
    () => {
        concat!(
            "  let n: i32 = 21;  const label = 'answer';\n",
            "  Types: i32 (int32), i64 (int64), u64, f64 (float64), bool, string; annotations are optional.\n",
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
            "  Objects: const obj = { n }; obj.extra = 1; a missing property is null.\n",
            "  import { name } from \"./module\"; loads .jx relative to the starting directory.\n",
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
        )
    };
}
macro_rules! standard {
    () => {
        concat!(
            "  import { min, max, isEven, isOdd } from \"std.math\"  // isOdd(-3) is true\n",
            "  import { abs, clamp, floor, ceil, trunc, round, sqrt } from \"std.math\"\n",
            "  import { sin, cos, tan, asin, acos, atan, atan2 } from \"std.math\"\n",
            "  import { exp, exp2, expm1, log, ln, log2, log10, log1p } from \"std.math\"\n",
            "  import { isNaN, isFinite, isInfinite, isNormal, isSubnormal, isNegativeZero } from \"std.math\"\n",
            "  import { sum, dot, mean, variance, stddev, matmul, solve } from \"std.numeric\"  // VM\n",
            "  import { panel, beside, menu, gauge, chart, wireframe } from \"std.tui\"\n",
            "  import { terminalInfo, openScreen, drawFrame, drawStyled, readEvent, closeScreen } from \"std.tui\"\n",
            "  import { fft, ifft, trapezoid, interpolate } from \"std.numeric\"\n",
            "  import { isAscii, toUpper, toLower, codeAt, fromCode } from \"std.ascii\"\n",
            "  isAscii('JX') is true. ASCII codes: 0..127 inclusive. codeAt('JX', 0) is 74.\n",
            "  JSON.parse(text), JSON.has(obj, key), JSON.stringify(value)  // dynamic JSON in the VM\n",
            "  import { find, split, replaceAll } from \"std.string\"  // find('甲乙', '乙') is 1\n",
            "  import { compile, test, find, findAll, replace, replaceAll } from \"std.regex\"  // VM, scalar offsets\n",
            "  import { registerBank, readRegisters, bankInfo, exchange } from \"std.device\"  // VM, local only\n",
            "  import { readHoldingRequest, decodeHoldingResponse } from \"std.modbus\"\n",
            "  import { logLine } from \"std.log\"\n",
            "  import { sqliteSnapshot, openSnapshot } from \"std.db\"  // optional Python 3.11+ provider\n",
            "  import { gzip, gunzip } from \"std.compress\"\n",
            "  import { sha256 } from \"std.crypto\"\n",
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
        )
    };
}
macro_rules! manual {
    () => {
        concat!(
            "  Enter submits a line. The ... prompt asks for more lines to finish it.\n",
            "  At the > prompt, ? or .help lists topics; .help all shows the whole manual; .exit quits.\n",
            "  .help NAME shows a keyword, a name defined in this session or a standard library function.\n",
            "  .help std.math lists the functions of one standard module.\n",
            "  Tab completes keywords, session names, members after a dot, std modules and their exports.\n",
            "  Inside a call, the line under the prompt shows its parameters, with the current one in [ ].\n",
            "  Input is coloured as you type and errors are red. Set NO_COLOR to turn colour off.\n",
            "  Redirected input has no interactive editor; redirected output is not paged.\n",
        )
    };
}
macro_rules! keys {
    () => {
        concat!(
            "  Left/Right move the cursor; Home/End jump to the start/end of the line.\n",
            "  Backspace/Delete remove the previous/next character.\n",
            "  Tab completes the word before the cursor; a second Tab lists the choices. At the start\n",
            "  of a line, Tab indents.\n",
            "  Matching names appear below the line. Right accepts the dimmed prediction at its end.\n",
            "  Up/Down browse submitted lines, then return to your draft.\n",
            "  PageUp/PageDown move through history one screenful at a time.\n",
            "  Ctrl+C cancels input, including unfinished multiline input.\n",
            "  Ctrl+D exits input on an empty line, or deletes the next character.\n",
        )
    };
}
macro_rules! pager {
    () => {
        concat!(
            "  PageUp/PageDown move a page; Space moves forward a page.\n",
            "  Up/Down scroll one row; q (or Ctrl+C) returns to the prompt.\n",
        )
    };
}

pub(super) const INDEX: &str = concat!(
    head!(),
    "\nTopics\n",
    "  .help syntax   bindings, types, operators, functions, classes and control flow\n",
    "  .help std      standard library imports; .help std.math lists one module\n",
    "  .help repl     submitting input, completion, colours and help\n",
    "  .help keys     keyboard shortcuts and the pager\n",
    "  .help all      the whole manual\n",
    "\nLook up a name\n",
    "  .help NAME     a keyword, a name defined in this session or a std function,\n",
    "                 for example .help class, .help readText or .help twice\n",
    "\nTab completes names; a second Tab lists them. ? also opens this index; .exit quits.\n",
);

const SYNTAX: &str = concat!(head!(), "\nSyntax\n", syntax!());
const STD: &str = concat!(head!(), "\nStandard library\n", standard!());
const REPL: &str = concat!(head!(), "\nREPL manual\n", manual!());
const KEYS: &str = concat!(
    head!(),
    "\nKeyboard shortcuts\n",
    keys!(),
    "\nPager (help and long results)\n",
    pager!()
);
pub(super) const ALL: &str = concat!(
    head!(),
    "\nSyntax\n",
    syntax!(),
    "\nStandard library\n",
    standard!(),
    "\nREPL manual\n",
    manual!(),
    "\nKeyboard shortcuts\n",
    keys!(),
    "\nPager (help and long results)\n",
    pager!()
);

/// Every function of one standard module, a line each.
fn module(path: &str) -> Option<String> {
    let mut out = format!("Help for {path}\n\n");
    for entry in std_help::module(path)? {
        out.push_str(&format!("  {}\n", entry.usage(path)));
    }
    out.push_str("\n.help NAME describes one of them and shows an example.\n");
    Some(out)
}

fn mentions(line: &str, name: &str) -> bool {
    line.match_indices(name).any(|(i, _)| {
        let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
        !line[..i].chars().next_back().is_some_and(word)
            && !line[i + name.len()..].chars().next().is_some_and(word)
    })
}

/// The text `.help ARG` shows: a topic, or everything known about a name.
pub(super) fn lookup(arg: &str, session: &str) -> String {
    match arg {
        "" => return INDEX.into(),
        "syntax" => return SYNTAX.into(),
        "std" => return STD.into(),
        "repl" => return REPL.into(),
        "keys" => return KEYS.into(),
        "all" => return ALL.into(),
        _ => {}
    }
    if let Some(text) = module(arg) {
        return text;
    }
    let mut out = format!("Help for {arg}\n");
    let start = out.len();
    if let Some(text) = crate::lsp::assist::describe(session, arg) {
        out.push_str("\nDefined in this session\n");
        for line in text.lines().map(str::trim_end) {
            if !line.is_empty() {
                out.push_str("  ");
            }
            out.push_str(line);
            out.push('\n');
        }
    }
    for (path, entry) in std_help::named(arg) {
        out.push_str(&format!(
            "\nStandard library\n  {}\n  {}\n  {}\n\n  Example\n",
            entry.import(path),
            entry.usage(path),
            entry.text
        ));
        for line in entry.example().lines() {
            out.push_str(&format!("    {line}\n"));
        }
    }
    let notes: Vec<_> = ALL.lines().filter(|l| mentions(l, arg)).take(12).collect();
    if !notes.is_empty() {
        out.push_str("\nIn the manual\n");
        for line in notes {
            out.push_str(line);
            out.push('\n');
        }
    }
    if out.len() == start {
        return format!("No help for '{arg}'. Type .help for topics.\n");
    }
    out
}

/// One line for the call open at `cursor` of `text`, after `context`, with
/// the current parameter in brackets. Matching `names` follow the parameters.
pub(super) fn hint(
    context: &str,
    text: &str,
    cursor: usize,
    names: &[String],
    width: usize,
) -> Option<String> {
    let names = names[..names.len().min(40)].join("  ");
    let source = format!("{context}{text}");
    let Some(call) = crate::lsp::assist::signature(&source, context.len() + cursor) else {
        return Some(names).filter(|n| !n.is_empty());
    };
    let label = &call.label;
    let mut out = match call.active.map(|i| call.params[i].clone()) {
        Some(at) => {
            let head = &label[..at.start];
            let marked = format!("[{}]", &label[at.clone()]);
            let mut out = format!("{head}{marked}");
            // Keep the current parameter in view.
            if fit(&out, width).len() < out.len() {
                let first = call.params[0].start;
                out = format!("{}…, {marked}", &label[..first]);
            }
            out + &label[at.end..]
        }
        None => label.clone(),
    };
    let rest = if names.is_empty() {
        call.text.lines().next().unwrap_or("")
    } else {
        &names
    };
    if !rest.is_empty() {
        out.push_str("   ");
        out.push_str(rest);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topics_split_the_manual() {
        for (topic, heading) in [
            ("syntax", "\nSyntax\n"),
            ("std", "\nStandard library\n"),
            ("repl", "\nREPL manual\n"),
            ("keys", "\nKeyboard shortcuts\n"),
        ] {
            let text = lookup(topic, "");
            assert!(text.contains(heading) && ALL.contains(heading), "{topic}");
            // Every topic line also appears in the whole manual.
            assert!(text.lines().skip(1).all(|l| ALL.contains(l)), "{topic}");
        }
        assert_eq!(lookup("", ""), INDEX);
    }

    #[test]
    fn names_show_session_definitions_std_arguments_and_manual_notes() {
        let session = "// Doubles a number.\nfn twice(x: i32): i32 => x * 2\n";
        let text = lookup("twice", session);
        assert!(text.starts_with("Help for twice\n\nDefined in this session\n  fn twice(x: i32): i32\n\n  Doubles a number.\n"), "{text}");
        assert!(text.contains("\nIn the manual\n"), "{text}");
        assert_eq!(
            lookup("readText", ""),
            concat!(
                "Help for readText\n\nStandard library\n",
                "  import { readText } from \"std.fs\"\n",
                "  const text, err = readText(path: string, limit: i32)\n",
                "  Read a UTF-8 file of at most limit bytes. err is null or a name such as NotFound.\n",
                "\n  Example\n",
                "    const text, err = readText(\"notes.txt\", 65536)\n",
                "    if err == null { print(text) } else { print(err) }\n",
                "    // hello\n",
            )
        );
        assert!(lookup("Vector", "").contains("import { Vector } from \"std.collections\""));
        assert!(lookup("formatUtc", "").contains("import { formatUtc } from \"std.time\""));
        assert_eq!(
            lookup("zzz", ""),
            "No help for 'zzz'. Type .help for topics.\n"
        );
    }

    #[test]
    fn hints_mark_the_parameter_of_the_innermost_open_call() {
        let session = concat!(
            "// Doubles a number.\nfn twice(x: i32): i32 => x * 2\n",
            "import { readText } from \"std.fs\"\n",
        );
        let hint = |text: &str| hint(session, text, text.len(), &[], 200);
        assert_eq!(
            hint("twice(").as_deref(),
            Some("twice([x: i32]): i32   Doubles a number.")
        );
        let text =
            "Read a UTF-8 file of at most limit bytes. err is null or a name such as NotFound.";
        assert_eq!(
            hint("twice(readText(a, "),
            Some(format!(
                "const text, err = readText(path: string, [limit: i32])   {text}"
            ))
        );
        for none in ["twice(3)", "fn other(", "'twice(", "unknown("] {
            assert_eq!(hint(none), None, "{none}");
        }
    }

    #[test]
    fn hints_put_matching_names_last_and_keep_the_parameter_in_view() {
        let session = "import { clamp } from \"std.math\"\nconst lower = 1\n";
        let names = ["low".to_string(), "lower".to_string()];
        let show =
            |text: &str, names: &[String], width| hint(session, text, text.len(), names, width);
        assert_eq!(
            show("clamp(1, lo", &names, 80).as_deref(),
            Some("clamp(x: number, [low: number], high: number): number   low  lower")
        );
        assert_eq!(show("lo", &names, 80).as_deref(), Some("low  lower"));
        assert!(
            show("clamp(1, 2, ", &[], 30)
                .unwrap()
                .starts_with("clamp(…, [high: number]): number")
        );
    }
}
