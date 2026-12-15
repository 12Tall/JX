//! Stack bytecode for the interpreter. JX calls use explicit frames, not the Rust call stack.
use crate::lexer::{Pos, Result};
use crate::module::{Module, ModuleError, ModuleGraph, ModuleResult};
use crate::scope::Scope;
use crate::syntax::{
    Expr, Expression, Param, Pattern, PatternKind, Program, RecordKind, Statement, Stmt, SwitchArm,
    TypeRef, parse,
};
use crate::value::{ArrayConstraintUndo, StructDef, StructId, Type, Value};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;

type Structs = HashMap<String, Rc<StructDef>>;

fn resolve_type(
    ty: &mut TypeRef,
    pos: Pos,
    lookup: &impl Fn(&str) -> Option<StructId>,
) -> Result<()> {
    match ty {
        Type::Named(name) => {
            *ty = Type::Struct(
                lookup(name).ok_or_else(|| pos.error(format!("unknown type '{name}'")))?,
            );
        }
        Type::Array(element, _) | Type::DynArray(element) => resolve_type(element, pos, lookup)?,
        _ => {}
    }
    Ok(())
}

// Assign IDs to all declarations before resolving their fields. Keep the new
// definitions separate until this submission has passed name resolution.
fn collect_structs(program: &[Stmt], existing: &Structs, base: usize) -> Result<Structs> {
    let mut ids = HashMap::new();
    let mut declarations = Vec::new();
    for stmt in program {
        if let Statement::StructDecl(name, fields) = &stmt.kind {
            let id = StructId(base + declarations.len());
            if existing.contains_key(name) || ids.insert(name.as_str(), id).is_some() {
                return Err(stmt
                    .pos
                    .error(format!("struct '{name}' is already defined")));
            }
            declarations.push((name, fields, stmt.pos));
        }
    }
    let mut defs = Vec::new();
    for (name, fields, _) in &declarations {
        let fields = fields
            .iter()
            .map(|field| {
                let mut ty = field.ty.clone();
                resolve_type(&mut ty, field.pos, &|name| {
                    ids.get(name)
                        .copied()
                        .or_else(|| existing.get(name).map(|def| def.id))
                })?;
                Ok((field.name.clone(), ty))
            })
            .collect::<Result<_>>()?;
        defs.push(StructDef::new(ids[name.as_str()], (*name).clone(), fields));
    }

    // A directly required struct, including one inside a nonempty fixed array,
    // must be constructible first. Dynamic and empty arrays break the dependency.
    let mut required = vec![0; defs.len()];
    let mut dependents = vec![Vec::new(); defs.len()];
    for (i, def) in defs.iter().enumerate() {
        for mut ty in def.field_types() {
            while let Type::Array(element, len) = ty {
                if *len == 0 {
                    break;
                }
                ty = element;
            }
            if let Type::Struct(StructId(id)) = ty
                && *id >= base
            {
                required[i] += 1;
                dependents[id - base].push(i);
            }
        }
    }
    let mut ready: Vec<_> = (0..defs.len()).filter(|&i| required[i] == 0).collect();
    while let Some(i) = ready.pop() {
        for &parent in &dependents[i] {
            required[parent] -= 1;
            if required[parent] == 0 {
                ready.push(parent);
            }
        }
    }
    if let Some(i) = required.iter().position(|&count| count != 0) {
        let (name, _, pos) = declarations[i];
        return Err(pos.error(format!("struct '{name}' has a required field cycle")));
    }
    Ok(defs
        .into_iter()
        .map(|def| (def.name.clone(), Rc::new(def)))
        .collect())
}

struct Resolver<'a> {
    existing: &'a Structs,
    pending: &'a Structs,
}

impl Resolver<'_> {
    fn lookup(&self, name: &str) -> Option<&Rc<StructDef>> {
        self.pending.get(name).or_else(|| self.existing.get(name))
    }

    fn ty(&self, ty: &mut TypeRef, pos: Pos) -> Result<()> {
        resolve_type(ty, pos, &|name| self.lookup(name).map(|def| def.id))
    }

    fn expr(&self, expr: &mut Expr) -> Result<()> {
        match &mut expr.kind {
            Expression::Literal(_) | Expression::Name(_) => {}
            Expression::Unary(_, operand) | Expression::Property(operand, _) => {
                self.expr(operand)?
            }
            Expression::Binary(_, lhs, rhs) | Expression::Index(lhs, rhs) => {
                self.expr(lhs)?;
                self.expr(rhs)?;
            }
            Expression::Choose(test, yes, no) => {
                self.expr(test)?;
                self.expr(yes)?;
                self.expr(no)?;
            }
            Expression::Call(_, args) | Expression::Array(args) | Expression::Template(args) => {
                self.exprs(args)?
            }
            Expression::MethodCall { target, args, .. } => {
                self.expr(target)?;
                self.exprs(args)?;
            }
            Expression::Record(kind, fields) => {
                if let RecordKind::Named(name) = kind {
                    let def = self
                        .lookup(name)
                        .ok_or_else(|| expr.pos.error(format!("unknown struct '{name}'")))?;
                    let mut seen = vec![false; def.field_names().len()];
                    for field in &*fields {
                        let slot = def.slot(&field.name).ok_or_else(|| {
                            field
                                .pos
                                .error(format!("unknown field '{}' in struct '{name}'", field.name))
                        })?;
                        seen[slot] = true; // Duplicates were rejected by the parser.
                    }
                    if let Some(slot) = seen.iter().position(|present| !present) {
                        let field = &def.field_names()[slot];
                        return Err(expr
                            .pos
                            .error(format!("missing field '{field}' in struct '{name}'")));
                    }
                    *kind = RecordKind::Struct(Rc::clone(def));
                }
                for field in fields {
                    self.expr(&mut field.value)?;
                }
            }
        }
        Ok(())
    }

    fn exprs(&self, exprs: &mut [Expr]) -> Result<()> {
        for expr in exprs {
            self.expr(expr)?;
        }
        Ok(())
    }

    fn statements(&self, body: &mut [Stmt]) -> Result<()> {
        for stmt in body {
            self.statement(stmt)?;
        }
        Ok(())
    }

    fn statement(&self, stmt: &mut Stmt) -> Result<()> {
        match &mut stmt.kind {
            Statement::StructDecl(..) | Statement::Break | Statement::Continue => {}
            Statement::Define(param, _, expr) => {
                self.ty(&mut param.ty, stmt.pos)?;
                self.expr(expr)?;
            }
            Statement::DefinePattern(_, _, expr)
            | Statement::Assign(_, expr)
            | Statement::Return(expr)
            | Statement::Evaluate(expr) => self.expr(expr)?,
            Statement::Print(args) => self.exprs(args)?,
            Statement::AssignIndex {
                target, index, rhs, ..
            } => {
                self.expr(target)?;
                self.expr(index)?;
                self.expr(rhs)?;
            }
            Statement::AssignProperty { target, rhs, .. } => {
                self.expr(target)?;
                self.expr(rhs)?;
            }
            Statement::Function(_, params, result, body) => {
                for param in params {
                    self.ty(&mut param.ty, param.pos)?;
                    if let Some(default) = &mut param.default {
                        self.expr(default)?;
                    }
                }
                self.ty(result, stmt.pos)?;
                self.statements(body)?;
            }
            Statement::Block(body) => self.statements(body)?,
            Statement::If(test, yes, no) => {
                self.expr(test)?;
                self.statements(yes)?;
                self.statements(no)?;
            }
            Statement::While(test, body) => {
                self.expr(test)?;
                self.statements(body)?;
            }
            Statement::DoWhile(test, body) => {
                self.statements(body)?;
                self.expr(test)?;
            }
            Statement::Switch(value, arms) => {
                self.expr(value)?;
                for arm in arms {
                    if let Some(test) = &mut arm.test {
                        self.expr(test)?;
                    }
                    self.statements(&mut arm.body)?;
                }
            }
            Statement::For {
                init,
                test,
                step,
                body,
            } => {
                if let Some(init) = init {
                    self.statement(init)?;
                }
                self.expr(test)?;
                if let Some(step) = step {
                    self.statement(step)?;
                }
                self.statements(body)?;
            }
        }
        Ok(())
    }
}

enum Op {
    Push(Value),
    Local(usize),
    Global(String),
    DefineGlobal(String),
    SetGlobal(String),
    SetLocal(usize, Type),
    Cast(Type),
    Unary(&'static str),
    Binary(&'static str),
    JumpUnless(usize),
    JumpCase(usize),
    Jump(usize),
    Truncate(usize),
    Discard,
    Print(usize),
    Fail(String),
    ToText,
    JoinText(usize),
    MakeArray(usize),
    MakeStruct(Rc<StructDef>, Vec<(usize, Pos)>),
    MakeObject(Vec<String>),
    Destructure(PatternKind, Vec<(Option<String>, Pos)>),
    Index,
    ReadIndexForUpdate,
    Property(String),
    ReadPropertyForUpdate(String),
    AssignProperty(String),
    AssignIndex,
    MethodCall {
        name: String,
        argc: usize,
    },
    Call {
        name: String,
        argc: usize,
        tail: bool,
    },
    Return,
}

type Code = Vec<(Pos, Op)>;

struct Control {
    slots: usize,
    breaks: Vec<usize>,
    continues: Option<Vec<usize>>, // Only loops accept continue.
}

enum LoopTest<'a> {
    Before(&'a Expr),
    After(&'a Expr),
}

struct Compiler<'a> {
    code: Code,
    controls: Vec<Control>,
    imports: &'a Imports,
}

impl Compiler<'_> {
    fn new(imports: &Imports) -> Compiler<'_> {
        Compiler {
            code: Vec::new(),
            controls: Vec::new(),
            imports,
        }
    }

    fn emit(&mut self, pos: Pos, op: Op) -> usize {
        let at = self.code.len();
        self.code.push((pos, op));
        at
    }

    fn patch(&mut self, at: usize) {
        let end = self.code.len();
        match &mut self.code[at].1 {
            Op::JumpUnless(target) | Op::JumpCase(target) | Op::Jump(target) => *target = end,
            _ => unreachable!("not a jump"),
        }
    }

    fn expr(&mut self, scope: &Scope, expr: &Expr, tail: bool) {
        let pos = expr.pos;
        let op = match &expr.kind {
            Expression::Literal(v) => Op::Push(v.clone()),
            Expression::Name(name) => match scope.lookup(name, pos) {
                Ok(Some(local)) => Op::Local(local.index),
                Ok(None) => Op::Global(name.clone()),
                Err(e) => Op::Fail(e.message),
            },
            Expression::Unary(op, e) => {
                self.expr(scope, e, false);
                Op::Unary(op)
            }
            Expression::Binary(op, a, b) => {
                self.expr(scope, a, false);
                self.expr(scope, b, false);
                Op::Binary(op)
            }
            Expression::Choose(test, yes, no) => {
                self.expr(scope, test, false);
                let branch = self.emit(pos, Op::JumpUnless(0));
                self.expr(scope, yes, tail);
                let end = self.emit(pos, Op::Jump(0));
                self.patch(branch);
                self.expr(scope, no, tail);
                self.patch(end);
                return;
            }
            Expression::Template(parts) => {
                for part in parts {
                    self.expr(scope, part, false);
                    // Snapshot each value before a later interpolation can mutate it.
                    if !matches!(&part.kind, Expression::Literal(Value::Text(_))) {
                        self.emit(part.pos, Op::ToText);
                    }
                }
                Op::JoinText(parts.len())
            }
            Expression::Array(elements) => {
                for elem in elements {
                    self.expr(scope, elem, false);
                }
                Op::MakeArray(elements.len())
            }
            Expression::Record(kind, fields) => {
                for field in fields {
                    self.expr(scope, &field.value, false);
                }
                match kind {
                    RecordKind::Struct(def) => Op::MakeStruct(
                        Rc::clone(def),
                        fields
                            .iter()
                            .map(|field| (def.slot(&field.name).unwrap(), field.pos))
                            .collect(),
                    ),
                    RecordKind::Object => {
                        Op::MakeObject(fields.iter().map(|field| field.name.clone()).collect())
                    }
                    RecordKind::Named(_) => unreachable!("structs are resolved before compilation"),
                }
            }
            Expression::Index(target, idx) => {
                self.expr(scope, target, false);
                self.expr(scope, idx, false);
                Op::Index
            }
            Expression::Property(target, prop) => {
                self.expr(scope, target, false);
                Op::Property(prop.clone())
            }
            Expression::MethodCall {
                target,
                method,
                args,
            } => {
                self.expr(scope, target, false);
                for arg in args {
                    self.expr(scope, arg, false);
                }
                Op::MethodCall {
                    name: method.clone(),
                    argc: args.len(),
                }
            }
            Expression::Call(name, args) => match scope.lookup(name, pos) {
                Err(e) => Op::Fail(e.message),
                Ok(Some(_)) => Op::Fail(format!("'{name}' is not callable")),
                Ok(None) => {
                    for arg in args {
                        self.expr(scope, arg, false);
                    }
                    Op::Call {
                        name: name.clone(),
                        argc: args.len(),
                        tail,
                    }
                }
            },
        };
        self.emit(pos, op);
    }

    fn destructure(&mut self, scope: &Scope, pattern: &Pattern, rhs: &Expr) {
        self.expr(scope, rhs, false);
        let reads = pattern
            .bindings
            .iter()
            .map(|b| (b.field.clone(), b.pos))
            .collect();
        self.emit(pattern.pos, Op::Destructure(pattern.kind, reads));
    }

    fn block(&mut self, pos: Pos, parent: &Scope, body: &[Stmt]) -> Result<()> {
        let mut scope = Scope::new(Some(parent), body);
        for stmt in body {
            self.statement(&mut scope, stmt)?;
        }
        if scope.slots > parent.slots {
            self.emit(pos, Op::Truncate(parent.slots));
        }
        Ok(())
    }

    fn compile_loop<'a>(
        &mut self,
        pos: Pos,
        scope: &mut Scope<'a>,
        test: LoopTest<'_>,
        step: Option<&'a Stmt>,
        body: &[Stmt],
    ) -> Result<()> {
        let start = self.code.len();
        let mut control = Control {
            slots: scope.slots,
            breaks: Vec::new(),
            continues: Some(Vec::new()),
        };
        if let LoopTest::Before(test) = test {
            self.expr(scope, test, false);
            control.breaks.push(self.emit(pos, Op::JumpUnless(0)));
        }
        self.controls.push(control);
        self.block(pos, scope, body)?;
        let mut current = self.controls.pop().unwrap();
        // Both normal completion and continue leave the body scope before
        // the for step or do-while condition.
        for jump in current.continues.unwrap() {
            self.patch(jump);
        }
        if let Some(step) = step {
            self.statement(scope, step)?;
        }
        if let LoopTest::After(test) = test {
            self.expr(scope, test, false);
            current.breaks.push(self.emit(test.pos, Op::JumpUnless(0)));
        }
        self.emit(pos, Op::Jump(start));
        for jump in current.breaks {
            self.patch(jump);
        }
        Ok(())
    }

    fn compile_switch(
        &mut self,
        pos: Pos,
        scope: &Scope,
        value: &Expr,
        arms: &[SwitchArm],
    ) -> Result<()> {
        // The discriminant stays on the stack only during dispatch. Every
        // arm starts with the original stack layout, including on fallthrough.
        self.expr(scope, value, false);
        let mut entries = Vec::with_capacity(arms.len());
        for arm in arms {
            entries.push(arm.test.as_ref().map(|test| {
                self.expr(scope, test, false);
                self.emit(test.pos, Op::JumpCase(0))
            }));
        }
        self.emit(pos, Op::Discard);
        let fallback = self.emit(pos, Op::Jump(0));
        let mut has_default = false;
        self.controls.push(Control {
            slots: scope.slots,
            breaks: Vec::new(),
            continues: None,
        });
        for (arm, entry) in arms.iter().zip(entries) {
            has_default |= entry.is_none();
            self.patch(entry.unwrap_or(fallback));
            self.block(pos, scope, &arm.body)?;
        }
        if !has_default {
            self.patch(fallback);
        }
        for jump in self.controls.pop().unwrap().breaks {
            self.patch(jump);
        }
        Ok(())
    }

    fn statement<'a>(&mut self, scope: &mut Scope<'a>, stmt: &'a Stmt) -> Result<()> {
        let pos = stmt.pos;
        match &stmt.kind {
            Statement::Function(..) | Statement::StructDecl(..) => {
                unreachable!("only top-level functions and structs are parsed")
            }
            Statement::Define(p, mutable, expr) => {
                // Keep the initializer's value on the stack as the next local slot.
                self.expr(scope, expr, false);
                if p.ty != Type::Dynamic {
                    self.emit(pos, Op::Cast(p.ty.clone()));
                }
                scope.define(&p.name, p.ty.clone(), *mutable);
            }
            Statement::DefinePattern(pattern, mutable, rhs) => {
                self.destructure(scope, pattern, rhs);
                for binding in &pattern.bindings {
                    scope.define(&binding.name, Type::Dynamic, *mutable);
                }
            }
            Statement::Assign(name, expr) => {
                self.expr(scope, expr, false);
                let op = match scope.lookup(name, pos) {
                    Ok(Some(v)) if v.mutable => Op::SetLocal(v.index, v.ty),
                    Ok(Some(_)) => Op::Fail(format!("cannot assign to const '{name}'")),
                    Ok(None) if self.imports.contains_key(name) => {
                        return Err(read_only_import(name, pos));
                    }
                    Ok(None) => Op::SetGlobal(name.clone()),
                    Err(e) => Op::Fail(e.message),
                };
                self.emit(pos, op);
            }
            Statement::AssignIndex {
                target,
                index,
                rhs,
                update,
            } => {
                self.expr(scope, target, false);
                self.expr(scope, index, false);
                if let Some(update) = update {
                    self.emit(update.index_pos, Op::ReadIndexForUpdate);
                }
                self.expr(scope, rhs, false);
                if let Some(update) = update {
                    self.emit(update.op_pos, Op::Binary(update.op));
                }
                self.emit(pos, Op::AssignIndex);
            }
            Statement::AssignProperty {
                target,
                name,
                access_pos,
                rhs,
                update,
            } => {
                self.expr(scope, target, false);
                if update.is_some() {
                    self.emit(*access_pos, Op::ReadPropertyForUpdate(name.clone()));
                }
                self.expr(scope, rhs, false);
                if let Some((op, op_pos)) = update {
                    self.emit(*op_pos, Op::Binary(op));
                }
                self.emit(*access_pos, Op::AssignProperty(name.clone()));
            }
            Statement::Block(body) => self.block(pos, scope, body)?,
            Statement::If(test, yes, no) => {
                self.expr(scope, test, false);
                let branch = self.emit(pos, Op::JumpUnless(0));
                self.block(pos, scope, yes)?;
                if no.is_empty() {
                    self.patch(branch);
                } else {
                    let end = self.emit(pos, Op::Jump(0));
                    self.patch(branch);
                    self.block(pos, scope, no)?;
                    self.patch(end);
                }
            }
            Statement::While(test, body) => {
                self.compile_loop(pos, scope, LoopTest::Before(test), None, body)?;
            }
            Statement::DoWhile(test, body) => {
                self.compile_loop(pos, scope, LoopTest::After(test), None, body)?;
            }
            Statement::Switch(value, arms) => self.compile_switch(pos, scope, value, arms)?,
            Statement::For {
                init,
                test,
                step,
                body,
            } => {
                let init = init
                    .as_deref()
                    .map(std::slice::from_ref)
                    .unwrap_or_default();
                let mut header = Scope::new(Some(scope), init);
                for stmt in init {
                    self.statement(&mut header, stmt)?;
                }
                self.compile_loop(
                    pos,
                    &mut header,
                    LoopTest::Before(test),
                    step.as_deref(),
                    body,
                )?;
                if header.slots > scope.slots {
                    self.emit(pos, Op::Truncate(scope.slots));
                }
            }
            Statement::Break | Statement::Continue => {
                // These jumps bypass every intervening block's normal cleanup.
                let is_break = matches!(stmt.kind, Statement::Break);
                let current = self
                    .controls
                    .iter_mut()
                    .rfind(|target| is_break || target.continues.is_some())
                    .unwrap();
                if scope.slots > current.slots {
                    self.code.push((pos, Op::Truncate(current.slots)));
                }
                let jumps = if is_break {
                    &mut current.breaks
                } else {
                    current.continues.as_mut().unwrap()
                };
                jumps.push(self.code.len());
                self.emit(pos, Op::Jump(0));
            }
            Statement::Return(expr) => {
                self.expr(scope, expr, true);
                self.emit(pos, Op::Return);
            }
            Statement::Print(args) => {
                for arg in args {
                    self.expr(scope, arg, false);
                }
                self.emit(pos, Op::Print(args.len()));
            }
            Statement::Evaluate(expr) => {
                self.expr(scope, expr, false);
                self.emit(pos, Op::Discard);
            }
        }
        Ok(())
    }
}

fn read_only_import(name: &str, pos: Pos) -> crate::lexer::Error {
    pos.error(format!("cannot assign to read-only import '{name}'"))
}

struct Function {
    params: Vec<Type>,
    result: Type,
    code: Code,
    // A call jumps directly to its first omitted parameter, or past the
    // entire prologue for a full-arity call. No sentinel values on the stack.
    default_entries: Vec<usize>,
    body_entry: usize,
}

impl Function {
    fn entry(&self, name: &str, argc: usize, pos: Pos) -> Result<usize> {
        let total = self.params.len();
        if argc == total {
            return Ok(self.body_entry);
        }
        let required = total - self.default_entries.len();
        if (required..total).contains(&argc) {
            return Ok(self.default_entries[argc - required]);
        }
        let count = if required == total {
            total.to_string()
        } else {
            format!("{required} to {total}")
        };
        Err(pos.error(format!("'{name}' expects {count} arguments, got {argc}")))
    }
}

struct Binding {
    ty: Type,
    mutable: bool,
    value: Option<Value>,
}

type Globals = HashMap<String, Binding>;
// Local binding -> (defining module, exported name). Exports are local
// declarations, so even a renamed import needs only one lookup.
type Imports = HashMap<String, (usize, String)>;

struct Namespace {
    source: String,
    imports: Imports,
    exports: HashSet<String>,
    functions: HashMap<String, Function>,
    structs: Structs,
}

impl Namespace {
    fn new(source: String) -> Self {
        Self {
            source,
            imports: Imports::new(),
            exports: HashSet::new(),
            functions: HashMap::new(),
            structs: Structs::new(),
        }
    }

    fn contains(&self, name: &str) -> bool {
        self.imports.contains_key(name)
            || self.functions.contains_key(name)
            || self.structs.contains_key(name)
    }

    fn definition<'a>(&'a self, module: usize, name: &'a str) -> (usize, &'a str) {
        match self.imports.get(name) {
            Some((id, exported)) => (*id, exported),
            None => (module, name),
        }
    }
}

struct Prepared {
    namespace: Namespace,
    globals: Globals,
    init: Code,
}

// Slot zero is the persistent virtual entry for eval/REPL. File modules get
// stable indices and their own namespace. Storage is separate so VM frames can
// borrow compiled functions while executing writes to any module's globals.
const SESSION: usize = 0;

pub struct Vm {
    modules: Vec<Namespace>,
    globals: Vec<Globals>,
    loaded: HashMap<PathBuf, usize>,
    next_struct: usize,
    next_run: usize,
}

impl Default for Vm {
    fn default() -> Self {
        Self {
            modules: vec![Namespace::new("<eval>".into())],
            globals: vec![Globals::new()],
            loaded: HashMap::new(),
            next_struct: 0,
            next_run: 0,
        }
    }
}

struct Frame<'a> {
    code: &'a Code,
    module: usize,
    pc: usize,
    base: usize,
    result: Type,
}

impl Vm {
    fn run(
        &mut self,
        module: usize,
        code: &Code,
        out: &mut impl Write,
        discard_failed_scope: impl FnOnce(&mut Self),
    ) -> ModuleResult<()> {
        let mut active = module;
        // Each initializer and the session entry commit independently. In
        // particular a failed importer must not undo a successful dependency.
        let mut undo = ArrayConstraintUndo::new(self.next_run);
        self.next_run += 1;
        self.run_code(module, code, &mut active, out, &mut undo)
            .map_err(|e| {
                let err = ModuleError::new(&self.modules[active].source, e);
                discard_failed_scope(self);
                undo.restore(
                    self.globals
                        .iter()
                        .flat_map(|globals| globals.values())
                        .filter_map(|binding| Some((binding.value.as_ref()?, &binding.ty))),
                );
                err
            })
    }

    fn run_code(
        &mut self,
        module: usize,
        code: &Code,
        active: &mut usize,
        out: &mut impl Write,
        undo: &mut ArrayConstraintUndo,
    ) -> Result<()> {
        let mut frame = Frame {
            code,
            module,
            pc: 0,
            base: 0,
            result: Type::Dynamic,
        };
        let mut callers = Vec::new();
        let mut stack: Vec<Value> = Vec::new();
        // Each frame holds arguments, live locals, then temporary expression values.
        while let Some((pos, op)) = frame.code.get(frame.pc) {
            frame.pc += 1;
            *active = frame.module;
            let namespace = &self.modules[frame.module];
            match op {
                Op::Push(v) => stack.push(v.clone()),
                Op::Local(i) => stack.push(stack[frame.base + i].clone()),
                Op::Global(name) => {
                    let (module, original) = namespace.definition(frame.module, name);
                    let binding = self.globals[module]
                        .get(original)
                        .ok_or_else(|| pos.error(format!("unknown variable '{name}'")))?;
                    let value = binding.value.as_ref().ok_or_else(|| {
                        pos.error(format!("cannot access '{name}' before initialization"))
                    })?;
                    stack.push(value.clone());
                }
                Op::DefineGlobal(name) => {
                    let binding = self.globals[frame.module].get_mut(name).unwrap();
                    binding.value = Some(stack.pop().unwrap().cast(&binding.ty, *pos, undo)?);
                }
                Op::SetGlobal(name) => {
                    // A function defined in an earlier REPL submission may
                    // refer to a name that only later became an import.
                    if namespace.imports.contains_key(name) {
                        return Err(read_only_import(name, *pos));
                    }
                    let binding = self.globals[frame.module]
                        .get_mut(name)
                        .ok_or_else(|| pos.error(format!("unknown variable '{name}'")))?;
                    if binding.value.is_none() {
                        return Err(
                            pos.error(format!("cannot access '{name}' before initialization"))
                        );
                    }
                    if !binding.mutable {
                        return Err(pos.error(format!("cannot assign to const '{name}'")));
                    }
                    binding.value = Some(stack.pop().unwrap().cast(&binding.ty, *pos, undo)?);
                }
                Op::SetLocal(index, ty) => {
                    stack[frame.base + index] = stack.pop().unwrap().cast(ty, *pos, undo)?;
                }
                Op::Cast(ty) => {
                    let value = stack.pop().unwrap().cast(ty, *pos, undo)?;
                    stack.push(value);
                }
                Op::Unary(op) => {
                    let x = stack.pop().unwrap();
                    stack.push(x.unary(op, *pos)?);
                }
                Op::Binary(op) => {
                    let rhs = stack.pop().unwrap();
                    let lhs = stack.pop().unwrap();
                    stack.push(lhs.binary(op, &rhs, *pos)?);
                }
                Op::Jump(ip) => frame.pc = *ip,
                Op::JumpUnless(ip) => {
                    if !stack.pop().unwrap().boolean(*pos)? {
                        frame.pc = *ip;
                    }
                }
                Op::JumpCase(ip) => {
                    let test = stack.pop().unwrap();
                    if stack.last().unwrap().strict_eq(&test) {
                        stack.pop();
                        frame.pc = *ip;
                    }
                }
                Op::Truncate(slots) => stack.truncate(frame.base + slots),
                Op::Discard => {
                    stack.pop().unwrap();
                }
                Op::ToText => {
                    let value = stack.pop().unwrap();
                    stack.push(value.into_text());
                }
                Op::JoinText(count) => {
                    let mut text = String::new();
                    for value in stack.drain(stack.len() - count..) {
                        let Value::Text(part) = value else {
                            unreachable!("template parts are strings")
                        };
                        text.push_str(&part);
                    }
                    stack.push(Value::Text(text.into()));
                }
                Op::MakeArray(count) => {
                    let elements = stack.drain(stack.len() - count..).collect();
                    stack.push(undo.array(elements));
                }
                Op::MakeStruct(def, slots) => {
                    let values = stack.drain(stack.len() - slots.len()..);
                    let fields = slots
                        .iter()
                        .zip(values)
                        .map(|(&(slot, at), value)| (slot, at, value));
                    let object = Value::structure(Rc::clone(def), fields, undo)?;
                    stack.push(object);
                }
                Op::MakeObject(names) => {
                    let values = stack.split_off(stack.len() - names.len());
                    stack.push(Value::object(names.clone(), values));
                }
                Op::Destructure(kind, reads) => {
                    let rhs = stack.pop().unwrap();
                    if !matches!(
                        (kind, &rhs),
                        (PatternKind::Array, Value::Array(_))
                            | (PatternKind::Object, Value::Object(_))
                    ) {
                        return Err(pos.error(kind.expected()));
                    }
                    for (i, (field, at)) in reads.iter().enumerate() {
                        let value = if let Some(field) = field {
                            rhs.property(field, *at)?
                        } else {
                            rhs.index(&Value::Number(i as f64), *at)?
                        };
                        stack.push(value);
                    }
                }
                Op::Index => {
                    let idx = stack.pop().unwrap();
                    let arr = stack.pop().unwrap();
                    stack.push(arr.index(&idx, *pos)?);
                }
                Op::ReadIndexForUpdate => {
                    // Retain the destination, but only an owned old value crosses the RHS.
                    let [target, idx] = &stack[stack.len() - 2..] else {
                        unreachable!("index update needs a target and index");
                    };
                    let old = target.index_for_update(idx, *pos)?;
                    stack.push(old);
                }
                Op::Property(prop) => {
                    let obj = stack.pop().unwrap();
                    stack.push(obj.property(prop, *pos)?);
                }
                Op::ReadPropertyForUpdate(prop) => {
                    let old = stack.last().unwrap().property_for_update(prop, *pos)?;
                    stack.push(old);
                }
                Op::AssignProperty(prop) => {
                    let val = stack.pop().unwrap();
                    let obj = stack.pop().unwrap();
                    obj.set_property(prop, val, *pos, undo)?;
                }
                Op::AssignIndex => {
                    let val = stack.pop().unwrap();
                    let idx = stack.pop().unwrap();
                    let arr = stack.pop().unwrap();
                    arr.set_index(&idx, val, *pos, undo)?;
                }
                Op::Print(argc) => {
                    let fields = stack
                        .drain(stack.len() - argc..)
                        .map(|v| v.to_string())
                        .collect::<Vec<_>>();
                    writeln!(out, "{}", fields.join(" ")).map_err(|e| pos.error(e.to_string()))?;
                }
                Op::MethodCall { name, argc } => {
                    let args = stack.split_off(stack.len() - argc);
                    let target = stack.pop().unwrap();
                    stack.push(target.call_method(name, args, *pos, undo)?);
                }
                Op::Fail(message) => return Err(pos.error(message.clone())),
                Op::Call { name, argc, tail } => {
                    // A declared function, binding or import shadows the builtin.
                    if name == "String"
                        && !namespace.contains(name)
                        && !self.globals[frame.module].contains_key(name)
                    {
                        if *argc != 1 {
                            return Err(pos.error("String expects one argument"));
                        }
                        let value = stack.pop().unwrap();
                        stack.push(value.into_text());
                        continue;
                    }
                    let (module, original) = namespace.definition(frame.module, name);
                    let f = self.modules[module]
                        .functions
                        .get(original)
                        .ok_or_else(|| pos.error(format!("unknown function '{name}'")))?;
                    let pc = f.entry(name, *argc, *pos)?;
                    // Do not skip the caller's result check when types differ.
                    let reuse_frame = *tail && f.result == frame.result;
                    if !reuse_frame && callers.len() >= 1024 {
                        return Err(pos.error("call depth exceeded"));
                    }
                    let mut base = stack.len() - argc;
                    Value::cast_many(&mut stack[base..], f.params[..*argc].iter(), *pos, undo)?;
                    if reuse_frame {
                        stack.drain(frame.base..base);
                        base = frame.base;
                    } else {
                        callers.push(frame);
                    }
                    frame = Frame {
                        code: &f.code,
                        module,
                        pc,
                        base,
                        result: f.result.clone(),
                    };
                }
                Op::Return => {
                    let value = stack.pop().unwrap().cast(&frame.result, *pos, undo)?;
                    stack.truncate(frame.base);
                    stack.push(value);
                    frame = callers.pop().unwrap();
                }
            }
        }
        debug_assert!(callers.is_empty() && stack.is_empty());
        Ok(())
    }

    fn prepare(
        &mut self,
        module: Module,
        staged: &HashMap<PathBuf, usize>,
        echo: bool,
    ) -> ModuleResult<Prepared> {
        let Module {
            path,
            source,
            imports,
            exports,
            mut body,
        } = module;
        let mut namespace = Namespace::new(source);
        namespace.exports = exports;
        let mut globals = Globals::new();
        let session = path.is_none().then(|| &self.modules[SESSION]);
        let session_contains = |name: &str| {
            session.is_some_and(|scope| {
                scope.contains(name) || self.globals[SESSION].contains_key(name)
            })
        };
        let located = |e| ModuleError::new(&namespace.source, e);

        for import in imports {
            let target = staged
                .get(&import.target)
                .or_else(|| self.loaded.get(&import.target))
                .copied()
                .expect("module graph puts dependencies first");
            let dependency = &self.modules[target];
            for item in import.names {
                if session_contains(&item.name) {
                    return Err(located(
                        item.pos
                            .error(format!("'{}' is already defined", item.name)),
                    ));
                }
                if !dependency.exports.contains(&item.exported) {
                    return Err(located(item.pos.error(format!(
                        "module '{}' does not export '{}'",
                        dependency.source, item.exported
                    ))));
                }
                if let Some(def) = dependency.structs.get(&item.exported) {
                    item.check_struct_name().map_err(located)?;
                    namespace.structs.insert(item.name.clone(), Rc::clone(def));
                }
                namespace.imports.insert(item.name, (target, item.exported));
            }
        }
        for stmt in &body {
            if let Some(name) = stmt
                .kind
                .declared_names()
                .find(|name| session_contains(name))
            {
                let prefix = if matches!(stmt.kind, Statement::StructDecl(..)) {
                    "struct "
                } else {
                    ""
                };
                return Err(located(
                    stmt.pos
                        .error(format!("{prefix}'{name}' is already defined")),
                ));
            }
        }

        let mut visible_structs = session.map_or_else(Structs::new, |scope| scope.structs.clone());
        visible_structs.extend(namespace.structs.clone());
        let structs =
            collect_structs(&body, &visible_structs, self.next_struct).map_err(located)?;
        self.next_struct += structs.len();
        Resolver {
            existing: &visible_structs,
            pending: &structs,
        }
        .statements(&mut body)
        .map_err(located)?;
        namespace.structs.extend(structs);

        let mut visible_imports = session.map_or_else(Imports::new, |scope| scope.imports.clone());
        visible_imports.extend(namespace.imports.clone());
        let mut init = Compiler::new(&visible_imports);
        for stmt in body {
            let pos = stmt.pos;
            match stmt.kind {
                Statement::StructDecl(..) => {}
                Statement::Function(name, params, result, body) => {
                    let mut compiler = Compiler::new(&visible_imports);
                    let required = Param::required_count(&params);
                    let mut param_scope = Scope::with_params(
                        params.iter().map(|p| (p.name.as_str(), p.ty.clone())),
                        required,
                    );
                    let mut default_entries = Vec::with_capacity(params.len() - required);
                    for p in &params[required..] {
                        let default = p.default.as_ref().unwrap();
                        default_entries.push(compiler.code.len());
                        // Each default leaves its value at the next parameter slot.
                        compiler.expr(&param_scope, default, false);
                        if p.ty != Type::Dynamic {
                            compiler.emit(default.pos, Op::Cast(p.ty.clone()));
                        }
                        param_scope.initialize_param(&p.name);
                    }
                    let body_entry = compiler.code.len();
                    let mut scope = Scope::new(Some(&param_scope), &body);
                    for inner in &body {
                        compiler.statement(&mut scope, inner).map_err(located)?;
                    }
                    if result == Type::Dynamic {
                        compiler.emit(pos, Op::Push(Value::Undefined));
                        compiler.emit(pos, Op::Return);
                    }
                    namespace.functions.insert(
                        name,
                        Function {
                            params: params.into_iter().map(|p| p.ty).collect(),
                            result,
                            code: compiler.code,
                            default_entries,
                            body_entry,
                        },
                    );
                }
                Statement::Define(p, mutable, expr) => {
                    init.expr(&Scope::default(), &expr, false);
                    init.emit(pos, Op::DefineGlobal(p.name.clone()));
                    globals.insert(
                        p.name,
                        Binding {
                            ty: p.ty,
                            mutable,
                            value: None,
                        },
                    );
                }
                Statement::DefinePattern(pattern, mutable, rhs) => {
                    init.destructure(&Scope::default(), &pattern, &rhs);
                    // Reads ran in source order. Pop the resulting values into
                    // their untyped global slots; the RHS itself is not a binding.
                    for binding in pattern.bindings.into_iter().rev() {
                        init.emit(binding.pos, Op::DefineGlobal(binding.name.clone()));
                        globals.insert(
                            binding.name,
                            Binding {
                                ty: Type::Dynamic,
                                mutable,
                                value: None,
                            },
                        );
                    }
                }
                Statement::Evaluate(expr) if echo => {
                    init.expr(&Scope::default(), &expr, false);
                    init.emit(pos, Op::Print(1));
                }
                _ => init
                    .statement(&mut Scope::default(), &stmt)
                    .map_err(located)?,
            }
        }
        Ok(Prepared {
            namespace,
            globals,
            init: init.code,
        })
    }

    pub fn execute_graph(
        &mut self,
        graph: ModuleGraph,
        echo: bool,
        out: &mut impl Write,
    ) -> ModuleResult<()> {
        // Link and compile every new module and the entry before running any
        // initializer. Nothing staged is visible to the session on failure.
        let start = self.modules.len();
        let mut staged = HashMap::new();
        let mut files = Vec::new();
        let mut session = None;
        let count = graph.modules.len();
        for (i, module) in graph.modules.into_iter().enumerate() {
            let path = module.path.clone();
            let has_imports = !module.imports.is_empty();
            let prepared = match self.prepare(module, &staged, echo && i + 1 == count) {
                Ok(prepared) => prepared,
                Err(err) => {
                    self.truncate_modules(start);
                    return Err(err);
                }
            };
            if let Some(path) = path {
                staged.insert(path.clone(), self.modules.len());
                files.push((path, prepared.init));
                self.modules.push(prepared.namespace);
                self.globals.push(prepared.globals);
            } else {
                session = Some((prepared, has_imports));
            }
        }
        for (id, (path, init)) in (start..).zip(files) {
            // Keep completed dependencies, but not the failed module or
            // any of the not-yet-initialized modules after it.
            self.run(id, &init, out, |vm| vm.truncate_modules(id))?;
            self.loaded.insert(path, id);
        }
        if let Some((entry, has_imports)) = session {
            self.execute_session(entry, has_imports, out)?;
        }
        Ok(())
    }

    fn truncate_modules(&mut self, len: usize) {
        self.modules.truncate(len);
        self.globals.truncate(len);
    }

    fn execute_session(
        &mut self,
        entry: Prepared,
        has_imports: bool,
        out: &mut impl Write,
    ) -> ModuleResult<()> {
        let Prepared {
            namespace,
            globals,
            init,
        } = entry;
        // For a submission with imports, keep track of its new names so even
        // an error in the entry's own code cannot leave partial declarations.
        let rollback: Vec<_> = if !has_imports {
            Vec::new()
        } else {
            namespace
                .imports
                .keys()
                .chain(namespace.structs.keys())
                .chain(namespace.functions.keys())
                .chain(globals.keys())
                .cloned()
                .collect()
        };
        let scope = &mut self.modules[SESSION];
        scope.source = namespace.source;
        scope.imports.extend(namespace.imports);
        scope.functions.extend(namespace.functions);
        scope.structs.extend(namespace.structs);
        self.globals[SESSION].extend(globals);
        self.run(SESSION, &init, out, |vm| {
            let scope = &mut vm.modules[SESSION];
            let globals = &mut vm.globals[SESSION];
            for name in rollback {
                scope.imports.remove(&name);
                scope.functions.remove(&name);
                scope.structs.remove(&name);
                globals.remove(&name);
            }
            // Do not reserve the name of a declaration whose initializer failed.
            globals.retain(|_, binding| binding.value.is_some());
        })
    }

    pub fn execute_submission(
        &mut self,
        program: Program,
        source: &str,
        base: &Path,
        echo: bool,
        out: &mut impl Write,
    ) -> ModuleResult<()> {
        let graph = ModuleGraph::from_program(program, source, base, |path| {
            self.loaded.contains_key(path)
        })?;
        self.execute_graph(graph, echo, out)
    }

    pub fn eval(&mut self, source: &str, echo: bool, out: &mut impl Write) -> ModuleResult<()> {
        let program = parse(source).map_err(|e| ModuleError::new("<eval>", e))?;
        let base = if program.imports.is_empty() {
            PathBuf::new()
        } else {
            std::env::current_dir().map_err(|e| ModuleError::at_start("<eval>", e.to_string()))?
        };
        self.execute_submission(program, "<eval>", &base, echo, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::tests::Fixture;

    fn submit(vm: &mut Vm, fixture: &Fixture, source: &str, out: &mut Vec<u8>) -> ModuleResult<()> {
        let program = parse(source).map_err(|e| ModuleError::new("<repl>", e))?;
        vm.execute_submission(program, "<repl>", &fixture.0, true, out)
    }

    #[test]
    fn repl_destructuring_only_publishes_user_declarations() {
        let mut vm = Vm::default();
        let mut out = Vec::new();
        vm.eval("let [a,b] = [1,2];", true, &mut out).unwrap();
        vm.eval("[a,b] = [b,a];", true, &mut out).unwrap();
        assert!(vm.eval("const [c,d] = [3];", true, &mut out).is_err());
        let globals = &vm.globals[SESSION];
        assert_eq!(globals.len(), 2);
        assert!(globals.contains_key("a") && globals.contains_key("b"));
        assert!(out.is_empty());
    }

    #[test]
    fn diamond_initializes_once_in_source_import_order() {
        let fixture = Fixture::new();
        fixture.write(
            "common.jx",
            r#"
            print('common');
            export let n = 0;
            export fn inc() { n += 1; return n; }
        "#,
        );
        fixture.write(
            "a.jx",
            r#"
            import {inc} from './common'; print('a');
            export fn a() { return inc(); }
        "#,
        );
        fixture.write(
            "sub/b.jx",
            r#"
            import {inc} from '../sub/../common.jx'; print('b');
            export fn b() { return inc(); }
        "#,
        );
        let entry = fixture.write(
            "main.jx",
            r#"
            import {a} from './a'; import {b} from './sub/b';
            import {n} from './common.jx';
            print(n, a(), n, b(), n);
        "#,
        );
        let graph = ModuleGraph::from_file(&entry).unwrap();
        assert_eq!(graph.modules.len(), 4);
        let mut out = Vec::new();
        Vm::default().execute_graph(graph, false, &mut out).unwrap();
        assert_eq!(out, b"common\na\nb\n0 1 1 2 2\n");
    }

    #[test]
    fn imported_values_are_live_and_only_the_binding_is_read_only() {
        let fixture = Fixture::new();
        fixture.write(
            "counter.jx",
            r#"
            export struct Point { x: i32 }
            export let count: i32 = 0;
            export const point: Point = Point {x: 4};
            let step = 2;
            export function bump(p: Point): i32 { count += step; return count + p.x; }
        "#,
        );
        let mut vm = Vm::default();
        let mut out = Vec::new();
        submit(
            &mut vm,
            &fixture,
            r#"
            import {Point, count, point, bump} from './counter';
            let step = 100;
            const alias: Point = point;
            alias.x += 1;
            print(count, bump(Point {x: 3}), count, bump(point), count);
            { let count = 7; count += 1; print(count); }
        "#,
            &mut out,
        )
        .unwrap();
        assert_eq!(out, b"0 5 2 9 4\n8\n");
        out.clear();
        for source in ["count = 9;", "count += 9;", "fn write() { count = 9; }"] {
            let err = submit(&mut vm, &fixture, source, &mut out).unwrap_err();
            assert_eq!(
                err.error.message,
                "cannot assign to read-only import 'count'"
            );
            assert_eq!(err.source, "<repl>");
        }
        submit(&mut vm, &fixture, "print(count, point.x, step);", &mut out).unwrap();
        assert_eq!(out, b"4 5 100\n");
    }

    #[test]
    fn cross_module_frames_report_the_defining_source() {
        let fixture = Fixture::new();
        let bad = fixture.write("bad.jx", "export function die() {\n  return missing;\n}");
        fixture.write(
            "proxy.jx",
            "import {die} from './bad'; export function call() { return die(); }",
        );
        let entry = fixture.write("main.jx", "import {call} from './proxy'; print(call());");
        let mut out = Vec::new();
        let err = Vm::default()
            .execute_graph(ModuleGraph::from_file(&entry).unwrap(), false, &mut out)
            .unwrap_err();
        assert_eq!(
            err.source,
            bad.canonicalize().unwrap().display().to_string()
        );
        assert_eq!(err.error.pos.to_string(), "2:10");
        assert_eq!(err.error.message, "unknown variable 'missing'");
    }

    #[test]
    fn repl_caches_successes_and_does_not_publish_failed_imports() {
        let fixture = Fixture::new();
        fixture.write(
            "good.jx",
            "print('init'); 42; export let n = 3; export const extra = 4; const private = 9;",
        );
        let bad = fixture.write("bad.jx", "export let failure = 1; missing();");
        let mut vm = Vm::default();
        let mut out = Vec::new();
        let err = submit(
            &mut vm,
            &fixture,
            "import {n, private} from './good';",
            &mut out,
        )
        .unwrap_err();
        assert!(err.error.message.contains("does not export 'private'"));
        assert!(out.is_empty());
        assert!(submit(&mut vm, &fixture, "n", &mut out).is_err());

        let err = submit(
            &mut vm,
            &fixture,
            "import {n} from './good'; import {failure} from './bad';",
            &mut out,
        )
        .unwrap_err();
        assert_eq!(
            err.source,
            bad.canonicalize().unwrap().display().to_string()
        );
        assert!(submit(&mut vm, &fixture, "n", &mut out).is_err());
        assert!(submit(&mut vm, &fixture, "failure", &mut out).is_err());
        assert_eq!(out, b"init\n"); // No echo from the dependency's bare expression.

        fixture.write("good.jx", "not valid source;"); // No hot reload.
        fixture.write("bad.jx", "export const failure = 8;"); // Failed init is not cached.
        assert!(
            submit(
                &mut vm,
                &fixture,
                "import {n} from './good.jx'; let temp = 10; missing();",
                &mut out
            )
            .is_err()
        );
        assert!(submit(&mut vm, &fixture, "temp", &mut out).is_err());
        submit(&mut vm, &fixture, "import {n, extra} from './good'; import {failure} from './bad'; print(n, extra, failure);", &mut out).unwrap();
        assert_eq!(out, b"init\n3 4 8\n");
    }

    #[test]
    fn failed_module_init_restores_cached_array_constraints_without_reusing_struct_ids() {
        let fixture = Fixture::new();
        fixture.write(
            "shared.jx",
            "export const cache = []; export let escaped = 0;
             export fn remember(value) { if (escaped === 0) { escaped = value; } }",
        );
        let bad = "import {cache, remember} from './shared';
                   export struct Item { x: i32 }
                   const typed: Item[] = cache; remember(Item {x: 1});";
        fixture.write("bad.jx", &format!("{bad} missing();"));
        let mut vm = Vm::default();
        let mut out = Vec::new();
        for _ in 0..2 {
            let err = submit(&mut vm, &fixture, "import {} from './bad';", &mut out).unwrap_err();
            assert_eq!(err.error.message, "unknown function 'missing'");
        }

        fixture.write("bad.jx", bad);
        submit(
            &mut vm,
            &fixture,
            "import {Item} from './bad'; import {cache, escaped} from './shared';",
            &mut out,
        )
        .unwrap();
        let err = submit(&mut vm, &fixture, "cache.push(escaped);", &mut out).unwrap_err();
        assert_eq!(err.error.message, "expected matching struct type");
        submit(
            &mut vm,
            &fixture,
            "print(cache.push(Item {x: 2}));",
            &mut out,
        )
        .unwrap();
        assert_eq!(out, b"1\n");
    }

    #[test]
    fn failed_session_preserves_constraints_on_new_and_existing_typed_globals() {
        for (setup, failing) in [
            ("let cache = [];", "let typed: i32[] = cache; missing();"),
            (
                "let cache = []; let typed: i32[] = [];",
                "typed = cache; missing();",
            ),
        ] {
            let mut vm = Vm::default();
            run(&mut vm, setup).unwrap();
            assert_eq!(
                run(&mut vm, failing).unwrap_err().message,
                "unknown function 'missing'"
            );
            assert!(
                run(&mut vm, "let other: string[] = cache;")
                    .unwrap_err()
                    .message
                    .contains("incompatible array element type")
            );
            assert_eq!(
                run(&mut vm, "print(typed.push(1), cache[0]);").unwrap(),
                "1 1\n"
            );
        }
    }

    #[test]
    fn failed_session_preserves_constraints_required_by_fields_and_array_elements() {
        let mut vm = Vm::default();
        run(
            &mut vm,
            "struct Holder {values: i32[]}
             const holder = Holder {values: []};
             const matrix: [i32[]; 1] = [[]];
             const field = []; const row = []; const new_parent_row = [];
             let saved = 0;
             fn save(rows: i32[][]) { saved = rows; }",
        )
        .unwrap();
        assert_eq!(
            run(
                &mut vm,
                "holder.values = field; matrix[0] = row; save([new_parent_row]); missing();",
            )
            .unwrap_err()
            .message,
            "unknown function 'missing'"
        );
        assert_eq!(
            run(
                &mut vm,
                "field.push(1); row.push(2); new_parent_row.push(3);
                 print(holder.values[0], matrix[0][0], saved[0][0]);",
            )
            .unwrap(),
            "1 2 3\n"
        );
    }

    #[test]
    fn failed_module_preserves_constraints_required_by_surviving_modules() {
        let fixture = Fixture::new();
        fixture.write(
            "shared.jx",
            "export const direct = []; export const row = []; export const nested = [[row]];",
        );
        fixture.write(
            "sink.jx",
            "struct Box {rows: i32[][][]}
             let typed: i32[] = [];
             const state = [[Box {rows: []}]];
             export fn store(a, b) { typed = a; state[0][0].rows = b; }
             export fn show() { print(typed[0], state[0][0].rows[0][0][0]); }",
        );
        fixture.write(
            "bad.jx",
            "import {direct, nested} from './shared'; import {store} from './sink';
             store(direct, nested); missing();",
        );
        let mut vm = Vm::default();
        let mut out = Vec::new();
        let err = submit(&mut vm, &fixture, "import {} from './bad';", &mut out).unwrap_err();
        assert_eq!(err.error.message, "unknown function 'missing'");
        submit(
            &mut vm,
            &fixture,
            "import {direct, row} from './shared'; import {show} from './sink';
             print(direct.push(7), row.push(8)); { show(); }",
            &mut out,
        )
        .unwrap();
        assert_eq!(out, b"1 1\n7 8\n");
    }

    #[test]
    fn failed_import_submission_keeps_only_constraints_required_by_surviving_positions() {
        let fixture = Fixture::new();
        fixture.write("shared.jx", "export const cache = [];");
        let mut vm = Vm::default();
        let mut out = Vec::new();
        run(
            &mut vm,
            "const row = []; const nested = [row];
             const kept = []; const overwritten = []; let keep: i32[] = [];",
        )
        .unwrap();
        let err = submit(
            &mut vm,
            &fixture,
            "import {cache} from './shared';
             const temporary: i32[][] = nested; const imported: i32[] = cache;
             keep = overwritten; keep = kept; missing();",
            &mut out,
        )
        .unwrap_err();
        assert_eq!(err.error.message, "unknown function 'missing'");
        submit(
            &mut vm,
            &fixture,
            "import {cache} from './shared';
             const temporary: bool[][] = nested; const imported: bool[] = cache;
             const reused: bool[] = overwritten;
             print(row.push(true), imported.push(true), reused.push(true), kept.push(9), keep[0]);",
            &mut out,
        )
        .unwrap();
        assert_eq!(out, b"1 1 1 1 9\n");
    }

    #[test]
    fn failed_session_undoes_nested_casts_from_function_arguments() {
        let mut vm = Vm::default();
        run(
            &mut vm,
            "const row = []; const rows = [row]; let assigned: i32[] = [];
             fn fail(p: i32[][]) { missing(); }",
        )
        .unwrap();
        let err = run(&mut vm, "assigned = [1]; fail(rows);").unwrap_err();
        assert_eq!(err.message, "unknown function 'missing'");
        run(&mut vm, "const typed: bool[][] = rows;").unwrap();
        assert_eq!(
            run(&mut vm, "print(row.push(true), assigned.push(2));").unwrap(),
            "1 2\n"
        );
    }

    fn run(vm: &mut Vm, source: &str) -> Result<String> {
        let mut out = Vec::new();
        vm.eval(source, false, &mut out).map_err(|err| err.error)?;
        Ok(String::from_utf8(out).unwrap())
    }

    #[test]
    fn struct_construction_evaluates_in_source_order_and_stores_by_slot() {
        let output = run(
            &mut Vm::default(),
            r#"
            let n = 0;
            fn next(): i32 { n += 1; return n; }
            function pass(p: Point): Point { let alias: Point = p; return alias; }
            const p: Point = Point { y: next(), x: next(), };
            struct Point { x: i32, y: i32 }
            struct Empty {}
            const rows: Point[] = [p];
            const fixed: [Point; 2] = [p, pass(rows[0])];
            fixed[1].x += 7;
            print(p, Empty {}, rows[0] === fixed[1], p !== Point {x: 9, y: 1});
        "#,
        )
        .unwrap();
        assert_eq!(output, "Point {x: 9, y: 1} Empty {} true true\n");
    }

    #[test]
    fn const_struct_fields_are_mutable_but_bindings_are_not() {
        let mut vm = Vm::default();
        run(&mut vm, "struct P { x: i32 } const p: P = P { x: 1 };").unwrap();
        run(&mut vm, "p.x += 2; { const alias = p; alias.x *= 2; }").unwrap();
        for source in [
            "p = P { x: 0 };",
            "{ const alias = p; alias = P { x: 0 }; }",
        ] {
            assert!(
                run(&mut vm, source)
                    .unwrap_err()
                    .message
                    .contains("cannot assign to const")
            );
        }
        assert_eq!(run(&mut vm, "print(p.x);").unwrap(), "6\n");
    }

    #[test]
    fn compile_time_struct_checks_cover_unexecuted_code_and_forward_types() {
        let mut vm = Vm::default();
        let error = run(&mut vm, "struct P {x: i32} if (false) { P {y: 1}; }").unwrap_err();
        assert!(error.message.contains("unknown field 'y'"));
        // Nothing is committed to the registry after a resolution error.
        run(&mut vm, "struct P {x: i32} struct P2 {x: i32}").unwrap();
        for (source, expected) in [
            ("if (false) { P {}; }", "missing field 'x'"),
            ("fn broken() { Missing {}; }", "unknown struct 'Missing'"),
            (
                "fn broken() { let a: Missing[] = []; }",
                "unknown type 'Missing'",
            ),
            ("struct P {}", "already defined"),
            (
                "struct A {b: [B; 1]} struct B {a: A}",
                "required field cycle",
            ),
            ("let p: P = P2 {x: 1};", "matching struct type"),
            ("let p: [P; 1] = [P2 {x: 1}];", "matching struct type"),
            (
                "let p: P[] = []; p.push(P2 {x: 1});",
                "matching struct type",
            ),
            ("(P {x: 1}).missing;", "property 'missing' not found"),
        ] {
            assert!(
                run(&mut vm, source).unwrap_err().message.contains(expected),
                "{source}"
            );
        }
        let output = run(
            &mut vm,
            r#"
            struct A { b: B }
            struct B { a: A[], empty: [B; 0] }
            const a = A { b: B { a: [], empty: [] } };
            print(a.b.a.length, a.b.empty.length);
        "#,
        )
        .unwrap();
        assert_eq!(output, "0 0\n");
        assert_eq!(
            run(&mut vm, "a.b.a.push(a);").unwrap_err().message,
            "array push would create a cycle"
        );
    }

    #[test]
    fn dynamic_property_update_keeps_target_and_old_value_before_rhs() {
        let mut vm = Vm::default();
        let output = run(
            &mut vm,
            r#"
            const saved = { c: 4 };
            const obj = { fn: [saved], length: 1, };
            let calls = 0;
            function target() { calls += 1; return obj; }
            function index() { calls += 10; return 0; }
            function rhs() {
                saved.c = 50;
                obj.fn[0] = { c: 100 };
                calls += 100;
                return 2;
            }
            target().fn[index()].c += rhs();
            obj.length += 2;
            obj.newKey = saved;
            print(calls, saved.c, obj.fn[0].c, obj.length, obj.missing);
            print(obj, obj.newKey === saved, obj.newKey === { c: 6 });
        "#,
        )
        .unwrap();
        assert_eq!(
            output,
            concat!(
                "111 6 100 3 undefined\n",
                "{fn: [{c: 100}], length: 3, newKey: {c: 6}} true false\n",
            )
        );
        for source in [
            "obj.fn.length = 0;",
            "obj.fn.length += 1;",
            "'text'.length = 9;",
        ] {
            assert!(
                run(&mut vm, source)
                    .unwrap_err()
                    .message
                    .contains("read-only")
            );
        }
        assert!(
            run(&mut vm, "saved.parent = obj;")
                .unwrap_err()
                .message
                .contains("cycle")
        );
        assert_eq!(
            run(&mut vm, "print(saved.parent, obj.fn.length);").unwrap(),
            "undefined 1\n"
        );
    }

    #[test]
    fn failed_struct_boundary_leaves_fields_and_shared_array_constraints_unchanged() {
        let mut vm = Vm::default();
        run(
            &mut vm,
            r#"
            struct P { x: i32 }
            struct Record { n: i32, items: [P[]; 2] }
            const p = P { x: 1 };
            const r = Record { n: 2147483647, items: [[], []] };
            const first = [p];
            const rhs = [first, [false]];
            const shared = [];
        "#,
        )
        .unwrap();
        assert!(
            run(&mut vm, "Record { items: [shared, []], n: false };")
                .unwrap_err()
                .message
                .contains("expected an in-range i32")
        );
        assert!(
            run(&mut vm, "r.items = rhs;")
                .unwrap_err()
                .message
                .contains("matching struct type")
        );
        assert!(
            run(&mut vm, "r.n += 1;")
                .unwrap_err()
                .message
                .contains("overflow")
        );
        let output = run(
            &mut vm,
            "let check: bool[] = shared; first[0] = false; print(r, first);",
        )
        .unwrap();
        assert_eq!(output, "Record {n: 2147483647, items: [[], []]} [false]\n");
    }
}
