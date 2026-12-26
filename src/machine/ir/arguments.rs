//! Calls evaluate explicit arguments in source order, convert at the call
//! boundary, then enter the callee. A hidden mask selects missing defaults
//! in the callee's own lexical environment, including on tail re-entry.
use super::{E, Expr, Kind, Lower, Op, Signature, Slot};
use crate::lexer::{Pos, Result};
use crate::syntax::{CallArgs, Param, bind_named};
use crate::value::Type;

#[derive(PartialEq)]
pub(super) enum Mode {
    Normal,
    Tail,
    Deferred,
}

impl Lower<'_> {
    pub(super) fn direct_call(
        &mut self,
        name: &str,
        args: &CallArgs,
        sig: &Signature,
        pos: Pos,
        tail: Option<Kind>,
    ) -> Result<Slot> {
        let mode = if tail == Some(sig.result) {
            Mode::Tail
        } else {
            Mode::Normal
        };
        let values = self.arguments(name, args, sig, pos, mode)?;
        let dst = self.slot(sig.result, pos)?;
        self.emit(pos, Op::Call(Some(dst), sig.index, values));
        Ok(dst)
    }
    pub(super) fn arguments(
        &mut self,
        name: &str,
        args: &CallArgs,
        sig: &Signature,
        pos: Pos,
        mode: Mode,
    ) -> Result<Vec<Slot>> {
        let layout = sig
            .layout
            .ok_or_else(|| pos.error("JX backend: parameter list exceeds frame limits"))?;
        if !args.spreads.is_empty() || sig.rest && args.named.is_empty() {
            let packed = self.pack_arguments(args, sig, pos)?;
            return self.unpack_arguments(name, packed, sig, layout.masks, pos);
        }
        let count = sig.args.len();
        let order = if args.named.is_empty() && args.values.len() == count {
            (0..count).collect()
        } else {
            bind_named(
                name,
                &sig.names,
                sig.required,
                args.values.len(),
                &args.named,
                pos,
            )?
        };
        let mut actuals = Vec::new();
        for (arg, index) in args.values.iter().zip(order) {
            // Explicit null is a supplied value, never an omission.
            if sig.annotated[index]
                && sig.args[index] != Kind::Variant
                && matches!(arg.kind, E::Literal(crate::value::Value::Null))
            {
                return Err(arg
                    .pos
                    .error("strict AOT does not support null for a typed parameter"));
            }
            let project = index == 0 && sig.instance.is_some() && sig.names[0] == "#this";
            let mut value = if sig.args[index].array()
                || !project && sig.args[index].record_choice(arg)
                || sig.annotated[index] && sig.args[index] == Kind::Long
            {
                self.typed_expr(arg, sig.args[index])?
            } else if sig.args[index] == Kind::ULong {
                // Like the VM: a named function gives its arguments a u64
                // context. A closure or a method, found when the call runs,
                // adapts only an argument that is itself a literal.
                let named = sig.names.first().is_none_or(|n| n != "#this")
                    && !self.locals.contains_key(name)
                    && self.capture(name).is_none();
                if named && sig.annotated[index] {
                    self.contextual_expr(arg, super::Wide::Unsigned)?
                } else {
                    self.unsigned_operand(arg)?
                }
            } else {
                self.expr(arg)?
            };
            if project
                && sig.args[0] != value.1
                && let Kind::Record(id) = value.1
                && let Some((prepared, module)) = self.module
            {
                let path = prepared.projection(
                    id,
                    name,
                    self.current.and_then(|s| s.instance),
                    module,
                    pos,
                )?;
                value = super::records::project(prepared, &mut self.f, value, &path, pos)?;
            }
            actuals.push((index, value, arg.pos));
        }
        let mut values = vec![None; count];
        let mut checked = false;
        for (i, value, at) in actuals {
            let expected = sig.args[i];
            if self.module.is_none()
                && mode == Mode::Tail
                && expected.fixed_len().is_some()
                && value.0 >= self.f.params
            {
                // A borrowed incoming array belongs to an older live frame.
                // Local storage, by contrast, dies before a tail successor.
                return Err(at.error("unsupported JX backend tail transfer of a local fixed array"));
            }
            let converted = if value.1 == Kind::Variant
                && sig.annotated[i]
                && mode != Mode::Deferred
                && matches!(expected, Kind::Int | Kind::Long | Kind::ULong | Kind::Float)
            {
                // The VM converts all arguments at the call itself.
                self.convert(value, expected, pos)?
            } else if matches!(expected, Kind::Record(_) | Kind::Variant)
                || (value.1 == Kind::Variant && sig.annotated[i] && mode != Mode::Deferred)
            {
                self.convert(value, expected, at)?
            } else if value.1 == expected || !sig.annotated[i] || mode == Mode::Deferred {
                // Deferred casts belong to execution, not registration. Reject
                // conversions we cannot yet put in the cleanup landing pad.
                value.expect(expected, at)?
            } else if value.1 == Kind::ULong || expected == Kind::ULong {
                self.convert(value, expected, pos)?
            } else if matches!(
                (value.1, expected),
                (Kind::Float, Kind::Int) | (Kind::Int, Kind::Float)
            ) {
                if !checked && mode == Mode::Normal && expected == Kind::Int {
                    // The VM checks depth before it attempts a fallible cast.
                    self.emit(pos, Op::CheckDepth);
                    checked = true;
                }
                self.convert(value, expected, pos)?
            } else {
                value.expect(expected, at)?
            };
            values[i] = Some(converted);
        }
        let mut missing = vec![0u32; layout.masks];
        let mut result = Vec::new();
        for (i, value) in values.into_iter().enumerate() {
            if let Some(v) = value {
                result.push(v);
                continue;
            }
            if let (Some((prepared, _)), Some(id)) = (self.module, sig.instance)
                && prepared.supplied(id, i)
            {
                return Err(pos.error("missing specialized JX backend argument"));
            }
            let (word, bit) = crate::machine::abi::mask_bit(i);
            missing[word] |= bit;
            // This private slot goes only to the call carrying the mask.
            // A zero root survives retain/drop, including cleanup if an
            // earlier default fails. Only the callee creates a real handle.
            let ty = sig.args[i];
            let slot = self.slot(ty, pos)?;
            let op = match ty {
                Kind::Int | Kind::Bool => Op::Imm(slot, 0),
                Kind::Long | Kind::ULong => Op::Long(slot, 0),
                Kind::Float => Op::Float(slot, 0.0),
                Kind::Text => Op::Text(slot, "".into()),
                k if self.module.is_some() && k.managed() => Op::Omitted(slot),
                _ => return Err(pos.error("unsupported JX backend default argument type")),
            };
            self.emit(pos, op);
            result.push(slot);
        }
        for word in missing {
            result.push(self.imm(pos, Kind::Int, word as i32)?);
        }
        Ok(result)
    }

    // Collect once in source order, then distribute into the regular ABI.
    // No operand is re-evaluated when a default or a rest suffix is needed.
    pub(super) fn pack_arguments(
        &mut self,
        args: &CallArgs,
        sig: &Signature,
        pos: Pos,
    ) -> Result<Vec<Slot>> {
        use crate::syntax::SpreadKind;
        // Only the suffix needs dynamic packing. Its last slot is always
        // the array, so a deferred adapter can capture the same representation.
        let fixed = args.fixed_prefix(sig.required);
        let prefix = sig.args[..fixed]
            .iter()
            .rposition(|k| matches!(k, Kind::Lease | Kind::Buffer))
            .map_or(0, |i| i + 1);
        let mut slots = Vec::with_capacity(prefix + 1);
        for (arg, &ty) in args.values[..prefix].iter().zip(&sig.args) {
            let value = self.typed_expr(arg, ty)?;
            slots.push(value);
        }
        let flags = if args.spreads.is_empty() {
            vec![false; args.values.len() - prefix]
        } else {
            args.spreads[prefix..].to_vec()
        };
        let array = super::arrays::container(Kind::Variant, None, pos)?;
        slots.push(self.spread_literal(
            &SpreadKind::Array(flags),
            &args.values[prefix..],
            Some(array),
            pos,
        )?);
        Ok(slots)
    }

    pub(super) fn unpack_arguments(
        &mut self,
        name: &str,
        mut slots: Vec<Slot>,
        sig: &Signature,
        masks: usize,
        pos: Pos,
    ) -> Result<Vec<Slot>> {
        let packed = slots.pop().expect("packed argument suffix");
        let prefix = slots.len();
        let array = packed.1;
        let len = self.length(packed, pos)?;
        let fixed = sig.args.len() - usize::from(sig.rest);
        let test = self.slot(Kind::Bool, pos)?;
        for (op, count) in [(">=", sig.required), ("<=", fixed)] {
            if op == "<=" && sig.rest {
                continue;
            }
            let bound = self.imm(pos, Kind::Int, (count - prefix) as i32)?;
            self.emit(pos, Op::Binary(test, op, len, bound));
            self.emit(
                pos,
                Op::Require(test, format!("wrong argument count for '{name}'").into()),
            );
        }
        let mut missing = Vec::new();
        for _ in 0..masks {
            missing.push(self.imm(pos, Kind::Int, 0)?);
        }
        for (i, &ty) in sig.args.iter().enumerate().skip(prefix) {
            if i == fixed {
                let tail_ty = if ty == Kind::Variant { array } else { ty };
                let tail = if fixed == prefix && ty == Kind::Variant {
                    packed
                } else {
                    let dst = self.slot(tail_ty, pos)?;
                    self.emit(pos, Op::Pack(dst, vec![]));
                    self.append_suffix(dst, packed, fixed - prefix, pos)?;
                    dst
                };
                slots.push(self.convert(tail, ty, pos)?);
                continue;
            }
            let index = self.imm(pos, Kind::Int, (i - prefix) as i32)?;
            let absent = if i >= sig.required {
                self.emit(pos, Op::Binary(test, "<", index, len));
                Some(self.emit(pos, Op::Unless(test, 0)))
            } else {
                None
            };
            let value = self.slot(Kind::Variant, pos)?;
            self.emit(pos, Op::Index(value, packed, index));
            let value = self.convert(value, ty, pos)?;
            if let Some(absent) = absent {
                let dst = self.snapshot(value, pos)?;
                let done = self.emit(pos, Op::Jump(0));
                self.bind(absent);
                let (word, bit) = crate::machine::abi::mask_bit(i);
                let bit = self.imm(pos, Kind::Int, bit as i32)?;
                self.emit(pos, Op::Binary(missing[word], "|", missing[word], bit));
                let zero = match ty {
                    Kind::Int | Kind::Bool => Op::Imm(dst, 0),
                    Kind::Long | Kind::ULong => Op::Long(dst, 0),
                    Kind::Float => Op::Float(dst, 0.0),
                    _ => Op::Omitted(dst),
                };
                self.emit(pos, zero);
                self.bind(done);
                slots.push(dst);
            } else {
                slots.push(value);
            }
        }
        slots.extend(missing);
        Ok(slots)
    }

    // A default may be skipped or select another branch. An uninitialized
    // parameter masks even a function or builtin with the same name. Only
    // look through operations that do no observable work before this read.
    fn first_unbound<'e>(&self, e: &'e Expr) -> Option<(&'e str, Pos)> {
        match &e.kind {
            E::Name(name) | E::Call(name, _) if matches!(self.locals.get(name), Some(None)) => {
                Some((name, e.pos))
            }
            E::Property(base, _) | E::Unary(_, base) => self.first_unbound(base),
            E::Arithmetic(..) => {
                let (a, b) = e.kind.operands();
                self.first_unbound(if matches!(a.kind, E::Literal(_)) {
                    b
                } else {
                    a
                })
            }
            E::Call(name, args)
                if !self.locals.contains_key(name)
                    && self
                        .module
                        .is_some_and(|(p, m)| p.builtin_target(m, name).is_some()) =>
            {
                self.first_unbound(args.values.first()?)
            }
            _ => None,
        }
    }

    fn default_into(&mut self, slot: Slot, annotated: bool, e: &Expr) -> Result<()> {
        if let Some((name, pos)) = self.first_unbound(e) {
            let never = self.imm(pos, Kind::Bool, 0)?;
            let reason = format!("cannot access '{name}' before initialization");
            self.emit(pos, Op::Require(never, reason.into()));
            return Ok(());
        }
        if let E::Choose(test, yes, no) = &e.kind {
            let cond = self.expr(test)?.expect(Kind::Bool, test.pos)?;
            let other = self.emit(e.pos, Op::Unless(cond, 0));
            self.default_into(slot, annotated, yes)?;
            let end = self.emit(e.pos, Op::Jump(0));
            self.bind(other);
            self.default_into(slot, annotated, no)?;
            self.bind(end);
            return Ok(());
        }
        let mark = self.pending;
        let value = if annotated && (slot.1.array() || matches!(slot.1, Kind::Long | Kind::ULong)) {
            self.typed_expr(e, slot.1)?
        } else {
            self.expr(e)?
        };
        let value = if annotated || slot.1 == Kind::Variant {
            self.convert(value, slot.1, e.pos)?
        } else {
            value.expect(slot.1, e.pos)?
        };
        self.emit(e.pos, Op::Copy(slot, value));
        self.leave(e.pos, mark, true);
        Ok(())
    }

    pub(super) fn parameters(&mut self, params: &[Param], sig: &Signature, pos: Pos) -> Result<()> {
        for (p, &ty) in params.iter().zip(&sig.args) {
            self.slot(ty, p.pos)?;
            for (name, _) in p.bound_names() {
                self.locals.insert(name.to_owned(), None);
            }
        }
        let masks = if let Some(layout) = sig.layout {
            (0..layout.masks)
                .map(|_| self.slot(Kind::Int, pos))
                .collect::<Result<Vec<_>>>()?
        } else {
            Vec::new()
        };
        self.f.params = self.f.slots.len();
        for (i, p) in params.iter().enumerate() {
            let slot = Slot(i, sig.args[i]);
            let annotated = p.ty != Type::Dynamic;
            let supplied = self
                .module
                .zip(sig.instance)
                .is_some_and(|((prepared, _), id)| prepared.supplied(id, i));
            if let Some(e) = &p.default
                && !supplied
            {
                // Validation-only declarations have no physical omission
                // mask. Check the expression even when uncallable.
                let (word, bit) = crate::machine::abi::mask_bit(i);
                let skip = if let Some(&mask) = masks.get(word) {
                    let bit = self.imm(e.pos, Kind::Int, bit as i32)?;
                    let selected = self.slot(Kind::Int, e.pos)?;
                    self.emit(e.pos, Op::Binary(selected, "&", mask, bit));
                    let missing = self.equality(e.pos, "==", selected, bit)?;
                    Some(self.emit(e.pos, Op::Unless(missing, 0)))
                } else {
                    None
                };
                let mark = self.pending;
                // Inheritance already rebound lexical names. Only diagnostic
                // sites inside this expression belong to the defining module.
                if let Some(path) = &p.default_source {
                    let id = self
                        .module
                        .and_then(|(prepared, _)| prepared.source_module(path))
                        .ok_or_else(|| e.pos.error("missing inherited default source"))?;
                    self.emit(e.pos, Op::Source(Some(id)));
                }
                self.default_into(slot, annotated, e)?;
                self.leave(e.pos, mark, true);
                if p.default_source.is_some() {
                    self.emit(e.pos, Op::Source(None));
                }
                if let Some(skip) = skip {
                    self.bind(skip);
                }
            }
            if let Type::Nullable(inner) = &p.ty {
                let checked = self.nullable(slot, super::kind(inner, p.pos)?, p.pos)?;
                self.emit(p.pos, Op::Copy(slot, checked));
            } else if annotated {
                self.constrain_array(slot, p.pos);
            }
            if let Some(pattern) = &p.pattern {
                self.pattern(pattern, slot, true, false, self.pending)?;
                continue;
            }
            let slot = self.binding_storage(&p.name, slot, p.pos)?;
            self.locals.insert(
                p.name.clone(),
                Some(super::Binding {
                    slot,
                    mutable: true,
                    constrained: annotated,
                    module_scope: false,
                }),
            );
        }
        Ok(())
    }
}
