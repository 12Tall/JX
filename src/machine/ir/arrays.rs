//! Container types describe both the storage and the exact element contract.
//! Upcasts are permitted on insertion, never on a mutable container alias.
use super::{BATCH, E, Expr, Function, Kind, Lower, Op, PackItem, Slot, Type, Value, kind};
use crate::lexer::{Pos, Result};
use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

const NESTING_LIMIT: u8 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::machine) struct ArrayId(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct ArrayDesc {
    pub(super) element: Kind,
    pub(super) len: Option<usize>,
    pub(super) depth: u8,
    pub(super) record_graph: bool,
    pub(super) scoped: bool,
}

#[derive(Default)]
struct Interner {
    list: Vec<ArrayDesc>,
    by_shape: HashMap<(Kind, Option<usize>), ArrayId>,
}

fn shapes() -> &'static RwLock<Interner> {
    static SHAPES: OnceLock<RwLock<Interner>> = OnceLock::new();
    SHAPES.get_or_init(Default::default)
}

pub(super) fn desc(id: ArrayId) -> ArrayDesc {
    let table = shapes().read().unwrap_or_else(|e| e.into_inner());
    table.list[id.0 as usize]
}

pub(super) fn intern(element: Kind, len: Option<usize>, pos: Pos) -> Result<ArrayId> {
    if let Some(&id) = shapes()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .by_shape
        .get(&(element, len))
    {
        return Ok(id);
    }
    // Compute properties before acquiring the write lock: nested elements read the table.
    let entry = ArrayDesc {
        element,
        len,
        depth: element.type_depth() + 1,
        record_graph: element.record_graph(),
        scoped: element.scoped(),
    };
    let mut table = shapes().write().unwrap_or_else(|e| e.into_inner());
    if let Some(&id) = table.by_shape.get(&(element, len)) {
        return Ok(id);
    }
    let index = u32::try_from(table.list.len())
        .map_err(|_| pos.error("JX backend: array layout table exceeded"))?;
    let id = ArrayId(index);
    table.list.push(entry);
    table.by_shape.insert((element, len), id);
    Ok(id)
}

pub(super) fn container(element: Kind, n: Option<usize>, pos: Pos) -> Result<Kind> {
    if matches!(element, Kind::Kernel | Kind::Unit) {
        return Err(pos.error("unsupported JX backend array element layout"));
    }
    if element.type_depth() >= NESTING_LIMIT {
        return Err(pos.error(format!(
            "strict AOT type nesting limit exceeded (maximum {NESTING_LIMIT} levels)"
        )));
    }
    Ok(match (element, n) {
        (Kind::Int, None) => Kind::Array,
        (Kind::Int, Some(n)) => Kind::Fixed(n),
        (Kind::Text, Some(n)) => Kind::FixedText(n),
        _ => Kind::Seq(intern(element, n, pos)?),
    })
}

impl Function {
    // The scalar JIT owns every floating array in its current frame. A
    // handle can only come from an allocation site or a copy of a handle.
    // Include every push in every site's capacity: aliases need no tracking.
    pub(in crate::machine) fn verify_inline_arrays(&self) -> std::result::Result<(), &'static str> {
        let floats = |k: Kind| k.element() == Some(Kind::Float);
        if !self.slots.iter().copied().any(floats) {
            return Ok(());
        }
        if self.slots.iter().take(self.params).copied().any(floats)
            || self.result.is_some_and(floats)
        {
            return Err("JIT inline array cannot cross a frame boundary");
        }
        let mut last_site = None;
        for (pc, (_, op)) in self.ops.iter().enumerate() {
            let effects = op.effects();
            if let Some(write) = effects.output
                && floats(write.slot().1)
                && !matches!(op, Op::Fixed(..) | Op::Copy(..))
            {
                return Err("invalid JIT inline array definition");
            }
            if !matches!(
                op,
                Op::Copy(..)
                    | Op::Length(..)
                    | Op::ByteLength(..)
                    | Op::Index(..)
                    | Op::Store(..)
                    | Op::Push(..)
                    | Op::Pop(..)
                    | Op::Binary(_, "==" | "!=", ..)
            ) {
                effects.try_inputs(|s, _| {
                    if floats(s.1) {
                        Err("JIT inline array escapes its frame")
                    } else {
                        Ok(())
                    }
                })?;
            }
            if matches!(op, Op::Fixed(s, _) | Op::Push(_, s, _) if floats(s.1)) {
                last_site = Some(pc);
            }
            // Any cycle revisiting a site has a backedge spanning that
            // site. Repeating a push could overflow the reserved range;
            // repeating a literal could overwrite a still-live alias.
            if let (Some(site), Some(to)) = (last_site, effects.flow.target())
                && to <= site
            {
                return Err("JIT inline allocation or push in loop");
            }
        }
        Ok(())
    }
}

impl PackItem {
    fn constant(item: &Expr) -> Option<Self> {
        match &item.kind {
            E::Literal(Value::Int(n)) => Some(Self::Int(*n)),
            E::Literal(Value::Bool(b)) => Some(Self::Bool(*b)),
            E::Literal(Value::Text(s)) => Some(Self::Text(s.clone())),
            E::Unary("-", x) => {
                let E::Literal(Value::Int(n)) = x.kind else {
                    return None;
                };
                n.checked_neg().map(Self::Int)
            }
            _ => None,
        }
    }
}

impl Lower<'_> {
    // A fixed outer array can contain a dynamic row without constraining
    // its replacement. Only an explicit boundary can contextualize [1] as
    // i32[]; otherwise the RHS must already be a dynamic row.
    pub(super) fn constrained_target(&self, target: &Expr) -> bool {
        match &target.kind {
            E::Name(name) => match self.locals.get(name) {
                Some(binding) => binding.is_some_and(|b| b.constrained),
                None => self.capture(name).is_some_and(|g| g.annotated),
            },
            E::Property(..) => !self
                .module
                .is_some_and(|(p, _)| p.inferred_capture_read(target)),
            E::Call(name, _) | E::MethodCall { method: name, .. } => {
                (self.resolve)(name, target).is_some_and(|sig| !sig.inferred_result)
            }
            E::Index(base, _) => self.constrained_target(base),
            E::Choose(_, a, b) => self.constrained_target(a) && self.constrained_target(b),
            _ => false,
        }
    }
    pub(super) fn declared_kind(&self, t: &Type, pos: Pos) -> Result<Kind> {
        match t {
            Type::Named(name) => Ok(Kind::Record(self.annotation(name, pos)?)),
            Type::Array(elem, n) => container(self.declared_kind(elem, pos)?, Some(*n), pos),
            Type::DynArray(elem) => container(self.declared_kind(elem, pos)?, None, pos),
            _ => kind(t, pos),
        }
    }
    // A temporary array passed directly to a service has no subsequent
    // typed reads. Preserve mixed element tags for the kernel to validate.
    pub(super) fn service_literal(&mut self, items: &[Expr], pos: Pos) -> Result<Slot> {
        let element = if items
            .iter()
            .all(|e| matches!(PackItem::constant(e), Some(PackItem::Int(_))))
        {
            Kind::Int
        } else if items.iter().all(|item| match &item.kind {
            E::Unary("-", x) => matches!(x.kind, E::Literal(Value::Number(_))),
            e => matches!(e, E::Literal(Value::Number(_))),
        }) {
            Kind::Float
        } else {
            Kind::Variant
        };
        let array = container(element, Some(items.len()), pos)?;
        self.literal(Some(array), items, pos, super::LiteralContext::Declared)
    }

    pub(super) fn literal(
        &mut self,
        expected: Option<Kind>,
        items: &[Expr],
        pos: Pos,
        literals: super::LiteralContext,
    ) -> Result<Slot> {
        self.literal_from(expected, None, items, pos, literals)
    }

    // `element` is an inferred kind. Unlike `expected` it converts nothing.
    pub(super) fn literal_from(
        &mut self,
        expected: Option<Kind>,
        mut element: Option<Kind>,
        items: &[Expr],
        pos: Pos,
        literals: super::LiteralContext,
    ) -> Result<Slot> {
        // Inferred with a u64 among mixed elements: every literal is a u64.
        let u64s = element == Some(Kind::ULong);
        if let Some(array) = expected {
            element = Some(
                array
                    .element()
                    .ok_or_else(|| pos.error("JX backend: expected array type"))?,
            );
            if let Some(n) = array.fixed_len()
                && n != items.len()
            {
                return Err(pos.error(format!("expected array of length {n}, got {}", items.len())));
            }
        }
        let mark = self.pending;
        let first_block = self.batch_blocks;
        let mut held = Vec::new();
        let mut packed = Vec::new();
        let mut inline = Vec::new();
        // Otherwise only the values can tell whether one of them is a u64.
        let literal = |e: &Expr| super::unsigned_literal(e).is_some();
        let mut adaptable: Vec<(Slot, u64)> = Vec::new();
        let wide = if self.u64s()
            && !u64s
            && element.is_none_or(|k| k == Kind::Variant)
            && items.iter().any(literal)
            && !items.iter().all(literal)
        {
            Some(self.imm(pos, Kind::Bool, 0)?)
        } else {
            None
        };
        for item in items {
            // Keep conversions and type errors on the ordinary expression path.
            if self.module.is_some()
                && let Some(c) = PackItem::constant(item)
                && element.is_none_or(|k| k == c.kind())
            {
                element = Some(c.kind());
                packed.push(c);
                continue;
            }
            let first_id = self.f.slots.len();
            let value = match element {
                // A literal next to a u64 element is a u64, like an operand.
                Some(Kind::ULong) if super::unsigned_literal(item).is_some() => {
                    self.unsigned_operand(item)?
                }
                // An inferred sibling is not a declaration. Promoting a
                // later element could hide an i32 overflow on a future read.
                Some(k) if expected.is_none() && k.fixed_leaf().wide() => {
                    self.expr(item)?.expect(k, item.pos)?
                }
                Some(Kind::Variant) => {
                    let raw = match super::unsigned_literal(item) {
                        Some(n) if u64s => self.ulong(item.pos, n)?,
                        _ => self.expr(item)?,
                    };
                    let mut value = self.box_value(raw, item.pos)?;
                    if let Some(flag) = wide {
                        if let Some(n) = super::unsigned_literal(item) {
                            value = self.snapshot(value, item.pos)?;
                            adaptable.push((value, n));
                        } else if raw.1 == Kind::ULong {
                            self.emit(item.pos, Op::Imm(flag, 1));
                        } else if raw.1 == Kind::Variant {
                            let test = self.is_kind(raw, Kind::ULong, item.pos)?;
                            let next = self.emit(item.pos, Op::Unless(test, 0));
                            self.emit(item.pos, Op::Imm(flag, 1));
                            self.bind(next);
                        }
                    }
                    value
                }
                Some(k) => self.expected_expr(item, k, literals)?,
                None => self.expr(item)?,
            };
            element = Some(value.1);
            if self.module.is_some() {
                packed.push(PackItem::Slot(value));
                // Only newly computed results put pressure on the frame.
                // Existing bindings remain live until Pack reads them.
                let settled = adaptable.last().is_none_or(|v| v.0.0 != value.0);
                if value.0 >= first_id && settled && value.1.stageable() && !self.scoped(value.1) {
                    held.push(packed.len() - 1);
                }
                if held.len() == BATCH {
                    let layout = intern(value.1, None, pos)?;
                    let token = self.slot(
                        Kind::Batch {
                            block: self.batch_blocks,
                            layout,
                        },
                        pos,
                    )?;
                    let mut values = Vec::with_capacity(BATCH);
                    for (index, at) in held.drain(..).enumerate() {
                        let PackItem::Slot(s) = packed[at] else {
                            unreachable!()
                        };
                        values.push(s);
                        packed[at] = PackItem::Staged(token, index as u8);
                    }
                    let stage = Op::Stage(token, values);
                    if stage.effects().owns_batch() {
                        // Stage registers an error-only release. Pack takes
                        // ownership of every entry on the success path.
                        self.pending += 1;
                    }
                    self.emit(pos, stage);
                    self.batch_blocks += 1;
                }
            } else {
                inline.push(value);
            }
        }
        if let Some(flag) = wide.filter(|_| !adaptable.is_empty()) {
            let end = self.emit(pos, Op::Unless(flag, 0));
            for (slot, n) in adaptable {
                let n = self.ulong(pos, n)?;
                let boxed = self.box_value(n, pos)?;
                self.emit(pos, Op::Copy(slot, boxed));
            }
            self.bind(end);
        }
        let element = element.ok_or_else(|| pos.error("strict AOT requires an element type for an empty array literal; supply an explicit array type"))?;
        // Evaluate every child before constructing the parent. No evaluated
        // child can possibly reach this fresh, as-yet unpublished identity.
        let layout = match expected {
            Some(ty) => ty,
            None => container(element, Some(items.len()), pos)?,
        };
        let dst = self.slot(layout, pos)?;
        if self.module.is_some() {
            self.emit(pos, Op::Pack(dst, packed));
            self.batch_blocks = first_block;
        } else {
            // Only the scalar JIT can prove these arrays cannot escape.
            if !(element == Kind::Float
                || layout.fixed_len().is_some() && matches!(element, Kind::Int | Kind::Text))
            {
                return Err(pos.error("unsupported JIT inline element"));
            }
            // The target assigns a contiguous range to this allocation site.
            // Aliases carry its handle, never the virtual ids of the elements.
            self.emit(pos, Op::Fixed(dst, inline));
        }
        self.leave(pos, mark, true);
        Ok(dst)
    }
}
