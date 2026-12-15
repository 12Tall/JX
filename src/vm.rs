//! Stack bytecode for the interpreter. JX calls use explicit frames, not the Rust call stack.
use crate::lexer::{Pos, Result};
use crate::scope::Scope;
use crate::syntax::{Expr, Expression, Mode, Param, Statement, Stmt};
use crate::value::{Type, Value};
use std::collections::HashMap;
use std::io::Write;

enum Op {
    Push(Value),
    Local(usize),
    Global(String),
    DefineGlobal(Param, bool),
    SetGlobal(String),
    SetLocal(usize, Type),
    Cast(Type),
    Unary(&'static str),
    Binary(&'static str),
    JumpUnless(usize),
    Jump(usize),
    Truncate(usize),
    Discard,
    Print(usize),
    Fail(String),
    MakeArray(usize),
    Index,
    ReadIndexForUpdate,
    Property(String),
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

struct Loop {
    slots: usize,
    breaks: Vec<usize>,
    continues: Vec<usize>,
}

#[derive(Default)]
struct Compiler {
    code: Code,
    loops: Vec<Loop>,
}

impl Compiler {
    fn emit(&mut self, pos: Pos, op: Op) -> usize {
        let at = self.code.len();
        self.code.push((pos, op));
        at
    }

    fn patch(&mut self, at: usize) {
        let end = self.code.len();
        match &mut self.code[at].1 {
            Op::JumpUnless(target) | Op::Jump(target) => *target = end,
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
            Expression::Array(elements) => {
                for elem in elements {
                    self.expr(scope, elem, false);
                }
                Op::MakeArray(elements.len())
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

    fn block(&mut self, pos: Pos, parent: &Scope, body: &[Stmt]) {
        let mut scope = Scope::new(Some(parent), &[], body);
        for stmt in body {
            self.statement(&mut scope, stmt);
        }
        if scope.slots > parent.slots {
            self.emit(pos, Op::Truncate(parent.slots));
        }
    }

    fn compile_loop<'a>(
        &mut self,
        pos: Pos,
        scope: &mut Scope<'a>,
        test: &Expr,
        step: Option<&'a Stmt>,
        body: &[Stmt],
    ) {
        let start = self.code.len();
        self.expr(scope, test, false);
        let exit = self.emit(pos, Op::JumpUnless(0));
        self.loops.push(Loop {
            slots: scope.slots,
            breaks: vec![exit],
            continues: Vec::new(),
        });
        self.block(pos, scope, body);
        let current = self.loops.pop().unwrap();
        // Both normal completion and continue leave the body scope before the step.
        for jump in current.continues {
            self.patch(jump);
        }
        if let Some(step) = step {
            self.statement(scope, step);
        }
        self.emit(pos, Op::Jump(start));
        for jump in current.breaks {
            self.patch(jump);
        }
    }

    fn statement<'a>(&mut self, scope: &mut Scope<'a>, stmt: &'a Stmt) {
        let pos = stmt.pos;
        match &stmt.kind {
            Statement::Function(..) => unreachable!("only top-level functions are parsed"),
            Statement::Define(p, mutable, expr) => {
                // Keep the initializer's value on the stack as the next local slot.
                self.expr(scope, expr, false);
                if p.ty != Type::Dynamic {
                    self.emit(pos, Op::Cast(p.ty.clone()));
                }
                scope.define(&p.name, p.ty.clone(), *mutable);
            }
            Statement::Assign(name, expr) => {
                self.expr(scope, expr, false);
                let op = match scope.lookup(name, pos) {
                    Ok(Some(v)) if v.mutable => Op::SetLocal(v.index, v.ty),
                    Ok(Some(_)) => Op::Fail(format!("cannot assign to const '{name}'")),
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
            Statement::Block(body) => self.block(pos, scope, body),
            Statement::If(test, yes, no) => {
                self.expr(scope, test, false);
                let branch = self.emit(pos, Op::JumpUnless(0));
                self.block(pos, scope, yes);
                if no.is_empty() {
                    self.patch(branch);
                } else {
                    let end = self.emit(pos, Op::Jump(0));
                    self.patch(branch);
                    self.block(pos, scope, no);
                    self.patch(end);
                }
            }
            Statement::While(test, body) => self.compile_loop(pos, scope, test, None, body),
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
                let mut header = Scope::new(Some(scope), &[], init);
                for stmt in init {
                    self.statement(&mut header, stmt);
                }
                self.compile_loop(pos, &mut header, test, step.as_deref(), body);
                if header.slots > scope.slots {
                    self.emit(pos, Op::Truncate(scope.slots));
                }
            }
            Statement::Break | Statement::Continue => {
                // These jumps bypass every intervening block's normal cleanup.
                let current = self.loops.last_mut().unwrap();
                if scope.slots > current.slots {
                    self.code.push((pos, Op::Truncate(current.slots)));
                }
                let jumps = if matches!(stmt.kind, Statement::Break) {
                    &mut current.breaks
                } else {
                    &mut current.continues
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
    }
}

struct Function {
    params: Vec<Param>,
    result: Type,
    code: Code,
}

struct Binding {
    ty: Type,
    mutable: bool,
    value: Value,
}

pub struct Vm {
    mode: Mode,
    globals: HashMap<String, Binding>,
    functions: HashMap<String, Function>,
}

impl Default for Vm {
    fn default() -> Self {
        Self::new(Mode::Jx)
    }
}

struct Frame<'a> {
    code: &'a Code,
    pc: usize,
    base: usize,
    result: Type,
}

impl Vm {
    pub fn new(mode: Mode) -> Self {
        Self {
            mode,
            globals: HashMap::new(),
            functions: HashMap::new(),
        }
    }

    fn run(&mut self, code: &Code, out: &mut impl Write) -> Result<()> {
        let mut frame = Frame {
            code,
            pc: 0,
            base: 0,
            result: Type::Dynamic,
        };
        let mut callers = Vec::new();
        let mut stack: Vec<Value> = Vec::new();
        // Each frame holds arguments, live locals, then temporary expression values.
        while let Some((pos, op)) = frame.code.get(frame.pc) {
            frame.pc += 1;
            match op {
                Op::Push(v) => stack.push(v.clone()),
                Op::Local(i) => stack.push(stack[frame.base + i].clone()),
                Op::Global(name) => {
                    let binding = self
                        .globals
                        .get(name)
                        .ok_or_else(|| pos.error(format!("unknown variable '{name}'")))?;
                    stack.push(binding.value.clone());
                }
                Op::DefineGlobal(p, mutable) => {
                    let value = stack.pop().unwrap().cast(&p.ty, *pos)?;
                    self.globals.insert(
                        p.name.clone(),
                        Binding {
                            ty: p.ty.clone(),
                            mutable: *mutable,
                            value,
                        },
                    );
                }
                Op::SetGlobal(name) => {
                    let binding = self
                        .globals
                        .get_mut(name)
                        .ok_or_else(|| pos.error(format!("unknown variable '{name}'")))?;
                    if !binding.mutable {
                        return Err(pos.error(format!("cannot assign to const '{name}'")));
                    }
                    binding.value = stack.pop().unwrap().cast(&binding.ty, *pos)?;
                }
                Op::SetLocal(index, ty) => {
                    stack[frame.base + index] = stack.pop().unwrap().cast(ty, *pos)?;
                }
                Op::Cast(ty) => {
                    let value = stack.pop().unwrap().cast(ty, *pos)?;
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
                    if !stack.pop().unwrap().truthy() {
                        frame.pc = *ip;
                    }
                }
                Op::Truncate(slots) => stack.truncate(frame.base + slots),
                Op::Discard => {
                    stack.pop().unwrap();
                }
                Op::MakeArray(count) => {
                    let elements = stack.drain(stack.len() - count..).collect();
                    stack.push(Value::array(elements));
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
                    stack.push(obj.property(prop, self.mode, *pos)?);
                }
                Op::AssignIndex => {
                    let val = stack.pop().unwrap();
                    let idx = stack.pop().unwrap();
                    let arr = stack.pop().unwrap();
                    arr.set_index(&idx, val, *pos)?;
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
                    stack.push(target.call_method(name, args, self.mode, *pos)?);
                }
                Op::Fail(message) => return Err(pos.error(message.clone())),
                Op::Call { name, argc, tail } => {
                    let f = self
                        .functions
                        .get(name)
                        .ok_or_else(|| pos.error(format!("unknown function '{name}'")))?;
                    if f.params.len() != *argc {
                        return Err(pos.error(format!(
                            "'{name}' expects {} arguments, got {argc}",
                            f.params.len()
                        )));
                    }
                    // Do not skip the caller's result check when types differ.
                    let reuse_frame = *tail && f.result == frame.result;
                    if !reuse_frame && callers.len() >= 1024 {
                        return Err(pos.error("call depth exceeded"));
                    }
                    let mut base = stack.len() - argc;
                    Value::cast_many(&mut stack[base..], f.params.iter().map(|p| &p.ty), *pos)?;
                    if reuse_frame {
                        stack.drain(frame.base..base);
                        base = frame.base;
                    } else {
                        callers.push(frame);
                    }
                    frame = Frame {
                        code: &f.code,
                        pc: 0,
                        base,
                        result: f.result.clone(),
                    };
                }
                Op::Return => {
                    let value = stack.pop().unwrap().cast(&frame.result, *pos)?;
                    stack.truncate(frame.base);
                    stack.push(value);
                    frame = callers.pop().unwrap();
                }
            }
        }
        debug_assert!(callers.is_empty() && stack.is_empty());
        Ok(())
    }

    fn ensure_free(&self, name: &str, pos: Pos) -> Result<()> {
        if self.functions.contains_key(name) || self.globals.contains_key(name) {
            return Err(pos.error(format!("'{name}' is already defined")));
        }
        Ok(())
    }

    pub fn execute(&mut self, program: Vec<Stmt>, echo: bool, out: &mut impl Write) -> Result<()> {
        for stmt in program {
            let mut compiler = Compiler::default();
            let pos = stmt.pos;
            match stmt.kind {
                Statement::Function(name, params, result, body) => {
                    self.ensure_free(&name, pos)?;
                    let mut scope = Scope::new(None, &params, &body);
                    for inner in &body {
                        compiler.statement(&mut scope, inner);
                    }
                    if result == Type::Dynamic {
                        compiler.emit(pos, Op::Push(Value::Undefined));
                        compiler.emit(pos, Op::Return);
                    }
                    self.functions.insert(
                        name,
                        Function {
                            params,
                            result,
                            code: compiler.code,
                        },
                    );
                    continue;
                }
                Statement::Define(p, mutable, expr) => {
                    self.ensure_free(&p.name, pos)?;
                    compiler.expr(&Scope::default(), &expr, false);
                    compiler.emit(pos, Op::DefineGlobal(p, mutable));
                }
                Statement::Evaluate(expr) if echo => {
                    compiler.expr(&Scope::default(), &expr, false);
                    compiler.emit(pos, Op::Print(1));
                }
                _ => compiler.statement(&mut Scope::default(), &stmt),
            }
            self.run(&compiler.code, out)?;
        }
        Ok(())
    }
}
