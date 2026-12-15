//! Shared lexical layout for VM stack slots and generated Rust bindings.
use crate::lexer::{Pos, Result};
use crate::syntax::{Param, Statement, Stmt};
use crate::value::Type;
use std::collections::HashMap;

#[derive(Clone)]
pub struct Local {
    pub index: usize,
    pub ty: Type,
    pub mutable: bool,
}

#[derive(Default)]
pub struct Scope<'a> {
    parent: Option<&'a Scope<'a>>,
    // A declaration shadows outer bindings even before its initializer runs.
    names: HashMap<&'a str, Option<Local>>,
    pub slots: usize,
}

impl<'a> Scope<'a> {
    pub fn new(parent: Option<&'a Self>, params: &'a [Param], body: &'a [Stmt]) -> Self {
        let mut scope = Self {
            parent,
            names: HashMap::new(),
            slots: parent.map_or(0, |s| s.slots),
        };
        for p in params {
            scope.define(&p.name, p.ty.clone(), true);
        }
        for stmt in body {
            if let Statement::Define(p, _, _) = &stmt.kind {
                scope.names.insert(&p.name, None);
            }
        }
        scope
    }

    pub fn define(&mut self, name: &'a str, ty: Type, mutable: bool) -> usize {
        let index = self.slots;
        self.slots += 1;
        self.names.insert(name, Some(Local { index, ty, mutable }));
        index
    }

    pub fn lookup(&self, name: &str, pos: Pos) -> Result<Option<Local>> {
        let mut scope = Some(self);
        while let Some(current) = scope {
            if let Some(entry) = current.names.get(name) {
                return entry.clone().map(Some).ok_or_else(|| {
                    pos.error(format!("cannot access '{name}' before initialization"))
                });
            }
            scope = current.parent;
        }
        Ok(None)
    }
}
