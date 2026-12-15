//! Shared lexical layout for VM stack slots and generated Rust bindings.
use crate::lexer::{Pos, Result};
use crate::syntax::Stmt;
use crate::value::Type;
use std::collections::HashMap;

#[derive(Clone)]
pub struct Local {
    pub index: usize,
    pub ty: Type,
    pub mutable: bool,
    pub initialized: bool,
}

pub fn uninitialized(name: &str, pos: Pos) -> crate::lexer::Error {
    pos.error(format!("cannot access '{name}' before initialization"))
}

#[derive(Default)]
pub struct Scope<'a> {
    parent: Option<&'a Scope<'a>>,
    // A declaration shadows outer bindings even before its initializer runs.
    names: HashMap<&'a str, Option<Local>>,
    pub slots: usize,
}

impl<'a> Scope<'a> {
    pub fn new(parent: Option<&'a Self>, body: &'a [Stmt]) -> Self {
        let mut scope = Self {
            parent,
            names: HashMap::new(),
            slots: parent.map_or(0, |s| s.slots),
        };
        for stmt in body {
            for name in stmt.kind.declared_names() {
                scope.names.insert(name, None);
            }
        }
        scope
    }

    // Reserve all parameter names up front: defaults cannot see body locals,
    // and a not-yet-initialized parameter still shadows outer bindings.
    pub fn with_params(params: impl Iterator<Item = (&'a str, Type)>, required: usize) -> Self {
        let mut scope = Self::default();
        for (name, ty) in params {
            let initialized = scope.slots < required;
            scope.bind(name, ty, true, initialized);
        }
        scope
    }

    pub fn reserve_param(&mut self, name: &'a str, ty: Type) {
        self.bind(name, ty, true, false);
    }

    pub fn initialize_param(&mut self, name: &str) {
        self.names
            .get_mut(name)
            .unwrap()
            .as_mut()
            .unwrap()
            .initialized = true;
    }

    pub fn define(&mut self, name: &'a str, ty: Type, mutable: bool) -> usize {
        self.bind(name, ty, mutable, true)
    }

    fn bind(&mut self, name: &'a str, ty: Type, mutable: bool, initialized: bool) -> usize {
        let index = self.slots;
        self.slots += 1;
        self.names.insert(
            name,
            Some(Local {
                index,
                ty,
                mutable,
                initialized,
            }),
        );
        index
    }

    pub fn lookup(&self, name: &str, pos: Pos) -> Result<Option<Local>> {
        let local = self.resolve(name, pos)?;
        if local.as_ref().is_some_and(|v| !v.initialized) {
            return Err(uninitialized(name, pos));
        }
        Ok(local)
    }

    // AOT needs a parameter's type even when emitting a lazy TDZ failure.
    pub fn resolve(&self, name: &str, pos: Pos) -> Result<Option<Local>> {
        let mut scope = Some(self);
        while let Some(current) = scope {
            if let Some(entry) = current.names.get(name) {
                return entry
                    .clone()
                    .map(Some)
                    .ok_or_else(|| uninitialized(name, pos));
            }
            scope = current.parent;
        }
        Ok(None)
    }
}
