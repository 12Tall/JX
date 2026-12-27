//! Nominal layouts and checked views. Field order is declaration order; evaluating
//! initializers in that order would incorrectly reorder observable effects.
use super::{Expr, Kind, Lower, Op, Slot, Type};
use crate::lexer::{Pos, Result};
use crate::native::Prepared;
use crate::syntax::{FieldInit, RecordKind, check_fields};
use crate::value::{StructDef, StructId};

fn layout<'a>(prepared: &'a Prepared<'_>, id: StructId, pos: Pos) -> Result<&'a StructDef> {
    prepared
        .record_fields(id)
        .ok_or_else(|| pos.error("unsupported JX backend polymorphic layout"))
}

pub(super) fn field_kind(def: &StructDef, i: usize, pos: Pos) -> Result<Kind> {
    match def.field_types().get(i) {
        Some(ty @ (Type::Buffer | Type::Lease | Type::TaskSlot | Type::Ticket | Type::Number))
            if crate::value::capture_layout(&def.name) =>
        {
            super::kind(ty, pos)
        }
        Some(Type::I32) => Ok(Kind::Int),
        Some(Type::I64) => Ok(Kind::Long),
        Some(Type::U64) => Ok(Kind::ULong),
        Some(Type::Number) => Ok(Kind::Float),
        Some(Type::Bool) => Ok(Kind::Bool),
        Some(Type::String) => Ok(Kind::Text),
        Some(ty @ (Type::DynArray(_) | Type::Array(..) | Type::Struct(_))) => super::kind(ty, pos),
        _ => Err(pos.error("unsupported JX backend record field layout")),
    }
}

pub(super) fn layouts(
    prepared: &Prepared<'_>,
    functions: &[super::Function],
) -> std::collections::HashMap<StructId, super::RecordLayout> {
    let mut found = std::collections::HashMap::new();
    let mut seen = std::collections::HashSet::new();
    let mut queue = functions
        .iter()
        .flat_map(|f| f.slots.iter().filter_map(|k| k.record_leaf()))
        .filter(|&id| seen.insert(id))
        .collect::<Vec<_>>();
    let pos = Pos { line: 1, col: 1 };
    while let Some(id) = queue.pop() {
        let Some(def) = prepared
            .record_fields(id)
            .or_else(|| prepared.interface(id))
        else {
            continue;
        };
        let Ok(kinds) = (0..def.field_types().len())
            .map(|i| field_kind(def, i, pos))
            .collect::<Result<Vec<_>>>()
        else {
            continue;
        };
        let parent = prepared.record_parent(id);
        queue.extend(
            kinds
                .iter()
                .filter_map(|k| k.record_leaf())
                .chain(parent)
                .filter(|&id| seen.insert(id)),
        );
        let layout = super::RecordLayout {
            id: def.id.0,
            name: def.name.clone(),
            fields: def.field_names().iter().cloned().zip(kinds).collect(),
            parent,
            variants: prepared.record_variants(id),
        };
        found.insert(id, layout);
    }
    found
}

// A parsed record need not have any constructor sites in the program.
// Validate every reachable layout, even through empty or recursive arrays.
pub(super) fn json_layouts(
    prepared: &Prepared<'_>,
    root: Kind,
    pos: Pos,
    seen: &mut std::collections::HashSet<StructId>,
    displays: &mut std::collections::BTreeMap<usize, super::DisplayLayout>,
) -> Result<()> {
    let mut queue = vec![root];
    while let Some(mut ty) = queue.pop() {
        while let Some(elem) = ty.element() {
            ty = elem;
        }
        let Kind::Record(id) = ty else { continue };
        if !seen.insert(id) {
            continue;
        }
        let def = prepared
            .record_fields(id)
            .filter(|def| !def.is_class && !def.is_interface)
            .ok_or_else(|| pos.error("JSON.parse requires a plain struct target"))?;
        let mut fields = Vec::new();
        let mut words = 0;
        for (i, name) in def.field_names().iter().enumerate() {
            let field = field_kind(def, i, pos)?;
            words += 1 + usize::from(field.wide());
            fields.push((name.clone(), field));
            queue.push(field);
        }
        if words > super::MAX_SLOTS {
            return Err(pos.error("JX backend record exceeds layout limits"));
        }
        displays.insert(
            id.0,
            super::DisplayLayout {
                name: def.name.clone(),
                fields,
            },
        );
    }
    Ok(())
}

impl<'a> Lower<'a> {
    pub(super) fn annotation(&self, name: &str, pos: Pos) -> Result<StructId> {
        self.module
            .and_then(|(p, m)| p.annotation_id(m, name))
            .ok_or_else(|| pos.error(format!("unknown type '{name}'")))
    }
    pub(super) fn named_record(&self, name: &str, pos: Pos) -> Result<&'a StructDef> {
        let (prepared, module) = self
            .module
            .ok_or_else(|| pos.error("JX backend record requires a module"))?;
        let id = prepared
            .record_id(module, name)
            .ok_or_else(|| pos.error(format!("unknown struct '{name}'")))?;
        layout(prepared, id, pos)
    }
    pub(super) fn record(
        &mut self,
        kind: &RecordKind,
        fields: &[FieldInit],
        pos: Pos,
    ) -> Result<Slot> {
        let name = match kind {
            RecordKind::Named(name) => name,
            RecordKind::Struct(def) => &def.name,
            RecordKind::Object => return self.object(fields, pos),
        };
        let def = self.named_record(name, pos)?;
        check_fields(def, name, fields, pos)?;
        let mut ordered = vec![None; def.field_types().len()];
        for f in fields {
            let i = def.slot(&f.name).unwrap();
            let expected = field_kind(def, i, f.pos)?;
            if self
                .module
                .is_some_and(|(p, _)| p.inferred_field(def.id, i))
            {
                // Preserve the VM's unannotated value, including raw arrays.
                ordered[i] = Some(self.expr(&f.value)?.expect(expected, f.pos)?);
                continue;
            }
            let value = if expected.array()
                || matches!(expected, Kind::Long | Kind::ULong)
                || expected.record_choice(&f.value)
            {
                self.typed_expr(&f.value, expected)?
            } else {
                self.expr(&f.value)?
            };
            let value = self.convert(value, expected, f.pos)?;
            if ordered[i].replace(value).is_some() {
                return Err(f.pos.error(format!("duplicate field '{}'", f.name)));
            }
        }
        let dst = self.slot(Kind::Record(def.id), pos)?;
        self.emit(
            pos,
            Op::Record(dst, ordered.into_iter().map(Option::unwrap).collect()),
        );
        Ok(dst)
    }
    pub(super) fn field(&self, base: Slot, name: &str, pos: Pos) -> Result<(usize, Kind)> {
        let (Kind::Record(id), Some((prepared, _))) = (base.1, self.module) else {
            return Err(pos.error("unsupported JX backend property receiver"));
        };
        let def = layout(prepared, id, pos)?;
        let i = def
            .slot(name)
            .ok_or_else(|| pos.error(format!("property '{name}' not found")))?;
        Ok((i, field_kind(def, i, pos)?))
    }
    pub(super) fn property(&mut self, base: Slot, name: &str, pos: Pos) -> Result<Slot> {
        if base.1 == Kind::Object {
            return self.get(base, name, pos);
        }
        if base.1 == Kind::Variant {
            return self.dynamic_property(base, name, pos);
        }
        if name == "length" && !matches!(base.1, Kind::Record(_)) {
            if base.1 == Kind::LeaseChoice {
                return self.lease_projection(base, None, pos);
            }
            return self.length(base, pos);
        }
        let (i, ty) = self.field(base, name, pos)?;
        let dst = self.slot(ty, pos)?;
        self.emit(pos, Op::Field(dst, base, i));
        Ok(dst)
    }
    pub(super) fn set_field(
        &mut self,
        target: &Expr,
        name: &str,
        access: Pos,
        rhs: &Expr,
        update: Option<(&'static str, Pos)>,
    ) -> Result<()> {
        let base = self.expr(target)?;
        if base.1 == Kind::Object {
            return self.set_object(base, name, access, rhs, update);
        }
        if base.1 == Kind::Variant {
            return self.set_dynamic_field(base, name, access, rhs, update);
        }
        if name == "length" && (base.1.array() || base.1 == Kind::Text) {
            return Err(access.error("cannot assign to read-only property 'length'"));
        }
        let (i, ty) = self.field(base, name, access)?;
        let value = if let Some((op, at)) = update {
            if matches!(op, "??" | "&&" | "||") {
                let old = self.slot(ty, access)?;
                self.emit(access, Op::Field(old, base, i));
                return self.conditional_store(old, op, at, |s| {
                    let value = s.store_expr(rhs, ty, access)?;
                    s.emit(access, Op::SetField(base, i, value));
                    Ok(())
                });
            }
            if !(ty == Kind::Text && op == "+"
                || matches!(ty, Kind::Int | Kind::Long)
                    && super::binary_kind(op) == Some(Kind::Int)
                || ty == Kind::ULong && super::unsigned_kind(op) == Some(Kind::ULong)
                || ty == Kind::Float && super::float_kind(op) == Some(Kind::Float))
            {
                return Err(at.error("unsupported JX backend field update"));
            }
            let old = self.slot(ty, access)?;
            self.emit(access, Op::Field(old, base, i));
            if ty == Kind::ULong {
                let value = self.unsigned_operand(rhs)?;
                if value.1 == Kind::Variant {
                    let value = self.dynamic_binary(at, op, old, value, None)?;
                    self.convert(value, ty, access)?
                } else {
                    self.ulong_binary(at, op, old, value)?
                }
            } else if ty == Kind::Float {
                // Mix widths as the operator does, not as a plain store.
                let value = self.expr(rhs)?;
                let value = match value.1 {
                    Kind::Variant => self.dynamic_binary(at, op, old, value, None)?,
                    Kind::ULong => self.ulong_binary(at, op, old, value)?,
                    Kind::Long => self.long_binary(at, op, old, value)?,
                    _ => self.float_binary(at, op, old, value)?,
                };
                self.convert(value, ty, access)?
            } else {
                let value = self.update_operand(rhs, ty, at)?;
                if value.1 == Kind::Variant {
                    let value = self.dynamic_binary(at, op, old, value, None)?;
                    self.convert(value, ty, access)?
                } else {
                    let dst = self.slot(ty, at)?;
                    self.emit(at, Op::Binary(dst, op, old, value));
                    dst
                }
            }
        } else if let (Kind::Record(id), Some((prepared, _))) = (base.1, self.module)
            && prepared.inferred_field(id, i)
        {
            self.expr(rhs)?.expect(ty, rhs.pos)?
        } else {
            let value = if ty.array() || ty == Kind::ULong || ty.record_choice(rhs) {
                self.store_expr(rhs, ty, access)?
            } else {
                self.expr(rhs)?
            };
            self.convert(value, ty, access)?
        };
        self.emit(access, Op::SetField(base, i, value));
        Ok(())
    }
}

pub(super) fn project(
    prepared: &Prepared<'_>,
    f: &mut super::Function,
    mut base: Slot,
    path: &[usize],
    pos: Pos,
) -> Result<Slot> {
    for &i in path {
        let Kind::Record(id) = base.1 else {
            return Err(pos.error("invalid component receiver"));
        };
        let ty = field_kind(layout(prepared, id, pos)?, i, pos)?;
        if !matches!(ty, Kind::Record(_)) {
            return Err(pos.error("unsupported JX backend component projection"));
        }
        let dst = Slot(f.slots.len(), ty);
        f.slots.push(ty);
        f.ops.push((pos, Op::Field(dst, base, i)));
        base = dst;
    }
    Ok(base)
}

// A route tail-transfers to the implementation or to a small adapter for
// component projection, argument permutation or result boxing.
pub(super) fn route(
    abi: super::Convention,
    r: crate::native::Route<'_>,
    signatures: &std::collections::HashMap<usize, super::Signature>,
    index: usize,
    prepared: &Prepared<'_>,
    adapters: &mut Vec<super::Function>,
) -> Result<(super::Signature, super::Function)> {
    let p = r.pos;
    if r.params.is_empty() || r.required > r.params.len() || r.arms.is_empty() {
        return Err(p.error("unsupported JX backend virtual signature"));
    }
    // Omitted virtual arguments carry Dynamic at the dispatch site. Borrow
    // the first implementation's layout only if every arm agrees below.
    let args = r
        .params
        .iter()
        .enumerate()
        .map(|(i, t)| {
            if i >= r.required && *t == Type::Dynamic {
                signatures
                    .get(&r.arms[0].target)
                    .and_then(|sig| sig.args.get(i))
                    .copied()
                    .ok_or_else(|| p.error("missing JX backend virtual default"))
            } else {
                super::kind(t, p)
            }
        })
        .collect::<Result<Vec<_>>>()?;
    let result = if r.unit {
        Kind::Unit
    } else {
        super::kind(r.result, p)?
    };
    // The dispatch stub and component adapter must forward the masks without
    // evaluating defaults. Only the selected implementation knows its scope.
    let layout = abi
        .layout(&args, r.required)
        .ok_or_else(|| p.error("unsupported JX backend virtual signature"))?;
    let mut slots = args.clone();
    slots.extend(std::iter::repeat_n(Kind::Int, layout.masks));
    let mut arms = Vec::new();
    for arm in r.arms {
        let id = arm.layout;
        let Some(sig) = signatures.get(&arm.target) else {
            return Err(p.error("missing JX backend method"));
        };
        let reorder = !arm.order.is_empty();
        let boxed = arm.box_result && result == Kind::Variant;
        if boxed && !sig.result.can_box(prepared) {
            return Err(p.error("strict AOT incompatible lambda return types for 'call'"));
        }
        if sig.args.len() != args.len()
            || sig.layout.is_none()
            || !reorder && (sig.layout != Some(layout) || sig.args[1..] != args[1..])
            || reorder && (arm.order.len() != args.len() || layout.masks != 0)
            || !boxed && sig.result != result
            || sig.required != r.required
        {
            return Err(p.error("unsupported JX backend virtual method layout"));
        }
        let target = if arm.fields.is_empty() && !reorder && !boxed {
            if sig.args[0] != Kind::Record(id) {
                return Err(p.error("unsupported JX backend receiver layout"));
            }
            sig.index
        } else {
            // All arguments have already been evaluated in source order.
            let mut f = super::Function {
                slots: slots.clone(),
                params: slots.len(),
                result: Some(result),
                ops: Vec::new(),
            };
            f.slots[0] = Kind::Record(id);
            let mut call: Vec<_> = f
                .slots
                .iter()
                .enumerate()
                .map(|(i, &k)| Slot(i, k))
                .collect();
            if reorder {
                call = arm.order.iter().map(|&i| call[i]).collect();
                for (arg, &ty) in call.iter().zip(&sig.args).skip(1) {
                    arg.expect(ty, p)?;
                }
            }
            call[0] = project(prepared, &mut f, call[0], arm.fields, p)?;
            call[0].expect(sig.args[0], p)?;
            if boxed {
                let value = Slot(f.slots.len(), sig.result);
                f.slots.push(sig.result);
                let dst = Slot(f.slots.len(), result);
                f.slots.push(result);
                f.ops.push((p, Op::Call(Some(value), sig.index, call)));
                f.ops.push((p, Op::BoxValue(dst, value)));
                f.ops.push((p, Op::Return(dst)));
            } else {
                f.ops.push((p, Op::Call(None, sig.index, call)));
            }
            adapters.push(f);
            index + adapters.len()
        };
        arms.push((id, target));
    }
    let sig = super::Signature {
        rest: false,
        layout: Some(layout),
        index,
        instance: None,
        names: r.names.to_vec(),
        required: r.required,
        annotated: vec![true; args.len()],
        args,
        result,
        inferred_result: false,
    };
    let f = super::Function {
        params: slots.len(),
        slots,
        result: Some(result),
        ops: vec![(p, Op::Route(arms))],
    };
    Ok((sig, f))
}

// Check offsets against the linked declaration, not against a shape guessed
// independently at each use. No untyped field access reaches the encoder.
pub(super) fn verify(
    prepared: &Prepared<'_>,
    pos: Pos,
    op: &mut Op,
    offsets: &mut std::collections::HashMap<StructId, Vec<usize>>,
) -> Result<()> {
    let assignment = matches!(op, Op::SetField(..));
    let def = |base: Slot| match base.1 {
        Kind::Record(id) => layout(prepared, id, pos),
        _ => Err(pos.error("invalid IR record handle")),
    };
    match op {
        Op::Drop(s) | Op::Temporary(s)
            if s.1
                .record_leaf()
                .is_some_and(|id| !prepared.scoped_record(id)) =>
        {
            return Err(pos.error("invalid resource cleanup for record"));
        }
        Op::TailView(Kind::Record(from), Kind::Record(to), ..)
        | Op::View(Slot(_, Kind::Record(to)), Slot(_, Kind::Record(from)))
            if prepared.accepts_record(*from, *to) => {}
        Op::TailView(..) | Op::View(..) => return Err(pos.error("invalid IR nominal conversion")),
        Op::Record(base, values) => {
            let record = def(*base)?;
            if values.len() != record.field_types().len()
                || values
                    .iter()
                    .map(|v| 1 + usize::from(v.1.wide()))
                    .sum::<usize>()
                    > super::MAX_SLOTS
            {
                return Err(pos.error("JX backend record exceeds layout limits"));
            }
            for (i, v) in values.iter().enumerate() {
                v.expect(field_kind(record, i, pos)?, pos)?;
            }
        }
        Op::Field(v, base, i) | Op::SetField(base, i, v) => {
            let ty = field_kind(def(*base)?, *i, pos)?;
            if assignment
                && def(*base)?.field_names()[*i].starts_with(crate::value::COMPONENT_PREFIX)
            {
                return Err(pos.error("cannot rebind a component"));
            }
            v.expect(ty, pos)?;
            // The declared prefix is identical through every upcast, including
            // base types that aren't directly constructed by this program.
            let record = def(*base)?;
            let words = offsets.entry(record.id).or_insert_with(|| {
                let mut word = 0;
                record
                    .field_types()
                    .iter()
                    .map(|t| {
                        let start = word;
                        word += if matches!(t, Type::I64 | Type::U64 | Type::Number) {
                            2
                        } else {
                            1
                        };
                        start
                    })
                    .collect()
            });
            *i = words[*i];
        }
        _ => (),
    }
    Ok(())
}
