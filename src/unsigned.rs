//! The u64 support boundary for backends that cannot build it yet.
//!
//! Standard modules may define u64 helpers next to helpers every backend
//! supports. A backend without u64 drops the standard functions that use it
//! and that no module imports, then reports the first remaining use in a
//! clear diagnostic instead of failing deep inside lowering.
use crate::lexer::Pos;
use crate::module::{ModuleError, ModuleGraph, ModuleResult};
use crate::syntax::{Expr, Expression as E, Param, Statement as S, Stmt};
use crate::value::{Type, Value};
use std::collections::HashSet;

pub(crate) fn require_none(graph: &mut ModuleGraph) -> ModuleResult<()> {
    let imported: HashSet<_> = graph
        .modules
        .iter()
        .flat_map(|m| {
            m.imports.iter().flat_map(|i| {
                i.names
                    .iter()
                    .map(move |n| (i.target.clone(), n.exported.clone()))
            })
        })
        .collect();
    for m in &mut graph.modules {
        // Only registered standard modules have a relative path.
        let Some(path) = m.path.clone().filter(|p| p.is_relative()) else {
            continue;
        };
        let mut dropped = vec![];
        m.body.retain(|stmt| match &stmt.kind {
            S::Function(name, ..)
                if !imported.contains(&(path.clone(), name.clone()))
                    && USES.stmt(stmt).is_some() =>
            {
                dropped.push(name.clone());
                false
            }
            _ => true,
        });
        for name in dropped {
            m.exports.remove(&name);
        }
    }
    // Report the program's own use first, else the import of a standard
    // helper that uses u64.
    let error = |source: &str, pos: Pos| {
        Err(ModuleError::new(
            source,
            pos.error(crate::value::U64_BACKEND),
        ))
    };
    let standard = |m: &crate::module::Module| m.path.as_ref().is_some_and(|p| p.is_relative());
    for m in graph.modules.iter().filter(|m| !standard(m)) {
        if let Some(pos) = m.body.iter().find_map(|s| USES.stmt(s)) {
            return error(&m.source, pos);
        }
    }
    // Without u64, a literal beyond i64 keeps the old error.
    for m in &graph.modules {
        if let Some(pos) = m.body.iter().find_map(|s| LITERALS.stmt(s)) {
            return Err(ModuleError::new(
                &m.source,
                pos.error("integer literal outside i64 range"),
            ));
        }
    }
    for m in graph.modules.iter().filter(|m| standard(m)) {
        for stmt in &m.body {
            let Some(pos) = USES.stmt(stmt) else { continue };
            let S::Function(name, ..) = &stmt.kind else {
                return error(&m.source, pos);
            };
            let import = graph.modules.iter().find_map(|user| {
                let item = user
                    .imports
                    .iter()
                    .filter(|i| Some(&i.target) == m.path.as_ref())
                    .flat_map(|i| &i.names)
                    .find(|n| &n.exported == name)?;
                Some((&user.source, item.pos))
            });
            return match import {
                Some((source, at)) => error(source, at),
                None => error(&m.source, pos),
            };
        }
    }
    Ok(())
}

/// What a scan looks for: u64 types and conversions, or decimal literals
/// beyond i64 (only the parser makes u64 literals before the VM runs).
struct Scan {
    literals: bool,
}

const USES: Scan = Scan { literals: false };
const LITERALS: Scan = Scan { literals: true };

fn ty_use(ty: &Type) -> bool {
    match ty {
        Type::U64 => true,
        Type::Nullable(inner) | Type::Array(inner, _) | Type::DynArray(inner) => ty_use(inner),
        _ => false,
    }
}

impl Scan {
    fn ty(&self, ty: &Type) -> bool {
        !self.literals && ty_use(ty)
    }

    fn param(&self, p: &Param) -> Option<Pos> {
        if self.ty(&p.ty) {
            return Some(p.pos);
        }
        p.default
            .iter()
            .map(|e| &**e)
            .chain(p.pattern.iter().flat_map(|pattern| pattern.defaults()))
            .find_map(|e| self.expr(e))
    }

    fn block(&self, body: &[Stmt]) -> Option<Pos> {
        body.iter().find_map(|s| self.stmt(s))
    }

    fn stmt(&self, s: &Stmt) -> Option<Pos> {
        let expr = |e: &Expr| self.expr(e);
        match &s.kind {
            S::Define(p, _, e) => {
                if self.ty(&p.ty) {
                    return Some(s.pos);
                }
                self.param(p).or_else(|| expr(e))
            }
            S::DefinePattern(pattern, _, e) => {
                pattern.defaults().find_map(expr).or_else(|| expr(e))
            }
            S::Assign(_, e) | S::Throw(e) | S::Return(e) | S::Evaluate(e) => expr(e),
            S::AssignIndex {
                target, index, rhs, ..
            } => expr(target).or_else(|| expr(index)).or_else(|| expr(rhs)),
            S::AssignProperty { target, rhs, .. } => expr(target).or_else(|| expr(rhs)),
            S::Function(_, params, result, body) => {
                if self.ty(result) {
                    return Some(s.pos);
                }
                params
                    .iter()
                    .find_map(|p| self.param(p))
                    .or_else(|| self.block(body))
            }
            S::StructDecl(_, fields, _) => fields.iter().any(|f| self.ty(&f.ty)).then_some(s.pos),
            S::Break | S::Continue => None,
            S::Block(body) => self.block(body),
            S::Try(a, b) => self.block(a).or_else(|| self.block(b)),
            S::If(e, a, b) => expr(e).or_else(|| self.block(a)).or_else(|| self.block(b)),
            S::While(e, body) | S::DoWhile(e, body) => expr(e).or_else(|| self.block(body)),
            S::Switch(e, arms) => expr(e).or_else(|| {
                arms.iter().find_map(|arm| {
                    arm.test
                        .as_ref()
                        .and_then(expr)
                        .or_else(|| self.block(&arm.body))
                })
            }),
            S::For {
                init,
                test,
                step,
                body,
            } => init
                .as_deref()
                .and_then(|s| self.stmt(s))
                .or_else(|| expr(test))
                .or_else(|| step.as_deref().and_then(|s| self.stmt(s)))
                .or_else(|| self.block(body)),
            S::ForIn {
                source, end, body, ..
            } => expr(source)
                .or_else(|| end.as_ref().and_then(expr))
                .or_else(|| self.block(body)),
            S::Print(values) => values.iter().find_map(expr),
            S::Defer { call, .. } => expr(call),
        }
    }

    fn expr(&self, e: &Expr) -> Option<Pos> {
        let expr = |e: &Expr| self.expr(e);
        match &e.kind {
            E::Literal(Value::ULong(_)) if self.literals => Some(e.pos),
            E::Literal(_) | E::Name(_) => None,
            E::Call(name, _) if !self.literals && name.trim_start_matches('#') == "u64" => {
                Some(e.pos)
            }
            E::Call(_, args) | E::MethodCall { args, .. } | E::Arithmetic(_, args) => {
                args.values.iter().find_map(expr)
            }
            E::Unary(_, x) | E::Property(x, _) => expr(x),
            E::Index(a, b) | E::Binary(_, a, b) | E::ShortCircuit(_, a, b) => {
                expr(a).or_else(|| expr(b))
            }
            E::Choose(a, b, c) => expr(a).or_else(|| expr(b)).or_else(|| expr(c)),
            E::Spread(_, values) | E::Template(values) | E::Array(values) => {
                values.iter().find_map(expr)
            }
            E::Record(_, fields) => fields.iter().find_map(|f| expr(&f.value)),
        }
    }
}
