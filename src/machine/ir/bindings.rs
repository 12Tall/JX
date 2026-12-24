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
    pub(super) fn binding_storage(&mut self, name: &str, slot: Slot, pos: Pos) -> Result<Slot> {
        if self.module.is_some_and(|(prepared, module)| {
            prepared.boxed_slot(module, self.current.and_then(|s| s.instance), name)
        }) {
            self.box_value(slot, pos)
        } else if let Some(id) = self.module.and_then(|(prepared, module)| {
            prepared.lambda_element(
                module,
                self.current.and_then(|s| s.instance),
                crate::native::LambdaSite::Binding(name),
            )
        }) {
            self.convert(slot, Kind::Record(id), pos)
        } else {
            Ok(slot)
        }
    }

    pub(super) fn define(
        &mut self,
        name: &str,
        mut binding: Binding,
        module_scope: bool,
        pos: Pos,
    ) -> Result<()> {
        let mark = self.pending;
        let initial = binding.slot;
        binding.slot = self.binding_storage(name, initial, pos)?;
        if initial.0 != binding.slot.0 && self.scoped(initial.1) {
            self.scope_drop(initial, pos, true);
            self.leave(pos, mark, true);
        }
        if self.scoped(binding.slot.1) {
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
        let value = if g.annotated
            && (expected.array() || expected == Kind::ULong || expected.record_choice(expr))
        {
            self.store_expr(expr, expected, pos)?
        } else {
            self.expr(expr)?
        };
        let value = if g.annotated
            || expected == Kind::Variant
            || value.1 == Kind::LeaseChoice && expected == Kind::Lease
        {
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
    fn pattern_parent(
        &mut self,
        base: Slot,
        shape: PatternKind,
        pos: Pos,
        nested: bool,
    ) -> Result<Slot> {
        let accepts = |kind: Kind| match shape {
            PatternKind::Array => kind.array(),
            PatternKind::Object => matches!(kind, Kind::Record(_) | Kind::Object),
        };
        if base.1 == Kind::Variant {
            // Guard the shape even for an empty pattern or a property such
            // as length that ordinary indexing also exposes on strings.
            let layouts = self
                .dynamic_layouts(pos)?
                .into_iter()
                .filter(|&k| accepts(k));
            self.dynamic_branches(base, layouts, pos, shape.expected(), |_, _| Ok(()))?;
        } else if !accepts(base.1) {
            if !nested {
                return Err(pos.error(shape.expected()));
            }
            // Earlier reads can fail first. Keep this check at its source
            // position even if the child is statically known to mismatch.
            let message = self.slot(Kind::Text, pos)?;
            self.emit(pos, Op::Text(message, shape.expected().into()));
            self.emit(pos, Op::Throw(message));
            return self.imm(pos, Kind::Variant, 0);
        }
        Ok(base)
    }

    fn pattern_index(&mut self, parent: Slot, index: Slot, pos: Pos) -> Result<Slot> {
        if parent.1 == Kind::Variant {
            return self.dynamic_index(parent, index, pos);
        }
        let dst = self.slot(parent.1.element().unwrap(), pos)?;
        self.emit(pos, Op::Index(dst, parent, index));
        Ok(dst)
    }

    fn pattern_rest(
        &mut self,
        parent: Slot,
        rest: &crate::syntax::PatternRest,
        index: usize,
        pos: Pos,
        element: Kind,
    ) -> Result<Slot> {
        use crate::syntax::PatternRest;
        if let PatternRest::Object(keys) = rest {
            let src = match parent.1 {
                Kind::Object => parent,
                Kind::Variant => self.unbox(parent, Kind::Object, pos)?,
                _ => return Err(pos.error("object rest requires a dynamic object")),
            };
            let dst = self.slot(Kind::Object, pos)?;
            self.emit(pos, Op::Object(dst));
            self.emit(pos, Op::ObjectRest(dst, src, keys.clone()));
            return Ok(dst);
        }
        let dst = self.slot(super::arrays::container(element, None, pos)?, pos)?;
        self.emit(pos, Op::Pack(dst, vec![]));
        self.append_suffix(dst, parent, index, pos)?;
        if element != Kind::Variant {
            return Ok(dst);
        }
        // A rest value has no T[] annotation. Use the same resize checks
        // as other unannotated arrays held in a dynamic value.
        self.box_value(dst, pos)
    }

    pub(super) fn append_suffix(
        &mut self,
        dst: Slot,
        parent: Slot,
        index: usize,
        pos: Pos,
    ) -> Result<()> {
        let limit = self.iteration_length(parent, pos)?;
        let cursor = self.imm(pos, Kind::Int, index as i32)?;
        let one = self.imm(pos, Kind::Int, 1)?;
        let test = self.slot(Kind::Bool, pos)?;
        let head = self.emit(pos, Op::Binary(test, "<", cursor, limit));
        let exit = self.emit(pos, Op::Unless(test, 0));
        let mark = self.pending;
        let item = self.pattern_index(parent, cursor, pos)?;
        if self.scoped(item.1) {
            self.scope_drop(item, pos, true);
        }
        let stored = self.convert_operand(item, dst.1.element().unwrap(), pos)?;
        let len = self.slot(Kind::Int, pos)?;
        self.emit(pos, Op::Push(len, dst, stored));
        self.leave(pos, mark, true);
        self.emit(pos, Op::Binary(cursor, "+", cursor, one));
        self.finish_loop(pos, head, exit, Vec::new());
        Ok(())
    }

    pub(super) fn spread_literal(
        &mut self,
        kind: &crate::syntax::SpreadKind,
        values: &[Expr],
        expected: Option<Kind>,
        pos: Pos,
    ) -> Result<Slot> {
        use crate::syntax::SpreadKind;
        if self.module.is_none() {
            return Err(pos.error("literal spread requires the default Linux backend"));
        }
        match kind {
            SpreadKind::Array(flags) => {
                let element = expected.and_then(Kind::element).unwrap_or(Kind::Variant);
                let dst = self.slot(super::arrays::container(element, None, pos)?, pos)?;
                self.emit(pos, Op::Pack(dst, vec![]));
                for (&spread, expr) in flags.iter().zip(values) {
                    let at = expr.pos;
                    if !spread {
                        let value = self.typed_expr(expr, element)?;
                        let len = self.slot(Kind::Int, at)?;
                        self.emit(at, Op::Push(len, dst, value));
                        continue;
                    }
                    let source = self.expr(expr)?;
                    if source.1 == Kind::Variant {
                        let layouts = self.dynamic_layouts(at)?.into_iter().filter(|k| k.array());
                        self.dynamic_branches(
                            source,
                            layouts,
                            at,
                            "array spread requires an array",
                            |_, _| Ok(()),
                        )?;
                    } else if !source.1.array() {
                        let never = self.imm(at, Kind::Bool, 0)?;
                        self.emit(
                            at,
                            Op::Require(never, "array spread requires an array".into()),
                        );
                        continue;
                    }
                    self.append_suffix(dst, source, 0, at)?;
                }
                if let Some(ty) = expected {
                    if ty.fixed_len().is_some() {
                        let fixed = self.slot(ty, pos)?;
                        self.emit(pos, Op::FixedSpread(fixed, dst));
                        self.constrain_array(fixed, pos);
                        return Ok(fixed);
                    }
                    return dst.expect(ty, pos);
                }
                self.box_value(dst, pos)
            }
            SpreadKind::Object(keys) => {
                let dst = self.slot(Kind::Object, pos)?;
                self.emit(pos, Op::Object(dst));
                for (key, expr) in keys.iter().zip(values) {
                    let at = expr.pos;
                    let source = self.expr(expr)?;
                    if let Some(key) = key {
                        let value = self.box_value(source, at)?;
                        self.emit(at, Op::Set(dst, key.as_str().into(), value));
                    } else {
                        let error = "object spread requires a dynamic object";
                        let src = match source.1 {
                            Kind::Object => source,
                            Kind::Variant => {
                                let valid = self.is_kind(source, Kind::Object, at)?;
                                self.emit(at, Op::Require(valid, error.into()));
                                self.unbox(source, Kind::Object, at)?
                            }
                            _ => {
                                let never = self.imm(at, Kind::Bool, 0)?;
                                self.emit(at, Op::Require(never, error.into()));
                                continue;
                            }
                        };
                        self.emit(at, Op::ObjectSpread(dst, src));
                    }
                }
                Ok(dst)
            }
        }
    }

    fn pattern_read(&mut self, parent: Slot, step: &crate::syntax::PatternRead) -> Result<Slot> {
        let pos = step.pos;
        let layout = self
            .module
            .and_then(|(prepared, module)| {
                prepared.lambda_element(
                    module,
                    self.current.and_then(|s| s.instance),
                    crate::native::LambdaSite::Pattern(step),
                )
            })
            .map_or(Kind::Variant, Kind::Record);
        if let Some(rest) = &step.rest {
            return self.pattern_rest(parent, rest, step.index, pos, layout);
        }
        let read = |s: &mut Self| {
            if let Some(name) = &step.field {
                s.property(parent, name, pos)
            } else {
                let index = s.imm(pos, Kind::Int, step.index as i32)?;
                s.pattern_index(parent, index, pos)
            }
        };
        let Some(default) = &step.default else {
            return read(self);
        };
        let present = if let Some(name) = &step.field {
            let key = self.slot(Kind::Text, pos)?;
            self.emit(pos, Op::Text(key, name.as_str().into()));
            self.has_key(parent, key, pos)?
        } else {
            let len = self.iteration_length(parent, pos)?;
            let index = self.imm(pos, Kind::Int, step.index as i32)?;
            let test = self.slot(Kind::Bool, pos)?;
            self.emit(pos, Op::Binary(test, "<", index, len));
            test
        };
        let dst = self.slot(layout, pos)?;
        let alt = self.emit(pos, Op::Unless(present, 0));
        let mark = self.pending;
        let selected = read(self)?;
        if self.scoped(selected.1) {
            self.scope_drop(selected, pos, true);
        }
        let value = self.convert_operand(selected, layout, pos)?;
        self.emit(pos, Op::Copy(dst, value));
        self.leave(pos, mark, true);
        let end = self.emit(pos, Op::Jump(0));
        self.bind(alt);
        // A rest element and a saved callback can have different concrete
        // layouts. Join the arms at the pattern's inferred interface.
        let value = if layout.record_choice(default) {
            self.store_expr(default, layout, default.pos)?
        } else {
            let fallback = self.expr(default)?;
            self.convert_operand(fallback, layout, default.pos)?
        };
        self.emit(default.pos, Op::Copy(dst, value));
        self.leave(default.pos, mark, true);
        self.bind(end);
        Ok(dst)
    }

    fn read_pattern(&mut self, pattern: &Pattern, base: Slot) -> Result<Vec<Slot>> {
        let base = self.pattern_parent(base, pattern.kind, pattern.pos, false)?;
        let mark = self.pending;
        let saved = pattern.options().then(|| self.locals.clone());
        let mut leaves = pattern.bindings.iter();
        let result = crate::syntax::PatternRead::select(&pattern.reads, base, |&parent, step| {
            let pos = step.pos;
            let mut slot = self.pattern_read(parent, step)?;
            // A later subscript can throw into a catch in this same frame.
            // Earlier reads must be cleared there, even before any binding
            // is published. Defaults may still borrow those slots by name.
            if self.scoped(slot.1) {
                self.scope_drop(slot, pos, false);
            }
            if let Some((kind, at)) = step.nested {
                return self.pattern_parent(slot, kind, at, true);
            }
            if step.index == 0 && pattern.fallible == Some(crate::syntax::PairValue::ByteLength) {
                let count = self.slot(Kind::Int, pos)?;
                self.emit(pos, Op::ByteLength(count, slot));
                slot = count;
            }
            if saved.is_some() {
                let b = leaves.next().unwrap();
                self.locals.insert(
                    b.name.clone(),
                    Some(Binding {
                        slot,
                        mutable: false,
                        constrained: false,
                        module_scope: false,
                    }),
                );
            }
            Ok(slot)
        });
        if let Some(saved) = saved {
            self.locals = saved;
        }
        self.finish_pattern_reads(result?, mark, pattern.pos)
    }

    // Keep every staged read in the cleanup stack until the last one
    // succeeds. Only then transfer the values to the new bindings.
    pub(super) fn finish_pattern_reads(
        &mut self,
        mut selected: Vec<Slot>,
        mark: usize,
        pos: Pos,
    ) -> Result<Vec<Slot>> {
        if self.pending > mark {
            for slot in &mut selected {
                if self.scoped(slot.1) {
                    *slot = self.snapshot(*slot, pos)?;
                }
            }
            self.leave(pos, mark, true);
        }
        Ok(selected)
    }

    fn dynamic_array_pattern(&mut self, pattern: &Pattern, base: Slot) -> Result<Vec<Slot>> {
        // Dispatch once for the entire pattern, even for []. Ordinary dynamic
        // indexing would also accept strings, which cannot be destructured.
        let arrays = self
            .dynamic_layouts(pattern.pos)?
            .into_iter()
            .filter(|k| k.array());
        let selected = pattern
            .bindings
            .iter()
            .map(|b| self.slot(Kind::Variant, b.pos))
            .collect::<Result<Vec<_>>>()?;
        self.dynamic_branches(
            base,
            arrays,
            pattern.pos,
            pattern.kind.expected(),
            |lower, array| {
                let values = lower.read_pattern(pattern, array)?;
                for ((b, &dst), value) in pattern.bindings.iter().zip(&selected).zip(values) {
                    let boxed = lower.box_value(value, b.pos)?;
                    lower.emit(b.pos, Op::Copy(dst, boxed));
                }
                Ok(())
            },
        )?;
        Ok(selected)
    }

    pub(super) fn pattern(
        &mut self,
        pattern: &Pattern,
        base: Slot,
        mutable: bool,
        module_scope: bool,
        mark: usize,
    ) -> Result<()> {
        let selected = if !pattern.requires_reads()
            && matches!(pattern.kind, PatternKind::Array)
            && base.1 == Kind::Variant
        {
            self.dynamic_array_pattern(pattern, base)?
        } else {
            self.read_pattern(pattern, base)?
        };
        // Selected slots now retain their own values. Retire the RHS before
        // installing lexical bindings so omitted elements can be dropped.
        self.leave(pattern.pos, mark, true);
        for (b, slot) in pattern.bindings.iter().zip(selected) {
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
