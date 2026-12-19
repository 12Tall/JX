//! Imports, function captures and forward reads share checked module cells.
//! Each read takes a fresh snapshot before evaluating the next operand.
use super::{Binding, Expr, Kind, Lower, Op, Slot, kind};
use crate::lexer::{Pos, Result};
use crate::native::Captured;
use crate::syntax::{Pattern, PatternKind};

impl<'a> Lower<'a> {
    pub(super) fn capture(&self, name: &str) -> Option<Captured<'a>> {
        let (prepared, module) = self.module?;
        prepared.captured(module, name)
    }
    pub(super) fn read_name(&mut self, name: &str, pos: Pos) -> Result<Slot> {
        if !self.locals.contains_key(name)
            && let Some(g) = self.capture(name)
        {
            let dst = self.slot(kind(g.ty, pos)?, pos)?;
            self.emit(pos, Op::Global(dst, g.id, name.into()));
            return Ok(dst);
        }
        Ok(self.binding(name, pos)?.slot)
    }
    pub(super) fn define(
        &mut self,
        name: &str,
        binding: Binding,
        module_scope: bool,
        pos: Pos,
    ) -> Result<()> {
        let mark = self.pending;
        if binding.slot.1.scoped() {
            self.scope_drop(binding.slot, pos, false);
        }
        if module_scope && let Some(g) = self.capture(name) {
            binding.slot.expect(kind(g.ty, pos)?, pos)?;
            self.emit(pos, Op::SetGlobal(g.id, binding.slot, None));
            // Only the cell, not an initializer temporary, owns the binding.
            self.leave(pos, mark, true);
        } else {
            self.locals.insert(name.into(), Some(binding));
        }
        Ok(())
    }
    pub(super) fn assign_global(&mut self, name: &str, expr: &Expr, pos: Pos) -> Result<()> {
        if self
            .module
            .is_some_and(|(prepared, m)| prepared.is_import(m, name))
        {
            return Err(pos.error(format!("cannot assign to read-only import '{name}'")));
        }
        let g = self
            .capture(name)
            .ok_or_else(|| pos.error(format!("unknown variable '{name}'")))?;
        if !g.mutable {
            return Err(pos.error(format!("cannot assign to const '{name}'")));
        }
        let mark = self.pending;
        let expected = kind(g.ty, pos)?;
        let value = if g.annotated && (expected.array() || expected.record_choice(expr)) {
            self.store_expr(expr, expected)?
        } else {
            self.expr(expr)?
        };
        let value = if g.annotated || expected == Kind::Variant {
            self.convert(value, expected, pos)?
        } else if value.1 == Kind::Variant {
            self.unbox(value, expected, pos)?
        } else {
            value.expect(expected, expr.pos)?
        };
        self.emit(pos, Op::SetGlobal(g.id, value, Some(name.into())));
        self.leave(pos, mark, true);
        Ok(())
    }
    // Destructuring snapshots are evaluated before the writes. Use only
    // static layouts here; looking up a live global could move a TDZ fault.
    pub(super) fn assignment_layout(&self, name: &str, pos: Pos) -> Result<Option<Kind>> {
        if let Some(field) = name.strip_prefix("#this.") {
            let receiver = self.binding("#this", pos)?.slot;
            return Ok(Some(self.field(receiver, field, pos)?.1));
        }
        if !self.locals.contains_key(name)
            && let Some(g) = self.capture(name)
        {
            return g.annotated.then(|| kind(g.ty, pos)).transpose();
        }
        let target = self.binding(name, pos)?;
        Ok(target.constrained.then_some(target.slot.1))
    }
    pub(super) fn pattern(
        &mut self,
        pattern: &Pattern,
        base: Slot,
        mutable: bool,
        module_scope: bool,
    ) -> Result<()> {
        if !match pattern.kind {
            PatternKind::Array => base.1.array(),
            PatternKind::Object => matches!(base.1, Kind::Record(_) | Kind::Object | Kind::Variant),
        } {
            return Err(pattern.pos.error(pattern.kind.expected()));
        }
        // Publish only after every selected element has been read successfully.
        let mut selected = Vec::new();
        for (i, b) in pattern.bindings.iter().enumerate() {
            let slot = if let Some(name) = &b.field {
                self.property(base, name, b.pos)?
            } else {
                let index = self.imm(b.pos, Kind::Int, i as i32)?;
                let dst = self.slot(base.1.element().unwrap(), b.pos)?;
                self.emit(b.pos, Op::Index(dst, base, index));
                dst
            };
            let slot = if i == 0 && pattern.fallible == Some(crate::syntax::PairValue::ByteLength) {
                let count = self.slot(Kind::Int, b.pos)?;
                self.emit(b.pos, Op::ByteLength(count, slot));
                count
            } else {
                slot
            };
            selected.push((b, slot));
        }
        for (b, slot) in selected {
            self.define(
                &b.name,
                Binding {
                    slot,
                    mutable,
                    constrained: false,
                    module_scope,
                },
                module_scope,
                b.pos,
            )?;
        }
        Ok(())
    }
}
