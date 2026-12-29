//! C11 export. Reuses the verified JX IR, like the LLVM prototype, and prints
//! one self-contained source file. Every managed slot owns one reference, so
//! no liveness facts are needed and each function releases its own slots.
use super::{
    ir::{self, BATCH, Export, Function, Kind, Op, PackItem, Slot},
    x64,
};
use crate::{
    CliError, diagnostic,
    lexer::Pos,
    module::{ModuleError, ModuleGraph},
    stdlib::Builtin,
    value::StructId,
};
use records::Records;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ffi::OsString,
    fmt::Write,
    io::Write as _,
    path::Path,
    process::{Command, Stdio},
};

mod records;

/// The file format of a shared library.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Library {
    /// Linux `.so`
    Elf,
    /// Windows `.dll`
    Dll,
}

// 1024 active calls must fit an ordinary 8 MiB stack, even without
// optimization. An initializer has only one active frame.
const FRAME_BYTES: usize = 4096;
const INITIALIZER_BYTES: usize = 1 << 20;

pub(crate) fn build(
    graph: &ModuleGraph,
    output: &str,
    header: Option<&str>,
    c_header: Option<&str>,
    library: Option<Library>,
) -> Result<(), CliError> {
    let program = ir::program(graph, x64::INTERNAL)?;
    let (source, declarations) = generate(&program, header, library.is_some())?;
    let image = library
        .map(|kind| link(&source, output, kind))
        .transpose()?;
    let write = |path: &str, text: String| {
        let [_, error] = crate::stdlib::fs::write_text_new(path, &text.into());
        if error.is_empty() {
            Ok(())
        } else {
            Err(CliError::from(format!("{path}: {error}")))
        }
    };
    // Publish both files or neither.
    if let Some(path) = c_header {
        write(path, declarations)?;
    }
    match image {
        Some(image) => super::host::publish(Path::new(output), &image)
            .map_err(|e| CliError::from(format!("{output}: {e}"))),
        None => write(output, source),
    }
    .inspect_err(|_| {
        if let Some(path) = c_header {
            let _ = std::fs::remove_file(path);
        }
    })
}

/// Compile the generated source with a fixed command. Only `jx_` functions
/// leave the library, so two JX libraries can share one process.
fn link(source: &str, output: &str, kind: Library) -> Result<Vec<u8>, CliError> {
    let compiler = match kind {
        Library::Elf => "cc",
        Library::Dll => "x86_64-w64-mingw32-gcc",
    };
    let fail =
        |e: &dyn std::fmt::Display| CliError::from(format!("shared library: {compiler}: {e}"));
    let path = std::env::temp_dir().join(format!("jx-shared-{}", std::process::id()));
    let mut builder = std::fs::DirBuilder::new();
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    // Fails if the name exists, so nobody else can own the directory.
    builder.create(&path).map_err(|e| fail(&e))?;
    // MinGW adds .exe to a name without an extension.
    let result = compile(source, output, kind, compiler, &path.join("library.dll"));
    let _ = std::fs::remove_dir_all(&path);
    result.map_err(|e| fail(&e))
}

fn compile(
    source: &str,
    output: &str,
    kind: Library,
    compiler: &str,
    temp: &Path,
) -> Result<Vec<u8>, String> {
    let mut command = Command::new(compiler);
    command.args([
        "-std=c11",
        "-O2",
        "-shared",
        "-DJX_NO_MAIN",
        "-DJX_SHARED",
        "-w",
    ]);
    match kind {
        Library::Elf => {
            let name = Path::new(output).file_name().unwrap_or_default();
            let mut soname = OsString::from("-Wl,-soname,");
            soname.push(name);
            // The linker option is split at commas.
            if name.as_encoded_bytes().contains(&b',') {
                return Err("the library name must not contain a comma".into());
            }
            command
                .args(["-m64", "-fPIC", "-fvisibility=hidden"])
                .args(["-Wl,-z,defs", "-Wl,-z,noexecstack"])
                .arg(soname);
        }
        Library::Dll => {
            command.arg("-static-libgcc");
        }
    }
    let mut child = command
        .args(["-x", "c", "-", "-lm", "-o"])
        .arg(temp)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot launch the C compiler: {e}"))?;
    let mut input = child.stdin.take().unwrap();
    // The compiler may report an error before it has read everything.
    let (result, sent) = std::thread::scope(|scope| {
        let sent = scope.spawn(move || input.write_all(source.as_bytes()));
        (child.wait_with_output(), sent.join().unwrap())
    });
    let result = result.map_err(|e| e.to_string())?;
    if !result.status.success() {
        let reason = String::from_utf8_lossy(&result.stderr);
        return Err(format!("{}: {}", result.status, reason.trim()));
    }
    sent.map_err(|e| e.to_string())?;
    let image = std::fs::read(temp).map_err(|e| e.to_string())?;
    let magic: &[u8] = match kind {
        Library::Elf => b"\x7fELF\x02\x01",
        Library::Dll => b"MZ",
    };
    if !image.starts_with(magic) {
        return Err("unexpected output format".into());
    }
    Ok(image)
}

const DYNAMIC: &str = "dynamic values; an explicit type may help";

/// Why this value type cannot be exported, or its C type.
fn ty(k: Kind) -> Result<&'static str, &'static str> {
    Ok(match k {
        Kind::Int => "int32_t",
        Kind::Long => "int64_t",
        Kind::ULong => "uint64_t",
        Kind::Bool => "bool",
        Kind::Float => "double",
        Kind::Text => "jxrt_text *",
        // Every operation that boxes a value is rejected, so the only dynamic
        // value left is null: the result of a function without one.
        Kind::Unit | Kind::Variant => "uint8_t",
        Kind::Record(_) => "jxrt_record *",
        Kind::Object => return Err("dynamic objects"),
        k if k.array() => {
            let element = k.element().unwrap();
            if element == Kind::Variant {
                return Err(DYNAMIC);
            }
            ty(element)?;
            "jxrt_array *"
        }
        _ => return Err("resource and task values"),
    })
}

fn tag(k: Kind) -> &'static str {
    match k {
        Kind::Int => "JXRT_I32",
        Kind::Long => "JXRT_I64",
        Kind::ULong => "JXRT_U64",
        Kind::Float => "JXRT_F64",
        Kind::Bool => "JXRT_BOOL",
        Kind::Text => "JXRT_TEXT",
        Kind::Record(_) => "JXRT_RECORD",
        _ => "JXRT_ARRAY",
    }
}

fn group(k: Kind) -> Option<&'static str> {
    match k {
        Kind::Text => Some("text"),
        Kind::Record(_) => Some("record"),
        k if k.array() => Some("array"),
        _ => None,
    }
}

/// The C element type of a string or array that can cross the C boundary.
fn elements(k: Kind) -> Option<&'static str> {
    match k {
        Kind::Text => Some("char"),
        _ => match k.element()? {
            e @ (Kind::Int | Kind::Long | Kind::ULong | Kind::Float | Kind::Bool) => ty(e).ok(),
            Kind::Text => Some("char *"),
            _ => None,
        },
    }
}

/// An array of strings has a second array with the length of each string.
fn texts(k: Kind) -> bool {
    k.element() == Some(Kind::Text)
}

fn crosses(k: Kind) -> bool {
    elements(k).is_some() || ty(k).is_ok() && group(k).is_none()
}

fn unsupported(op: &Op) -> Option<String> {
    let what = match op {
        Op::Protect(_) | Op::Caught(_) | Op::Throw(_) => "exceptions",
        Op::Defer { .. } | Op::DeferBuiltin(..) | Op::Leave { count: 1.., .. } => "defer",
        Op::JsonParse(..) | Op::JsonGet(..) | Op::JsonSet(..) | Op::JsonStringify(..) => "JSON",
        Op::Object(_)
        | Op::Get(..)
        | Op::Has(..)
        | Op::ObjectRest(..)
        | Op::ObjectSpread(..)
        | Op::Set(..) => "dynamic objects",
        Op::BoxValue(..)
        | Op::Unbox(..)
        | Op::Is(..)
        | Op::Constrained(..)
        | Op::CheckStore(..) => DYNAMIC,
        Op::Group(_) | Op::Kernel(..) => "worker threads",
        Op::Builtin(_, b, _) if !supported(*b) => {
            return Some(format!("the built-in function '{}'", b.name()));
        }
        _ => return None,
    };
    Some(what.into())
}

fn supported(b: Builtin) -> bool {
    use Builtin::*;
    matches!(
        b,
        Min | Max
            | IsEven
            | IsOdd
            | Abs
            | AbsI64
            | AbsF64
            | Clamp
            | ClampI64
            | ClampF64
            | IsNaN
            | IsFinite
            | IsInfinite
            | IsNormal
            | IsSubnormal
            | IsNegativeZero
            | Floor
            | Ceil
            | Trunc
            | Round
            | Sqrt
            | SetExitCode
    )
}

// Encode every byte. Source text never reaches the output as C syntax.
fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for b in s.bytes() {
        match b {
            b'\n' => out.push_str("\\n"),
            b'"' | b'\\' => {
                out.push('\\');
                out.push(b.into());
            }
            // Avoid trigraphs.
            b' '..=b'~' if b != b'?' => out.push(b.into()),
            _ => write!(out, "\\{b:03o}").unwrap(),
        }
    }
    out.push('"');
    out
}

fn double(x: f64) -> String {
    if x.is_nan() {
        return "NAN".into();
    }
    let sign = if x.is_sign_negative() { "-" } else { "" };
    if x.is_infinite() {
        return format!("{sign}INFINITY");
    }
    let bits = x.abs().to_bits();
    let (exp, fraction) = ((bits >> 52) as i32, bits & ((1 << 52) - 1));
    if bits == 0 {
        return format!("{sign}0.0");
    }
    let (lead, exp) = if exp == 0 {
        (0, -1022)
    } else {
        (1, exp - 1023)
    };
    format!("{sign}0x{lead}.{fraction:013x}p{exp:+}")
}

fn long(n: i64) -> String {
    if n == i64::MIN {
        "INT64_MIN".into()
    } else {
        format!("INT64_C({n})")
    }
}

fn int(n: i32) -> String {
    if n == i32::MIN {
        "INT32_MIN".into()
    } else {
        n.to_string()
    }
}

/// A C function that calls an exported function with `given` arguments.
struct Entry<'p> {
    /// The name in JX, for messages.
    function: &'p str,
    /// The name in C, without the prefix.
    name: String,
    export: Export,
    given: usize,
}

struct Emitter<'a> {
    code: String,
    texts: String,
    literals: HashMap<String, usize>,
    globals: HashMap<usize, Kind>,
    /// Functions reached by a tail call from another function.
    landings: BTreeSet<usize>,
    /// Functions that make such a call, and so need a trampoline.
    bounces: HashSet<usize>,
    records: Records<'a>,
    file: &'a str,
    pos: Pos,
    header: Option<&'a str>,
}

fn generate<'a>(
    program: &'a ir::Program<'a>,
    header: Option<&'a str>,
    shared: bool,
) -> Result<(String, String), CliError> {
    let mut e = Emitter {
        code: String::new(),
        texts: String::new(),
        literals: HashMap::new(),
        globals: HashMap::new(),
        landings: BTreeSet::new(),
        bounces: HashSet::new(),
        records: Records::new(&program.records),
        file: "",
        pos: Pos { line: 1, col: 1 },
        header,
    };
    // C can call an exported function of the entry module when each argument
    // is a number, a boolean, a string or a flat array of these, and the name
    // is a C identifier.
    let mut exports = Vec::new();
    let mut skipped = Vec::new();
    for (name, export) in &program.exports {
        let reason = match export {
            None => Some("not a function with fixed argument types"),
            Some(export) => {
                let f = &program.functions[export.id];
                if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                    Some("the name is not a C identifier")
                } else if !f.slots[..export.params]
                    .iter()
                    .copied()
                    .all(|k| k != Kind::Variant && crosses(k))
                    || !f.result.is_some_and(crosses)
                {
                    Some(
                        "only numbers, booleans, strings and flat arrays of them \
                         can cross the C boundary",
                    )
                } else {
                    exports.push(Entry {
                        function: name,
                        name: name.clone(),
                        export: *export,
                        given: export.params,
                    });
                    None
                }
            }
        };
        if let Some(reason) = reason {
            skipped.push((name.clone(), reason));
        }
    }
    // C has no optional arguments, so each shorter call is its own function.
    // The argument count ends its name; a function of that name comes first.
    let full = std::mem::take(&mut exports);
    let names = full.iter().map(|e| e.function).collect::<HashSet<_>>();
    for entry in full {
        let (function, export) = (entry.function, entry.export);
        exports.push(entry);
        for given in (export.required..export.params).rev() {
            let name = format!("{function}_{given}");
            if names.contains(name.as_str()) {
                skipped.push((
                    format!("{function} with {given} of {} arguments", export.params),
                    "another exported function has the name of this short form",
                ));
            } else {
                exports.push(Entry {
                    function,
                    name,
                    export,
                    given,
                });
            }
        }
    }
    if shared && exports.is_empty() {
        let mut message =
            String::from("shared library: the entry module exports no usable function");
        for (name, reason) in &skipped {
            write!(message, "\n  {name}: {reason}").unwrap();
        }
        return Err(message.into());
    }
    let live = program.reachable(exports.iter().map(|e| e.export.id));
    let targets = program.functions.iter().enumerate().collect();
    for &id in &live {
        e.check(id, program, &targets)?;
    }
    let live_functions = || live.iter().map(|&id| (id, &program.functions[id]));
    for (id, f) in live_functions() {
        for (_, op) in &f.ops {
            match op {
                Op::Call(None, target, _) | Op::TailView(_, _, target, _) if *target != id => {
                    e.landings.insert(*target);
                    e.bounces.insert(id);
                }
                _ => {}
            }
        }
    }
    e.records.create(live_functions().flat_map(|(_, f)| {
        f.ops.iter().filter_map(|(_, op)| match op {
            Op::Record(d, _) => Some(d.1),
            _ => None,
        })
    }));
    // A method selected at run time may make a tail call, too.
    for (id, f) in live_functions() {
        if let [(_, Op::Route(arms))] = f.ops.as_slice()
            && arms.iter().any(|(_, to)| e.bounces.contains(to))
        {
            e.bounces.insert(id);
        }
    }
    let mut prototypes = String::new();
    for (id, f) in live_functions() {
        writeln!(prototypes, "JXRT {};", e.signature("f", id, f)).unwrap();
        if e.bounces.contains(&id) {
            writeln!(prototypes, "JXRT {};", e.signature("b", id, f)).unwrap();
        }
    }
    for &id in &e.landings {
        let f = &program.functions[id];
        prototypes.push_str("static struct { ");
        for (i, &k) in f.slots[..f.params].iter().enumerate() {
            write!(prototypes, "{} a{i}; ", ty(k).unwrap()).unwrap();
        }
        // C has no empty structures.
        writeln!(prototypes, "char unused; }} t{id};").unwrap();
    }
    for (id, f) in live_functions() {
        e.function(id, f, &program.sources)?;
    }
    e.trampolines(program, &live);
    e.entry(program, &exports);
    let mut out = String::new();
    if e.records.graph {
        out.push_str("#define JXRT_GRAPH\n");
    }
    out.push_str(include_str!("c/runtime.c"));
    out.push_str(&e.records.declarations());
    out.push_str(&e.texts);
    let mut globals = e.globals.into_iter().collect::<Vec<_>>();
    globals.sort_unstable_by_key(|g| g.0);
    for (id, k) in globals {
        writeln!(out, "static {} g{id};\nstatic bool r{id};", ty(k).unwrap()).unwrap();
    }
    out.push_str(&prototypes);
    out.push_str(&e.code);
    Ok((out, declarations(program, &exports, &skipped, shared)))
}

/// The element type of a result that the C caller has to free.
fn returned(f: &Function) -> Option<&'static str> {
    f.result.and_then(elements)
}

fn prototype(entry: &Entry<'_>, f: &Function) -> String {
    let name = &entry.name;
    let params = f.slots[..entry.given]
        .iter()
        .enumerate()
        .map(|(i, &k)| match elements(k) {
            Some(_) if texts(k) => {
                format!("const char *const *a{i}, const size_t *a{i}_lens, size_t a{i}_len")
            }
            Some(element) => format!("const {element} *a{i}, size_t a{i}_len"),
            None => format!("{} a{i}", ty(k).unwrap()),
        })
        .chain(
            f.result
                .filter(|&k| texts(k))
                .map(|_| "size_t **result_lens".into()),
        )
        .chain(returned(f).map(|_| "size_t *result_len".into()))
        .collect::<Vec<_>>();
    let result = match (f.result, returned(f)) {
        (Some(k), Some(_)) if texts(k) => "const char **".into(),
        (_, Some(element)) => format!("{element} *"),
        (None | Some(Kind::Unit | Kind::Variant), _) => "void ".into(),
        (Some(k), _) => format!("{} ", ty(k).unwrap()),
    };
    let params = if params.is_empty() {
        "void".into()
    } else {
        params.join(", ")
    };
    format!("{result}jx_{name}({params})")
}

fn declarations(
    program: &ir::Program<'_>,
    exports: &[Entry<'_>],
    skipped: &[(String, &str)],
    shared: bool,
) -> String {
    let mut out = format!(
        "/* Generated by jx. {}\n\
         \x20  Not thread safe. */\n\
         #pragma once\n#include <stdbool.h>\n#include <stddef.h>\n#include <stdint.h>\n\
         #ifdef __cplusplus\nextern \"C\" {{\n#endif\n\n",
        if shared {
            "The first call into the library runs the module bodies."
        } else {
            "Compile the matching C file with -DJX_NO_MAIN."
        }
    );
    if !shared {
        out.push_str(
            "/* Runs the module bodies once. Exported functions do so when needed. */\n\
             void jxrt_init(void);\n",
        );
    }
    out.push_str(
        "/* A JX error prints its position and ends the process. After\n\
         \x20  jxrt_return_errors(), a failed call returns 0, false or NULL instead. Then\n\
         \x20  jxrt_error() is the message until the next call, or NULL after success. */\n\
         void jxrt_return_errors(void);\nconst char *jxrt_error(void);\n",
    );
    let functions = || exports.iter().map(|e| &program.functions[e.export.id]);
    let parameters = || {
        exports
            .iter()
            .flat_map(|e| &program.functions[e.export.id].slots[..e.given])
    };
    if parameters().any(|&k| elements(k).is_some()) {
        out.push_str(
            "/* Strings are UTF-8. A length counts bytes of a string or elements of an\n\
             \x20  array. Arguments are copied, so JX never changes or keeps them. */\n",
        );
    }
    if parameters().any(|&k| texts(k)) {
        out.push_str(
            "/* a0_lens holds the byte length of each string in a0. When it is NULL, every\n\
             \x20  string ends with a zero byte. */\n",
        );
    }
    if functions().any(|f| returned(f).is_some()) {
        out.push_str(
            "/* Free every returned string or array with jxrt_free. It is NULL only\n\
             \x20  after an error. *result_len is its length. A string also ends with a zero byte. */\n\
             void jxrt_free(void *result);\n",
        );
    }
    if functions().any(|f| f.result.is_some_and(texts)) {
        out.push_str(
            "/* One jxrt_free releases a returned array, its strings and *result_lens, the\n\
             \x20  byte length of each string. */\n",
        );
    }
    if exports.iter().any(|e| e.given < e.export.params) {
        out.push_str(
            "/* A name that ends with an argument count, such as jx_f_1, calls the function\n\
             \x20  with only its first arguments. JX computes the other defaults. */\n",
        );
    }
    for entry in exports {
        let f = &program.functions[entry.export.id];
        writeln!(out, "{};", prototype(entry, f)).unwrap();
    }
    if !skipped.is_empty() {
        out.push_str("\n/* Not available from C:\n");
        for (name, reason) in skipped {
            writeln!(out, "   {name}: {reason}").unwrap();
        }
        out.push_str("*/\n");
    }
    out.push_str("\n#ifdef __cplusplus\n}\n#endif\n");
    out
}

impl<'a> Emitter<'a> {
    fn error(&self, message: &str) -> CliError {
        ModuleError::new(self.file, self.pos.error(format!("C backend: {message}"))).into()
    }

    fn check(
        &mut self,
        id: usize,
        program: &ir::Program<'a>,
        targets: &HashMap<usize, &Function>,
    ) -> Result<(), CliError> {
        let f = &program.functions[id];
        self.file = program.sources[id];
        if let Some((pos, _)) = f.ops.first() {
            self.pos = *pos;
        }
        let reject = |e: &Self, what: &str| Err(e.error(&format!("no support for {what}")));
        // Report the first unsupported operation at its own position. A slot
        // has no position, so its type is reported where it is first written.
        for (pos, op) in &f.ops {
            self.pos = *pos;
            if let Op::Source(module) = op {
                self.file = program.sources[module.unwrap_or(id)];
            }
            if let Some(what) = unsupported(op) {
                return reject(self, &what);
            }
            if let Some(out) = op.effects().output {
                let kind = match out.slot().1 {
                    k @ Kind::Batch { .. } => k.batch_element().unwrap(),
                    k => k,
                };
                if let Err(what) = self.records.check(kind) {
                    return reject(self, what);
                }
            }
        }
        self.file = program.sources[id];
        if let Some((pos, _)) = f.ops.first() {
            self.pos = *pos;
        }
        let mut bytes = 0;
        for &kind in &f.slots {
            let (kind, count) = match kind.batch_element() {
                Some(element) => (element, BATCH),
                None => (kind, 1),
            };
            if let Err(what) = self.records.check(kind) {
                return reject(self, what);
            }
            bytes += 8 * count;
        }
        let limit = if id < program.initializers {
            INITIALIZER_BYTES
        } else {
            FRAME_BYTES
        };
        if bytes > limit {
            return Err(self.error("this function needs too many local values; split it up"));
        }
        f.verify_for(x64::INTERNAL)?;
        f.verify_calls(targets, |_, _| {})?;
        Ok(())
    }

    fn line(&mut self, text: impl std::fmt::Display) {
        writeln!(self.code, "    {text}").unwrap();
    }

    fn report(&self, message: &str) -> String {
        match self.header {
            Some(header) => format!(
                "{header}{}{}",
                diagnostic::source(Some(self.file)),
                diagnostic::detail(Some((self.pos.line, self.pos.col)), message)
            ),
            None => format!("{}:{}: {message}", self.file, self.pos),
        }
    }

    fn fail_if(&mut self, test: impl std::fmt::Display, message: &str) {
        let report = quoted(&self.report(message));
        self.line(format!("if ({test}) jxrt_fail({report});"));
    }

    fn set(&mut self, Slot(id, k): Slot, value: impl std::fmt::Display) {
        self.line(match group(k) {
            Some(g) => format!("jxrt_set_{g}(&s{id}, {value});"),
            None => format!("s{id} = {value};"),
        });
    }

    // A fresh allocation. Free the old value only once the new one exists.
    fn create(&mut self, Slot(id, k): Slot, value: impl std::fmt::Display, message: &str) {
        let g = group(k).unwrap();
        self.line(format!("{{ {}n = {value};", ty(k).unwrap()));
        self.fail_if("!n", message);
        self.line(format!("jxrt_set_{g}(&s{id}, n); }}"));
    }

    fn text(&mut self, s: &str) -> String {
        let next = self.literals.len();
        let id = *self.literals.entry(s.into()).or_insert(next);
        if id == next {
            writeln!(
                self.texts,
                "static jxrt_text c{id} = {{-1, {}, {}, {}, 0, 0}};",
                s.len(),
                s.chars().count(),
                quoted(s)
            )
            .unwrap();
        }
        format!("&c{id}")
    }

    fn signature(&self, prefix: &str, id: usize, f: &Function) -> String {
        let params = f.slots[..f.params]
            .iter()
            .enumerate()
            .map(|(i, &k)| format!("{} s{i}", ty(k).unwrap()))
            .collect::<Vec<_>>();
        format!(
            "{} {prefix}{id}({})",
            f.result.map_or("void", |k| ty(k).unwrap()),
            if params.is_empty() {
                "void".into()
            } else {
                params.join(", ")
            }
        )
    }

    fn global(&mut self, id: usize, k: Kind, name: Option<&str>) {
        let known = *self.globals.entry(id).or_insert(k);
        debug_assert!(known == k, "inconsistent IR global type");
        if let Some(name) = name {
            self.fail_if(
                format!("!r{id}"),
                &format!("cannot access '{name}' before initialization"),
            );
        }
    }

    fn function(&mut self, id: usize, f: &Function, sources: &[&'a str]) -> Result<(), CliError> {
        self.file = sources[id];
        if let [(_, Op::Route(arms))] = f.ops.as_slice() {
            self.route(id, f, arms);
            return Ok(());
        }
        let bounces = self.bounces.contains(&id);
        let head = self.signature(if bounces { "b" } else { "f" }, id, f);
        writeln!(self.code, "\nJXRT {head} {{").unwrap();
        let targets = f
            .ops
            .iter()
            .filter_map(|(_, op)| match op {
                Op::Jump(to) | Op::Unless(_, to) => Some(*to),
                _ => None,
            })
            .collect::<HashSet<_>>();
        for (i, &k) in f.slots.iter().enumerate().skip(f.params) {
            if let Some(element) = k.batch_element() {
                self.line(format!("{} s{i}[{BATCH}];", ty(element).unwrap()));
            } else {
                self.line(format!("{} s{i} = 0;", ty(k).unwrap()));
            }
        }
        if let Some(k) = f.result {
            self.line(format!("{} result = 0;", ty(k).unwrap()));
        }
        // An optimizer may prove a slot unused. That is not a C mistake.
        let unused = (0..f.slots.len())
            .map(|i| format!("(void)s{i};"))
            .collect::<Vec<_>>();
        for part in unused.chunks(8) {
            self.line(part.join(" "));
        }
        let restarts = f.ops.iter().any(
            |(_, op)| matches!(op, Op::Call(None, to, _) | Op::TailView(_, _, to, _) if *to == id),
        );
        if restarts {
            self.code.push_str("start:;\n");
        }
        for (i, &(pos, ref op)) in f.ops.iter().enumerate() {
            self.pos = pos;
            if targets.contains(&i) {
                writeln!(self.code, "l{i}:;").unwrap();
            }
            if let Op::Source(module) = op {
                self.file = sources[module.unwrap_or(id)];
            } else {
                self.op(id, op)?;
            }
        }
        if targets.contains(&f.ops.len()) {
            writeln!(self.code, "l{}:;", f.ops.len()).unwrap();
        }
        // Each exit leaves through one place that gives up every slot.
        self.line("goto done;");
        self.code.push_str("done:;\n");
        for (i, &k) in f.slots.iter().enumerate() {
            if let Some(g) = group(k) {
                self.line(format!("jxrt_drop_{g}(s{i});"));
            }
        }
        if f.result.is_some() {
            self.line("return result;");
        }
        self.code.push_str("}\n");
        Ok(())
    }

    /// Call the method for the receiver's class. It takes over the arguments,
    /// and the caller of this function has already checked the depth.
    fn route(&mut self, id: usize, f: &Function, arms: &[(StructId, usize)]) {
        let name = |e: &Self, id| if e.bounces.contains(&id) { "b" } else { "f" };
        let head = self.signature(name(self, id), id, f);
        writeln!(self.code, "\nJXRT {head} {{").unwrap();
        let args = (0..f.params).map(|i| format!("s{i}")).collect::<Vec<_>>();
        let args = args.join(", ");
        let calls = arms
            .iter()
            .filter_map(|&(class, to)| {
                let layout = self.records.created(class)?;
                Some((layout, format!("return {}{to}({args});", name(self, to))))
            })
            .collect::<Vec<_>>();
        if let Some(((_, last), others)) = calls.split_last() {
            for (layout, call) in others {
                self.line(format!("if (s0->layout == &d{layout}) {call}"));
            }
            self.line(last);
        } else {
            // No receiver exists, so this never runs.
            let to = arms[0].1;
            self.line(format!("return {}{to}({args});", name(self, to)));
        }
        self.code.push_str("}\n");
    }

    // The callee owns its arguments.
    fn arguments(&self, args: &[Slot]) -> Vec<String> {
        args.iter().map(|&s| kept(s)).collect()
    }

    fn op(&mut self, id: usize, op: &Op) -> Result<(), CliError> {
        match *op {
            Op::Imm(d, n) if d.1 == Kind::Bool => self.set(d, n != 0),
            Op::Imm(d, n) => self.set(d, int(n)),
            Op::Long(d, n) if d.1 == Kind::ULong => self.set(d, format!("UINT64_C({})", n as u64)),
            Op::Long(d, n) => self.set(d, long(n)),
            Op::Float(d, x) => self.set(d, double(x)),
            Op::Text(d, ref s) => {
                let s = self.text(s);
                self.set(d, s);
            }
            Op::Omitted(d) => self.set(d, "NULL"),
            // Every record has the same C type, so an upcast changes nothing.
            Op::Copy(d, x) | Op::View(d, x) => self.set(d, kept(x)),
            Op::Global(d, g, ref name) => {
                self.global(g, d.1, Some(name));
                self.set(d, keep(d.1, format!("g{g}")));
            }
            Op::SetGlobal(g, x, ref name) => {
                self.global(g, x.1, name.as_deref());
                match group(x.1) {
                    Some(kind) => self.line(format!("jxrt_set_{kind}(&g{g}, {});", kept(x))),
                    None => self.line(format!("g{g} = s{};", x.0)),
                }
                self.line(format!("r{g} = true;"));
            }
            Op::Binary(d, op, a, b) => self.binary(d, op, a, b)?,
            Op::Widen(d, x) | Op::Cast(d, x) | Op::Narrow(d, x) => self.convert(d, x)?,
            Op::Unsigned(d, x, width) => {
                let v = format!("s{}", x.0);
                let max = width.max();
                if x.1 == Kind::Float {
                    self.fail_if(
                        format!("!({v} >= 0.0 && {v} <= {max}.0) || (double)(int64_t){v} != {v}"),
                        width.error(),
                    );
                } else if x.1 == Kind::ULong {
                    self.fail_if(format!("{v} > {max}u"), width.error());
                } else {
                    let test = format!("(int64_t){v} < 0 || (int64_t){v} > INT64_C({max})");
                    self.fail_if(test, width.error());
                }
                self.set(d, format!("({}){v}", ty(d.1).unwrap()));
            }
            Op::Negate(d, x) => match x.1 {
                Kind::Float => self.set(d, format!("-s{}", x.0)),
                Kind::Long => {
                    self.fail_if(format!("s{} == INT64_MIN", x.0), "i64 overflow");
                    self.set(d, format!("-s{}", x.0));
                }
                _ => {
                    self.fail_if(format!("s{} != 0", x.0), "u64 underflow");
                    self.set(d, 0);
                }
            },
            Op::Builtin(d, b, ref args) => self.math(d, b, args),
            Op::Stringify(d, x) => {
                self.put(x);
                self.create(d, "jxrt_take()", "string allocation failed");
            }
            Op::Length(d, x) if x.1 == Kind::Text => {
                self.set(d, format!("(int32_t)s{}->chars", x.0))
            }
            Op::Length(d, x) => self.set(d, format!("s{}->len", x.0)),
            Op::ByteLength(d, x) => self.set(d, format!("(int32_t)s{}->bytes", x.0)),
            Op::Slice(d, x, from, Some(to)) => {
                let (x, from, to) = (x.0, from.0, to.0);
                self.fail_if(
                    format!("s{from} < 0 || s{from} > s{to} || (uint32_t)s{to} > s{x}->chars"),
                    "slice bounds out of range",
                );
                let value = format!("jxrt_slice(s{x}, s{from}, s{to})");
                self.create(d, value, "string allocation failed");
            }
            Op::Slice(d, x, at, None) => {
                let (x, at) = (x.0, at.0);
                self.fail_if(
                    format!("(uint32_t)s{at} >= s{x}->chars"),
                    "index out of bounds",
                );
                let value = format!("jxrt_slice(s{x}, s{at}, s{at} + 1)");
                self.create(d, value, "string allocation failed");
            }
            Op::Find(d, x, needle) => self.set(d, format!("jxrt_find(s{}, s{})", x.0, needle.0)),
            Op::Fixed(d, ref values) => {
                self.array(d, values.len(), values.iter().map(|&s| kept(s)).collect())
            }
            Op::Pack(d, ref values) => {
                let mut items = Vec::with_capacity(values.len());
                for value in values {
                    items.push(match value {
                        PackItem::Int(n) => int(*n),
                        PackItem::Bool(b) => b.to_string(),
                        PackItem::Text(s) => self.text(s),
                        PackItem::Slot(s) => kept(*s),
                        // The batch already owns this reference.
                        PackItem::Staged(batch, i) => format!("s{}[{i}]", batch.0),
                    });
                }
                self.array(d, values.len(), items);
            }
            Op::Stage(batch, ref values) => {
                for (i, &v) in values.iter().enumerate() {
                    self.line(format!("s{}[{i}] = {};", batch.0, kept(v)));
                }
            }
            Op::Index(d, base, index) => {
                self.bounds(base, index);
                let element = format!("{}, s{}, s{}", ty(d.1).unwrap(), base.0, index.0);
                self.set(d, keep(d.1, format!("JXRT_AT({element})")));
            }
            Op::Store(base, index, x) => {
                self.bounds(base, index);
                self.acyclic(base, x, "array assignment would create a cycle");
                let t = ty(x.1).unwrap();
                let at = format!("JXRT_AT({t}, s{}, s{})", base.0, index.0);
                match group(x.1) {
                    Some(g) => self.line(format!("jxrt_set_{g}(&{at}, {});", kept(x))),
                    None => self.line(format!("{at} = s{};", x.0)),
                }
            }
            Op::Record(d, ref values) => self.record(d, values),
            Op::Field(d, base, word) => {
                let field = self.records.field(base.0, base.1, word);
                self.set(d, keep(d.1, field));
            }
            Op::SetField(base, word, x) => {
                self.acyclic(base, x, "property assignment would create a cycle");
                let field = self.records.field(base.0, base.1, word);
                match group(x.1) {
                    Some(g) => self.line(format!("jxrt_set_{g}(&{field}, {});", kept(x))),
                    None => self.line(format!("{field} = s{};", x.0)),
                }
            }
            Op::Push(d, base, x) => {
                self.acyclic(base, x, "array push would create a cycle");
                self.fail_if(format!("jxrt_grow(s{})", base.0), "array allocation failed");
                let (t, b) = (ty(x.1).unwrap(), base.0);
                self.line(format!("JXRT_AT({t}, s{b}, s{b}->len) = {};", kept(x)));
                self.set(d, format!("++s{b}->len"));
            }
            Op::Pop(d, base) => {
                let b = base.0;
                self.fail_if(format!("s{b}->len == 0"), "cannot pop an empty array");
                self.line(format!("s{b}->len--;"));
                // The element's reference moves to the result.
                self.set(d, format!("JXRT_AT({}, s{b}, s{b}->len)", ty(d.1).unwrap()));
            }
            Op::FixedSpread(d, x) => {
                let n = d.1.fixed_len().unwrap();
                self.fail_if(
                    format!("s{}->len != {n}", x.0),
                    &format!("expected array of length {n}"),
                );
                self.set(d, kept(x));
            }
            Op::Require(test, ref message) => self.fail_if(format!("!s{}", test.0), message),
            Op::CheckDepth => self.check_depth(),
            Op::Jump(to) => self.line(format!("goto l{to};")),
            Op::Unless(test, to) => self.line(format!("if (!s{}) goto l{to};", test.0)),
            Op::Call(Some(d), target, ref args) => {
                self.check_depth();
                self.line("jxrt_depth++;");
                let args = self.arguments(args).join(", ");
                self.set(d, format!("f{target}({args})"));
                self.line("jxrt_depth--;");
            }
            Op::Call(None, target, ref args) | Op::TailView(_, _, target, ref args) => {
                // Read all arguments before replacing any parameter.
                let values = self.arguments(args);
                if target == id {
                    self.line("{");
                    for (i, (arg, value)) in args.iter().zip(values).enumerate() {
                        self.line(format!("{} n{i} = {value};", ty(arg.1).unwrap()));
                    }
                    for (i, arg) in args.iter().enumerate() {
                        self.set(Slot(i, arg.1), format!("n{i}"));
                    }
                    self.line("}");
                    self.line("goto start;");
                } else {
                    for (i, value) in values.iter().enumerate() {
                        self.line(format!("t{target}.a{i} = {value};"));
                    }
                    self.line(format!("jxrt_next = {};", target + 1));
                    self.line("goto done;");
                }
            }
            Op::Return(x) => {
                self.line(format!("result = {};", kept(x)));
                self.line("goto done;");
            }
            Op::Print(ref args) => {
                for (i, &x) in args.iter().enumerate() {
                    if i != 0 {
                        self.line("jxrt_put(\" \", 1);");
                    }
                    self.put(x);
                }
                // The reason is known only at run time.
                const REASON: &str = "<reason>";
                let report = self.report(REASON);
                let (before, after) = report.rsplit_once(REASON).unwrap();
                self.line(format!(
                    "if (jxrt_print()) jxrt_io_fail({}, {});",
                    quoted(before),
                    quoted(after)
                ));
            }
            // Array element rules matter only to dynamic values.
            Op::ConstrainArray(_) | Op::Temporary(_) | Op::Drop(_) | Op::Leave { .. } => {}
            _ => return Err(self.error("unsupported operation")),
        }
        Ok(())
    }

    fn check_depth(&mut self) {
        self.fail_if("jxrt_depth >= JXRT_MAX_DEPTH", "call depth exceeded");
    }

    fn bounds(&mut self, base: Slot, index: Slot) {
        self.fail_if(
            format!("!JXRT_IN(s{}, s{})", base.0, index.0),
            "index out of bounds",
        );
    }

    /// Stop before a write that would make a value contain itself. Types show
    /// that most writes cannot. Debug builds check those, too.
    fn acyclic(&mut self, base: Slot, value: Slot, message: &str) {
        let message = if self.records.recursive(value.1) {
            message
        } else if cfg!(debug_assertions) && value.1.record_leaf().is_some() {
            "internal error: unexpected cycle"
        } else {
            return;
        };
        self.records.graph = true;
        let test = format!("jxrt_reaches({}, s{}, s{})", tag(value.1), value.0, base.0);
        self.fail_if(test, message);
    }

    fn record(&mut self, d: Slot, values: &[Slot]) {
        let (id, fields) = self.records.members(d.1);
        debug_assert_eq!(fields.len(), values.len());
        self.line(format!("{{ R{id} *n = jxrt_alloc(sizeof *n, JXRT_RECORD);"));
        self.fail_if("!n", "record allocation failed");
        self.line(format!(
            "*(jxrt_record *)n = (jxrt_record){{.refs = 1, .layout = &d{id}}};"
        ));
        for (field, &value) in fields.iter().zip(values) {
            self.line(format!("{field} = {};", kept(value)));
        }
        self.line(format!("jxrt_set_record(&s{}, (jxrt_record *)n); }}", d.0));
    }

    fn put(&mut self, Slot(id, k): Slot) {
        self.line(match k {
            Kind::Int | Kind::Long => format!("jxrt_put_i64(s{id});"),
            Kind::ULong => format!("jxrt_put_u64(s{id});"),
            Kind::Float => format!("jxrt_put_f64(s{id});"),
            Kind::Bool => format!("jxrt_put_bool(s{id});"),
            Kind::Text => format!("jxrt_put_text(s{id});"),
            Kind::Variant => "jxrt_put(\"null\", 4);".into(),
            Kind::Record(_) => format!("jxrt_put_record(s{id});"),
            _ => format!("jxrt_put_array(s{id});"),
        });
    }

    fn array(&mut self, d: Slot, len: usize, items: Vec<String>) {
        let element = d.1.element().unwrap();
        let t = ty(element).unwrap();
        self.line(format!(
            "{{ jxrt_array *n = jxrt_array_new({}, {len});",
            tag(element)
        ));
        self.fail_if("!n", "array allocation failed");
        for (i, item) in items.into_iter().enumerate() {
            self.line(format!("JXRT_AT({t}, n, {i}) = {item};"));
        }
        self.line(format!("jxrt_set_array(&s{}, n); }}", d.0));
    }

    fn convert(&mut self, d: Slot, x: Slot) -> Result<(), CliError> {
        const I32: &str = "expected an in-range i32 integer";
        const I64: &str = "expected an in-range i64 integer";
        const U64: &str = crate::value::U64_EXPECTED;
        let (v, to) = (format!("s{}", x.0), format!("s{}", d.0));
        let test = match (x.1, d.1) {
            (Kind::Int, Kind::Long) | (Kind::Int | Kind::Long | Kind::ULong, Kind::Float) => None,
            (Kind::Long, Kind::Int) => Some((format!("jxrt_i32({v}, &{to})"), I32)),
            (Kind::Float, Kind::Int) => Some((format!("jxrt_f64_i32({v}, &{to})"), I32)),
            (Kind::Float, Kind::Long) => Some((format!("jxrt_f64_i64({v}, &{to})"), I64)),
            (Kind::Float, Kind::ULong) => Some((format!("jxrt_f64_u64({v}, &{to})"), U64)),
            (Kind::ULong, Kind::Int) => {
                self.fail_if(format!("{v} > INT32_MAX"), I32);
                None
            }
            (Kind::ULong, Kind::Long) => {
                self.fail_if(format!("{v} > INT64_MAX"), I64);
                None
            }
            (Kind::Int | Kind::Long, Kind::ULong) => {
                self.fail_if(format!("{v} < 0"), U64);
                None
            }
            _ => return Err(self.error("unsupported conversion")),
        };
        match test {
            Some((test, message)) => self.fail_if(test, message),
            None => self.set(d, format!("({}){v}", ty(d.1).unwrap())),
        }
        Ok(())
    }

    fn binary(&mut self, d: Slot, op: &str, x: Slot, y: Slot) -> Result<(), CliError> {
        let (a, b) = (format!("s{}", x.0), format!("s{}", y.0));
        if x.1 == Kind::Text {
            match op {
                "+" => {
                    self.fail_if(
                        format!("(uint64_t){a}->bytes + {b}->bytes > INT32_MAX"),
                        "string length out of range",
                    );
                    let value = format!("jxrt_concat({a}, {b})");
                    self.create(d, value, "string allocation failed");
                }
                "==" => self.set(d, format!("jxrt_same_text({a}, {b})")),
                _ => self.set(d, format!("!jxrt_same_text({a}, {b})")),
            }
            return Ok(());
        }
        let suffix = match x.1 {
            Kind::Long => "i64",
            Kind::ULong => "u64",
            _ => "i32",
        };
        match op {
            // Everything but these compares or needs no check.
            _ if x.1 == Kind::Float && op == "%" => self.set(d, format!("fmod({a}, {b})")),
            _ if x.1 == Kind::Float => self.set(d, format!("{a} {op} {b}")),
            "+" | "-" | "*" | "#range_index" => {
                let name = match op {
                    "+" => "add",
                    "*" => "mul",
                    _ => "sub",
                };
                let message = match (op, x.1) {
                    ("#range_index", _) => "iteration index exceeds i32".into(),
                    ("-", Kind::ULong) => "u64 underflow".into(),
                    _ => format!("{suffix} overflow"),
                };
                let test = format!("jxrt_{name}_{suffix}({a}, {b}, &s{})", d.0);
                self.fail_if(test, &message);
            }
            "%" => {
                self.fail_if(format!("{b} == 0"), "remainder by zero");
                match x.1 {
                    Kind::ULong => self.set(d, format!("{a} % {b}")),
                    // JX traps i32::MIN % -1, but defines i64::MIN % -1 as 0.
                    Kind::Long => self.set(d, format!("{b} == -1 ? 0 : {a} % {b}")),
                    _ => {
                        self.fail_if(format!("{b} == -1 && {a} == INT32_MIN"), "i32 overflow");
                        self.set(d, format!("{a} % {b}"));
                    }
                }
            }
            "<<" | ">>" | ">>>" => {
                let (width, unsigned) = match x.1 {
                    Kind::Int => (32, "uint32_t"),
                    _ => (64, "uint64_t"),
                };
                self.fail_if(
                    format!("({unsigned}){b} >= {width}"),
                    &format!("shift count must be in 0..{}", width - 1),
                );
                let t = ty(x.1).unwrap();
                self.set(
                    d,
                    match op {
                        "<<" => format!("({t})(({unsigned}){a} << {b})"),
                        ">>" if x.1 != Kind::ULong => format!("jxrt_sar_{suffix}({a}, {b})"),
                        _ => format!("({t})(({unsigned}){a} >> {b})"),
                    },
                );
            }
            // Arrays compare by identity, like the VM.
            "&" | "|" | "^" | "==" | "!=" | "<" | "<=" | ">" | ">=" => {
                self.set(d, format!("{a} {op} {b}"))
            }
            _ => return Err(self.error(&format!("unsupported operator '{op}'"))),
        }
        Ok(())
    }

    fn math(&mut self, d: Slot, b: Builtin, args: &[Slot]) {
        use Builtin::*;
        let x = format!("s{}", args[0].0);
        let arg = |i: usize| format!("s{}", args[i].0);
        let value = match b {
            Min => format!("{x} > {0} ? {0} : {x}", arg(1)),
            Max => format!("{x} < {0} ? {0} : {x}", arg(1)),
            IsEven => format!("({x} & 1) == 0"),
            IsOdd => format!("({x} & 1) != 0"),
            Abs | AbsI64 => {
                let (min, message) = match b {
                    Abs => ("INT32_MIN", "i32 overflow"),
                    _ => ("INT64_MIN", "i64 overflow"),
                };
                self.fail_if(format!("{x} == {min}"), message);
                format!("{x} < 0 ? -{x} : {x}")
            }
            AbsF64 => format!("fabs({x})"),
            Clamp | ClampI64 | ClampF64 => {
                let (low, high) = (arg(1), arg(2));
                self.fail_if(format!("!({low} <= {high})"), "invalid clamp bounds");
                format!("{low} > {x} ? {low} : {x} > {high} ? {high} : {x}")
            }
            IsNaN => format!("{x} != {x}"),
            IsFinite => format!("isfinite({x}) != 0"),
            IsInfinite => format!("isinf({x}) != 0"),
            IsNormal => format!("isnormal({x}) != 0"),
            IsSubnormal => format!("fpclassify({x}) == FP_SUBNORMAL"),
            IsNegativeZero => format!("{x} == 0.0 && signbit({x})"),
            Floor => format!("floor({x})"),
            Ceil => format!("ceil({x})"),
            Trunc => format!("trunc({x})"),
            Round => format!("nearbyint({x})"),
            Sqrt => format!("sqrt({x})"),
            SetExitCode => {
                self.fail_if(
                    format!("{x} < 0 || {x} > 255"),
                    "exit code must be in 0..255",
                );
                self.line(format!("jxrt_exit = {x};"));
                "0".into()
            }
            _ => unreachable!("checked builtin subset"),
        };
        self.set(d, value);
    }

    // A tail call to another function returns its target here instead of
    // growing the C stack. One loop per result type runs the whole chain.
    fn trampolines(&mut self, program: &ir::Program<'_>, live: &BTreeSet<usize>) {
        for &id in live {
            let f = &program.functions[id];
            let Some(result) = f.result.filter(|_| self.bounces.contains(&id)) else {
                continue;
            };
            let head = self.signature("f", id, f);
            writeln!(self.code, "\nJXRT {head} {{").unwrap();
            let params = (0..f.params).map(|i| format!("s{i}")).collect::<Vec<_>>();
            let t = ty(result).unwrap();
            self.line(format!("{t} result = b{id}({});", params.join(", ")));
            self.line("while (jxrt_next) {");
            self.line("int32_t next = jxrt_next;");
            self.line("jxrt_next = 0;");
            self.line("switch (next) {");
            for &to in &self.landings.clone() {
                let g = &program.functions[to];
                if g.result.map(chain) != f.result.map(chain) {
                    continue;
                }
                let prefix = if self.bounces.contains(&to) { "b" } else { "f" };
                let args = (0..g.params)
                    .map(|i| format!("t{to}.a{i}"))
                    .collect::<Vec<_>>();
                let args = args.join(", ");
                self.line(format!(
                    "case {}: result = {prefix}{to}({args}); break;",
                    to + 1
                ));
            }
            self.line("}");
            self.line("}");
            self.line("return result;");
            self.code.push_str("}\n");
        }
    }

    /// Check and copy the arguments, call the function, and copy its result.
    fn wrapper(&mut self, entry: &Entry<'_>, f: &Function, file: &str) {
        let Entry {
            function,
            name,
            export,
            given,
        } = entry;
        let header = self.header;
        let report = |message: &str| {
            let message = format!("{function}: {message}");
            match header {
                Some(header) => format!(
                    "{header}{}{}",
                    diagnostic::source(Some(file)),
                    diagnostic::detail(None, &message)
                ),
                None => format!("{file}: {message}"),
            }
        };
        let fail = |test: String, message: &str| {
            format!("if ({test}) jxrt_fail({});", quoted(&report(message)))
        };
        let head = prototype(entry, f);
        // The part that can fail runs below the function that returns errors.
        let body = head.replacen(&format!("jx_{name}("), &format!("w_{name}("), 1);
        writeln!(self.code, "\nJXRT_BODY {body} {{").unwrap();
        self.line("jxrt_start();");
        let mut args = Vec::new();
        for (i, &k) in f.slots[..*given].iter().enumerate() {
            if elements(k).is_none() {
                args.push(format!("a{i}"));
                continue;
            }
            let argument = |problem: &str| format!("argument {} {problem}", i + 1);
            self.line(fail(
                format!("a{i}_len > INT32_MAX"),
                &argument("is too long"),
            ));
            self.line(fail(format!("!a{i} && a{i}_len"), &argument("is NULL")));
            if let Some(n) = k.fixed_len() {
                self.line(fail(
                    format!("a{i}_len != {n}"),
                    &argument(&format!("must have {n} elements")),
                ));
            }
            let value = if k == Kind::Text {
                self.line(fail(
                    format!("!jxrt_utf8(a{i}, a{i}_len)"),
                    &argument("is not valid UTF-8"),
                ));
                format!("jxrt_text_new(a{i}, a{i}_len, NULL, 0)")
            } else if texts(k) {
                // The index and the problem are known only at run time.
                const PROBLEM: &str = "<problem>";
                let report = report(&argument(&format!("at index {PROBLEM}")));
                let (before, after) = report.rsplit_once(PROBLEM).unwrap();
                self.line(format!(
                    "jxrt_check_texts(a{i}, a{i}_lens, a{i}_len, {}, {});",
                    quoted(before),
                    quoted(after)
                ));
                format!("jxrt_texts_in(a{i}, a{i}_lens, a{i}_len)")
            } else {
                format!(
                    "jxrt_array_in({}, a{i}, a{i}_len)",
                    tag(k.element().unwrap())
                )
            };
            self.line(format!("{} p{i} = {value};", ty(k).unwrap()));
            self.line(fail(format!("!p{i}"), "out of memory"));
            args.push(format!("p{i}"));
        }
        // Like a JX call, pass an unused value and a mask bit for each default.
        let mut masks = vec![0u32; f.params - export.params];
        for (i, &k) in f.slots[..export.params].iter().enumerate().skip(*given) {
            let (word, bit) = super::abi::mask_bit(i);
            masks[word] |= bit;
            args.push(match k {
                Kind::Text => self.text(""),
                _ => "0".into(),
            });
        }
        args.extend(masks.into_iter().map(|mask| int(mask as i32)));
        let call = format!("f{}({})", export.id, args.join(", "));
        match (f.result, returned(f)) {
            (Some(k), Some(element)) => {
                let length = if k == Kind::Text { "bytes" } else { "len" };
                self.line(format!("{} value = {call};", ty(k).unwrap()));
                self.line(format!("size_t length = (size_t)value->{length};"));
                if texts(k) {
                    self.line("size_t *lens;");
                    self.line("const char **copy = jxrt_texts_out(value, &lens);");
                } else {
                    self.line(format!(
                        "{element} *copy = jxrt_copy_out(value->data, length * sizeof({element}));"
                    ));
                }
                self.line(fail("!copy".into(), "out of memory"));
                self.line(format!("jxrt_drop_{}(value);", group(k).unwrap()));
                if texts(k) {
                    self.line("if (result_lens) *result_lens = lens;");
                }
                self.line("if (result_len) *result_len = length;");
                self.line("return copy;");
            }
            (Some(Kind::Unit | Kind::Variant), _) => self.line(format!("{call};")),
            _ => self.line(format!("return {call};")),
        }
        writeln!(self.code, "}}\nJX_EXPORT {head};\nJX_EXPORT {head} {{").unwrap();
        let mut args = Vec::new();
        for (i, &k) in f.slots[..*given].iter().enumerate() {
            args.push(format!("a{i}"));
            if texts(k) {
                args.push(format!("a{i}_lens"));
            }
            args.extend(elements(k).map(|_| format!("a{i}_len")));
        }
        if f.result.is_some_and(texts) {
            args.push("result_lens".into());
        }
        args.extend(returned(f).map(|_| "result_len".into()));
        let call = format!("w_{name}({});", args.join(", "));
        let (failed, call) = match (f.result, returned(f)) {
            (Some(k), Some(_)) if texts(k) => (
                "if (result_lens) *result_lens = NULL; if (result_len) *result_len = 0; return NULL",
                format!("return {call}"),
            ),
            (_, Some(_)) => (
                "if (result_len) *result_len = 0; return NULL",
                format!("return {call}"),
            ),
            (Some(Kind::Unit | Kind::Variant), _) => ("return", call),
            _ => ("return 0", format!("return {call}")),
        };
        self.line(format!("JXRT_CALL({failed})"));
        self.line(call);
        self.code.push_str("}\n");
    }

    fn entry(&mut self, program: &ir::Program<'_>, exports: &[Entry<'_>]) {
        self.code
            .push_str("\n#ifdef JX_NO_MAIN\nstatic void jxrt_roots(void) {\n");
        let mut globals = self
            .globals
            .iter()
            .map(|(&g, &k)| (g, k))
            .collect::<Vec<_>>();
        globals.sort_unstable_by_key(|g| g.0);
        for (g, k) in globals {
            if let Some(kind) = group(k) {
                self.line(format!("jxrt_mark_{kind}(g{g});"));
            }
        }
        self.code.push_str(
            "}\n#endif\nstatic void jxrt_start(void) {\n#ifdef JX_NO_MAIN\n    \
             if (jxrt_state == 3) jxrt_fail(jxrt_start_message);\n#endif\n    \
             if (jxrt_state) return;\n    jxrt_state = 1;\n",
        );
        for id in 0..program.initializers {
            self.line(format!("f{id}();"));
        }
        self.code.push_str(
            "    jxrt_state = 2;\n}\n\
             #if defined JX_NO_MAIN && !defined JX_SHARED\nvoid jxrt_init(void);\n\
             void jxrt_init(void) {\n    JXRT_CALL(return)\n    jxrt_start();\n}\n#endif\n",
        );
        if exports
            .iter()
            .any(|e| returned(&program.functions[e.export.id]).is_some())
        {
            self.code.push_str(
                "\nJX_EXPORT void jxrt_free(void *result);\n\
                 JX_EXPORT void jxrt_free(void *result) { free(result); }\n",
            );
        }
        for entry in exports {
            let id = entry.export.id;
            self.wrapper(entry, &program.functions[id], program.sources[id]);
        }
        self.code.push_str(
            "\n#ifndef JX_NO_MAIN\nint main(void) {\n#ifdef SIGPIPE\n    \
             signal(SIGPIPE, SIG_IGN);\n#endif\n    jxrt_start();\n    return jxrt_exit;\n}\n#endif\n",
        );
    }
}

/// Tail calls stay within one result type, except that one can upcast.
fn chain(k: Kind) -> Kind {
    match k {
        Kind::Record(_) => Kind::Record(StructId(0)),
        k => k,
    }
}

fn keep(k: Kind, value: String) -> String {
    match group(k) {
        Some(g) => format!("jxrt_keep_{g}({value})"),
        None => value,
    }
}

fn kept(s: Slot) -> String {
    keep(s.1, format!("s{}", s.0))
}
