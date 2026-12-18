//! Validate fallible bindings before ordinary destructuring lowers the pair.
//! Proofs belong to declarations, not names. A shadowing error (or a new
//! call reading the same path) cannot establish success for another result.
use crate::lexer::Result;
use crate::module::{Module, ModuleError, ModuleResult};
use crate::syntax::{Expr, Expression as E, Param, Statement as S, Stmt, falls_through};
use crate::value::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Clone, Copy)]
enum Role {
    Reader,
    Data(usize),
    Error(usize),
    Ordinary,
}

// Only the REPL needs to carry these bindings between submissions. Never
// carry a success proof beyond the control flow that established it.
#[derive(Default, Clone)]
pub(crate) struct Bindings {
    pub(crate) syntax: bool,
    names: HashMap<String, Role>,
    next: usize,
}

impl Bindings {
    pub(crate) fn retain_bound(&mut self, bound: impl Fn(&str) -> bool) {
        self.names
            .retain(|name, role| matches!(role, Role::Reader) || bound(name));
    }

    pub(crate) fn data_id(&self, name: &str) -> Option<usize> {
        match self.names.get(name) {
            Some(Role::Data(id)) => Some(*id),
            _ => None,
        }
    }

    pub(crate) fn extend(&mut self, other: Self) {
        self.names.extend(other.names);
        self.next = self.next.max(other.next);
    }
}

pub(crate) fn checked_link<T>(
    module: &mut Module,
    previous: Option<&Bindings>,
    strict: bool,
    link: impl FnOnce(&mut Module) -> ModuleResult<T>,
) -> ModuleResult<T> {
    let mut globals = previous.cloned().unwrap_or_default();
    for import in &module.imports {
        if import.target == Path::new("std.fs") {
            for item in &import.names {
                if item.exported == "readText" {
                    globals.names.insert(item.name.clone(), Role::Reader);
                }
            }
        }
    }
    if !module.loans.results.syntax && globals.names.is_empty() {
        return link(module);
    }
    let mut pass = Pass {
        strict,
        next: globals.next,
        scopes: vec![globals.names],
        proven: Proofs::default(),
    };
    pass.declare(&module.body);
    // Inheritance caches and renames defaults. Check them exactly once in
    // their defining module, before null or other names can become aliases.
    for stmt in &mut module.body {
        if let S::Function(_, params, ..) = &mut stmt.kind {
            pass.defaults(params)
                .map_err(|e| ModuleError::new(&module.source, e))?;
        }
    }
    // Parent and component arguments only enter the body during linking.
    let classes = link(module)?;
    let located = |e| ModuleError::new(&module.source, e);
    for stmt in &mut module.body {
        if let S::DefinePattern(pattern, ..) = &stmt.kind
            && pattern.fallible
            && pattern
                .bindings
                .iter()
                .any(|b| module.exports.contains(&b.name))
        {
            return Err(located(stmt.pos.error("cannot export a fallible binding")));
        }
        pass.statement(stmt).map_err(located)?;
    }
    if module.path.is_none() {
        let mut names = pass.scopes.pop().unwrap();
        names.retain(|name, role| !matches!(role, Role::Ordinary) && !name.starts_with("#discard"));
        module.loans.results.names = names;
        module.loans.results.next = pass.next;
    }
    Ok(classes)
}

#[derive(Clone, Copy)]
struct Guard {
    pair: usize,
    success: bool,
}

// Record only newly established proofs. Exiting a branch costs no more than
// the number of checks inside it, even with many successive early returns.
#[derive(Default)]
struct Proofs {
    active: HashSet<usize>,
    added: Vec<usize>,
}

impl Proofs {
    fn establish(&mut self, id: usize) {
        if self.active.insert(id) {
            self.added.push(id);
        }
    }

    fn restore(&mut self, saved: usize) {
        for id in self.added.drain(saved..) {
            self.active.remove(&id);
        }
    }
}

struct Pass {
    strict: bool,
    next: usize,
    scopes: Vec<HashMap<String, Role>>,
    proven: Proofs,
}

impl Pass {
    fn parameters(params: &[Param]) -> HashMap<String, Role> {
        params
            .iter()
            .flat_map(|p| p.bound_names())
            .map(|(n, _)| (n.to_owned(), Role::Ordinary))
            .collect()
    }

    fn defaults(&mut self, params: &mut [Param]) -> Result<()> {
        if params.iter().any(|p| p.default.is_some()) {
            self.scopes.push(Self::parameters(params));
            for param in params {
                if let Some(e) = &mut param.default {
                    self.expr(e)?;
                }
            }
            self.scopes.pop();
        }
        Ok(())
    }

    fn role(&self, name: &str) -> Role {
        self.scopes
            .iter()
            .rev()
            .find_map(|s| s.get(name).copied())
            .unwrap_or(Role::Ordinary)
    }

    fn declare(&mut self, body: &[Stmt]) {
        let scope = self.scopes.last_mut().unwrap();
        for stmt in body {
            if let S::DefinePattern(pattern, ..) = &stmt.kind
                && pattern.fallible
            {
                let pair = self.next;
                self.next += 1;
                scope.insert(pattern.bindings[0].name.clone(), Role::Data(pair));
                scope.insert(pattern.bindings[1].name.clone(), Role::Error(pair));
            } else {
                for name in stmt.kind.declared_names() {
                    scope.insert(name.to_owned(), Role::Ordinary);
                }
            }
        }
    }

    fn block(&mut self, body: &mut [Stmt], guard: Option<Guard>) -> Result<()> {
        let saved = self.proven.added.len();
        if let Some(g) = guard
            && g.success
        {
            self.proven.establish(g.pair);
        }
        self.scopes.push(HashMap::new());
        self.declare(body);
        for stmt in body {
            self.statement(stmt)?;
        }
        self.scopes.pop();
        self.proven.restore(saved);
        Ok(())
    }

    fn statement(&mut self, stmt: &mut Stmt) -> Result<()> {
        match &mut stmt.kind {
            S::DefinePattern(pattern, _, rhs) if pattern.fallible => {
                if let E::Call(name, args) = &mut rhs.kind
                    && matches!(self.role(name), Role::Reader)
                {
                    crate::stdlib::Builtin::ReadText.check(
                        args.values.len(),
                        !args.named.is_empty(),
                        rhs.pos,
                    )?;
                    self.arguments(&mut args.values)?;
                } else {
                    return Err(rhs
                        .pos
                        .error("a fallible binding requires a call to std.fs.readText"));
                }
            }
            S::Define(_, _, e)
            | S::DefinePattern(_, _, e)
            | S::Assign(_, e)
            | S::Evaluate(e)
            | S::Return(e)
            | S::Defer { call: e, .. } => {
                self.expr(e)?;
            }
            S::AssignIndex {
                target, index, rhs, ..
            } => {
                self.expr(target)?;
                self.expr(index)?;
                self.expr(rhs)?;
            }
            S::AssignProperty { target, rhs, .. } => {
                self.expr(target)?;
                self.expr(rhs)?;
            }
            S::Print(args) => self.arguments(args)?,
            S::Block(body) => self.block(body, None)?,
            S::Function(_, params, _, body) => {
                let saved = std::mem::take(&mut self.proven);
                if self.scopes.len() > 1 {
                    self.defaults(params)?;
                }
                self.scopes.push(Self::parameters(params));
                self.block(body, None)?;
                self.scopes.pop();
                self.proven = saved;
            }
            S::If(test, yes, no) => {
                let guard = self.expr(test)?;
                self.block(yes, guard)?;
                self.block(
                    no,
                    guard.map(|g| Guard {
                        success: !g.success,
                        ..g
                    }),
                )?;
                // A logged failure can still reach the next statement.
                // Only a return, break or continue removes the failure edge.
                if let Some(g) = guard
                    && !falls_through(if g.success { no } else { yes })
                {
                    self.proven.establish(g.pair);
                }
            }
            S::While(test, body) => {
                let guard = self.expr(test)?;
                self.block(body, guard)?;
            }
            S::DoWhile(test, body) => {
                self.block(body, None)?;
                self.expr(test)?;
            }
            S::For {
                init,
                test,
                step,
                body,
            } => {
                self.scopes.push(HashMap::new());
                if let Some(init) = init {
                    self.declare(std::slice::from_ref(init));
                    self.statement(init)?;
                }
                let guard = self.expr(test)?;
                self.block(body, guard)?;
                if let Some(step) = step {
                    self.statement(step)?;
                }
                self.scopes.pop();
            }
            S::ForIn {
                source, end, body, ..
            } => {
                self.expr(source)?;
                if let Some(end) = end {
                    self.expr(end)?;
                }
                self.block(body, None)?;
            }
            S::Switch(value, arms) => {
                self.expr(value)?;
                for arm in arms {
                    if let Some(test) = &mut arm.test {
                        self.expr(test)?;
                    }
                    self.block(&mut arm.body, None)?;
                }
            }
            S::StructDecl(..) | S::Break | S::Continue => {}
        }
        Ok(())
    }

    fn arguments(&mut self, args: &mut [Expr]) -> Result<()> {
        for e in args {
            self.expr(e)?;
        }
        Ok(())
    }

    fn expr(&mut self, e: &mut Expr) -> Result<Option<Guard>> {
        match &mut e.kind {
            E::Name(name) if name == "#null" => {
                return Err(e.pos.error("null requires an error comparison"));
            }
            E::Name(name) => {
                if let Role::Data(id) = self.role(name)
                    && !self.proven.active.contains(&id)
                {
                    if self.strict {
                        return Err(e.pos.error(format!(
                            "unchecked result '{name}'; check its error against null first"
                        )));
                    }
                    e.kind = E::Unary("#unchecked", Box::new(e.clone()));
                }
            }
            E::Call(name, _) if matches!(self.role(name), Role::Reader) => {
                return Err(e
                    .pos
                    .error("readText requires const value, err = readText(path, limit)"));
            }
            E::Call(_, args) | E::Arithmetic(_, args) | E::MethodCall { args, .. } => {
                self.arguments(&mut args.values)?;
            }
            E::Binary(op @ ("==" | "!="), a, b) => {
                let (err, null) = if matches!(&a.kind, E::Name(n) if n == "#null") {
                    (&**b, &mut **a)
                } else {
                    (&**a, &mut **b)
                };
                if let E::Name(name) = &err.kind
                    && let Role::Error(pair) = self.role(name)
                    && matches!(&null.kind, E::Name(n) if n == "#null")
                {
                    null.kind = E::Literal(Value::Text("".into()));
                    return Ok(Some(Guard {
                        pair,
                        success: *op == "==",
                    }));
                }
                self.expr(a)?;
                self.expr(b)?;
            }
            E::Binary(_, a, b) | E::Index(a, b) => {
                self.expr(a)?;
                self.expr(b)?;
            }
            E::Unary("!", x) => {
                return Ok(self.expr(x)?.map(|g| Guard {
                    success: !g.success,
                    ..g
                }));
            }
            E::Unary(_, x) | E::Property(x, _) => {
                self.expr(x)?;
            }
            E::Choose(test, yes, no) => {
                if let Some(g) = self.expr(test)? {
                    let (good, bad) = if g.success { (yes, no) } else { (no, yes) };
                    let saved = self.proven.added.len();
                    self.proven.establish(g.pair);
                    self.expr(good)?;
                    self.proven.restore(saved);
                    self.expr(bad)?;
                } else {
                    self.expr(yes)?;
                    self.expr(no)?;
                }
            }
            E::Record(_, fields) => {
                for field in fields {
                    self.expr(&mut field.value)?;
                }
            }
            E::Array(args) | E::Template(args) => self.arguments(args)?,
            E::Literal(_) => {}
        }
        Ok(None)
    }
}
