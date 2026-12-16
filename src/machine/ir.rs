//! Typed scalar IR. Slots are local to one invocation and reused across
//! iterations. A loop backedge cannot initialize a slot on its first trip.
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
    pub slots: Vec<Kind>,
    pub ops: Vec<(Pos, Op)>,
}

impl Function {
    // Structured loops have one forward entry. At joins intersect all reachable
    // predecessors; a backedge must preserve everything known at its header.
    pub(super) fn verify(&self) -> std::result::Result<(), &'static str> {
        if self.params > 4 || self.params > self.slots.len() || self.slots.len() > 256 {
            return Err("invalid IR frame");
        }
        let mut incoming = vec![None; self.ops.len() + 1];
        incoming[0] = Some([(1u64 << self.params) - 1, 0, 0, 0]);
        for (pc, (_, op)) in self.ops.iter().enumerate() {
            let mut live = incoming[pc];
            let check = |slot: Slot| {
                if self.slots.get(slot.0) != Some(&slot.1) {
                    return Err("invalid IR slot");
                }
                Ok((slot.0 / 64, 1u64 << (slot.0 % 64)))
            };
            let read = |slot: Slot| {
                let (word, bit) = check(slot)?;
                if live.is_some_and(|set| set[word] & bit == 0) {
                    return Err("uninitialized IR slot");
                }
                Ok(())
            };
            let dst = match op {
                Op::Imm(dst, _) => Some(*dst),
                Op::Copy(dst, src) => {
                    read(*src)?;
                    if dst.1 != src.1 {
                        return Err("invalid IR copy");
                    }
                    Some(*dst)
                }
                Op::Binary(dst, op, a, b) => {
                    read(*a)?;
                    read(*b)?;
                    let result = if matches!(*op, "+" | "-" | "*") {
                        Kind::Int
                    } else {
                        Kind::Bool
                    };
                    if a.1 != Kind::Int || b.1 != Kind::Int || dst.1 != result {
                        return Err("invalid IR operands");
                    }
                    Some(*dst)
                }
                Op::Call(dst, _, args) => {
                    for arg in args {
                        read(*arg)?;
                    }
                    Some(*dst)
                }
                Op::Print(src) | Op::Return(src) => {
                    read(*src)?;
                    None
                }
                Op::Unless(test, _) => {
                    read(*test)?;
                    if test.1 != Kind::Bool {
                        return Err("invalid IR condition");
                    }
                    None
                }
                Op::Jump(_) => None,
            };
            if let Some(slot) = dst {
                let (word, bit) = check(slot)?;
                if let Some(set) = &mut live {
                    set[word] |= bit;
                }
            }
            let mut edge = |target: usize| {
                let entry = incoming.get_mut(target).ok_or("invalid IR branch")?;
                let Some(set) = live else { return Ok(()) };
                if let Some(join) = entry {
                    for (old, new) in join.iter_mut().zip(set) {
                        if target <= pc && *old & !new != 0 {
                            return Err("invalid IR backedge");
                        }
                        *old &= new;
                    }
                } else if target <= pc {
                    return Err("unreachable IR loop header");
                } else {
                    *entry = Some(set);
                }
                Ok(())
            };
            if let Op::Jump(to) | Op::Unless(_, to) = op {
                edge(*to)?;
            }
            if !matches!(op, Op::Jump(_) | Op::Return(_)) {
                edge(pc + 1)?;
            }
        }
        Ok(())
    }
}

struct Signature {
    index: usize,
    args: Vec<Kind>,
    result: Kind,
}
type Symbols = HashMap<String, Signature>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loop_exit_cannot_read_a_body_only_definition() {
        let pos = Pos { line: 1, col: 1 };
        let flag = Slot(0, Kind::Bool);
        let value = Slot(1, Kind::Int);
        let mut f = Function {
            params: 1,
            slots: vec![Kind::Bool, Kind::Int],
            ops: vec![
                (pos, Op::Unless(flag, 3)),
                (pos, Op::Imm(value, 1)),
                (pos, Op::Jump(0)),
                (pos, Op::Return(value)),
            ],
        };
        assert_eq!(f.verify(), Err("uninitialized IR slot"));
        f.params = 2;
        f.verify().unwrap();
        f.ops[2].1 = Op::Jump(5);
        assert_eq!(f.verify(), Err("invalid IR branch"));
        f.ops[2].1 = Op::Copy(value, flag);
        assert_eq!(f.verify(), Err("invalid IR copy"));
    }
}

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

#[derive(Clone, Copy)]
struct Binding {
    slot: Slot,
    mutable: bool,
}

struct Lower<'a> {
    functions: &'a Symbols,
    locals: HashMap<String, Option<Binding>>,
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
        if self.f.slots.len() >= 256 {
            return Err(pos.error("JX backend: function exceeds 256 scalar slots"));
        }
        let slot = Slot(self.f.slots.len(), ty);
        self.f.slots.push(ty);
        Ok(slot)
    }
    fn binding(&self, name: &str, pos: Pos) -> Result<Binding> {
        self.locals
            .get(name)
            .copied()
            .flatten()
            .ok_or_else(|| pos.error(format!("unknown or uninitialized local '{name}'")))
    }
    fn snapshot(&mut self, value: Slot, pos: Pos) -> Result<Slot> {
        let dst = self.slot(value.1, pos)?;
        self.emit(pos, Op::Copy(dst, value));
        Ok(dst)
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
            E::Name(n) => Ok(self.binding(n, p)?.slot),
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
    fn range(&mut self, pos: Pos, start: &Expr, end: &Expr, body: &[Stmt]) -> Result<()> {
        // Freeze both endpoints before entering the body. Neither writes to the
        // induction variable nor changes to an outer bound affect this cursor.
        let lo = self.expr(start)?.expect(Kind::Int, start.pos)?;
        let cursor = self.snapshot(lo, start.pos)?;
        let hi = self.expr(end)?.expect(Kind::Int, end.pos)?;
        let limit = self.snapshot(hi, end.pos)?;
        let one = self.imm(pos, Kind::Int, 1)?;
        let test = self.slot(Kind::Bool, pos)?;
        let head = self.emit(pos, Op::Binary(test, "<", cursor, limit));
        let exit = self.emit(pos, Op::Unless(test, 0));
        // The parser prepends `let i = #item` to the body, just as in the VM.
        let item = self.locals.insert(
            "#item".into(),
            Some(Binding {
                slot: cursor,
                mutable: false,
            }),
        );
        self.block(body)?;
        if let Some(previous) = item {
            self.locals.insert("#item".into(), previous);
        } else {
            self.locals.remove("#item");
        }
        // The strict comparison guarantees cursor < limit <= i32::MAX.
        self.emit(pos, Op::Binary(cursor, "+", cursor, one));
        self.emit(pos, Op::Jump(head));
        self.bind(exit);
        Ok(())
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
                S::Define(param, mutable, expr) => {
                    let mut slot = self.expr(expr)?;
                    if param.ty != Type::Dynamic {
                        slot.expect(kind(&param.ty, p)?, p)?;
                    }
                    // Expressions other than a bare name already produce a fresh
                    // temporary. Never share storage with a writable binding.
                    if let E::Name(name) = &expr.kind
                        && (*mutable || self.binding(name, expr.pos)?.mutable)
                    {
                        slot = self.snapshot(slot, p)?;
                    }
                    self.locals.insert(
                        param.name.clone(),
                        Some(Binding {
                            slot,
                            mutable: *mutable,
                        }),
                    );
                }
                S::Assign(name, expr) => {
                    let target = self.binding(name, p)?;
                    if !target.mutable {
                        return Err(p.error(format!("cannot assign to const '{name}'")));
                    }
                    let value = self.expr(expr)?.expect(target.slot.1, expr.pos)?;
                    self.emit(p, Op::Copy(target.slot, value));
                }
                S::ForIn {
                    source,
                    end: Some(end),
                    indexed: false,
                    body,
                } => {
                    self.range(p, source, end, body)?;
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
        lower.locals.insert(
            p.name.clone(),
            Some(Binding {
                slot,
                mutable: true,
            }),
        );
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
