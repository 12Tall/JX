//! Optional LLVM AOT. Reuse the verified JX IR, including its resolved
//! call graph and initialization order. LLVM promotes the virtual slots.
mod arithmetic;
use super::{
    host,
    ir::{self, Function, Kind, Op, Slot},
    x64,
};
use crate::{
    CliError, diagnostic,
    lexer::Pos,
    module::{ModuleError, ModuleGraph},
};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
    io::Write as _,
    path::Path,
    process::{Command, Stdio},
};

pub(crate) fn build(
    graph: &ModuleGraph,
    output: &str,
    header: Option<&str>,
    emit_ir: bool,
) -> Result<(), CliError> {
    let program = ir::program(graph, x64::INTERNAL)?;
    let text = generate(&program, header)?;
    if emit_ir {
        let [_, error] = crate::stdlib::fs::write_text_new(output, &text.into());
        if !error.is_empty() {
            return Err(format!("{output}: {error}").into());
        }
        return Ok(());
    }
    // Static musl jx cannot dlopen a host libLLVM. Pass only generated IR,
    // never source, output paths or user-selected compiler flags.
    let mut child = Command::new("python3")
        .args(["-I", "-S", "-B", "-c", include_str!("llvm/compile.py")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("LLVM backend: cannot launch python3: {e}"))?;
    let sent = child.stdin.take().unwrap().write_all(text.as_bytes());
    let result = child
        .wait_with_output()
        .map_err(|e| format!("LLVM backend: {e}"))?;
    if !result.status.success() {
        let reason = String::from_utf8_lossy(&result.stderr);
        return Err(format!("LLVM backend ({}): {}", result.status, reason.trim()).into());
    }
    sent.map_err(|e| format!("LLVM backend: {e}"))?;
    if !result.stdout.starts_with(b"\x7fELF\x02\x01") {
        return Err("LLVM backend: missing ELF output".into());
    }
    host::publish(Path::new(output), &result.stdout).map_err(|e| format!("{output}: {e}"))?;
    Ok(())
}

fn ty(k: Kind) -> &'static str {
    match k {
        Kind::Int => "i32",
        Kind::Long => "i64",
        Kind::Bool => "i1",
        Kind::Float => "double",
        Kind::Text => "ptr",
        Kind::Unit => "i8",
        _ => unreachable!("checked scalar subset"),
    }
}

struct Emitter<'a> {
    code: String,
    data: String,
    literals: HashMap<String, String>,
    globals: HashSet<usize>,
    next: usize,
    decimal: bool,
    file: &'a str,
    pos: Pos,
    header: Option<&'a str>,
}

fn generate(program: &ir::Program<'_>, header: Option<&str>) -> Result<String, CliError> {
    let mut e = Emitter {
        code: String::new(),
        data: include_str!("llvm/runtime.ll").into(),
        literals: HashMap::new(),
        globals: HashSet::new(),
        next: 0,
        decimal: false,
        file: "",
        pos: Pos { line: 1, col: 1 },
        header,
    };
    let targets = program
        .functions
        .iter()
        .enumerate()
        .collect::<HashMap<_, _>>();
    for (id, f) in program.functions.iter().enumerate() {
        e.file = program.sources[id];
        e.pos = f
            .ops
            .first()
            .map_or(Pos { line: 1, col: 1 }, |(pos, _)| *pos);
        if f.slots.len() > 512 || f.params > 64 {
            return Err(e.error("at most 512 slots and 64 parameters per function"));
        }
        for kind in f.slots.iter().copied().chain(f.result) {
            if !matches!(
                kind,
                Kind::Int | Kind::Long | Kind::Bool | Kind::Float | Kind::Text | Kind::Unit
            ) {
                return Err(e.error(&format!("unsupported type {kind:?}")));
            }
        }
        f.verify_for(x64::INTERNAL)?;
        f.verify_calls(&targets, |_, _| {})?;
    }
    for t in ["i32", "i64"] {
        for op in ["sadd", "ssub", "smul"] {
            writeln!(
                e.data,
                "declare {{ {t}, i1 }} @llvm.{op}.with.overflow.{t}({t}, {t})"
            )
            .unwrap();
        }
    }
    for (id, f) in program.functions.iter().enumerate() {
        e.function(id, f, &program.sources)?;
    }
    if e.decimal {
        e.decimal_helper()?;
    }
    e.line("define i32 @main() {");
    for id in 0..program.initializers {
        e.line(format!("call tailcc void @f{id}(i32 0)"));
    }
    e.line("ret i32 0\n}");
    e.data.push_str(&e.code);
    Ok(e.data)
}

impl<'a> Emitter<'a> {
    fn error(&self, message: &str) -> CliError {
        ModuleError::new(
            self.file,
            self.pos.error(format!("LLVM backend: {message}")),
        )
        .into()
    }
    fn line(&mut self, text: impl std::fmt::Display) {
        writeln!(self.code, "  {text}").unwrap();
    }
    fn fresh(&mut self) -> usize {
        self.next += 1;
        self.next
    }
    fn value(&mut self, op: impl std::fmt::Display) -> String {
        let id = self.fresh();
        self.line(format!("%v{id} = {op}"));
        format!("%v{id}")
    }
    fn load(&mut self, Slot(id, k): Slot) -> String {
        self.value(format!("load {}, ptr %s{id}", ty(k)))
    }
    fn store(&mut self, Slot(id, k): Slot, x: impl std::fmt::Display) {
        self.line(format!("store {} {x}, ptr %s{id}", ty(k)));
    }

    // No identifiers or syntax are derived from input text. Encode every byte.
    fn constant(&mut self, s: &str) -> String {
        if let Some(name) = self.literals.get(s) {
            return name.clone();
        }
        let name = format!("@str{}", self.literals.len());
        let n = s.len();
        write!(
            self.data,
            "{name} = private constant {{i64, [{n} x i8]}} {{i64 {n}, [{n} x i8] c\""
        )
        .unwrap();
        for b in s.bytes() {
            write!(self.data, "\\{b:02X}").unwrap();
        }
        self.data.push_str("\"}, align 8\n");
        self.literals.insert(s.into(), name.clone());
        name
    }

    fn guard(&mut self, ok: String, message: &str) {
        let id = self.fresh();
        self.line(format!(
            "br i1 {ok}, label %ok{id}, label %err{id}\nerr{id}:"
        ));
        let pos = self.pos;
        let report = match self.header {
            Some(header) => format!(
                "{header}{}{}\n",
                diagnostic::source(Some(self.file)),
                diagnostic::detail(Some((pos.line, pos.col)), message)
            ),
            None => format!("{}:{pos}: {message}\n", self.file),
        };
        let s = self.constant(&report);
        self.line(format!(
            "call void @bytes(i32 2, ptr getelementptr (i8, ptr {s}, i64 8), i64 {})",
            report.len()
        ));
        self.line(format!("call void @_exit(i32 1)\nunreachable\nok{id}:"));
    }

    fn check_depth(&mut self) {
        let ok = self.value(format!("icmp ult i32 %depth, {}", super::MAX_DEPTH));
        self.guard(ok, "call depth exceeded");
    }

    fn global(&mut self, id: usize, k: Kind, name: Option<&str>) {
        if self.globals.insert(id) {
            writeln!(self.data,"@g{id} = internal global {} zeroinitializer\n@ready{id} = internal global i1 false",ty(k)).unwrap();
        }
        if let Some(name) = name {
            let ok = self.value(format!("load i1, ptr @ready{id}"));
            self.guard(ok, &format!("cannot access '{name}' before initialization"));
        }
    }

    fn function(&mut self, id: usize, f: &Function, sources: &[&'a str]) -> Result<(), CliError> {
        self.file = sources[id];
        let result = f.result.map_or("void", ty);
        write!(
            self.code,
            "define internal tailcc {result} @f{id}(i32 %depth"
        )
        .unwrap();
        for (i, &k) in f.slots[..f.params].iter().enumerate() {
            write!(self.code, ", {} %a{i}", ty(k)).unwrap();
        }
        self.code.push_str(") {\nentry:\n");
        for (i, &k) in f.slots.iter().enumerate() {
            self.line(format!("%s{i} = alloca {}", ty(k)));
            if i < f.params {
                self.store(Slot(i, k), format!("%a{i}"));
            }
        }
        self.line("br label %b0");
        for (i, &(pos, ref op)) in f.ops.iter().enumerate() {
            self.pos = pos;
            writeln!(self.code, "b{i}:").unwrap();
            let next = i + 1;
            match *op {
                Op::Source(module) => self.file = sources[module.unwrap_or(id)],
                Op::Imm(d, n) => self.store(d, n),
                Op::Long(d, n) => self.store(d, n),
                Op::Float(d, x) => self.store(d, format!("0x{:016X}", x.to_bits())),
                Op::Text(d, ref text) => {
                    let s = self.constant(text);
                    self.store(d, s);
                }
                Op::Copy(d, x) => {
                    let v = self.load(x);
                    self.store(d, v);
                }
                Op::Global(d, i, ref name) => {
                    self.global(i, d.1, Some(name));
                    let v = self.value(format!("load {}, ptr @g{i}", ty(d.1)));
                    self.store(d, v);
                }
                Op::SetGlobal(i, x, ref name) => {
                    self.global(i, x.1, name.as_deref());
                    let v = self.load(x);
                    self.line(format!(
                        "store {} {v}, ptr @g{i}\n  store i1 true, ptr @ready{i}",
                        ty(x.1)
                    ));
                }
                Op::Binary(d, op, x, y) => self.binary(d, op, x, y)?,
                Op::Widen(d, x) | Op::Cast(d, x) | Op::Narrow(d, x) => self.convert(d, x)?,
                Op::Negate(d, x) => {
                    let v = self.load(x);
                    let neg = if x.1 == Kind::Float {
                        self.value(format!("fneg double {v}"))
                    } else {
                        self.checked("ssub", "i64", "0", &v, "i64 overflow")
                    };
                    self.store(d, neg);
                }
                Op::Require(test, ref message) => {
                    let ok = self.load(test);
                    self.guard(ok, message);
                }
                Op::CheckDepth => self.check_depth(),
                Op::Jump(to) => {
                    self.line(format!("br label %b{to}"));
                    continue;
                }
                Op::Unless(test, to) => {
                    let ok = self.load(test);
                    self.line(format!("br i1 {ok}, label %b{next}, label %b{to}"));
                    continue;
                }
                Op::Call(dst, target, ref args) => {
                    let depth = if dst.is_some() {
                        self.check_depth();
                        self.value("add i32 %depth, 1")
                    } else {
                        "%depth".into()
                    };
                    let mut params = format!("i32 {depth}");
                    for &x in args {
                        write!(params, ", {} {}", ty(x.1), self.load(x)).unwrap();
                    }
                    if let Some(d) = dst {
                        let v = self.value(format!("call tailcc {} @f{target}({params})", ty(d.1)));
                        self.store(d, v);
                    } else {
                        let v = self.value(format!(
                            "musttail call tailcc {result} @f{target}({params})"
                        ));
                        self.line(format!("ret {result} {v}"));
                        continue;
                    }
                }
                Op::Return(x) => {
                    let v = self.load(x);
                    self.line(format!("ret {} {v}", ty(x.1)));
                    continue;
                }
                Op::Print(ref args) => self.print(args),
                Op::Temporary(_) | Op::Drop(_) | Op::Leave { count: 0, .. } => {}
                Op::Builtin(_, b, _) => {
                    return Err(self.error(&format!("unsupported builtin {b:?}")));
                }
                _ => return Err(self.error("instruction outside the scalar subset")),
            }
            self.line(format!("br label %b{next}"));
        }
        writeln!(self.code, "b{}:", f.ops.len()).unwrap();
        self.line(if f.result.is_none() {
            "ret void\n}"
        } else {
            "unreachable\n}"
        });
        Ok(())
    }

    fn print(&mut self, args: &[Slot]) {
        for (i, &x) in args.iter().enumerate() {
            if i != 0 {
                self.line("call void @bytes(i32 1, ptr @space, i64 1)");
            }
            let v = self.load(x);
            let (name, t, value) = match x.1 {
                Kind::Int => ("int", "i64", self.value(format!("sext i32 {v} to i64"))),
                Kind::Long => ("int", "i64", v),
                Kind::Bool => ("bool", "i1", v),
                Kind::Text => ("text", "ptr", v),
                Kind::Float => {
                    self.decimal = true;
                    ("float", "double", v)
                }
                _ => unreachable!("verified print operand"),
            };
            self.line(format!("call void @print_{name}({t} {value})"));
        }
        self.line("call void @bytes(i32 1, ptr @newline, i64 1)");
    }

    // The bundled decimal formatter takes integer bits in RDI and a buffer
    // in RSI. Adapt its length result from RDX to the SysV return register.
    fn decimal_helper(&mut self) -> Result<(), CliError> {
        let runtime = x64::Runtime::linux();
        let bytes = x64::Runtime::helper(runtime.decimal, "decimal")?;
        self.data.push_str("module asm \".text\\0A.hidden jx_decimal\\0Ajx_decimal:\\0A pushq %rbp\\0A call .Ldecimal\\0A popq %rbp\\0A movq %rdx, %rax\\0A retq\\0A.Ldecimal:\\0A\"\n");
        for chunk in bytes.chunks(24) {
            self.data.push_str("module asm \".byte ");
            for (i, b) in chunk.iter().enumerate() {
                if i > 0 {
                    self.data.push(',');
                }
                write!(self.data, "{b}").unwrap();
            }
            self.data.push_str("\"\n");
        }
        self.data.push_str(
            "declare hidden i64 @jx_decimal(i64, ptr)
define internal void @print_float(double %x) {
  %buf = alloca [352 x i8], align 16
  %bits = bitcast double %x to i64
  %n = call i64 @jx_decimal(i64 %bits, ptr %buf)
  call void @bytes(i32 1, ptr %buf, i64 %n)
  ret void
}\n",
        );
        Ok(())
    }
}
