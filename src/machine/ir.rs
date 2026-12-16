//! Typed, forward-only scalar IR. Slots are local to one invocation. Only the
//! lowering pass constructs functions, so an uninitialized slot cannot escape
//! a branch except through a merge written on both paths.
use crate::lexer::{Pos, Result};
use crate::syntax::{Expr, Expression as E, Param, Statement as S, Stmt};
use crate::value::{Type, Value};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Int,
    Bool,
}

fn kind(t: &Type, pos: Pos) -> Result<Kind> {
    match t {
        Type::I32 => Ok(Kind::Int),
        Type::Bool => Ok(Kind::Bool),
        _ => Err(pos.error("JX backend requires i32 or bool")),
    }
}

#[derive(Clone, Copy)]
pub(super) struct Slot(pub usize, pub Kind);
impl Slot {
    fn expect(self, ty: Kind, pos: Pos) -> Result<Self> {
        if self.1 == ty {
            Ok(self)
        } else {
            Err(pos.error("JX backend: scalar type mismatch"))
        }
    }
}

pub(super) enum Op {
    Imm(Slot, i32),
    Copy(Slot, Slot),
    Binary(Slot, &'static str, Slot, Slot),
    Jump(usize),
    Unless(Slot, usize),
    Call(Slot, usize, Vec<Slot>),
    Print(Slot),
    Return(Slot),
}

#[derive(Default)]
pub(super) struct Function {
    pub params: usize,
    pub slots: usize,
    pub ops: Vec<(Pos, Op)>,
}

struct Signature {
    index: usize,
    args: Vec<Kind>,
    result: Kind,
}
type Symbols = HashMap<String, Signature>;

fn signature(index: usize, params: &[Param], result: &Type, pos: Pos) -> Result<Signature> {
    if params.len() > 4
        || params
            .iter()
            .any(|p| p.default.is_some() || p.pattern.is_some())
    {
        return Err(pos.error("JX backend requires up to four plain parameters"));
    }
    let args = params
        .iter()
        .map(|p| kind(&p.ty, p.pos))
        .collect::<Result<_>>()?;
    Ok(Signature {
        index,
        args,
        result: kind(result, pos)?,
    })
}

struct Lower<'a> {
    functions: &'a Symbols,
    locals: HashMap<String, Option<Slot>>,
    result: Option<Kind>,
    f: Function,
}

impl<'a> Lower<'a> {
    fn new(functions: &'a Symbols, result: Option<Kind>) -> Self {
        Self {
            functions,
            locals: HashMap::new(),
            result,
            f: Function::default(),
        }
    }
    fn slot(&mut self, ty: Kind, pos: Pos) -> Result<Slot> {
        if self.f.slots >= 256 {
            return Err(pos.error("JX backend: function exceeds 256 scalar slots"));
        }
        let slot = Slot(self.f.slots, ty);
        self.f.slots += 1;
        Ok(slot)
    }
    fn emit(&mut self, pos: Pos, op: Op) -> usize {
        let pc = self.f.ops.len();
        self.f.ops.push((pos, op));
        pc
    }
    fn bind(&mut self, pc: usize) {
        let end = self.f.ops.len();
        match &mut self.f.ops[pc].1 {
            Op::Jump(to) | Op::Unless(_, to) => *to = end,
            _ => unreachable!("not a forward branch"),
        }
    }
    fn imm(&mut self, pos: Pos, ty: Kind, n: i32) -> Result<Slot> {
        let dst = self.slot(ty, pos)?;
        self.emit(pos, Op::Imm(dst, n));
        Ok(dst)
    }
    fn expr(&mut self, e: &Expr) -> Result<Slot> {
        let p = e.pos;
        match &e.kind {
            E::Literal(Value::Int(i)) => self.imm(p, Kind::Int, *i),
            E::Literal(Value::Bool(b)) => self.imm(p, Kind::Bool, i32::from(*b)),
            E::Name(n) => self
                .locals
                .get(n)
                .copied()
                .flatten()
                .ok_or_else(|| p.error(format!("unknown or uninitialized local '{n}'"))),
            E::Unary("-", x) => {
                let zero = self.imm(p, Kind::Int, 0)?;
                let a = self.expr(x)?.expect(Kind::Int, p)?;
                let dst = self.slot(Kind::Int, p)?;
                self.emit(p, Op::Binary(dst, "-", zero, a));
                Ok(dst)
            }
            E::Binary(op, a, b) => {
                let left = self.expr(a)?.expect(Kind::Int, p)?;
                let right = self.expr(b)?.expect(Kind::Int, p)?;
                let ty = match *op {
                    "+" | "-" | "*" => Kind::Int,
                    "<" | ">" | "<=" | ">=" | "==" | "===" | "!=" | "!==" => Kind::Bool,
                    _ => return Err(p.error(format!("unsupported JX backend operator '{op}'"))),
                };
                let dst = self.slot(ty, p)?;
                self.emit(p, Op::Binary(dst, op, left, right));
                Ok(dst)
            }
            E::Choose(c, a, b) => {
                let test = self.expr(c)?.expect(Kind::Bool, p)?;
                let no = self.emit(p, Op::Unless(test, 0));
                let yes = self.expr(a)?;
                let dst = self.slot(yes.1, p)?;
                self.emit(p, Op::Copy(dst, yes));
                let end = self.emit(p, Op::Jump(0));
                self.bind(no);
                let other = self.expr(b)?.expect(yes.1, p)?;
                self.emit(p, Op::Copy(dst, other));
                self.bind(end);
                Ok(dst)
            }
            E::Call(n, args) if !self.locals.contains_key(n) => {
                let sig = self
                    .functions
                    .get(n)
                    .ok_or_else(|| p.error(format!("unsupported call '{n}'")))?;
                if !args.named.is_empty() || args.values.len() != sig.args.len() {
                    return Err(p.error("JX backend: expected exact positional arguments"));
                }
                let mut values = Vec::new();
                for (arg, ty) in args.values.iter().zip(&sig.args) {
                    values.push(self.expr(arg)?.expect(*ty, arg.pos)?);
                }
                let dst = self.slot(sig.result, p)?;
                self.emit(p, Op::Call(dst, sig.index, values));
                Ok(dst)
            }
            _ => Err(p.error("unsupported JX backend expression")),
        }
    }
    fn block(&mut self, body: &[Stmt]) -> Result<bool> {
        let outer = self.locals.clone();
        for stmt in body {
            if let S::Define(param, _, _) = &stmt.kind {
                self.locals.insert(param.name.clone(), None);
            }
        }
        let mut returns = false;
        for stmt in body {
            let p = stmt.pos;
            match &stmt.kind {
                S::Define(param, _, expr) => {
                    let value = self.expr(expr)?;
                    if param.ty != Type::Dynamic {
                        value.expect(kind(&param.ty, p)?, p)?;
                    }
                    self.locals.insert(param.name.clone(), Some(value));
                }
                S::Return(e) => {
                    let ty = self
                        .result
                        .ok_or_else(|| p.error("return outside function"))?;
                    let value = self.expr(e)?.expect(ty, p)?;
                    self.emit(p, Op::Return(value));
                    returns = true;
                }
                S::Print(args) if self.result.is_none() && args.len() == 1 => {
                    let value = self.expr(&args[0])?.expect(Kind::Int, p)?;
                    self.emit(p, Op::Print(value));
                }
                S::Block(stmts) => returns |= self.block(stmts)?,
                S::If(cond, yes, no) => {
                    let test = self.expr(cond)?.expect(Kind::Bool, p)?;
                    let other = self.emit(p, Op::Unless(test, 0));
                    let a = self.block(yes)?;
                    let end = self.emit(p, Op::Jump(0));
                    self.bind(other);
                    let b = self.block(no)?;
                    self.bind(end);
                    returns |= a && b;
                }
                S::Function(..) if self.result.is_none() => (),
                _ => return Err(p.error("unsupported JX backend statement")),
            }
        }
        self.locals = outer;
        Ok(returns)
    }
}

fn lower(
    symbols: &Symbols,
    sig: &Signature,
    params: &[Param],
    body: &[Stmt],
    pos: Pos,
) -> Result<Function> {
    let mut lower = Lower::new(symbols, Some(sig.result));
    for (p, ty) in params.iter().zip(&sig.args) {
        let slot = lower.slot(*ty, p.pos)?;
        lower.locals.insert(p.name.clone(), Some(slot));
    }
    lower.f.params = params.len();
    if !lower.block(body)? {
        return Err(pos.error("JX backend requires a return on every path"));
    }
    Ok(lower.f)
}

pub(super) fn leaf(params: &[Param], result: &Type, body: &[Stmt], pos: Pos) -> Result<Function> {
    let sig = signature(0, params, result, pos)?;
    lower(&Symbols::new(), &sig, params, body, pos)
}

pub(super) fn program(body: &[Stmt]) -> Result<Vec<Function>> {
    let mut symbols = Symbols::new();
    for stmt in body {
        if let S::Function(name, params, ret, _) = &stmt.kind {
            if symbols.len() >= 64 {
                return Err(stmt.pos.error("JX backend: at most 64 functions"));
            }
            let sig = signature(symbols.len() + 1, params, ret, stmt.pos)?;
            if symbols.insert(name.clone(), sig).is_some() {
                return Err(stmt.pos.error("duplicate function"));
            }
        }
    }
    let mut main = Lower::new(&symbols, None);
    main.block(body)?;
    let mut functions = vec![main.f];
    for stmt in body {
        if let S::Function(n, params, _, stmts) = &stmt.kind {
            functions.push(lower(&symbols, &symbols[n], params, stmts, stmt.pos)?);
        }
    }
    // Bound native stack usage: no recursive call graphs in this first subset.
    fn visit(id: usize, functions: &[Function], state: &mut [u8]) -> Result<()> {
        state[id] = 1;
        for (pos, op) in &functions[id].ops {
            if let Op::Call(_, target, _) = op {
                match state[*target] {
                    0 => visit(*target, functions, state)?,
                    1 => return Err(pos.error("recursive calls not supported by JX backend")),
                    _ => (),
                }
            }
        }
        state[id] = 2;
        Ok(())
    }
    let mut state = vec![0; functions.len()];
    for id in 0..functions.len() {
        if state[id] == 0 {
            visit(id, &functions, &mut state)?;
        }
    }
    Ok(functions)
}
