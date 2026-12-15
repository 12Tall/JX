//! Stack bytecode for the interpreter. JX calls use explicit frames, not the Rust call stack.
use crate::lexer::{Pos, Result};
use crate::syntax::{Expr, Expression, Param, Statement, Stmt};
use crate::value::{Type, Value};
use std::collections::HashMap;
use std::io::Write;

enum Op {
    Push(Value),
    Local(usize),
    Global(String),
    Unary(&'static str),
    Binary(&'static str),
    JumpUnless(usize),
    Jump(usize),
    NotCallable(String),
    Call {
        name: String,
        argc: usize,
        tail: bool,
    },
}

type Code = Vec<(Pos, Op)>;

fn emit(code: &mut Code, params: &[Param], expr: &Expr, tail: bool) {
    let pos = expr.pos;
    let op = match &expr.kind {
        Expression::Literal(v) => Op::Push(v.clone()),
        Expression::Name(name) => match params.iter().position(|p| p.name == *name) {
            Some(index) => Op::Local(index),
            None => Op::Global(name.clone()),
        },
        Expression::Unary(op, e) => {
            emit(code, params, e, false);
            Op::Unary(op)
        }
        Expression::Binary(op, a, b) => {
            emit(code, params, a, false);
            emit(code, params, b, false);
            Op::Binary(op)
        }
        Expression::Choose(test, yes, no) => {
            emit(code, params, test, false);
            let branch = code.len();
            code.push((pos, Op::JumpUnless(0)));
            emit(code, params, yes, tail);
            let end = code.len();
            code.push((pos, Op::Jump(0)));
            code[branch].1 = Op::JumpUnless(code.len());
            emit(code, params, no, tail);
            code[end].1 = Op::Jump(code.len());
            return;
        }
        Expression::Call(name, _) if params.iter().any(|p| p.name == *name) => {
            Op::NotCallable(name.clone())
        }
        Expression::Call(name, args) => {
            for arg in args {
                emit(code, params, arg, false);
            }
            Op::Call {
                name: name.clone(),
                argc: args.len(),
                tail,
            }
        }
    };
    code.push((pos, op));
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

#[derive(Default)]
pub struct Vm {
    globals: HashMap<String, Binding>,
    functions: HashMap<String, Function>,
}

struct Frame<'a> {
    code: &'a Code,
    pc: usize,
    base: usize,
    result: Type,
}

impl Vm {
    fn eval(&self, expr: &Expr) -> Result<Value> {
        let mut code = Vec::new();
        emit(&mut code, &[], expr, false);
        let mut frame = Frame {
            code: &code,
            pc: 0,
            base: 0,
            result: Type::Dynamic,
        };
        let mut callers = Vec::new();
        let mut stack: Vec<Value> = Vec::new();
        // Only compiler-generated instructions enter this loop. Each evaluated
        // expression leaves exactly one value above the frame's arguments.
        loop {
            let Some((pos, op)) = frame.code.get(frame.pc) else {
                let value = stack
                    .pop()
                    .unwrap()
                    .cast(frame.result, frame.code.last().unwrap().0)?;
                let Some(caller) = callers.pop() else {
                    return Ok(value);
                };
                stack.truncate(frame.base);
                stack.push(value);
                frame = caller;
                continue;
            };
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
                Op::NotCallable(name) => return Err(pos.error(format!("'{name}' is not callable"))),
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
                    let mut base = stack.len() - argc;
                    for (arg, param) in stack[base..].iter_mut().zip(&f.params) {
                        *arg = arg.clone().cast(param.ty, *pos)?;
                    }
                    // Do not skip the caller's result check when types differ.
                    if *tail && f.result == frame.result {
                        stack.drain(frame.base..base);
                        base = frame.base;
                    } else {
                        if callers.len() >= 1024 {
                            return Err(pos.error("call depth exceeded"));
                        }
                        callers.push(frame);
                    }
                    frame = Frame {
                        code: &f.code,
                        pc: 0,
                        base,
                        result: f.result,
                    };
                }
            }
        }
    }

    fn ensure_free(&self, name: &str, pos: Pos) -> Result<()> {
        if self.functions.contains_key(name) || self.globals.contains_key(name) {
            return Err(pos.error(format!("'{name}' is already defined")));
        }
        Ok(())
    }

    pub fn execute(&mut self, program: Vec<Stmt>, echo: bool, out: &mut impl Write) -> Result<()> {
        for Stmt { pos, kind } in program {
            match kind {
                Statement::Function(name, params, result, body) => {
                    self.ensure_free(&name, pos)?;
                    let mut code = Vec::new();
                    emit(&mut code, &params, &body, true);
                    self.functions.insert(
                        name,
                        Function {
                            params,
                            result,
                            code,
                        },
                    );
                }
                Statement::Define(param, mutable, expr) => {
                    self.ensure_free(&param.name, pos)?;
                    let value = self.eval(&expr)?.cast(param.ty, pos)?;
                    self.globals.insert(
                        param.name,
                        Binding {
                            ty: param.ty,
                            mutable,
                            value,
                        },
                    );
                }
                Statement::Assign(name, expr) => {
                    let binding = self
                        .globals
                        .get(&name)
                        .ok_or_else(|| pos.error(format!("unknown variable '{name}'")))?;
                    if !binding.mutable {
                        return Err(pos.error(format!("cannot assign to const '{name}'")));
                    }
                    let value = self.eval(&expr)?.cast(binding.ty, pos)?;
                    self.globals.get_mut(&name).unwrap().value = value;
                }
                Statement::Print(args) => {
                    let fields = args
                        .iter()
                        .map(|e| self.eval(e).map(|v| v.to_string()))
                        .collect::<Result<Vec<_>>>()?;
                    writeln!(out, "{}", fields.join(" ")).map_err(|e| pos.error(e.to_string()))?;
                }
                Statement::Evaluate(expr) => {
                    let value = self.eval(&expr)?;
                    if echo {
                        writeln!(out, "{value}").map_err(|e| pos.error(e.to_string()))?;
                    }
                }
            }
        }
        Ok(())
    }
}
