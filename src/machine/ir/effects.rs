//! Operand and control effects of verified IR. Keep the match exhaustive:
//! a new instruction must describe its inputs, writes and exits here.
use super::{Kind, Op, PackItem, Slot};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Access {
    Read,
    // The consumer takes a reference if the value is managed.
    Retain,
    // A call can move a registered temporary, otherwise it retains the value.
    Argument,
    // A handler may read this slot on normal or exceptional exit.
    Capture,
    // Pack takes the reference at this index, without a second retain.
    Transfer(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Flow {
    Next,
    Jump(usize),
    Branch(usize),
    Exit,
}

impl Flow {
    pub(super) fn target(self) -> Option<usize> {
        match self {
            Self::Jump(to) | Self::Branch(to) => Some(to),
            Self::Next | Self::Exit => None,
        }
    }

    pub(super) fn falls_through(self) -> bool {
        matches!(self, Self::Next | Self::Branch(_))
    }
}

// A managed Value already owns its reference (including a popped
// element). A Borrowed result must acquire one before replacing its root.
#[derive(Clone, Copy)]
pub(in crate::machine) enum Write {
    Value(Slot),
    Borrowed(Slot),
    Batch(Slot),
    // Reserve storage, but don't define a readable value at registration.
    Scratch(Slot),
}

impl Write {
    pub(in crate::machine) fn slot(self) -> Slot {
        match self {
            Self::Value(s) | Self::Borrowed(s) | Self::Batch(s) | Self::Scratch(s) => s,
        }
    }
}

// Borrow variadic arguments directly. Fixed arity operands are visited in
// IR order, with no per-instruction allocation even for a large Pack.
enum Inputs<'a> {
    None,
    One(Slot, Access),
    Pair(Slot, Slot),
    Triple(Slot, Slot, Slot),
    Store(Slot, Option<Slot>, Slot),
    List(&'a [Slot], Access),
    Packed(&'a [PackItem]),
}

// Registration happens only on success. An early Leave runs a suffix
// without ending its lexical extent for code reached via other branches.
#[derive(Clone, Copy)]
pub(super) enum Cleanup {
    None,
    Register { on_error: bool, can_fail: bool },
    Leave { count: usize, end: bool },
}

pub(in crate::machine) struct Effects<'a> {
    inputs: Inputs<'a>,
    pub(in crate::machine) output: Option<Write>,
    pub(super) flow: Flow,
    pub(super) cleanup: Cleanup,
    pub(super) calls_runtime: bool,
    pub(super) needs_heap: bool,
    // A possible exceptional edge at this instruction, not at registration
    // of a handler that may later fail during Leave.
    pub(in crate::machine) may_fail: bool,
}

impl Effects<'_> {
    // Direct calls have their own ABI. Other runtime operations and
    // deferred actions need separate clobber and exceptional-edge handling.
    pub(in crate::machine) fn needs_runtime_or_cleanup(&self) -> bool {
        self.calls_runtime || self.needs_heap || !matches!(self.cleanup, Cleanup::None)
    }

    pub(in crate::machine) fn owns_batch(&self) -> bool {
        matches!(self.output, Some(Write::Batch(_)))
            && matches!(self.cleanup, Cleanup::Register { .. })
    }

    pub(super) fn try_inputs<E>(
        &self,
        mut visit: impl FnMut(Slot, Access) -> Result<(), E>,
    ) -> Result<(), E> {
        use Access::*;
        match self.inputs {
            Inputs::None => {}
            Inputs::One(s, access) => visit(s, access)?,
            Inputs::Pair(a, b) => {
                visit(a, Read)?;
                visit(b, Read)?;
            }
            Inputs::Triple(a, b, c) => {
                visit(a, Read)?;
                visit(b, Read)?;
                visit(c, Read)?;
            }
            Inputs::Store(base, index, value) => {
                visit(base, Read)?;
                if let Some(i) = index {
                    visit(i, Read)?;
                }
                visit(value, Retain)?;
            }
            Inputs::List(args, access) => {
                for &arg in args {
                    visit(arg, access)?;
                }
            }
            Inputs::Packed(items) => {
                for item in items {
                    match item {
                        PackItem::Slot(s) => visit(*s, Retain)?,
                        PackItem::Staged(s, index) => visit(*s, Transfer(*index))?,
                        PackItem::Int(_) | PackItem::Bool(_) | PackItem::Text(_) => {}
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn inputs(&self, mut visit: impl FnMut(Slot, Access)) {
        let Ok(()) = self.try_inputs(|s, access| {
            visit(s, access);
            Ok::<_, std::convert::Infallible>(())
        });
    }
}

impl Op {
    pub(in crate::machine) fn effects(&self) -> Effects<'_> {
        use Access::*;
        use Inputs::{List, One, Packed, Pair, Triple};
        use Write::{Batch, Borrowed, Scratch, Value};
        let mut e = Effects {
            inputs: Inputs::None,
            output: None,
            flow: Flow::Next,
            cleanup: Cleanup::None,
            calls_runtime: false,
            needs_heap: false,
            may_fail: false,
        };
        (e.inputs, e.output) = match self {
            Self::Source(_) => (Inputs::None, None),
            Self::Imm(d, _)
            | Self::Long(d, _)
            | Self::Float(d, _)
            | Self::Text(d, _)
            | Self::Omitted(d) => (Inputs::None, Some(Value(*d))),
            Self::Kernel(d, _) => {
                e.needs_heap = true;
                (Inputs::None, Some(Value(*d)))
            }
            Self::Group(_) => {
                e.cleanup = Cleanup::Register {
                    on_error: false,
                    can_fail: true,
                };
                e.needs_heap = true;
                e.calls_runtime = true;
                e.may_fail = true;
                (Inputs::None, None)
            }
            Self::Builtin(d, b, args) => {
                use crate::stdlib::Builtin;
                e.needs_heap = d.1.managed()
                    || matches!(b, Builtin::Regex(_) | Builtin::Numeric(_) | Builtin::Tui(_));
                e.calls_runtime = true;
                e.may_fail = true;
                (List(args, Read), Some(Value(*d)))
            }
            Self::DeferBuiltin(d, _, args, on_error) => {
                e.cleanup = Cleanup::Register {
                    on_error: *on_error,
                    can_fail: true,
                };
                e.needs_heap = true;
                e.calls_runtime = true;
                (List(args, Capture), Some(Scratch(*d)))
            }
            Self::Global(d, ..) => {
                e.may_fail = true;
                (Inputs::None, Some(Borrowed(*d)))
            }
            Self::SetGlobal(_, value, name) => {
                e.may_fail = name.is_some();
                (One(*value, Retain), None)
            }
            Self::Object(dst) => {
                e.needs_heap = true;
                e.calls_runtime = true;
                e.may_fail = true;
                (Inputs::None, Some(Value(*dst)))
            }
            Self::BoxValue(dst, src) => {
                e.needs_heap = true;
                e.calls_runtime = true;
                e.may_fail = true;
                (One(*src, Retain), Some(Value(*dst)))
            }
            Self::Unbox(dst, src) | Self::Get(dst, src, _) => {
                e.calls_runtime = true;
                e.may_fail = matches!(self, Self::Unbox(..));
                (One(*src, Read), Some(Borrowed(*dst)))
            }
            Self::Is(dst, src, _) => (One(*src, Read), Some(Value(*dst))),
            Self::JsonGet(d, base, key) => {
                e.calls_runtime = true;
                e.may_fail = true;
                (Pair(*base, *key), Some(Borrowed(*d)))
            }
            Self::JsonSet(base, key, value) => {
                e.needs_heap = true;
                e.calls_runtime = true;
                e.may_fail = true;
                (Inputs::Store(*base, Some(*key), *value), None)
            }
            Self::ObjectSpread(base, value)
            | Self::ObjectRest(base, value, _)
            | Self::Set(base, _, value) => {
                e.needs_heap = true;
                e.calls_runtime = true;
                e.may_fail = true;
                (Inputs::Store(*base, None, *value), None)
            }
            Self::FixedSpread(d, s) => {
                e.may_fail = true;
                (One(*s, Read), Some(Borrowed(*d)))
            }
            Self::Copy(d, s) | Self::View(d, s) | Self::Field(d, s, _) => {
                (One(*s, Read), Some(Borrowed(*d)))
            }
            Self::Cast(d, s) => {
                // Only i32 to i64 and u64 to f64 always succeed.
                e.may_fail = s.1 == Kind::Float
                    || d.1 == Kind::Int
                    || d.1 == Kind::ULong
                    || (s.1, d.1) == (Kind::ULong, Kind::Long);
                (One(*s, Read), Some(Value(*d)))
            }
            Self::Negate(d, s) => {
                e.may_fail = matches!(s.1, Kind::Long | Kind::ULong);
                (One(*s, Read), Some(Value(*d)))
            }
            Self::Widen(d, s) | Self::Length(d, s) | Self::ByteLength(d, s) => {
                (One(*s, Read), Some(Value(*d)))
            }
            Self::Narrow(d, s)
            | Self::Unsigned(d, s, _)
            | Self::Pop(d, s)
            | Self::Stringify(d, s)
            | Self::JsonParse(d, s, ..)
            | Self::JsonStringify(d, s) => {
                e.needs_heap = matches!(
                    self,
                    Self::Stringify(..) | Self::JsonStringify(..) | Self::JsonParse(..)
                );
                e.calls_runtime = matches!(self, Self::JsonStringify(..) | Self::JsonParse(..));
                e.may_fail = true;
                (One(*s, Read), Some(Value(*d)))
            }
            Self::Binary(d, op, a, b) => {
                e.calls_runtime = a.1 == Kind::Variant;
                e.needs_heap = d.1 == Kind::Text && *op == "+";
                e.may_fail = a.1 == Kind::Variant
                    || e.needs_heap
                    || (matches!(a.1, Kind::Int | Kind::Long | Kind::ULong)
                        && matches!(
                            *op,
                            "+" | "-" | "*" | "%" | "<<" | ">>" | ">>>" | "#range_index"
                        ));
                (Pair(*a, *b), Some(Value(*d)))
            }
            Self::Slice(d, base, start, end) => {
                e.needs_heap = true;
                e.may_fail = true;
                let inputs = match end {
                    Some(last) => Triple(*base, *start, *last),
                    None => Pair(*base, *start),
                };
                (inputs, Some(Value(*d)))
            }
            Self::Find(d, a, b) | Self::Has(d, a, b) => (Pair(*a, *b), Some(Value(*d))),
            Self::Record(d, values) => {
                e.needs_heap = true;
                e.may_fail = true;
                (List(values, Retain), Some(Value(*d)))
            }
            Self::Fixed(d, values) => (List(values, Read), Some(Value(*d))),
            Self::Stage(d, values) => {
                if d.1.batch_element().is_some_and(Kind::managed) {
                    e.cleanup = Cleanup::Register {
                        on_error: true,
                        can_fail: false,
                    };
                }
                (List(values, Retain), Some(Batch(*d)))
            }
            Self::Pack(d, items) => {
                e.needs_heap = true;
                e.may_fail = true;
                (Packed(items), Some(Value(*d)))
            }
            Self::Index(d, base, index) => {
                e.may_fail = true;
                (Pair(*base, *index), Some(Borrowed(*d)))
            }
            Self::SetField(base, _, value) => {
                e.may_fail = value.1.record_graph();
                (Inputs::Store(*base, None, *value), None)
            }
            Self::ConstrainArray(base) => (One(*base, Read), None),
            Self::Constrained(dst, base) => (One(*base, Read), Some(Value(*dst))),
            Self::CheckStore(base, index, value) => {
                e.may_fail = true;
                (Triple(*base, *index, *value), None)
            }
            Self::Store(base, index, value) => {
                e.may_fail = true;
                (Inputs::Store(*base, Some(*index), *value), None)
            }
            Self::Push(d, base, value) => {
                e.calls_runtime = true;
                e.may_fail = true;
                (Inputs::Store(*base, None, *value), Some(Value(*d)))
            }
            Self::Require(test, _) => {
                e.may_fail = true;
                (One(*test, Read), None)
            }
            Self::Leave { count, end } => {
                e.cleanup = Cleanup::Leave {
                    count: *count,
                    end: *end,
                };
                e.may_fail = true;
                (Inputs::None, None)
            }
            Self::CheckDepth => {
                e.may_fail = true;
                (Inputs::None, None)
            }
            Self::Drop(s) | Self::Temporary(s) => {
                e.cleanup = Cleanup::Register {
                    on_error: false,
                    can_fail: false,
                };
                (One(*s, Capture), None)
            }
            Self::Defer { args, on_error, .. } => {
                e.cleanup = Cleanup::Register {
                    on_error: *on_error,
                    can_fail: true,
                };
                e.calls_runtime = true;
                (List(args, Capture), None)
            }
            Self::Print(args) => {
                e.calls_runtime = true;
                e.may_fail = true;
                (List(args, Read), None)
            }
            Self::Protect(to) => {
                e.flow = Flow::Branch(*to);
                e.cleanup = Cleanup::Register {
                    on_error: true,
                    can_fail: false,
                };
                (Inputs::None, None)
            }
            Self::Caught(dst) => {
                e.calls_runtime = true;
                (Inputs::None, Some(Value(*dst)))
            }
            Self::Throw(src) => {
                e.flow = Flow::Exit;
                e.may_fail = true;
                (One(*src, Retain), None)
            }
            Self::Jump(to) => {
                e.flow = Flow::Jump(*to);
                (Inputs::None, None)
            }
            Self::Unless(test, to) => {
                e.flow = Flow::Branch(*to);
                (One(*test, Read), None)
            }
            Self::Call(Some(d), _, args) => {
                e.calls_runtime = true;
                e.may_fail = true;
                (List(args, Argument), Some(Value(*d)))
            }
            // Tail edges exit this frame. The callee reports any error
            // directly to the caller, bypassing this frame's handlers.
            Self::Call(None, _, args) | Self::TailView(_, _, _, args) => {
                e.flow = Flow::Exit;
                e.calls_runtime = true;
                (List(args, Retain), None)
            }
            Self::Return(s) => {
                e.flow = Flow::Exit;
                (One(*s, Retain), None)
            }
            Self::Route(_) => {
                e.flow = Flow::Exit;
                (Inputs::None, None)
            }
        };
        e
    }
}
