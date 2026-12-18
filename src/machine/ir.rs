//! Typed IR. A Slot identifies a virtual value or binding within one
//! invocation. It has no physical offset until the target lays out the frame.
//! A loop backedge cannot initialize a slot on its first trip.
use super::abi::{CallLayout, Convention};
use crate::lexer::{Pos, Result};
use crate::module::{ModuleError, ModuleGraph, ModuleResult};
use crate::stdlib::Builtin;
use crate::syntax::{Expr, Expression as E, Param, Statement as S, Stmt};
use crate::value::{Type, Value};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
mod arguments;
mod arrays;
mod bindings;
pub(super) mod cfg;
mod effects;
pub(super) use effects::Write;
pub(super) mod liveness;
mod loans;
mod records;
use arguments::Mode;

// Maximum number of physical words. Standalone IR ids are virtual and
// checked against the byte budget only after storage assignment.
pub(super) const MAX_SLOTS: usize = super::MAX_STRIDE as usize / 4;
// An index within a staged batch fits exactly in a byte.
pub(super) const BATCH: usize = u8::MAX as usize + 1;
// Bound candidate analysis and definite-assignment bitsets independently of
// the physical JIT frame. Inline elements are storage, not virtual values.
const JIT_MAX_SLOTS: usize = 256;
const MAX_FUNCTIONS: usize = 65_536;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Kind {
    Int,
    Float,
    Bool,
    Buffer,
    Lease,
    Endpoint,
    Ticket,
    Work,
    Batch { block: u32, layout: arrays::ArrayId }, // IR-only proof that a batch is ready
    Unit,         // statement method completion, never a source-language value
    Kernel,       // closed worker code; never a user-supplied address
    Text,         // pool offset or owned, tagged UTF-8 record
    Array,        // stable i32[] descriptor, never the movable element address
    Fixed(usize), // frame-local in scalar JIT, owned by standalone ELF
    FixedText(usize),
    Record(crate::value::StructId),
    Seq(arrays::ArrayId), // arbitrary fixed/dynamic nested container layout
}

impl Kind {
    pub(super) fn batch_element(self) -> Option<Self> {
        let Self::Batch { layout, .. } = self else {
            return None;
        };
        Some(arrays::desc(layout).element)
    }

    // Never shorten a resource's lifetime (including via a container).
    // Record fields are restricted to ordinary values by records::field_kind.
    pub(super) fn reusable(mut self) -> bool {
        while let Some(element) = self.element() {
            self = element;
        }
        matches!(
            self,
            Self::Int | Self::Bool | Self::Float | Self::Text | Self::Record(_)
        )
    }

    fn stageable(self) -> bool {
        self != Self::Float && self.reusable()
    }

    pub(super) fn managed(self) -> bool {
        matches!(
            self,
            Self::Text
                | Self::Record(_)
                | Self::Buffer
                | Self::Lease
                | Self::Endpoint
                | Self::Ticket
                | Self::Work
        ) || self.array()
    }
    pub(super) fn fixed_len(self) -> Option<usize> {
        match self {
            Self::Fixed(n) | Self::FixedText(n) => Some(n),
            Self::Seq(id) => arrays::desc(id).len,
            _ => None,
        }
    }
    pub(super) fn type_depth(self) -> u8 {
        match self {
            Self::Array | Self::Fixed(_) | Self::FixedText(_) => 2,
            Self::Seq(id) => arrays::desc(id).depth,
            _ => 1,
        }
    }
    fn dynamic(self) -> bool {
        self.array() && self.fixed_len().is_none()
    }
    fn has_nested_dynamic(mut self) -> bool {
        while let Some(inner) = self.element() {
            if self.fixed_len().is_some() {
                self = inner;
            } else {
                return true;
            }
        }
        false
    }
    // These values have observable last-reference semantics. Ordinary heap
    // temporaries may live until frame exit; a permit cannot.
    fn scoped(self) -> bool {
        match self {
            Self::Lease | Self::Endpoint => true,
            Self::Seq(id) => arrays::desc(id).scoped,
            _ => false,
        }
    }
    pub(super) fn opaque(self) -> Option<&'static str> {
        match self {
            Self::Buffer => Some("<buffer>"),
            Self::Lease => Some("<lease>"),
            Self::Endpoint => Some("<task slot>"),
            Self::Ticket => Some("<ticket>"),
            Self::Work => Some("<work>"),
            _ => None,
        }
    }
    pub(super) fn record_graph(self) -> bool {
        match self {
            Self::Record(_) => true,
            Self::Seq(id) => arrays::desc(id).record_graph,
            _ => false,
        }
    }
    fn printable(self) -> bool {
        self.record_graph()
            || self.array()
            || matches!(
                self,
                Self::Int
                    | Self::Float
                    | Self::Text
                    | Self::Bool
                    | Self::Work
                    | Self::Endpoint
                    | Self::Ticket
                    | Self::Lease
                    | Self::Buffer
            )
    }
    pub(super) fn array(self) -> bool {
        self.element().is_some()
    }
    pub(super) fn element(self) -> Option<Self> {
        match self {
            Self::Fixed(_) | Self::Array => Some(Self::Int),
            Self::FixedText(_) => Some(Self::Text),
            Self::Seq(id) => Some(arrays::desc(id).element),
            _ => None,
        }
    }
}

fn float_kind(op: &str) -> Option<Kind> {
    match op {
        "+" | "-" | "*" | "/" | "%" => Some(Kind::Float),
        "<" | ">" | "<=" | ">=" | "==" | "!=" => Some(Kind::Bool),
        _ => None,
    }
}

fn binary_kind(op: &str) -> Option<Kind> {
    match op {
        "+" | "-" | "*" | "%" | "&" | "|" | "^" | "<<" | ">>" | ">>>" | "#range_index" => {
            Some(Kind::Int)
        }
        "<" | ">" | "<=" | ">=" | "==" | "!=" => Some(Kind::Bool),
        _ => None,
    }
}

fn kind(t: &Type, pos: Pos) -> Result<Kind> {
    match t {
        Type::I32 => Ok(Kind::Int),
        Type::Number => Ok(Kind::Float),
        Type::Bool => Ok(Kind::Bool),
        Type::String => Ok(Kind::Text),
        Type::Buffer => Ok(Kind::Buffer),
        Type::Lease => Ok(Kind::Lease),
        Type::TaskSlot => Ok(Kind::Endpoint),
        Type::Ticket => Ok(Kind::Ticket),
        Type::Work => Ok(Kind::Work),
        Type::Kernel => Ok(Kind::Kernel),
        Type::Struct(id) => Ok(Kind::Record(*id)),
        Type::DynArray(elem) => arrays::container(kind(elem, pos)?, None, pos),
        Type::Array(elem, n) => arrays::container(kind(elem, pos)?, Some(*n), pos),
        _ => Err(pos.error("JX backend requires i32, f64, bool, string or i32[]")),
    }
}

#[derive(Clone, Copy)]
pub(super) struct Slot(pub usize, pub Kind);
impl Slot {
    fn expect(self, ty: Kind, pos: Pos) -> Result<Self> {
        if self.1 == ty {
            Ok(self)
        } else {
            let record_dyn = |k: Kind| k.dynamic() && matches!(k.element(), Some(Kind::Record(_)));
            if matches!((ty, self.1), (Kind::Record(_), Kind::Record(_)))
                || (record_dyn(ty) && record_dyn(self.1))
            {
                return Err(pos.error("JX backend: expected matching struct type; distinct declarations cannot share a layout"));
            }
            let name = |k: Kind| match k {
                Kind::Int => "i32",
                Kind::Float => "f64",
                Kind::Bool => "bool",
                Kind::Text => "string",
                Kind::Buffer => "buffer",
                Kind::Lease => "buffer lease",
                Kind::Endpoint => "task slot",
                Kind::Ticket => "task ticket",
                Kind::Work => "worker handle",
                Kind::Batch { .. } => "internal array batch",
                Kind::Kernel => "scalar function",
                Kind::Unit => "statement method",
                Kind::Array => "i32[]",
                Kind::Fixed(_) => "fixed i32 array",
                Kind::FixedText(_) => "fixed string array",
                Kind::Record(_) => "matching struct type",
                Kind::Seq(_) => match (k.element().unwrap(), k.fixed_len().is_some()) {
                    (Kind::Text, false) => "string[]",
                    (Kind::Bool, false) => "bool[]",
                    (Kind::Bool, true) => "fixed bool array",
                    (Kind::Array, false) => "i32[][]",
                    (Kind::Array, true) => "fixed array of i32[]",
                    (Kind::Fixed(_), false) => "dynamic array of fixed i32 rows",
                    (Kind::Fixed(_), true) => "fixed i32 matrix",
                    (Kind::Record(_), false) => "matching struct array",
                    _ if k.record_graph() => "record array layout",
                    (_, true) => "fixed array",
                    (_, false) => "dynamic array",
                },
            };
            Err(pos.error(format!(
                "JX backend: expected {}, got {}",
                name(ty),
                name(self.1)
            )))
        }
    }
}

pub(super) fn supported_builtin(b: Builtin) -> bool {
    use Builtin::*;
    matches!(
        b,
        DeepEqual
            | Min
            | Max
            | IsEven
            | IsOdd
            | IsAscii
            | ToUpper
            | ToLower
            | CodeAt
            | FromCode
            | Buffer
            | BorrowRead
            | BorrowWrite
            | Read
            | Write
            | Release
            | Close
            | TryClose
            | Transfer
            | TryTransfer
            | State
            | Slot
            | Submit
            | Pending
            | Receive
            | Cancel
            | Status
            | Shutdown
    ) || worker_builtin(b)
}

pub(super) fn worker_builtin(b: Builtin) -> bool {
    use Builtin::*;
    matches!(
        b,
        PlanScan
            | PlanMap
            | PlanReadScan
            | PlanRangeScan
            | PlanWriteMap
            | After
            | AfterBoth
            | AfterEither
            | RunPlan
            | StartScan
            | StartMap
            | Joined
            | Join
            | JoinFor
            | RequestStop
            | ResultBuffer
            | SetDeadline
            | CancelGroup
    )
}

// ELF arrays store four-byte elements. Literal values have no lifetime in
// the frame. Computed values still need a home until all children succeed.
pub(super) enum PackItem {
    Int(i32),
    Bool(bool),
    Text(Rc<str>),
    Slot(Slot),
    Staged(Slot, u8),
}

impl PackItem {
    fn kind(&self) -> Kind {
        match self {
            Self::Int(_) => Kind::Int,
            Self::Bool(_) => Kind::Bool,
            Self::Text(_) => Kind::Text,
            Self::Slot(s) => s.1,
            Self::Staged(batch, _) => batch.1.batch_element().expect("verified array batch"),
        }
    }
}

pub(super) enum Op {
    Source(Option<usize>), // diagnostic module for an inherited default; None restores the caller
    Builtin(Slot, Builtin, Vec<Slot>),
    Group(bool), // register a lexical join; true selects fast failure
    Kernel(Slot, crate::safety::functions::Kernel),
    Omitted(Slot), // zero root for an omitted managed argument, not an expression
    Imm(Slot, i32),
    Float(Slot, f64),
    Widen(Slot, Slot),
    Narrow(Slot, Slot),
    Negate(Slot, Slot),
    Text(Slot, Rc<str>),
    Stringify(Slot, Slot),
    Slice(Slot, Slot, Slot, Option<Slot>), // missing end means index
    Find(Slot, Slot, Slot),
    Length(Slot, Slot),
    Global(Slot, usize, Rc<str>),
    SetGlobal(usize, Slot, Option<Rc<str>>), // no name on first initialization
    Record(Slot, Vec<Slot>),
    View(Slot, Slot),
    Route(Vec<(crate::value::StructId, usize)>),
    Field(Slot, Slot, usize),
    SetField(Slot, usize, Slot),
    Stage(Slot, Vec<Slot>),
    Pack(Slot, Vec<PackItem>),
    Fixed(Slot, Vec<Slot>),
    Push(Slot, Slot, Slot),
    Pop(Slot, Slot),
    Index(Slot, Slot, Slot),
    Store(Slot, Slot, Slot),
    Copy(Slot, Slot),
    Binary(Slot, &'static str, Slot, Slot),
    Require(Slot, Rc<str>),
    CheckDepth,
    Drop(Slot),      // lexical release, including exceptional exits
    Temporary(Slot), // a call can take this operand instead of retaining it
    DeferBuiltin(Slot, Builtin, Vec<Slot>, bool),
    Jump(usize),
    Unless(Slot, usize),
    // No destination means a same-result tail transfer, not a discarded call.
    Call(Option<Slot>, usize, Vec<Slot>),
    // A nominal upcast changes neither representation nor ownership. Keep
    // both types so the linker verifies the call and the view independently.
    TailView(Kind, Kind, usize, Vec<Slot>),
    // A missing target denotes print. All operands are immutable captures.
    Defer {
        on_error: bool,
        target: Option<usize>,
        args: Vec<Slot>,
    },
    Leave {
        count: usize,
        end: bool,
    },
    Print(Vec<Slot>),
    Return(Slot),
}

impl Op {
    pub(super) fn allocates(&self) -> bool {
        self.effects().needs_heap
    }
}

#[derive(Default)]
pub(super) struct Function {
    pub params: usize,
    pub result: Option<Kind>, // Only a module initializer can fall through.
    pub slots: Vec<Kind>,
    pub ops: Vec<(Pos, Op)>,
}

type Incoming = Option<[u64; 4]>;

trait BitRow: Clone {
    fn zero(words: usize) -> Self;
    fn as_slice(&self) -> &[u64];
    fn as_mut_slice(&mut self) -> &mut [u64];
}

impl BitRow for [u64; 4] {
    fn zero(_words: usize) -> Self {
        [0; 4]
    }
    fn as_slice(&self) -> &[u64] {
        self
    }
    fn as_mut_slice(&mut self) -> &mut [u64] {
        self
    }
}

impl BitRow for Vec<u64> {
    fn zero(words: usize) -> Self {
        vec![0; words]
    }
    fn as_slice(&self) -> &[u64] {
        self
    }
    fn as_mut_slice(&mut self) -> &mut [u64] {
        self
    }
}

impl Function {
    pub(super) fn batch_count(&self) -> usize {
        self.slots
            .iter()
            .filter_map(|k| match k {
                Kind::Batch { block, .. } => Some(*block as usize + 1),
                _ => None,
            })
            .max()
            .unwrap_or(0)
    }
    pub(super) fn has_fixed_params(&self) -> bool {
        self.slots
            .iter()
            .take(self.params)
            .any(|k| k.fixed_len().is_some())
    }
    pub(super) fn has_calls(&self) -> bool {
        self.ops
            .iter()
            .any(|(_, op)| matches!(op, Op::Call(..) | Op::TailView(..)))
    }
    pub(super) fn verify_calls(
        &self,
        targets: &HashMap<usize, &Function>,
        mut edge: impl FnMut(usize, &Op),
    ) -> std::result::Result<(), &'static str> {
        for (_, op) in &self.ops {
            let (id, args, result) = match op {
                Op::Route(arms) => {
                    if self.ops.len() != 1
                        || self.params == 0
                        || self.params != self.slots.len()
                        || arms.is_empty()
                        || !matches!(self.slots[0], Kind::Record(_))
                    {
                        return Err("invalid IR route");
                    }
                    for (layout, id) in arms {
                        let f = targets.get(id).ok_or("missing IR method")?;
                        edge(*id, op);
                        if f.params != self.params
                            || f.slots.first() != Some(&Kind::Record(*layout))
                            || f.slots.get(1..f.params) != Some(&self.slots[1..])
                            || f.result != self.result
                        {
                            return Err("invalid IR method signature");
                        }
                    }
                    continue;
                }
                Op::Call(dst, id, args) => (id, args, Some(dst.map(|s| s.1).or(self.result))),
                Op::TailView(from, to, id, args) => {
                    if Some(*to) != self.result {
                        return Err("invalid IR tail view result");
                    }
                    (id, args, Some(Some(*from)))
                }
                Op::Defer {
                    target: Some(id),
                    args,
                    ..
                } => (id, args, None),
                _ => continue,
            };
            let target = targets.get(id).ok_or("missing IR callee")?;
            edge(*id, op);
            if target.result.is_none()
                || result.is_some_and(|kind| target.result != kind)
                || args.len() != target.params
                || !args.iter().map(|slot| slot.1).eq(target
                    .slots
                    .iter()
                    .copied()
                    .take(target.params))
            {
                return Err("invalid IR call signature");
            }
        }
        Ok(())
    }
    // The IR already contains mask words. Check the actual input prefix,
    // independently of source signatures, including synthesized adapters.
    pub(super) fn verify_for(
        &self,
        abi: Convention,
    ) -> std::result::Result<CallLayout, &'static str> {
        let params = self.slots.get(..self.params).ok_or("invalid IR frame")?;
        let incoming = abi
            .layout(params, params.len())
            .ok_or("invalid IR parameter layout")?;
        self.verify()?;
        Ok(incoming)
    }
    // Structured loops have one forward entry. At joins intersect all reachable
    // predecessors; a backedge must preserve everything known at its header.
    pub(super) fn verify(&self) -> std::result::Result<(), &'static str> {
        if self.params > self.slots.len() {
            return Err("invalid IR frame");
        }
        let count = self.ops.len() + 1;
        if self.slots.len() > 256 {
            let mut table: Vec<Option<Vec<u64>>> = vec![None; count];
            return self.verify_edges(&mut table);
        }
        // Avoid a syscall for small functions. Larger control-flow tables have
        // a bounded lifetime and are released before we allocate executable code.
        if count <= 32 {
            return self.verify_edges::<[u64; 4]>(&mut [None; 32][..count]);
        }
        super::memory::with_scratch(count, None, |table: &mut [Incoming]| {
            self.verify_edges(table)
        })
        .ok_or("JX backend: IR scratch capacity exceeded or mapping failed")?
    }

    // Slot bounds, definite assignment and batch transfers are checked
    // by verify_edges before the instruction-specific type rules.
    fn verify_types(&self, pos: Pos, op: &Op) -> std::result::Result<(), &'static str> {
        match op {
            Op::Omitted(dst) => {
                if !dst.1.managed() {
                    return Err("invalid IR omitted root");
                }
            }
            Op::Imm(Slot(_, Kind::Unit), 0)
            | Op::Imm(Slot(_, Kind::Bool | Kind::Int), _)
            | Op::Text(Slot(_, Kind::Text), _)
            | Op::Float(Slot(_, Kind::Float), _) => (),
            Op::Imm(..) | Op::Float(..) | Op::Text(..) => return Err("invalid IR literal"),
            Op::Narrow(dst, src) => {
                if src.1 != Kind::Float || dst.1 != Kind::Int {
                    return Err("invalid IR narrowing");
                }
            }
            Op::Widen(dst, src) | Op::Negate(dst, src) => {
                let input = if matches!(op, Op::Widen(..)) {
                    Kind::Int
                } else {
                    Kind::Float
                };
                if src.1 != input || dst.1 != Kind::Float {
                    return Err("invalid IR float conversion");
                }
            }
            Op::Builtin(dst, builtin, args) | Op::DeferBuiltin(dst, builtin, args, _) => {
                let (inputs, result) = builtin.signature();
                if !supported_builtin(*builtin)
                    || inputs.len() != args.len()
                    || kind(&result, pos).ok() != Some(dst.1)
                {
                    return Err("invalid IR builtin");
                }
                for (&arg, input) in args.iter().zip(inputs) {
                    let valid = if *input == Type::Dynamic {
                        !matches!(arg.1, Kind::Kernel | Kind::Unit | Kind::Batch { .. })
                    } else {
                        kind(input, pos).ok() == Some(arg.1)
                    };
                    if !valid {
                        return Err("invalid IR builtin operand");
                    }
                }
            }
            Op::Stringify(dst, src) => {
                if dst.1 != Kind::Text || !src.1.printable() {
                    return Err("invalid IR string conversion");
                }
            }
            Op::Slice(dst, base, start, end) => {
                if dst.1 != Kind::Text
                    || base.1 != Kind::Text
                    || start.1 != Kind::Int
                    || end.is_some_and(|s| s.1 != Kind::Int)
                {
                    return Err("invalid IR slice");
                }
            }
            Op::Find(dst, base, needle) => {
                if dst.1 != Kind::Int || base.1 != Kind::Text || needle.1 != Kind::Text {
                    return Err("invalid IR string search");
                }
            }
            Op::Fixed(dst, values) => {
                let element = dst.1.element().ok_or("invalid IR inline kind")?;
                if !matches!(dst.1, Kind::Fixed(n) | Kind::FixedText(n) if n == values.len()) {
                    return Err("invalid IR inline storage");
                }
                for value in values {
                    if value.1 != element {
                        return Err("invalid IR element");
                    }
                }
            }
            Op::Stage(dst, values) => {
                let element = dst.1.batch_element().ok_or("invalid IR batch kind")?;
                if !element.stageable() {
                    return Err("invalid IR batch layout");
                }
                if values.len() != BATCH {
                    return Err("invalid IR batch length");
                }
                for &v in values {
                    if v.1 != element {
                        return Err("invalid IR batch element");
                    }
                }
            }
            Op::Pack(dst, values) => {
                // Capacity rounds up to a power of two in elements.
                // The resulting byte count must fit u32.
                if !dst.1.array()
                    || dst.1.fixed_len().is_some_and(|n| n != values.len())
                    || values.len() > (1 << 29)
                {
                    return Err("invalid IR packed length");
                }
                if values.iter().any(|v| Some(v.kind()) != dst.1.element()) {
                    return Err("invalid IR packed element");
                }
            }
            Op::Push(dst, base, value) => {
                if !base.1.dynamic() || base.1.element() != Some(value.1) || dst.1 != Kind::Int {
                    return Err("invalid IR array push");
                }
            }
            Op::Index(dst, base, index) => {
                if base.1.element() != Some(dst.1) || index.1 != Kind::Int {
                    return Err("invalid IR array access");
                }
            }
            Op::Store(base, index, value) => {
                if base.1.element() != Some(value.1) || index.1 != Kind::Int {
                    return Err("invalid IR array write");
                }
            }
            Op::Length(dst, src) | Op::Pop(dst, src) => {
                let valid = if matches!(op, Op::Length(..)) {
                    (src.1.dynamic() || src.1 == Kind::Text) && dst.1 == Kind::Int
                } else {
                    src.1.dynamic() && src.1.element() == Some(dst.1)
                };
                if !valid {
                    return Err("invalid IR length");
                }
            }
            Op::Copy(dst, src) => {
                if dst.1 != src.1 {
                    return Err("invalid IR copy");
                }
            }
            Op::Binary(dst, op, a, b) => {
                let result = if a.1 == Kind::Text && *op == "+" {
                    Some(Kind::Text)
                } else if a.1 == Kind::Float {
                    float_kind(op)
                } else {
                    binary_kind(op)
                }
                .ok_or("invalid IR operator")?;
                let identity = matches!((a.1, b.1), (Kind::Record(_), Kind::Record(_)))
                    && matches!(*op, "==" | "!=");
                if (a.1 != b.1 && !identity)
                    || (!matches!(a.1, Kind::Int | Kind::Float)
                        && !matches!(*op, "==" | "!=")
                        && result != Kind::Text)
                    || dst.1 != result
                {
                    return Err("invalid IR operands");
                }
            }
            Op::Require(test, _) => {
                if test.1 != Kind::Bool {
                    return Err("invalid IR guard");
                }
            }
            Op::Leave { .. } | Op::CheckDepth | Op::Group(_) | Op::Source(_) => (),
            Op::Kernel(dst, _) => {
                if dst.1 != Kind::Kernel {
                    return Err("invalid IR scalar kernel");
                }
            }
            Op::Drop(s) | Op::Temporary(s) => {
                if !s.1.scoped() {
                    return Err("invalid resource cleanup");
                }
            }
            Op::Print(values)
            | Op::Defer {
                target: None,
                args: values,
                ..
            } => {
                for value in values {
                    if !value.1.printable() {
                        return Err("invalid IR print");
                    }
                }
            }
            Op::Return(src) => {
                if self.result != Some(src.1) {
                    return Err("invalid IR return");
                }
            }
            Op::Unless(test, _) => {
                if test.1 != Kind::Bool {
                    return Err("invalid IR condition");
                }
            }
            // Nominal layouts and call signatures are checked at link time.
            Op::Global(..)
            | Op::SetGlobal(..)
            | Op::Record(..)
            | Op::Route(_)
            | Op::View(..)
            | Op::Field(..)
            | Op::SetField(..)
            | Op::TailView(..)
            | Op::Call(..)
            | Op::Defer {
                target: Some(_), ..
            }
            | Op::Jump(_) => (),
        };
        Ok(())
    }

    fn verify_edges<R: BitRow>(
        &self,
        incoming: &mut [Option<R>],
    ) -> std::result::Result<(), &'static str> {
        let words = self.slots.len().div_ceil(64).max(1);
        // Wide frames use heap bitsets. Only backedge targets need to keep
        // their incoming state once the instruction has been verified.
        let mut headers = Vec::new();
        if words > 4 {
            headers.resize(incoming.len(), false);
            for (pc, (_, op)) in self.ops.iter().enumerate() {
                if let Some(to) = op.effects().flow.target()
                    && to <= pc
                {
                    headers[to] = true;
                }
            }
        }
        let mut init = R::zero(words);
        for i in 0..self.params {
            init.as_mut_slice()[i / 64] |= 1u64 << (i % 64);
        }
        incoming[0] = Some(init);
        // Batches can own references. Each Stage must feed exactly one
        // complete, ordered transfer in the lexical IR, even inside loops.
        let mut batches = HashMap::new();
        for (pc, (pos, op)) in self.ops.iter().enumerate() {
            let mut live = if headers.is_empty() || headers[pc] {
                incoming[pc].clone()
            } else {
                incoming[pc].take()
            };
            let check = |slot: Slot| {
                if self.slots.get(slot.0) != Some(&slot.1) {
                    return Err("invalid IR slot");
                }
                Ok((slot.0 / 64, 1u64 << (slot.0 % 64)))
            };
            let effects = op.effects();
            let mut next_entry = None;
            effects.try_inputs(|slot, access| {
                let (word, bit) = check(slot)?;
                if live
                    .as_ref()
                    .is_some_and(|set| set.as_slice()[word] & bit == 0)
                {
                    return Err("uninitialized IR slot");
                }
                if let effects::Access::Transfer(index) = access {
                    let Kind::Batch { block, .. } = slot.1 else {
                        return Err("invalid IR batch reference");
                    };
                    if next_entry.is_none() && batches.remove(&block) != Some(slot.0) {
                        return Err("invalid IR batch transfer");
                    }
                    if (slot.0, index) != next_entry.unwrap_or((slot.0, 0)) {
                        return Err("invalid IR batch order");
                    }
                    next_entry = index.checked_add(1).map(|i| (slot.0, i));
                } else if matches!(slot.1, Kind::Batch { .. }) {
                    return Err("invalid IR batch use");
                }
                Ok(())
            })?;
            if next_entry.is_some() {
                return Err("incomplete IR batch");
            }
            if let Some(output) = effects.output {
                let slot = output.slot();
                let (word, bit) = check(slot)?;
                if let Kind::Batch { block, .. } = slot.1 {
                    if !matches!(output, Write::Batch(_)) {
                        return Err("invalid IR batch definition");
                    }
                    if batches.insert(block, slot.0).is_some() {
                        return Err("overlapping IR batch");
                    }
                }
                if !matches!(output, Write::Scratch(_))
                    && let Some(set) = &mut live
                {
                    set.as_mut_slice()[word] |= bit;
                }
            }
            self.verify_types(*pos, op)?;
            let edge = |incoming: &mut [Option<R>], target: usize| {
                let entry = incoming.get_mut(target).ok_or("invalid IR branch")?;
                let Some(set) = &live else { return Ok(()) };
                if let Some(join) = entry {
                    for (old, &new) in join.as_mut_slice().iter_mut().zip(set.as_slice()) {
                        if target <= pc && *old & !new != 0 {
                            return Err("invalid IR backedge");
                        }
                        *old &= new;
                    }
                } else if target <= pc {
                    return Err("unreachable IR loop header");
                } else {
                    *entry = Some(set.clone());
                }
                Ok(())
            };
            if let Some(to) = effects.flow.target() {
                edge(incoming, to)?;
            }
            if effects.flow.falls_through() {
                if incoming[pc + 1].is_none() {
                    incoming[pc + 1] = live;
                } else {
                    edge(incoming, pc + 1)?;
                }
            }
        }
        if !batches.is_empty() {
            return Err("unclaimed IR batch");
        }
        if self.result.is_some() && incoming[self.ops.len()].is_some() {
            return Err("IR function falls through");
        }
        Ok(())
    }
}

struct Signature {
    layout: Option<CallLayout>,
    index: usize,
    instance: Option<usize>,
    args: Vec<Kind>,
    names: Vec<String>,
    annotated: Vec<bool>,
    required: usize,
    result: Kind,
    inferred_result: bool,
}
type Resolver<'a> = dyn Fn(&str, &Expr) -> Option<&'a Signature> + 'a;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifier_checks_the_real_end_on_both_sides_of_the_inline_limit() {
        let pos = Pos { line: 1, col: 1 };
        for count in [31, 32, 128] {
            let mut f = Function::default();
            for i in 0..count {
                f.ops.push((pos, Op::Jump(i + 1)));
            }
            f.verify().unwrap();
            f.ops[count - 1].1 = Op::Jump(count + 1);
            assert_eq!(f.verify(), Err("invalid IR branch"));
        }
    }

    #[test]
    fn linked_frames_cannot_forge_array_handles_or_fall_through() {
        let pos = Pos { line: 1, col: 1 };
        let handle = Slot(0, Kind::Array);
        let callee = Function {
            params: 1,
            result: Some(Kind::Array),
            slots: vec![Kind::Array],
            ops: vec![(pos, Op::Return(handle))],
        };
        let targets = HashMap::from([(7, &callee)]);
        let mut f = Function {
            params: 1,
            result: Some(Kind::Array),
            slots: vec![Kind::Int],
            ops: vec![],
        };
        assert_eq!(f.verify(), Err("IR function falls through"));
        f.ops
            .push((pos, Op::Call(None, 7, vec![Slot(0, Kind::Int)])));
        f.verify().unwrap();
        assert_eq!(
            f.verify_calls(&targets, |_, _| {}),
            Err("invalid IR call signature")
        );
        f.ops[0].1 = Op::Call(None, 7, vec![handle]);
        f.slots[0] = Kind::Array;
        f.verify_calls(&targets, |_, _| {}).unwrap();
        f.result = Some(Kind::Int);
        assert_eq!(
            f.verify_calls(&targets, |_, _| {}),
            Err("invalid IR call signature")
        );
        f.ops[0].1 = Op::Imm(handle, 42);
        assert_eq!(f.verify(), Err("invalid IR literal"));
    }

    #[test]
    fn staged_arrays_require_a_complete_initialized_scalar_batch() {
        let pos = Pos { line: 1, col: 1 };
        let n = Slot(0, Kind::Int);
        let flag = Slot(1, Kind::Bool);
        let batch = Slot(
            2,
            Kind::Batch {
                block: 0,
                layout: arrays::intern(Kind::Int, None, pos).unwrap(),
            },
        );
        let dst = Slot(3, Kind::Array);
        let mut f = Function {
            params: 2,
            slots: vec![n.1, flag.1, batch.1, dst.1],
            ops: vec![
                (pos, Op::Stage(batch, vec![n; BATCH])),
                (
                    pos,
                    Op::Pack(
                        dst,
                        (0..=u8::MAX).map(|i| PackItem::Staged(batch, i)).collect(),
                    ),
                ),
            ],
            ..Function::default()
        };
        f.verify().unwrap();
        f.ops[0].1 = Op::Stage(batch, vec![n; BATCH - 1]);
        assert_eq!(f.verify(), Err("invalid IR batch length"));
        f.ops[0].1 = Op::Stage(batch, vec![flag; BATCH]);
        assert_eq!(f.verify(), Err("invalid IR batch element"));
        f.ops[0].1 = Op::Jump(1);
        assert_eq!(f.verify(), Err("uninitialized IR slot"));
        f.ops[1].1 = Op::Pack(dst, vec![PackItem::Staged(n, 0)]);
        assert_eq!(f.verify(), Err("invalid IR batch reference"));
    }

    #[test]
    fn staged_text_transfers_each_reference_exactly_once() {
        let pos = Pos { line: 1, col: 1 };
        let batch = Slot(
            1,
            Kind::Batch {
                block: 0,
                layout: arrays::intern(Kind::Text, None, pos).unwrap(),
            },
        );
        let array = Slot(2, Kind::FixedText(BATCH));
        let pack = || {
            Op::Pack(
                array,
                (0..=u8::MAX).map(|i| PackItem::Staged(batch, i)).collect(),
            )
        };
        let mut f = Function {
            params: 1,
            slots: vec![Kind::Text, batch.1, array.1],
            ops: vec![
                (pos, Op::Stage(batch, vec![Slot(0, Kind::Text); BATCH])),
                (pos, pack()),
            ],
            ..Function::default()
        };
        f.verify().unwrap();
        f.ops.push((pos, pack()));
        assert_eq!(f.verify(), Err("invalid IR batch transfer"));
        f.ops.pop();
        if let Op::Pack(_, values) = &mut f.ops[1].1 {
            values[1] = PackItem::Staged(batch, 0);
        }
        assert_eq!(f.verify(), Err("invalid IR batch order"));
        f.ops.pop();
        assert_eq!(f.verify(), Err("unclaimed IR batch"));
    }

    #[test]
    fn staging_checks_nominal_types_and_exclusive_block_ownership() {
        let p = Pos { line: 1, col: 1 };
        let a = Kind::Record(crate::value::StructId(1));
        let b = Kind::Record(crate::value::StructId(2));
        let batch = Kind::Batch {
            block: 0,
            layout: arrays::intern(a, None, p).unwrap(),
        };
        let mut f = Function {
            params: 2,
            slots: vec![a, b, batch, batch],
            ops: vec![(p, Op::Stage(Slot(2, batch), vec![Slot(1, b); BATCH]))],
            ..Function::default()
        };
        assert_eq!(f.verify(), Err("invalid IR batch element"));
        f.ops[0].1 = Op::Stage(Slot(2, batch), vec![Slot(0, a); BATCH]);
        f.ops
            .push((p, Op::Stage(Slot(3, batch), vec![Slot(0, a); BATCH])));
        assert_eq!(f.verify(), Err("overlapping IR batch"));
        for resource in [
            Kind::Lease,
            Kind::Endpoint,
            Kind::Ticket,
            Kind::Work,
            Kind::Buffer,
        ] {
            assert!(!resource.reusable());
            assert!(!arrays::container(resource, None, p).unwrap().stageable());
        }
    }

    #[test]
    fn wide_virtual_frames_keep_loop_headers() {
        let pos = Pos { line: 1, col: 1 };
        let flag = Slot(0, Kind::Bool);
        let value = Slot(MAX_SLOTS - 1, Kind::Int);
        let mut f = Function {
            slots: vec![Kind::Int; MAX_SLOTS],
            params: 1,
            result: Some(Kind::Int),
            ops: vec![
                (pos, Op::Unless(flag, 3)),
                (pos, Op::Imm(value, 1)),
                (pos, Op::Jump(0)),
                (pos, Op::Return(value)),
            ],
        };
        f.slots[0] = Kind::Bool;
        assert_eq!(f.verify(), Err("uninitialized IR slot"));
        f.ops.insert(0, (pos, Op::Imm(value, 0)));
        f.ops[1].1 = Op::Unless(flag, 4);
        f.ops[3].1 = Op::Jump(1);
        f.verify().unwrap();
        f.slots.push(Kind::Float);
        f.verify().unwrap(); // The ELF byte limit applies after allocation.
    }

    #[test]
    fn loop_exit_cannot_read_a_body_only_definition() {
        let pos = Pos { line: 1, col: 1 };
        let flag = Slot(0, Kind::Bool);
        let value = Slot(1, Kind::Int);
        let mut f = Function {
            params: 1,
            result: Some(Kind::Int),
            slots: vec![Kind::Bool, Kind::Int],
            ops: vec![
                (pos, Op::Unless(flag, 3)),
                (pos, Op::Imm(value, 1)),
                (pos, Op::Jump(0)),
                (pos, Op::Return(value)),
            ],
        };
        assert_eq!(f.verify(), Err("uninitialized IR slot"));
        f.params = 2;
        f.verify().unwrap();
        f.ops[2].1 = Op::Jump(5);
        assert_eq!(f.verify(), Err("invalid IR branch"));
        f.ops[2].1 = Op::Copy(value, flag);
        assert_eq!(f.verify(), Err("invalid IR copy"));
    }
}

fn signature<'a>(
    abi: Convention,
    index: usize,
    params: &[Param],
    inputs: impl Iterator<Item = &'a Type>,
    result: Option<&Type>,
    pos: Pos,
) -> Result<Signature> {
    let required = Param::required_count(params);
    let args: Vec<Kind> = params
        .iter()
        .zip(inputs)
        .map(|(p, ty)| match ty {
            Type::Array(elem, n) if **elem == Type::I32 => Ok(Kind::Fixed(*n)),
            Type::Array(elem, n) if **elem == Type::String => Ok(Kind::FixedText(*n)),
            _ => kind(ty, p.pos),
        })
        .collect::<Result<_>>()?;
    Ok(Signature {
        layout: abi.layout(&args, required),
        index,
        instance: None,
        args,
        names: params.iter().map(|p| p.name.clone()).collect(),
        annotated: params.iter().map(|p| p.ty != Type::Dynamic).collect(),
        required,
        result: result
            .map(|t| kind(t, pos))
            .transpose()?
            .unwrap_or(Kind::Unit),
        inferred_result: false,
    })
}

#[derive(Clone, Copy)]
struct Binding {
    slot: Slot,
    mutable: bool,
    annotated: bool,
}

#[derive(Default)]
struct LoopJumps {
    breaks: Vec<usize>,
    continues: Vec<usize>,
    switch: bool,
    pending: usize,
}

struct Lower<'a> {
    resolve: &'a Resolver<'a>,
    locals: HashMap<String, Option<Binding>>,
    current: Option<&'a Signature>,
    module: Option<(&'a crate::native::Prepared<'a>, usize)>,
    loops: Vec<LoopJumps>,
    pending: usize,
    drops: Vec<usize>,
    batch_blocks: u32,
    f: Function,
}

impl<'a> Lower<'a> {
    fn new(
        resolve: &'a Resolver<'a>,
        current: Option<&'a Signature>,
        module: Option<(&'a crate::native::Prepared<'a>, usize)>,
    ) -> Self {
        Self {
            resolve,
            module,
            locals: HashMap::new(),
            current,
            loops: Vec::new(),
            pending: 0,
            drops: Vec::new(),
            batch_blocks: 0,
            f: Function::default(),
        }
    }
    fn slot(&mut self, ty: Kind, pos: Pos) -> Result<Slot> {
        let fresh = Slot(self.f.slots.len(), ty);
        if self.module.is_none() && fresh.0 >= JIT_MAX_SLOTS {
            return Err(pos.error(format!(
                "JX backend: function exceeds {JIT_MAX_SLOTS} scalar slots"
            )));
        }
        self.f.slots.push(ty);
        Ok(fresh)
    }
    fn binding(&self, name: &str, pos: Pos) -> Result<Binding> {
        self.locals
            .get(name)
            .copied()
            .flatten()
            .ok_or_else(|| pos.error(format!("unknown or uninitialized local '{name}'")))
    }
    fn snapshot(&mut self, value: Slot, pos: Pos) -> Result<Slot> {
        let dst = self.slot(value.1, pos)?;
        self.emit(pos, Op::Copy(dst, value));
        Ok(dst)
    }
    fn emit(&mut self, pos: Pos, op: Op) -> usize {
        let pc = self.f.ops.len();
        self.f.ops.push((pos, op));
        pc
    }
    fn bind(&mut self, pc: usize) {
        let end = self.f.ops.len();
        match &mut self.f.ops[pc].1 {
            Op::Jump(to) | Op::Unless(_, to) => *to = end,
            _ => unreachable!("not a forward branch"),
        }
    }
    fn imm(&mut self, pos: Pos, ty: Kind, n: i32) -> Result<Slot> {
        let dst = self.slot(ty, pos)?;
        self.emit(pos, Op::Imm(dst, n));
        Ok(dst)
    }
    fn widen(&mut self, src: Slot, pos: Pos) -> Result<Slot> {
        if src.1 == Kind::Float {
            return Ok(src);
        }
        src.expect(Kind::Int, pos)?;
        let dst = self.slot(Kind::Float, pos)?;
        self.emit(pos, Op::Widen(dst, src));
        Ok(dst)
    }
    // Only source annotations convert values. An inferred slot kind must
    // never silently round, promote or constrain a dynamic assignment.
    fn convert(&mut self, value: Slot, ty: Kind, pos: Pos) -> Result<Slot> {
        match (value.1, ty) {
            (Kind::Float, Kind::Int) => {
                let dst = self.slot(Kind::Int, pos)?;
                self.emit(pos, Op::Narrow(dst, value));
                Ok(dst)
            }
            (Kind::Int, Kind::Float) => self.widen(value, pos),
            (Kind::Record(from), Kind::Record(to))
                if from != to && self.module.is_some_and(|(p, _)| p.accepts_record(from, to)) =>
            {
                let dst = self.slot(ty, pos)?;
                self.emit(pos, Op::View(dst, value));
                Ok(dst)
            }
            _ => value.expect(ty, pos),
        }
    }
    fn result_value(&mut self, e: &Expr, sig: &Signature, pos: Pos) -> Result<Slot> {
        let value = if let E::Array(items) = &e.kind {
            self.literal(Some(sig.result), items, e.pos)?
        } else {
            self.expr_with_tail(e, (self.pending == self.drops.len()).then_some(sig.result))?
        };
        if sig.inferred_result && !matches!(sig.result, Kind::Record(_)) {
            value.expect(sig.result, e.pos)
        } else {
            self.convert(value, sig.result, pos)
        }
    }
    fn builtin_arg(&mut self, arg: &Expr, ty: &Type) -> Result<Slot> {
        if *ty == Type::Dynamic {
            self.expr(arg)
        } else {
            self.typed_expr(arg, kind(ty, arg.pos)?)
        }
    }
    fn typed_expr(&mut self, e: &Expr, ty: Kind) -> Result<Slot> {
        // Join both branches at the declared contract. The first branch
        // need not be the common base, and [] has no layout of its own.
        if self.module.is_some()
            && (matches!(ty, Kind::Record(_)) || ty.array() && !ty.scoped())
            && let E::Choose(cond, a, b) = &e.kind
        {
            let other = self.condition(cond)?;
            let mark = self.pending;
            let yes = self.typed_expr(a, ty)?;
            let dst = self.snapshot(yes, e.pos)?;
            self.leave(e.pos, mark, true);
            let end = self.emit(e.pos, Op::Jump(0));
            self.bind(other);
            let no = self.typed_expr(b, ty)?;
            self.emit(e.pos, Op::Copy(dst, no));
            self.leave(e.pos, mark, true);
            self.bind(end);
            return Ok(dst);
        }
        if let E::Array(items) = &e.kind {
            let v = self.literal(Some(ty), items, e.pos)?;
            if v.1.scoped() {
                self.scope_drop(v, e.pos, true);
            }
            return Ok(v);
        }
        let value = self.expr(e)?;
        if matches!(ty, Kind::Record(_)) {
            self.convert(value, ty, e.pos)
        } else if ty == Kind::Float {
            self.widen(value, e.pos)
        } else {
            value.expect(ty, e.pos)
        }
    }
    fn float_binary(&mut self, pos: Pos, op: &'static str, a: Slot, b: Slot) -> Result<Slot> {
        let kind =
            float_kind(op).ok_or_else(|| pos.error("unsupported JX backend float operation"))?;
        let left = self.widen(a, pos)?;
        let right = self.widen(b, pos)?;
        let dst = self.slot(kind, pos)?;
        self.emit(pos, Op::Binary(dst, op, left, right));
        Ok(dst)
    }
    fn length(&mut self, src: Slot, pos: Pos) -> Result<Slot> {
        if let Some(n) = src.1.fixed_len() {
            return self.imm(pos, Kind::Int, n as i32);
        }
        if src.1 != Kind::Text && !src.1.dynamic() {
            return Err(pos.error("JX backend: length requires a string or array"));
        }
        let dst = self.slot(Kind::Int, pos)?;
        self.emit(pos, Op::Length(dst, src));
        Ok(dst)
    }
    fn stringify(&mut self, e: &Expr) -> Result<Slot> {
        let mark = self.pending;
        let value = self.expr(e)?;
        let result = match value.1 {
            Kind::Text => self.snapshot(value, e.pos),
            k if k.opaque().is_some() => {
                let dst = self.slot(Kind::Text, e.pos)?;
                self.emit(e.pos, Op::Text(dst, k.opaque().unwrap().into()));
                Ok(dst)
            }
            k if self.module.is_some() && k.printable() => {
                let dst = self.slot(Kind::Text, e.pos)?;
                self.emit(e.pos, Op::Stringify(dst, value));
                Ok(dst)
            }
            _ => Err(e.pos.error("unsupported JX backend string conversion")),
        };
        self.leave(e.pos, mark, true);
        result
    }
    fn concat(&mut self, pos: Pos, left: Slot, right: Slot) -> Result<Slot> {
        right.expect(Kind::Text, pos)?;
        let dst = self.slot(Kind::Text, pos)?;
        self.emit(pos, Op::Binary(dst, "+", left, right));
        Ok(dst)
    }
    fn expr(&mut self, e: &Expr) -> Result<Slot> {
        let v = self.expr_with_tail(e, None)?;
        if v.1.scoped() && !matches!(&e.kind, E::Name(name) if self.locals.contains_key(name)) {
            self.scope_drop(v, e.pos, true);
        }
        Ok(v)
    }
    fn scope_drop(&mut self, v: Slot, pos: Pos, temporary: bool) {
        self.emit(
            pos,
            if temporary {
                Op::Temporary(v)
            } else {
                Op::Drop(v)
            },
        );
        self.drops.push(self.pending);
        self.pending += 1;
    }
    // Keep child operands alive together, but release their temporary permits
    // before evaluating a sibling of this expression. The result itself is
    // owned by the caller (binding, return, capture, or another expression).
    fn expr_with_tail(&mut self, e: &Expr, tail: Option<Kind>) -> Result<Slot> {
        let mark = self.pending;
        let value = self.expression(e, tail)?;
        if value.1 == Kind::Unit {
            return Err(e.pos.error("statement method does not return a value"));
        }
        self.leave(e.pos, mark, true);
        Ok(value)
    }
    fn expression(&mut self, e: &Expr, tail: Option<Kind>) -> Result<Slot> {
        let p = e.pos;
        match &e.kind {
            E::Literal(Value::Int(i)) => self.imm(p, Kind::Int, *i),
            E::Literal(Value::Kernel(kernel)) if self.module.is_some() => {
                let dst = self.slot(Kind::Kernel, p)?;
                self.emit(p, Op::Kernel(dst, kernel.clone()));
                Ok(dst)
            }
            E::Literal(Value::Number(n)) => {
                let dst = self.slot(Kind::Float, p)?;
                self.emit(p, Op::Float(dst, *n));
                Ok(dst)
            }
            E::Literal(Value::Bool(b)) => self.imm(p, Kind::Bool, i32::from(*b)),
            E::Literal(Value::Text(text)) => {
                let dst = self.slot(Kind::Text, p)?;
                self.emit(p, Op::Text(dst, text.clone()));
                Ok(dst)
            }
            E::Template(parts) => {
                let Some((first, rest)) = parts.split_first() else {
                    let dst = self.slot(Kind::Text, p)?;
                    self.emit(p, Op::Text(dst, "".into()));
                    return Ok(dst);
                };
                let mut text = self.stringify(first)?;
                for part in rest {
                    let value = self.stringify(part)?;
                    text = self.concat(part.pos, text, value)?;
                }
                Ok(text)
            }
            E::Array(items) => self.literal(None, items, p),
            E::Record(kind, fields) => self.record(kind, fields, p),
            E::Property(base, name) => {
                let src = self.expr(base)?;
                self.property(src, name, p)
            }
            E::Index(base, index) => {
                let array = self.expr(base)?;
                let index = self.expr(index)?.expect(Kind::Int, index.pos)?;
                let dst = if array.1 == Kind::Text {
                    let dst = self.slot(Kind::Text, p)?;
                    self.emit(p, Op::Slice(dst, array, index, None));
                    dst
                } else {
                    let kind = array
                        .1
                        .element()
                        .ok_or_else(|| base.pos.error("cannot index non-array"))?;
                    let dst = self.slot(kind, p)?;
                    self.emit(p, Op::Index(dst, array, index));
                    dst
                };
                Ok(dst)
            }
            E::MethodCall { method, args }
                if self.module.is_some() && (self.resolve)(method, e).is_some() =>
            {
                let sig = (self.resolve)(method, e).unwrap();
                self.direct_call(method, args, sig, p, tail)
            }
            E::Arithmetic(op, args) if self.module.is_some() && (self.resolve)(op, e).is_some() => {
                let sig = (self.resolve)(op, e).unwrap();
                let method = crate::syntax::infix_method(op).unwrap();
                if method != "compareTo" {
                    return self.direct_call(method, args, sig, p, tail);
                }
                if sig.result != Kind::Int {
                    return Err(p.error("compareTo must return i32"));
                }
                let ordering = self.direct_call(method, args, sig, p, None)?;
                let zero = self.imm(p, Kind::Int, 0)?;
                let dst = self.slot(Kind::Bool, p)?;
                self.emit(p, Op::Binary(dst, op, ordering, zero));
                Ok(dst)
            }
            E::MethodCall { method, args } if args.named.is_empty() => {
                if method == "pop"
                    && let [base] = args.values.as_slice()
                {
                    let array = self.expr(base)?;
                    if !array.1.dynamic() {
                        return Err(p.error("JX backend: pop requires a dynamic array"));
                    }
                    let dst = self.slot(array.1.element().unwrap(), p)?;
                    self.emit(p, Op::Pop(dst, array));
                    return Ok(dst);
                }
                let dst = self.slot(
                    if method == "slice" {
                        Kind::Text
                    } else {
                        Kind::Int
                    },
                    p,
                )?;
                let op = match (method.as_str(), args.values.as_slice()) {
                    ("slice", [base, from, to]) => Op::Slice(
                        dst,
                        self.typed_expr(base, Kind::Text)?,
                        self.typed_expr(from, Kind::Int)?,
                        Some(self.typed_expr(to, Kind::Int)?),
                    ),
                    ("indexOf", [base, needle]) => Op::Find(
                        dst,
                        self.typed_expr(base, Kind::Text)?,
                        self.typed_expr(needle, Kind::Text)?,
                    ),
                    ("push", [base, value]) => {
                        let array = self.expr(base)?;
                        if !array.1.dynamic() {
                            return Err(p.error("JX backend: push requires a dynamic array"));
                        }
                        let value = self.typed_expr(value, array.1.element().unwrap())?;
                        Op::Push(dst, array, value)
                    }
                    _ => return Err(p.error(format!("unsupported JX backend method '{method}'"))),
                };
                self.emit(p, op);
                Ok(dst)
            }
            E::Unary("#loan_i32", arg) => {
                let value = self.typed_expr(arg, Kind::Int)?;
                self.snapshot(value, p)
            }
            E::Unary(op @ ("!" | "~"), arg) => {
                let (ty, binary, constant) = if *op == "!" {
                    (Kind::Bool, "==", 0)
                } else {
                    (Kind::Int, "^", -1)
                };
                let a = self.expr(arg)?.expect(ty, arg.pos)?;
                let other = self.imm(p, ty, constant)?;
                let dst = self.slot(ty, p)?;
                self.emit(p, Op::Binary(dst, binary, a, other));
                Ok(dst)
            }
            E::Name(n) => self.read_name(n, p),
            E::Unary("-", x) => {
                let a = self.expr(x)?;
                if a.1 == Kind::Float {
                    let dst = self.slot(Kind::Float, p)?;
                    self.emit(p, Op::Negate(dst, a));
                    return Ok(dst);
                }
                a.expect(Kind::Int, p)?;
                let zero = self.imm(p, Kind::Int, 0)?;
                let dst = self.slot(Kind::Int, p)?;
                self.emit(p, Op::Binary(dst, "-", zero, a));
                Ok(dst)
            }
            E::Binary(op, ..) | E::Arithmetic(op, _) => {
                let (a, b) = e.kind.operands();
                // Only fold successful closed operations. An overflow or a bad
                // shift must still fail at runtime, and only on the selected path.
                if let (E::Literal(x @ Value::Int(_)), E::Literal(y @ Value::Int(_))) =
                    (&a.kind, &b.kind)
                    && let Ok(v) = x.binary(crate::value::BinaryOp::decode(op), y, p)
                {
                    match v {
                        Value::Int(n) => return self.imm(p, Kind::Int, n),
                        Value::Bool(b) => return self.imm(p, Kind::Bool, i32::from(b)),
                        Value::Number(_) => (), // division uses the floating path below
                        _ => unreachable!(),
                    }
                }
                let left = self.expr(a)?;
                if matches!(left.1, Kind::Record(_))
                    && let E::Arithmetic(op, _) = e.kind
                    && let Some(method) = crate::syntax::infix_method(op)
                {
                    return Err(p.error(format!("unknown method '{method}'")));
                }
                if matches!(*op, "==" | "!=") {
                    let right = self.expr(b)?;
                    return self.equality(p, op, left, right);
                }
                let right = self.expr(b)?;
                if *op == "+" && left.1 == Kind::Text {
                    return self.concat(p, left, right);
                }
                if *op == "/" || left.1 == Kind::Float || right.1 == Kind::Float {
                    return self.float_binary(p, op, left, right);
                }
                left.expect(Kind::Int, a.pos)?;
                right.expect(Kind::Int, b.pos)?;
                let op = if *op == "#loan_add" { "+" } else { *op };
                let ty = binary_kind(op)
                    .ok_or_else(|| p.error(format!("unsupported JX backend operator '{op}'")))?;
                let dst = self.slot(ty, p)?;
                self.emit(p, Op::Binary(dst, op, left, right));
                Ok(dst)
            }
            E::Choose(c, a, b) => {
                let test = self.expr(c)?.expect(Kind::Bool, p)?;
                let no = self.emit(p, Op::Unless(test, 0));
                let mark = self.pending;
                let yes = self.expr(a)?;
                let dst = self.slot(yes.1, p)?;
                self.emit(p, Op::Copy(dst, yes));
                self.leave(p, mark, true);
                let end = self.emit(p, Op::Jump(0));
                self.bind(no);
                let other = self.expr(b)?.expect(yes.1, b.pos)?;
                self.emit(p, Op::Copy(dst, other));
                self.leave(p, mark, true);
                self.bind(end);
                Ok(dst)
            }
            E::Call(n, args) if !self.locals.contains_key(n) => {
                if let Some(loan) = crate::vm::loan::Kind::from_name(n) {
                    return self.loan(p, loan, args);
                }
                let Some(sig) = (self.resolve)(n, e) else {
                    if let Some((prepared, module)) = self.module
                        && let Some(b) = prepared.builtin_target(module, n)
                    {
                        if !supported_builtin(b) {
                            return Err(p.error(format!("unsupported JX backend builtin '{n}'")));
                        }
                        let result = b.check(args.values.len(), !args.named.is_empty(), p)?;
                        let mut values = Vec::new();
                        for (arg, ty) in args.values.iter().zip(b.signature().0) {
                            values.push(self.builtin_arg(arg, ty)?);
                        }
                        let dst = self.slot(kind(&result, p)?, p)?;
                        self.emit(p, Op::Builtin(dst, b, values));
                        return Ok(dst);
                    }
                    if (n == "#String"
                        || (n == "String"
                            && self
                                .module
                                .is_some_and(|(prepared, m)| prepared.has_string_builtin(m))))
                        && args.named.is_empty()
                        && let [arg] = args.values.as_slice()
                    {
                        return self.stringify(arg);
                    }
                    return Err(p.error(format!("unsupported call '{n}'")));
                };
                self.direct_call(n, args, sig, p, tail)
            }
            _ => Err(p.error("unsupported JX backend expression")),
        }
    }
    fn array(&mut self, base: &Expr) -> Result<Slot> {
        let value = self.expr(base)?;
        if !value.1.array() {
            return Err(base.pos.error("JX backend: expected an array"));
        }
        Ok(value)
    }
    fn equality(&mut self, pos: Pos, op: &'static str, left: Slot, right: Slot) -> Result<Slot> {
        if matches!(
            (left.1, right.1),
            (Kind::Float, Kind::Float | Kind::Int) | (Kind::Int, Kind::Float)
        ) {
            return self.float_binary(pos, op, left, right);
        }
        if left.1 != right.1 && !matches!((left.1, right.1), (Kind::Record(_), Kind::Record(_))) {
            // Both operands, including any faults, have already been emitted.
            return self.imm(pos, Kind::Bool, i32::from(op == "!="));
        }
        let dst = self.slot(Kind::Bool, pos)?;
        self.emit(pos, Op::Binary(dst, op, left, right));
        Ok(dst)
    }

    // Both arms of a tail conditional terminate, so neither needs a merge slot.
    fn tail(&mut self, pos: Pos, e: &Expr) -> Result<()> {
        let sig = self
            .current
            .ok_or_else(|| pos.error("return outside function"))?;
        if self.pending != self.drops.len() {
            // The result is evaluated while the frame is live. Neither self
            // recursion nor a cross-function jump may bypass a pending action.
            let mut value = self.result_value(e, sig, pos)?;
            if value.1.scoped() && matches!(e.kind, E::Name(_)) {
                value = self.snapshot(value, pos)?;
            }
            self.leave(pos, 0, false);
            self.emit(pos, Op::Return(value));
            return Ok(());
        }
        match &e.kind {
            E::Choose(test, yes, no) => {
                let cond = self.expr(test)?.expect(Kind::Bool, test.pos)?;
                let other = self.emit(e.pos, Op::Unless(cond, 0));
                self.tail(pos, yes)?;
                self.bind(other);
                self.tail(pos, no)?;
            }
            E::Call(n, args)
                if !self.locals.contains_key(n)
                    && !sig.args.iter().any(|k| k.scoped())
                    && (self.resolve)(n, e).is_some_and(|target| std::ptr::eq(target, sig)) =>
            {
                // Snapshot aliases before writing any parameter, including the
                // hidden mask. Jump zero re-runs only omitted defaults.
                let mut next = self.arguments(n, args, sig, e.pos, Mode::Tail)?;
                for value in &mut next {
                    if value.0 < self.f.params {
                        *value = self.snapshot(*value, e.pos)?;
                    }
                }
                for (i, value) in next.into_iter().enumerate() {
                    self.emit(e.pos, Op::Copy(Slot(i, value.1), value));
                }
                self.leave(pos, 0, false);
                // Label zero follows the prologue and the incoming register spills.
                self.emit(e.pos, Op::Jump(0));
            }
            _ => {
                let value = self.result_value(e, sig, pos)?;
                // Only automatic drops can be pending here. A trailing Leave
                // ends temporary argument scopes; frame transfer consumes
                // their roots and retains forwarded arguments atomically.
                if matches!(
                    e.kind,
                    E::Call(..) | E::MethodCall { .. } | E::Arithmetic(..)
                ) {
                    let view = match self.f.ops.last() {
                        Some((_, Op::View(_, src))) => Some(*src),
                        _ => None,
                    };
                    let source = view.unwrap_or(value);
                    let candidate = self
                        .f
                        .ops
                        .iter_mut()
                        .rev()
                        .skip(usize::from(view.is_some()))
                        .find(|(_, op)| !matches!(op, Op::Leave { .. }));
                    if let Some((_, op)) = candidate
                        && let Op::Call(dst @ Some(_), id, args) = op
                        && dst.unwrap().0 == source.0
                    {
                        if view.is_some() {
                            *op = Op::TailView(source.1, value.1, *id, std::mem::take(args));
                            self.f.ops.pop();
                            self.f.slots.pop();
                        } else {
                            *dst = None;
                        }
                        self.f.slots.pop();
                        return Ok(());
                    }
                }
                self.emit(pos, Op::Return(value));
            }
        }
        Ok(())
    }

    fn loop_body(&mut self, body: &[Stmt]) -> Result<Vec<usize>> {
        self.loops.push(LoopJumps {
            pending: self.pending,
            ..Default::default()
        });
        self.block(body)?;
        let jumps = self.loops.pop().unwrap();
        for jump in jumps.continues {
            self.bind(jump);
        }
        Ok(jumps.breaks)
    }

    fn finish_loop(&mut self, pos: Pos, head: usize, exit: usize, breaks: Vec<usize>) {
        self.emit(pos, Op::Jump(head));
        self.bind(exit);
        for jump in breaks {
            self.bind(jump);
        }
    }

    fn condition(&mut self, test: &Expr) -> Result<usize> {
        let flag = self.expr(test)?.expect(Kind::Bool, test.pos)?;
        Ok(self.emit(test.pos, Op::Unless(flag, 0)))
    }

    fn range(
        &mut self,
        pos: Pos,
        start: &Expr,
        end: &Expr,
        indexed: bool,
        body: &[Stmt],
    ) -> Result<()> {
        // Freeze both endpoints before entering the body. Neither writes to the
        // induction variable nor changes to an outer bound affect this cursor.
        let lo = self.expr(start)?.expect(Kind::Int, start.pos)?;
        let cursor = self.snapshot(lo, start.pos)?;
        let origin = indexed
            .then(|| self.snapshot(cursor, start.pos))
            .transpose()?;
        let hi = self.expr(end)?.expect(Kind::Int, end.pos)?;
        let limit = self.snapshot(hi, end.pos)?;
        let one = self.imm(pos, Kind::Int, 1)?;
        let test = self.slot(Kind::Bool, pos)?;
        let head = self.emit(pos, Op::Binary(test, "<", cursor, limit));
        let exit = self.emit(pos, Op::Unless(test, 0));
        // The parser prepends `let i = #item` to the body, just as in the VM.
        let outer = self.locals.clone();
        let local = |slot| {
            Some(Binding {
                slot,
                mutable: false,
                annotated: false,
            })
        };
        self.locals.insert("#item".into(), local(cursor));
        if let Some(origin) = origin {
            // Subtract only on entry to a real iteration, never for a skipped
            // value after break or on the final backedge.
            let index = self.slot(Kind::Int, pos)?;
            self.emit(pos, Op::Binary(index, "#range_index", cursor, origin));
            self.locals.insert("#index".into(), local(index));
        }
        let breaks = self.loop_body(body)?;
        self.locals = outer;
        // The strict comparison guarantees cursor < limit <= i32::MAX.
        self.emit(pos, Op::Binary(cursor, "+", cursor, one));
        self.finish_loop(pos, head, exit, breaks);
        Ok(())
    }
    fn iterate(&mut self, pos: Pos, source: &Expr, indexed: bool, body: &[Stmt]) -> Result<()> {
        let outer = self.locals.clone();
        let mark = self.pending;
        let value = self.expr(source)?;
        let array = self.snapshot(value, source.pos)?;
        if array.1.scoped() {
            self.scope_drop(array, pos, false);
        }
        let element = if array.1 == Kind::Text {
            Kind::Text
        } else {
            array
                .1
                .element()
                .ok_or_else(|| source.pos.error("unsupported JX backend iteration source"))?
        };
        let limit = self.length(array, source.pos)?;
        let cursor = self.imm(pos, Kind::Int, 0)?;
        let one = self.imm(pos, Kind::Int, 1)?;
        let test = self.slot(Kind::Bool, pos)?;
        let head = self.emit(pos, Op::Binary(test, "<", cursor, limit));
        let exit = self.emit(pos, Op::Unless(test, 0));
        // Read through the original descriptor on every step. Shrinking can
        // stop the loop early, but growth never extends the initial limit.
        let shrink = if array.1.dynamic() {
            let current = self.length(array, source.pos)?;
            self.emit(pos, Op::Binary(test, "<", cursor, current));
            Some(self.emit(pos, Op::Unless(test, 0)))
        } else {
            None
        };
        let item = self.slot(element, pos)?;
        if array.1 == Kind::Text {
            self.emit(pos, Op::Slice(item, array, cursor, None));
        } else {
            self.emit(pos, Op::Index(item, array, cursor));
        }
        let local = |slot| {
            Some(Binding {
                slot,
                mutable: false,
                annotated: false,
            })
        };
        if item.1.scoped() {
            self.scope_drop(item, pos, false);
        }
        self.locals.insert("#item".into(), local(item));
        if indexed {
            self.locals.insert("#index".into(), local(cursor));
        }
        let mut breaks = self.loop_body(body)?;
        breaks.extend(shrink);
        self.emit(pos, Op::Binary(cursor, "+", cursor, one));
        self.finish_loop(pos, head, exit, breaks);
        self.leave(pos, mark, true);
        self.locals = outer;
        Ok(())
    }
    fn switch(&mut self, pos: Pos, expr: &Expr, arms: &[crate::syntax::SwitchArm]) -> Result<()> {
        let value = self.expr(expr)?;
        let mut entries = Vec::with_capacity(arms.len());
        // Emit tests separately from bodies: a hit skips all later tests,
        // while a fallthrough enters the next body directly.
        for arm in arms {
            entries.push(if let Some(test) = &arm.test {
                let rhs = self.expr(test)?;
                let different = self.equality(test.pos, "!=", value, rhs)?;
                Some(self.emit(test.pos, Op::Unless(different, 0)))
            } else {
                None
            });
        }
        let fallback = self.emit(pos, Op::Jump(0));
        self.loops.push(LoopJumps {
            switch: true,
            pending: self.pending,
            ..Default::default()
        });
        for (arm, entry) in arms.iter().zip(entries) {
            self.bind(entry.unwrap_or(fallback));
            self.block(&arm.body)?;
        }
        if arms.iter().all(|arm| arm.test.is_some()) {
            self.bind(fallback);
        }
        for jump in self.loops.pop().unwrap().breaks {
            self.bind(jump);
        }
        Ok(())
    }
    fn defer(&mut self, call: &Expr, on_error: bool) -> Result<()> {
        let pos = call.pos;
        let E::Call(name, actual) = &call.kind else {
            return Err(pos.error("unsupported JX backend cleanup"));
        };
        if self.module.is_some() && matches!(name.as_str(), "#parallel" | "#parallelAll") {
            self.emit(pos, Op::Group(name == "#parallel"));
            self.pending += 1;
            return Ok(());
        }
        if !self.locals.contains_key(name)
            && let Some((prepared, m)) = self.module
            && let Some(b) = prepared
                .builtin_target(m, name)
                .filter(|&b| supported_builtin(b))
        {
            let result = b.check(actual.values.len(), !actual.named.is_empty(), pos)?;
            let mut args = Vec::new();
            for (arg, ty) in actual.values.iter().zip(b.signature().0) {
                let value = self.builtin_arg(arg, ty)?;
                let copy = self.snapshot(value, pos)?;
                if copy.1.scoped() {
                    self.scope_drop(copy, pos, false);
                }
                args.push(copy);
            }
            let dst = self.slot(kind(&result, pos)?, pos)?;
            self.emit(pos, Op::DeferBuiltin(dst, b, args, on_error));
            self.pending += 1;
            return Ok(());
        }
        let sig = if name == "#print" {
            None
        } else {
            Some(
                (self.resolve)(name, call)
                    .filter(|_| !self.locals.contains_key(name) && actual.named.is_empty())
                    .ok_or_else(|| {
                        pos.error("JX backend: defer requires a direct positional call")
                    })?,
            )
        };
        let mut args = if let Some(s) = sig {
            self.arguments(name, actual, s, pos, Mode::Deferred)?
        } else {
            let mut values = Vec::new();
            for arg in &actual.values {
                let slot = self.expr(arg)?;
                if !slot.1.printable() {
                    return Err(arg.pos.error("unsupported JX backend print type"));
                }
                values.push(slot);
            }
            values
        };
        for value in &mut args {
            *value = self.snapshot(*value, pos)?;
            if value.1.scoped() {
                self.scope_drop(*value, pos, false);
            }
        }
        self.emit(
            pos,
            Op::Defer {
                on_error,
                target: sig.map(|s| s.index),
                args,
            },
        );
        self.pending += 1;
        Ok(())
    }
    fn leave(&mut self, pos: Pos, mark: usize, end: bool) {
        if self.pending > mark {
            self.emit(
                pos,
                Op::Leave {
                    count: self.pending - mark,
                    end,
                },
            );
            if end {
                self.pending = mark;
                self.drops.retain(|&depth| depth < mark);
            }
        }
    }
    fn block(&mut self, body: &[Stmt]) -> Result<()> {
        let outer = self.locals.clone();
        let mark = self.pending;
        self.statements(body, false)?;
        if let Some(last) = body.last() {
            self.leave(last.pos, mark, true);
        }
        self.locals = outer;
        Ok(())
    }
    fn statements(&mut self, body: &[Stmt], module_scope: bool) -> Result<()> {
        for stmt in body {
            if !matches!(stmt.kind, S::Define(..) | S::DefinePattern(..)) {
                continue;
            }
            for name in stmt.kind.declared_names() {
                if !module_scope || self.capture(name).is_none() {
                    self.locals.insert(name.into(), None);
                }
            }
        }
        for stmt in body {
            let p = stmt.pos;
            match &stmt.kind {
                S::DefinePattern(pattern, mutable, expr) => {
                    if let E::Array(items) = &expr.kind
                        && matches!(pattern.kind, crate::syntax::PatternKind::Array)
                        && items.len() == pattern.bindings.len()
                    {
                        // The parser lowers parallel assignment to a temporary
                        // pattern. Capture all RHS values before any rebinding.
                        let mark = self.pending;
                        let mut snapshots = Vec::new();
                        for (item, binding) in items.iter().zip(&pattern.bindings) {
                            let v = if matches!(item.kind, E::Array(_))
                                && let Some(name) = &binding.assignment_target
                                && let Some(ty) = self.assignment_layout(name, binding.pos)?
                                && ty.array()
                            {
                                self.typed_expr(item, ty)?
                            } else {
                                self.expr(item)?
                            };
                            snapshots.push(self.snapshot(v, item.pos)?);
                        }
                        self.leave(p, mark, true);
                        for (b, slot) in pattern.bindings.iter().zip(snapshots) {
                            self.define(
                                &b.name,
                                Binding {
                                    slot,
                                    mutable: *mutable,
                                    annotated: false,
                                },
                                module_scope,
                                b.pos,
                            )?;
                        }
                        continue;
                    }
                    let base = self.expr(expr)?;
                    self.pattern(pattern, base, *mutable, module_scope)?;
                }
                S::Define(param, mutable, expr) => {
                    let join = match &param.ty {
                        Type::Named(name) => Some(self.annotation(name, p)?),
                        Type::Dynamic if module_scope => self
                            .module
                            .and_then(|(prepared, m)| prepared.global_record(m, &param.name)),
                        _ => None,
                    };
                    let mut slot = if let Some(id) = join
                        && matches!(expr.kind, E::Choose(..))
                    {
                        self.typed_expr(expr, Kind::Record(id))?
                    } else if matches!(param.ty, Type::Array(..) | Type::DynArray(_))
                        && matches!(expr.kind, E::Choose(..))
                    {
                        self.typed_expr(expr, self.declared_kind(&param.ty, p)?)?
                    } else if let E::Array(items) = &expr.kind {
                        let expected = if param.ty == Type::Dynamic {
                            None
                        } else {
                            Some(self.declared_kind(&param.ty, p)?)
                        };
                        self.literal(expected, items, expr.pos)?
                    } else {
                        self.expr_with_tail(expr, None)?
                    };
                    if matches!(param.ty, Type::Array(..) | Type::DynArray(_)) {
                        slot.expect(self.declared_kind(&param.ty, p)?, p)?;
                    } else if let Type::Named(name) = &param.ty {
                        let ty = Kind::Record(self.annotation(name, p)?);
                        let checked = self.convert(slot, ty, p)?;
                        if *mutable {
                            slot = checked;
                        }
                    } else if param.ty != Type::Dynamic {
                        slot = self.convert(slot, kind(&param.ty, p)?, p)?;
                    }
                    // Expressions other than a bare name already produce a fresh
                    // temporary. Never share storage with a writable binding.
                    if let E::Name(name) = &expr.kind
                        && self.locals.contains_key(name)
                        && (slot.1.scoped() || *mutable || self.binding(name, expr.pos)?.mutable)
                    {
                        slot = self.snapshot(slot, p)?;
                    }
                    self.define(
                        &param.name,
                        Binding {
                            slot,
                            mutable: *mutable,
                            annotated: param.ty != Type::Dynamic,
                        },
                        module_scope,
                        p,
                    )?;
                }
                S::Assign(name, expr) if !self.locals.contains_key(name) => {
                    self.assign_global(name, expr, p)?
                }
                S::Assign(name, expr) => {
                    let target = self.binding(name, p)?;
                    if !target.mutable {
                        return Err(p.error(format!("cannot assign to const '{name}'")));
                    }
                    if self.module.is_none() && target.slot.1.fixed_len().is_some() {
                        return Err(p.error("unsupported JX backend fixed array rebinding"));
                    }
                    let mark = self.pending;
                    // An inferred dynamic array argument is not a declaration
                    // constraint on the next value assigned to that name.
                    let value = if target.annotated && target.slot.1.array() {
                        self.typed_expr(expr, target.slot.1)?
                    } else {
                        self.expr(expr)?
                    };
                    let value = if target.annotated {
                        self.convert(value, target.slot.1, p)?
                    } else {
                        value.expect(target.slot.1, expr.pos)?
                    };
                    self.emit(p, Op::Copy(target.slot, value));
                    self.leave(p, mark, true);
                }
                S::AssignProperty {
                    target,
                    name,
                    access_pos,
                    rhs,
                    update,
                } => self.set_field(target, name, *access_pos, rhs, *update)?,
                S::AssignIndex {
                    target,
                    index,
                    rhs,
                    update,
                } => {
                    let mark = self.pending;
                    let array = self.array(target)?;
                    let index = self.expr(index)?.expect(Kind::Int, index.pos)?;
                    let element = array.1.element().unwrap();
                    let value = if let Some(update) = update {
                        // Check and snapshot the old element before RHS effects.
                        // The final store must reload the descriptor and check again.
                        let old = self.slot(element, update.index_pos)?;
                        self.emit(update.index_pos, Op::Index(old, array, index));
                        let right = self.expr(rhs)?.expect(element, rhs.pos)?;
                        if binary_kind(update.op) != Some(Kind::Int)
                            || (element != Kind::Int
                                && !(element == Kind::Text && update.op == "+"))
                        {
                            return Err(update.op_pos.error("unsupported JX backend array update"));
                        }
                        let dst = self.slot(element, update.op_pos)?;
                        self.emit(update.op_pos, Op::Binary(dst, update.op, old, right));
                        dst
                    } else if array.1.fixed_len().is_some()
                        && element.has_nested_dynamic()
                        && !self.constrained_target(target)
                    {
                        let value = self.expr(rhs)?;
                        if value.1 != element {
                            return Err(p.error("strict AOT cannot prove the nested array constraint; add an explicit array type"));
                        }
                        value
                    } else {
                        self.typed_expr(rhs, element)?
                    };
                    self.emit(p, Op::Store(array, index, value));
                    self.leave(p, mark, true);
                }
                S::Evaluate(expr) => {
                    let mark = self.pending;
                    // This is the only context that can discard Unit. Nested
                    // arguments still pass through the ordinary value check.
                    let v = self.expression(expr, None)?;
                    self.leave(p, mark, true);
                    if v.1.scoped() && !matches!(expr.kind, E::Name(_)) {
                        self.scope_drop(v, p, true);
                    }
                    self.leave(p, mark, true);
                }
                S::ForIn {
                    source,
                    end: None,
                    indexed,
                    body,
                } => self.iterate(p, source, *indexed, body)?,
                S::ForIn {
                    source,
                    end: Some(end),
                    indexed,
                    body,
                } => {
                    self.range(p, source, end, *indexed, body)?;
                }
                S::While(test, body) => {
                    let head = self.f.ops.len();
                    let exit = self.condition(test)?;
                    let breaks = self.loop_body(body)?;
                    self.finish_loop(p, head, exit, breaks);
                }
                S::DoWhile(test, body) => {
                    let head = self.f.ops.len();
                    let breaks = self.loop_body(body)?;
                    let exit = self.condition(test)?;
                    self.finish_loop(p, head, exit, breaks);
                }
                S::For {
                    init,
                    test,
                    step,
                    body,
                } => {
                    let outer = self.locals.clone();
                    let mark = self.pending;
                    if let Some(init) = init.as_deref() {
                        self.statements(std::slice::from_ref(init), false)?;
                    }
                    let head = self.f.ops.len();
                    let exit = self.condition(test)?;
                    let breaks = self.loop_body(body)?;
                    if let Some(step) = step.as_deref() {
                        self.statements(std::slice::from_ref(step), false)?;
                    }
                    self.finish_loop(p, head, exit, breaks);
                    self.leave(p, mark, true);
                    self.locals = outer;
                }
                S::Break | S::Continue => {
                    let index = self
                        .loops
                        .iter()
                        .rposition(|target| !target.switch || matches!(stmt.kind, S::Break))
                        .ok_or_else(|| p.error("jump outside loop"))?;
                    self.leave(p, self.loops[index].pending, false);
                    let jump = self.emit(p, Op::Jump(0));
                    let target = &mut self.loops[index];
                    if matches!(stmt.kind, S::Break) {
                        target.breaks.push(jump);
                    } else {
                        target.continues.push(jump);
                    }
                }
                S::Return(e)
                    if self.f.result == Some(Kind::Unit)
                        && matches!(e.kind, E::Literal(Value::Undefined)) =>
                {
                    self.leave(p, 0, false);
                    let unit = self.imm(p, Kind::Unit, 0)?;
                    self.emit(p, Op::Return(unit));
                }
                S::Return(e) => self.tail(p, e)?,
                S::Defer { on_error, call } => self.defer(call, *on_error)?,
                S::Print(args) => {
                    let mark = self.pending;
                    let values = args
                        .iter()
                        .map(|arg| {
                            let value = self.expr(arg)?;
                            if !value.1.printable() {
                                return Err(arg.pos.error("unsupported JX backend print type"));
                            }
                            Ok(value)
                        })
                        .collect::<Result<_>>()?;
                    self.emit(p, Op::Print(values));
                    self.leave(p, mark, true);
                }
                S::Switch(value, arms) => self.switch(p, value, arms)?,
                S::Block(stmts) => self.block(stmts)?,
                S::If(cond, yes, no) => {
                    let test = self.expr(cond)?.expect(Kind::Bool, p)?;
                    let other = self.emit(p, Op::Unless(test, 0));
                    self.block(yes)?;
                    let end = self.emit(p, Op::Jump(0));
                    self.bind(other);
                    self.block(no)?;
                    self.bind(end);
                }
                S::Function(..) | S::StructDecl(..) if self.current.is_none() => (),
                _ => return Err(p.error("unsupported JX backend statement")),
            }
        }
        Ok(())
    }
}

fn lower<'a>(
    resolve: &'a Resolver<'a>,
    sig: &'a Signature,
    params: &[Param],
    body: &[Stmt],
    pos: Pos,
    module: Option<(&'a crate::native::Prepared<'a>, usize)>,
) -> Result<Function> {
    let mut lower = Lower::new(resolve, Some(sig), module);
    lower.parameters(params, sig, pos)?;
    lower.f.result = Some(sig.result);
    lower.block(body)?;
    if sig.result == Kind::Unit {
        let unit = lower.imm(pos, Kind::Unit, 0)?;
        lower.emit(pos, Op::Return(unit));
        return Ok(lower.f);
    }
    if !crate::syntax::returns_on_all_paths(body)
        || !lower
            .f
            .ops
            .iter()
            .any(|(_, op)| matches!(op, Op::Return(_) | Op::Call(None, ..) | Op::TailView(..)))
    {
        return Err(pos.error("JX backend requires a return on every path"));
    }
    Ok(lower.f)
}

pub(super) struct Candidate {
    pub args: Vec<Kind>,
    pub result: Kind,
    // The entry comes first. Original module IDs remain stable for relocations.
    pub group: Vec<(usize, Rc<Function>)>,
}

// A tail-only cycle with no value exit is not a valid scalar function. Normal
// recursion is bounded at runtime; a tail edge reuses the current frame.
fn missing_exit<'a>(
    functions: impl Iterator<Item = (usize, &'a Function)> + Clone,
) -> Option<usize> {
    let mut exits = HashSet::new();
    loop {
        let before = exits.len();
        let mut pending = None;
        for (id, f) in functions.clone() {
            if exits.contains(&id) {
                continue;
            }
            if f.ops.iter().any(|(_, op)| match op {
                Op::Return(_) => true,
                Op::Call(None, target, _) | Op::TailView(_, _, target, _) => exits.contains(target),
                Op::Route(arms) => arms.iter().any(|(_, target)| exits.contains(target)),
                _ => false,
            }) {
                exits.insert(id);
            } else {
                pending.get_or_insert(id);
            }
        }
        if pending.is_none() || before == exits.len() {
            return pending;
        }
    }
}

// Resolve only definitions from this immutable module. A rejected callee
// disqualifies its callers, not unrelated functions, and never becomes a VM
// callback from RX code. Lower each body once, including forward references.
pub(super) fn candidates(body: &[Stmt], abi: Convention) -> Vec<(String, Candidate)> {
    let mut symbols = HashMap::new();
    for (id, stmt) in body.iter().enumerate() {
        if let S::Function(name, params, result, _) = &stmt.kind
            && !name.starts_with('#')
            // The VM entry ABI carries four arguments and no omission mask.
            && params.len() <= abi.registers.len() && Param::required_count(params) == params.len()
            && let Ok(sig) = signature(abi, id, params, params.iter().map(|p| &p.ty), Some(result), stmt.pos)
            // VM references are not native pool offsets or ELF descriptors.
            && sig.args.iter().chain([&sig.result]).all(|ty| matches!(ty, Kind::Int | Kind::Bool | Kind::Float))
        {
            symbols.insert(name.clone(), sig);
        }
    }
    let mut lowered = HashMap::new();
    for sig in symbols.values() {
        let stmt = &body[sig.index];
        let S::Function(_, params, _, inner) = &stmt.kind else {
            unreachable!()
        };
        // JIT cannot rule out a non-scalar or imported binding named String.
        if let Ok(f) = lower(&|n, _| symbols.get(n), sig, params, inner, stmt.pos, None)
            && !f
                .ops
                .iter()
                .any(|(_, op)| op.allocates() || matches!(op, Op::Print(_) | Op::Defer { .. }))
        {
            lowered.insert(sig.index, Rc::new(f));
        }
    }
    body.iter()
        .filter_map(|stmt| {
            let S::Function(name, ..) = &stmt.kind else {
                return None;
            };
            let sig = symbols.get(name)?;
            let mut group = Vec::new();
            let mut pending = vec![sig.index];
            let mut seen = HashSet::from([sig.index]);
            while let Some(id) = pending.pop() {
                let f = lowered.get(&id)?;
                for (_, op) in &f.ops {
                    if let Op::Call(_, target, _) = op
                        && seen.insert(*target)
                    {
                        if seen.len() > 64 {
                            return None;
                        }
                        pending.push(*target);
                    }
                }
                group.push((id, Rc::clone(f)));
            }
            if missing_exit(group.iter().map(|(id, f)| (*id, f.as_ref()))).is_some() {
                return None;
            }
            Some((
                name.clone(),
                Candidate {
                    args: sig.args.clone(),
                    result: sig.result,
                    group,
                },
            ))
        })
        .collect()
}

pub(super) struct DisplayLayout {
    pub name: String,
    pub fields: Vec<(String, Kind)>,
}

pub(super) struct Program<'a> {
    pub entry: Option<usize>,
    pub displays: std::collections::BTreeMap<usize, DisplayLayout>,
    pub functions: Vec<Function>,
    pub sources: Vec<&'a str>,
    pub initializers: usize,
}

pub(super) fn program(graph: &ModuleGraph, abi: Convention) -> ModuleResult<Program<'_>> {
    program_with_entry(graph, abi, None)
}

pub(super) fn program_with_entry<'a>(
    graph: &'a ModuleGraph,
    abi: Convention,
    name: Option<&str>,
) -> ModuleResult<Program<'a>> {
    let prepared = crate::native::prepare_machine(graph)?;
    let initializers = graph.modules.len();
    let mut signatures = HashMap::new();
    let mut sources = Vec::new();
    let mut functions = Vec::new();
    let mut next_index = initializers;
    // Reserve a separate initializer frame for each module in DFS postorder.
    // Specialization IDs in the front end can be sparse (templates have no code).
    for instance in prepared.instances() {
        let source = &graph.modules[instance.module].source;
        // Constructors and method specializations are separate instances.
        // A legal 64-level class chain can need more than 64 entries. Unlike
        // the JIT this image is not subject to the per-entry RX cache budget.
        if signatures.len() >= MAX_FUNCTIONS {
            return Err(ModuleError::new(
                source,
                instance
                    .pos
                    .error(format!("JX backend: at most {MAX_FUNCTIONS} functions")),
            ));
        }
        let mut sig = signature(
            abi,
            next_index,
            instance.params,
            instance.inputs.iter(),
            (!instance.unit).then_some(instance.result),
            instance.pos,
        )
        .map_err(|e| ModuleError::new(source, e))?;
        // Keep wide declarations visible for name resolution and validation.
        // Direct, deferred and virtual calls must reject them before emission.
        if sig.layout.is_some() {
            next_index += 1;
        }
        sig.inferred_result = instance.inferred_result;
        sig.instance = Some(instance.id);
        signatures.insert(instance.id, sig);
    }
    let route_base = next_index;
    let mut routes = Vec::new();
    for route in prepared.routes() {
        let source = graph.modules[route.module].source.as_str();
        let id = route.id;
        let mut adapters = Vec::new();
        let (sig, f) = records::route(
            abi,
            route,
            &signatures,
            route_base + routes.len(),
            &prepared,
            &mut adapters,
        )
        .map_err(|e| ModuleError::new(source, e))?;
        signatures.insert(id, sig);
        routes.push((source, f));
        routes.extend(adapters.into_iter().map(|f| (source, f)));
    }
    let target = |module, caller, name: &str, expr: &Expr| {
        let id = prepared.direct_target(module, caller, name, expr)?;
        signatures.get(&id)
    };
    for (module, m) in graph.modules.iter().enumerate() {
        let resolve = |name: &str, e: &Expr| target(module, None, name, e);
        let mut main = Lower::new(&resolve, None, Some((&prepared, module)));
        main.statements(&m.body, true)
            .map_err(|e| ModuleError::new(&m.source, e))?;
        if let Some(last) = m.body.last() {
            main.leave(last.pos, 0, true);
        }
        functions.push(main.f);
        sources.push(m.source.as_str());
    }
    for instance in prepared.instances() {
        let source = graph.modules[instance.module].source.as_str();
        let resolve = |name: &str, e: &Expr| target(instance.module, Some(instance.id), name, e);
        let sig = &signatures[&instance.id];
        let function = lower(
            &resolve,
            sig,
            instance.params,
            instance.body,
            instance.pos,
            Some((&prepared, instance.module)),
        )
        .map_err(|e| ModuleError::new(source, e))?;
        if sig.layout.is_some() {
            debug_assert_eq!(sig.index, functions.len());
            functions.push(function);
            sources.push(source);
        }
    }
    for (source, f) in routes {
        sources.push(source);
        functions.push(f);
    }
    let mut displays = std::collections::BTreeMap::new();
    for (f, source) in functions.iter().zip(&sources) {
        for (pos, op) in &f.ops {
            records::verify(&prepared, *pos, op).map_err(|e| ModuleError::new(source, e))?;
            if let Op::Record(Slot(_, Kind::Record(id)), values) = op {
                displays.entry(id.0).or_insert_with(|| {
                    let def = prepared.record_fields(*id).expect("verified record");
                    DisplayLayout {
                        name: def.name.clone(),
                        fields: def
                            .field_names()
                            .iter()
                            .cloned()
                            .zip(values.iter().map(|s| s.1))
                            .collect(),
                    }
                });
            }
        }
    }
    if let Some(id) = missing_exit(functions.iter().enumerate().skip(initializers)) {
        let pos = functions[id]
            .ops
            .iter()
            .find(|(_, op)| matches!(op, Op::Call(None, ..) | Op::TailView(..) | Op::Route(_)))
            .unwrap()
            .0;
        return Err(ModuleError::new(
            sources[id],
            pos.error("JX backend: tail call cycle without a value exit"),
        ));
    }
    let entry = name
        .and_then(|name| prepared.local_function(initializers - 1, name))
        .and_then(|id| signatures.get(&id))
        .filter(|sig| sig.layout.is_some() && sig.required == sig.args.len())
        .map(|sig| sig.index);
    Ok(Program {
        entry,
        displays,
        functions,
        sources,
        initializers,
    })
}
