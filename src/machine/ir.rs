//! Typed IR. A Slot identifies a virtual value or binding within one
//! invocation. It has no physical offset until the target lays out the frame.
//! A loop backedge cannot initialize a slot on its first trip.
use super::abi::{CallLayout, Convention};
use crate::lexer::{Pos, Result};
use crate::module::{ModuleError, ModuleGraph, ModuleResult};
use crate::native::LiteralContext;
use crate::stdlib::Builtin;
use crate::syntax::{Expr, Expression as E, Param, Statement as S, Stmt};
use crate::value::{Type, Unsigned, Value};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
mod arguments;
mod arrays;
mod bindings;
pub(super) mod bounds;
pub(super) mod cfg;
mod confirm;
mod dynamic_numbers;
mod dynamic_reads;
mod dynamic_writes;
mod effects;
mod objects;
pub(super) mod proof;
pub(super) use effects::Write;
pub(super) mod liveness;
mod loans;
mod records;
use arguments::Mode;
use dynamic_writes::Place;

// Maximum number of physical words. Standalone IR ids are virtual and
// checked against the byte budget only after storage assignment.
pub(super) const MAX_SLOTS: usize = super::STANDALONE_FRAME_LIMIT as usize / 4;
// An index within a staged batch fits exactly in a byte.
pub(super) const BATCH: usize = u8::MAX as usize + 1;
// Bound candidate analysis and definite-assignment bitsets independently of
// the physical JIT frame. Inline elements are storage, not virtual values.
const JIT_MAX_SLOTS: usize = 256;
const MAX_FUNCTIONS: usize = 65_536;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Kind {
    Int,
    Long,
    ULong, // u64: the same register and storage as i64, unsigned operations
    Float,
    Bool,
    Buffer,
    Lease,
    LeaseChoice, // tagged lease or fixed lease array, always lexically scoped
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
    Object,               // shared mutable dictionary
    Pattern,              // private box layout, never a slot or an array element
    Variant,              // immutable boxed payload; zero denotes null
    Seq(arrays::ArrayId), // arbitrary fixed/dynamic nested container layout
}

impl Kind {
    pub(super) fn wide(self) -> bool {
        matches!(self, Self::Long | Self::ULong | Self::Float)
    }

    // Join a conditional at the requested nominal type before either
    // concrete arm can fix the layout of its sibling.
    fn record_choice(self, e: &Expr) -> bool {
        matches!(self, Self::Record(_)) && matches!(e.kind, E::Choose(..))
    }

    pub(super) fn batch_element(self) -> Option<Self> {
        let Self::Batch { layout, .. } = self else {
            return None;
        };
        Some(arrays::desc(layout).element)
    }

    // Never shorten a resource's lifetime (including via a container).
    // Scoped record roots are pinned by cleanup uses in liveness analysis.
    pub(super) fn reusable(mut self) -> bool {
        while let Some(element) = self.element() {
            self = element;
        }
        matches!(
            self,
            Self::Int
                | Self::Long
                | Self::ULong
                | Self::Bool
                | Self::Float
                | Self::Text
                | Self::Record(_)
                | Self::Object
                | Self::Variant
        )
    }

    fn stageable(self) -> bool {
        !self.wide() && self.reusable()
    }

    pub(super) fn managed(self) -> bool {
        matches!(
            self,
            Self::Text
                | Self::Object
                | Self::Variant
                | Self::Record(_)
                | Self::Buffer
                | Self::Lease
                | Self::LeaseChoice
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
    // An inferred fixed shape does not impose a scalar constraint on a
    // replacement row. Stop at dynamic arrays, which have their own contract.
    fn fixed_leaf(mut self) -> Self {
        while self.fixed_len().is_some() {
            self = self.element().unwrap();
        }
        self
    }
    fn lease_result(self) -> bool {
        self == Self::LeaseChoice || self.array() && self.fixed_leaf() == Self::Lease
    }
    pub(super) fn fixed_numeric_array(self) -> bool {
        self.fixed_len().is_some()
            && matches!(
                self.fixed_leaf(),
                Self::Int | Self::Long | Self::ULong | Self::Float
            )
    }
    pub(super) fn record_leaf(mut self) -> Option<crate::value::StructId> {
        while let Some(element) = self.element() {
            self = element;
        }
        match self {
            Self::Record(id) => Some(id),
            _ => None,
        }
    }
    fn can_box(self, prepared: &crate::native::Prepared<'_>) -> bool {
        self.reusable()
            && !self.scoped()
            && !self
                .record_leaf()
                .is_some_and(|id| prepared.scoped_record(id))
    }
    // Layout-independent cases. Lower::scoped also checks nominal fields.
    fn scoped(self) -> bool {
        match self {
            Self::Lease | Self::LeaseChoice | Self::Endpoint => true,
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
            Self::Record(_) | Self::Object | Self::Variant => true,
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
                    | Self::Long
                    | Self::ULong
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

fn long_kind(op: &str) -> Option<Kind> {
    match op {
        "min" | "max" => Some(Kind::Long),
        "#range_index" => None,
        _ => binary_kind(op).map(|k| if k == Kind::Int { Kind::Long } else { k }),
    }
}

// A non-negative integer literal: next to a u64 it becomes a u64.
fn unsigned_literal(e: &Expr) -> Option<u64> {
    match e.kind {
        E::Literal(Value::Int(n @ 0..)) => Some(n as u64),
        E::Literal(Value::Long(n @ 0..)) => Some(n as u64),
        _ => None,
    }
}

// u64 has no division: `/` produces an f64 and needs a conversion.
fn unsigned_kind(op: &str) -> Option<Kind> {
    long_kind(op).map(|k| if k == Kind::Long { Kind::ULong } else { k })
}

fn kind(t: &Type, pos: Pos) -> Result<Kind> {
    match t {
        Type::Nullable(_) => Ok(Kind::Variant),
        Type::I32 => Ok(Kind::Int),
        Type::I64 => Ok(Kind::Long),
        Type::U64 => Ok(Kind::ULong),
        Type::Number => Ok(Kind::Float),
        Type::Bool => Ok(Kind::Bool),
        Type::String => Ok(Kind::Text),
        Type::Buffer => Ok(Kind::Buffer),
        Type::Lease => Ok(Kind::Lease),
        Type::TaskSlot => Ok(Kind::Endpoint),
        Type::Ticket => Ok(Kind::Ticket),
        Type::Process => Err(pos.error("process handle requires the VM")),
        Type::Socket => Err(pos.error("std.net requires the VM")),
        Type::Regex => Err(pos.error("std.regex requires the VM")),
        Type::Device => Err(pos.error("std.device requires the VM")),
        Type::Work => Ok(Kind::Work),
        Type::Kernel => Ok(Kind::Kernel),
        Type::Struct(id) => Ok(Kind::Record(*id)),
        Type::Named(name) if name == "#object" => Ok(Kind::Object),
        Type::Named(name) if name == "#variant" => Ok(Kind::Variant),
        Type::Named(name) if name == "#leaseChoice" => Ok(Kind::LeaseChoice),
        Type::DynArray(elem) => arrays::container(kind(elem, pos)?, None, pos),
        Type::Array(elem, n) => arrays::container(kind(elem, pos)?, Some(*n), pos),
        _ => Err(pos.error("JX backend requires i32, f64, bool, string or i32[]")),
    }
}

/// Which literals an expression's context widens: an i64 context widens
/// every integer literal; a u64 context only the non-negative ones, and only
/// through operators and conditionals, like the VM.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wide {
    No,
    Long,
    Unsigned,
}

impl Wide {
    fn of(ty: Kind, declared: bool) -> Self {
        match ty {
            Kind::Long if declared => Self::Long,
            Kind::ULong if declared => Self::Unsigned,
            _ => Self::No,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Slot(pub usize, pub Kind);
impl Slot {
    fn expect(self, ty: Kind, pos: Pos) -> Result<Self> {
        if self.1 == ty {
            Ok(self)
        } else {
            if let (Some(expected), Some(actual)) = (ty.fixed_len(), self.1.fixed_len())
                && expected != actual
                && ty.element() == self.1.element()
            {
                return Err(pos.error(format!("expected array of length {expected}, got {actual}")));
            }
            let record_dyn = |k: Kind| k.dynamic() && matches!(k.element(), Some(Kind::Record(_)));
            if matches!((ty, self.1), (Kind::Record(_), Kind::Record(_)))
                || (record_dyn(ty) && record_dyn(self.1))
            {
                return Err(pos.error("JX backend: expected matching struct type; distinct declarations cannot share a layout"));
            }
            let name = |k: Kind| match k {
                Kind::Int => "i32",
                Kind::Long => "i64",
                Kind::ULong => "u64",
                Kind::Float => "f64",
                Kind::Bool => "bool",
                Kind::Text => "string",
                Kind::Buffer => "buffer",
                Kind::Lease => "buffer lease",
                Kind::LeaseChoice => "lease or lease array",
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
                Kind::Object => "object",
                Kind::Pattern => "regex",
                Kind::Variant => "dynamic property",
                Kind::Seq(_) => match (k.element().unwrap(), k.fixed_len().is_some()) {
                    (Kind::Text, false) => "string[]",
                    (Kind::Bool, false) => "bool[]",
                    (Kind::Bool, true) => "fixed bool array",
                    (Kind::Float, false) => "f64[]",
                    (Kind::Float, true) => "fixed f64 array",
                    (Kind::Long, false) => "i64[]",
                    (Kind::Long, true) => "fixed i64 array",
                    (Kind::ULong, false) => "u64[]",
                    (Kind::ULong, true) => "fixed u64 array",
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

pub(super) fn service_array(numeric: bool, pos: Pos) -> Result<Kind> {
    arrays::container(if numeric { Kind::Float } else { Kind::Variant }, None, pos)
}

fn builtin_result(b: Builtin, pos: Pos) -> Result<Kind> {
    let ty = b.signature().1;
    if matches!(b, Builtin::Numeric(_) | Builtin::Regex(_) | Builtin::Tui(_))
        && matches!(ty, Type::Dynamic | Type::Regex)
    {
        return Ok(Kind::Variant);
    }
    kind(&ty, pos)
}

pub(super) fn supported_builtin(b: Builtin) -> bool {
    use Builtin::*;
    #[cfg(feature = "c-abi-probe")]
    if matches!(b, ProbeMix | ProbeSum) {
        return true;
    }
    matches!(
        b,
        DeepEqual
            | Tui(_)
            | Numeric(_)
            | Regex(_)
            | MakeDir
            | RemoveDir
            | ReadDir
            | CurrentDir
            | GetEnv
            | UnixMillis
            | MonotonicNanos
            | SecureI32
            | ProcessId
            | RunProcess
            | ReadText
            | WriteTextNew
            | JoinPath
            | ReadStdin
            | WriteStdout
            | WriteStderr
            | ArgCount
            | Arg
            | SetExitCode
            | Min
            | Max
            | IsEven
            | IsOdd
            | Abs
            | AbsI64
            | AbsF64
            | Clamp
            | ClampI64
            | ClampF64
            | IsNaN
            | IsFinite
            | IsInfinite
            | IsNormal
            | IsSubnormal
            | IsNegativeZero
            | Floor
            | Ceil
            | Trunc
            | Round
            | Sqrt
            | Elementary(_)
            | IsAscii
            | ByteLength
            | ByteAt
            | Utf8Length
            | Utf8ByteAt
            | Utf8Char
            | HashString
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

// Literal values have no lifetime in the frame. Computed values still
// need a home until all children succeed.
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
    Long(Slot, i64),
    Float(Slot, f64),
    Cast(Slot, Slot),               // numeric conversion to or from i64
    Unsigned(Slot, Slot, Unsigned), // checked range with a signed carrier
    Widen(Slot, Slot),
    Narrow(Slot, Slot),
    Negate(Slot, Slot),
    Text(Slot, Rc<str>),
    Stringify(Slot, Slot),
    JsonParse(Slot, Slot, Kind, Pos),
    JsonGet(Slot, Slot, Slot),
    JsonSet(Slot, Slot, Slot),
    JsonStringify(Slot, Slot),
    Slice(Slot, Slot, Slot, Option<Slot>), // missing end means index
    Find(Slot, Slot, Slot),
    Length(Slot, Slot),
    ByteLength(Slot, Slot),
    Global(Slot, usize, Rc<str>),
    SetGlobal(usize, Slot, Option<Rc<str>>), // no name on first initialization
    Record(Slot, Vec<Slot>),
    Object(Slot),
    Get(Slot, Slot, Rc<str>),
    Has(Slot, Slot, Slot),
    ObjectRest(Slot, Slot, Vec<String>),
    ObjectSpread(Slot, Slot),
    Set(Slot, Rc<str>, Slot),
    BoxValue(Slot, Slot),
    Unbox(Slot, Slot),
    Is(Slot, Slot, Kind),
    View(Slot, Slot),
    FixedSpread(Slot, Slot), // checked length, private builder cannot escape
    Route(Vec<(crate::value::StructId, usize)>),
    // Logical field index until record verification resolves it to a word offset.
    Field(Slot, Slot, usize),
    SetField(Slot, usize, Slot),
    Stage(Slot, Vec<Slot>),
    Pack(Slot, Vec<PackItem>),
    Fixed(Slot, Vec<Slot>),
    Push(Slot, Slot, Slot),
    Pop(Slot, Slot),
    Index(Slot, Slot, Slot),
    ConstrainArray(Slot),         // source annotation on a shared fixed array
    Constrained(Slot, Slot),      // whether such an annotation applies
    CheckStore(Slot, Slot, Slot), // bounds and boxed element before conversion
    Store(Slot, Slot, Slot),
    Copy(Slot, Slot),
    Binary(Slot, &'static str, Slot, Slot),
    Require(Slot, Rc<str>),
    CheckDepth,
    Drop(Slot),      // lexical release, including exceptional exits
    Temporary(Slot), // a call can take this operand instead of retaining it
    DeferBuiltin(Slot, Builtin, Vec<Slot>, bool),
    Protect(usize),
    Caught(Slot),
    Throw(Slot),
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
        self.verify_slots(self.slots.len(), |i| self.slots[i])
    }

    fn verify_slots(
        &self,
        slots: usize,
        kind_at: impl Fn(usize) -> Kind,
    ) -> std::result::Result<(), &'static str> {
        if self.params > slots {
            return Err("invalid IR frame");
        }
        let count = self.ops.len() + 1;
        if slots > 256 {
            let mut table: Vec<Option<Vec<u64>>> = vec![None; count];
            return self.verify_edges(&mut table, slots, kind_at);
        }
        // Avoid a syscall for small functions. Larger control-flow tables have
        // a bounded lifetime and are released before we allocate executable code.
        if count <= 32 {
            return self.verify_edges::<[u64; 4]>(&mut [None; 32][..count], slots, kind_at);
        }
        super::memory::with_scratch(count, None, |table: &mut [Incoming]| {
            self.verify_edges(table, slots, kind_at)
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
            Op::Object(Slot(_, Kind::Object)) => (),
            Op::Get(Slot(_, Kind::Variant), Slot(_, Kind::Object), _) => (),
            Op::Has(Slot(_, Kind::Bool), Slot(_, Kind::Object), Slot(_, Kind::Text)) => (),
            Op::ObjectRest(Slot(_, Kind::Object), Slot(_, Kind::Object), _)
            | Op::ObjectSpread(Slot(_, Kind::Object), Slot(_, Kind::Object)) => (),
            Op::Set(Slot(_, Kind::Object), _, Slot(_, Kind::Variant)) => (),
            Op::BoxValue(Slot(_, Kind::Variant), s) | Op::Unbox(s, Slot(_, Kind::Variant))
                if s.1 != Kind::Variant && s.1.reusable() => {}
            Op::Is(Slot(_, Kind::Bool), Slot(_, Kind::Variant), ty)
                if *ty != Kind::Variant && ty.reusable() => {}
            Op::BoxValue(Slot(_, Kind::LeaseChoice), s)
            | Op::Unbox(s, Slot(_, Kind::LeaseChoice))
                if s.1.fixed_leaf() == Kind::Lease => {}
            Op::Is(Slot(_, Kind::Bool), Slot(_, Kind::LeaseChoice), ty)
                if ty.fixed_leaf() == Kind::Lease => {}
            Op::Object(..)
            | Op::Get(..)
            | Op::Has(..)
            | Op::ObjectSpread(..)
            | Op::ObjectRest(..)
            | Op::Set(..)
            | Op::BoxValue(..)
            | Op::Unbox(..)
            | Op::Is(..) => {
                return Err("invalid IR dynamic object operation");
            }
            Op::Imm(Slot(_, Kind::Unit | Kind::Variant), 0)
            | Op::Imm(Slot(_, Kind::Bool | Kind::Int), _)
            | Op::Text(Slot(_, Kind::Text), _)
            | Op::Long(Slot(_, Kind::Long | Kind::ULong), _)
            | Op::Float(Slot(_, Kind::Float), _) => (),
            Op::Imm(..) | Op::Long(..) | Op::Float(..) | Op::Text(..) => {
                return Err("invalid IR literal");
            }
            Op::Cast(dst, src) => {
                if !matches!(
                    (src.1, dst.1),
                    (Kind::Long, Kind::Int | Kind::Float)
                        | (Kind::Int | Kind::Float, Kind::Long)
                        | (Kind::ULong, Kind::Int | Kind::Long | Kind::Float)
                        | (Kind::Int | Kind::Long | Kind::Float, Kind::ULong)
                ) {
                    return Err("invalid IR i64 conversion");
                }
            }
            Op::Narrow(dst, src) => {
                if src.1 != Kind::Float || dst.1 != Kind::Int {
                    return Err("invalid IR narrowing");
                }
            }
            Op::Unsigned(dst, src, width) => {
                if !matches!(src.1, Kind::Int | Kind::Long | Kind::ULong | Kind::Float)
                    || kind(&width.carrier(), pos).ok() != Some(dst.1)
                {
                    return Err("invalid IR unsigned conversion");
                }
            }
            Op::Negate(dst, src) => {
                if src.1 != dst.1 || !src.1.wide() {
                    return Err("invalid IR negation");
                }
            }
            Op::Widen(dst, src) => {
                if src.1 != Kind::Int || dst.1 != Kind::Float {
                    return Err("invalid IR float conversion");
                }
            }
            Op::Builtin(dst, builtin, args) | Op::DeferBuiltin(dst, builtin, args, _) => {
                let (inputs, _) = builtin.signature();
                if !supported_builtin(*builtin)
                    || inputs.len() != args.len()
                    || builtin_result(*builtin, pos).ok() != Some(dst.1)
                {
                    return Err("invalid IR builtin");
                }
                for (&arg, input) in args.iter().zip(inputs) {
                    let valid = if *input == Type::Dynamic
                        || matches!(
                            builtin,
                            Builtin::Numeric(_) | Builtin::Regex(_) | Builtin::Tui(_)
                        ) {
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
            Op::JsonParse(dst, src, array, _) => {
                if src.1 != Kind::Text
                    || !(dst.1 == Kind::Variant
                        || matches!(dst.1, Kind::Record(_))
                        || dst.1.array())
                    || array.element() != Some(Kind::Variant)
                    || !array.dynamic()
                {
                    return Err("invalid IR JSON reader");
                }
            }
            Op::JsonGet(Slot(_, Kind::Variant), Slot(_, Kind::Object), Slot(_, Kind::Text))
            | Op::JsonSet(Slot(_, Kind::Object), Slot(_, Kind::Text), Slot(_, Kind::Variant)) => (),
            Op::JsonGet(..) | Op::JsonSet(..) => return Err("invalid IR JSON key"),
            Op::JsonStringify(dst, src) => {
                if dst.1 != Kind::Text || !src.1.reusable() {
                    return Err("invalid IR JSON conversion");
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
                if dst.1.fixed_len().is_some_and(|n| n != values.len())
                    || !(element == Kind::Float
                        || matches!(dst.1, Kind::Fixed(_) | Kind::FixedText(_)))
                {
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
                // Capacity rounds up to a power of two in elements. Wide
                // elements must also fit the signed inline byte budget.
                let limit = if dst.1.element().is_some_and(Kind::wide) {
                    1 << 27
                } else {
                    1 << 29
                };
                if !dst.1.array()
                    || dst.1.fixed_len().is_some_and(|n| n != values.len())
                    || values.len() > limit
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
            Op::ConstrainArray(base) => {
                if !base.1.fixed_numeric_array() {
                    return Err("invalid IR fixed array constraint");
                }
            }
            Op::Constrained(dst, base) => {
                if dst.1 != Kind::Bool || !base.1.fixed_numeric_array() {
                    return Err("invalid IR fixed array test");
                }
            }
            Op::CheckStore(base, index, value) => {
                if !base.1.array() || index.1 != Kind::Int || value.1 != Kind::Variant {
                    return Err("invalid IR dynamic array write");
                }
            }
            Op::Store(base, index, value) => {
                if base.1.element() != Some(value.1) || index.1 != Kind::Int {
                    return Err("invalid IR array write");
                }
            }
            Op::ByteLength(dst, src) => {
                if src.1 != Kind::Text || dst.1 != Kind::Int {
                    return Err("invalid IR byte length");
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
            Op::FixedSpread(dst, src) => {
                if dst.1.fixed_len().is_none()
                    || !src.1.dynamic()
                    || dst.1.element() != src.1.element()
                {
                    return Err("invalid IR fixed spread");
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
                } else if a.1 == Kind::Long {
                    long_kind(op)
                } else if a.1 == Kind::ULong {
                    unsigned_kind(op)
                } else {
                    binary_kind(op)
                }
                .ok_or("invalid IR operator")?;
                let identity = matches!((a.1, b.1), (Kind::Record(_), Kind::Record(_)))
                    && matches!(*op, "==" | "!=");
                if (a.1 != b.1 && !identity)
                    || (!matches!(a.1, Kind::Int | Kind::Long | Kind::ULong | Kind::Float)
                        && !matches!(*op, "==" | "!=")
                        && result != Kind::Text)
                    || dst.1 != result
                {
                    return Err("invalid IR operands");
                }
            }
            Op::Protect(target) => {
                if !matches!(self.ops.get(*target), Some((_, Op::Caught(_)))) {
                    return Err("invalid IR catch target");
                }
            }
            Op::Caught(s) | Op::Throw(s) => {
                if s.1 != Kind::Text {
                    return Err("invalid IR exception payload");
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
                if !s.1.scoped() && s.1.record_leaf().is_none() {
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
        slots: usize,
        kind_at: impl Fn(usize) -> Kind,
    ) -> std::result::Result<(), &'static str> {
        let words = slots.div_ceil(64).max(1);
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
                if slot.0 >= slots || kind_at(slot.0) != slot.1 {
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
    rest: bool,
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
        // Exercise the real bitsets at the frame boundary without allocating
        // a second, multi-GiB table of identical slot types.
        let kind_at = |i| match i {
            0 => Kind::Bool,
            MAX_SLOTS => Kind::Float,
            _ => Kind::Int,
        };
        let mut f = Function {
            slots: vec![],
            params: 1,
            result: Some(Kind::Int),
            ops: vec![
                (pos, Op::Unless(flag, 3)),
                (pos, Op::Imm(value, 1)),
                (pos, Op::Jump(0)),
                (pos, Op::Return(value)),
            ],
        };
        assert_eq!(
            f.verify_slots(MAX_SLOTS, kind_at),
            Err("uninitialized IR slot")
        );
        f.ops.insert(0, (pos, Op::Imm(value, 0)));
        f.ops[1].1 = Op::Unless(flag, 4);
        f.ops[3].1 = Op::Jump(1);
        f.verify_slots(MAX_SLOTS, kind_at).unwrap();
        // The ELF byte limit applies after allocation.
        f.verify_slots(MAX_SLOTS + 1, kind_at).unwrap();
        assert_eq!(
            f.verify_slots(MAX_SLOTS - 1, kind_at),
            Err("invalid IR slot")
        );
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
        rest: params.last().is_some_and(|p| p.rest),
        layout: abi.layout(&args, required),
        index,
        instance: None,
        args,
        names: params.iter().map(|p| p.label().to_owned()).collect(),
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
    // A declaration or a proven immutable alias of a constrained array.
    constrained: bool,
    module_scope: bool,
}

#[derive(Default)]
struct LoopJumps {
    breaks: Vec<usize>,
    continues: Vec<usize>,
    switch: bool,
    pending: usize,
}

// Deferred packed calls capture a fixed prefix and one array. An adapter unpacks it
// at cleanup time and tail-calls the callee, including its omission masks.
type CleanupAdapters = Vec<(usize, Function)>;

struct Lower<'a> {
    adapters: CleanupAdapters,
    receiver: Option<Slot>,
    resolve: &'a Resolver<'a>,
    locals: HashMap<String, Option<Binding>>,
    current: Option<&'a Signature>,
    module: Option<(&'a crate::native::Prepared<'a>, usize)>,
    loops: Vec<LoopJumps>,
    pending: usize,
    protected: usize,
    drops: Vec<usize>,
    scoped_versions: Vec<(String, Slot)>,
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
            adapters: Vec::new(),
            receiver: None,
            locals: HashMap::new(),
            current,
            loops: Vec::new(),
            pending: 0,
            protected: 0,
            drops: Vec::new(),
            scoped_versions: Vec::new(),
            batch_blocks: 0,
            f: Function::default(),
        }
    }
    fn slot(&mut self, ty: Kind, pos: Pos) -> Result<Slot> {
        // The scalar JIT leaves u64 to the VM: the function stays interpreted.
        if self.module.is_none() && ty.fixed_leaf() == Kind::ULong {
            return Err(pos.error(crate::value::U64_BACKEND));
        }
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
            Op::Protect(to) | Op::Jump(to) | Op::Unless(_, to) => *to = end,
            _ => unreachable!("not a forward branch"),
        }
    }
    fn imm(&mut self, pos: Pos, ty: Kind, n: i32) -> Result<Slot> {
        let dst = self.slot(ty, pos)?;
        self.emit(pos, Op::Imm(dst, n));
        Ok(dst)
    }
    fn long(&mut self, pos: Pos, n: i64) -> Result<Slot> {
        let dst = self.slot(Kind::Long, pos)?;
        self.emit(pos, Op::Long(dst, n));
        Ok(dst)
    }
    // A u64 constant keeps its 64 bits in the i64 payload.
    fn ulong(&mut self, pos: Pos, n: u64) -> Result<Slot> {
        let dst = self.slot(Kind::ULong, pos)?;
        self.emit(pos, Op::Long(dst, n as i64));
        Ok(dst)
    }
    fn cast_long(&mut self, value: Slot, ty: Kind, pos: Pos) -> Result<Slot> {
        let dst = self.slot(ty, pos)?;
        self.emit(pos, Op::Cast(dst, value));
        Ok(dst)
    }
    fn numeric_cast(
        &mut self,
        name: &str,
        ty: Kind,
        args: &crate::syntax::CallArgs,
        pos: Pos,
    ) -> Result<Slot> {
        if !args.named.is_empty() {
            return Err(pos.error(format!("{name} does not accept named arguments")));
        }
        let [arg] = args.values.as_slice() else {
            return Err(pos.error(format!("{name} expects one argument")));
        };
        let src = self.expr(arg)?;
        if let Some(width) = Unsigned::parse(name) {
            return self.unsigned_cast(src, ty, width, pos);
        }
        if src.1 == Kind::Variant {
            self.dynamic_cast(src, ty, true, pos)
        } else if src.1 == ty {
            self.snapshot(src, pos)
        } else {
            self.cast_number(src, ty, pos)
        }
    }
    fn cast_number(&mut self, src: Slot, ty: Kind, pos: Pos) -> Result<Slot> {
        match (src.1, ty) {
            (Kind::Long, Kind::Int | Kind::Float)
            | (Kind::Float, Kind::Long)
            | (Kind::ULong, Kind::Int | Kind::Long | Kind::Float)
            | (Kind::Int | Kind::Long | Kind::Float, Kind::ULong) => self.cast_long(src, ty, pos),
            (Kind::Int | Kind::Long | Kind::Float, _) | (Kind::ULong, Kind::ULong) => {
                self.convert(src, ty, pos)
            }
            _ => Err(pos.error("numeric conversion expects a number")),
        }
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
    // A nullable scalar uses the same tagged representation as a dynamic
    // property. Convert the payload once and leave the null tag untouched.
    fn nullable(&mut self, value: Slot, ty: Kind, p: Pos) -> Result<Slot> {
        if value.1 == ty {
            return self.box_value(value, p);
        }
        let value = self.box_value(value, p)?;
        let result = self.imm(p, Kind::Variant, 0)?;
        let present = self.equality(p, "!=", value, result)?;
        let end = self.emit(p, Op::Unless(present, 0));
        let checked = self.convert(value, ty, p)?;
        let boxed = self.box_value(checked, p)?;
        self.emit(p, Op::Copy(result, boxed));
        self.bind(end);
        Ok(result)
    }

    fn convert(&mut self, value: Slot, ty: Kind, pos: Pos) -> Result<Slot> {
        match (value.1, ty) {
            (_, Kind::Variant) => self.box_value(value, pos),
            (Kind::LeaseChoice, Kind::Lease) => {
                let lease = self.unbox(value, Kind::Lease, pos)?;
                self.scope_drop(lease, pos, true);
                Ok(lease)
            }
            (Kind::Variant, Kind::Int | Kind::Long | Kind::ULong | Kind::Float) => {
                self.dynamic_cast(value, ty, false, pos)
            }
            (Kind::Variant, Kind::Bool) => {
                let valid = self.is_kind(value, Kind::Bool, pos)?;
                self.emit(pos, Op::Require(valid, "expected bool".into()));
                self.unbox(value, Kind::Bool, pos)
            }
            (Kind::Variant, _) => {
                let value = self.unbox(value, ty, pos)?;
                self.constrain_array(value, pos);
                Ok(value)
            }
            (from, to) if from == to && to.fixed_len().is_some() => {
                self.constrain_array(value, pos);
                Ok(value)
            }
            (Kind::Int, Kind::Long) => self.cast_long(value, ty, pos),
            // Only an explicit conversion crosses between u64 and another
            // numeric type. Literals were adapted before they got here.
            (Kind::Int | Kind::Long | Kind::Float, Kind::ULong) => {
                Err(pos.error(crate::value::U64_EXPECTED))
            }
            (Kind::ULong, Kind::Int) => Err(pos.error("expected an in-range i32 integer")),
            (Kind::ULong, Kind::Long) => Err(pos.error("expected an in-range i64 integer")),
            (Kind::ULong, Kind::Float) => {
                Err(pos.error("u64 and f64 require an explicit conversion"))
            }
            (Kind::Long, Kind::Int) => Err(pos.error("expected an in-range i32 integer")),
            (Kind::Long, Kind::Float) | (Kind::Float, Kind::Long) => {
                Err(pos.error("i64 and f64 require an explicit conversion"))
            }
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

    // A nominal upcast creates its own root. Retire that view after the
    // copy or store, without dropping an unchanged local used as the RHS.
    fn convert_operand(&mut self, value: Slot, ty: Kind, pos: Pos) -> Result<Slot> {
        let result = self.convert(value, ty, pos)?;
        if result.0 != value.0 && matches!(ty, Kind::Record(_)) && self.scoped(ty) {
            self.scope_drop(result, pos, true);
        }
        Ok(result)
    }
    fn parse_target(&self, e: &Expr) -> bool {
        let E::MethodCall { method, args } = &e.kind else {
            return false;
        };
        let [receiver, _] = args.values.as_slice() else {
            return false;
        };
        self.module.is_some()
            && method == "parse"
            && args.named.is_empty()
            && matches!(&receiver.kind,E::Name(name) if name=="JSON")
            && !self.locals.contains_key("JSON")
            && self.capture("JSON").is_none()
            && (self.resolve)(method, e).is_none()
    }
    fn json_parse(&mut self, e: &Expr, target: Kind, binding: Pos) -> Result<Slot> {
        let E::MethodCall { args, .. } = &e.kind else {
            unreachable!()
        };
        let mark = self.pending;
        let src = self.expr(&args.values[1])?;
        let src = match src.1 {
            Kind::Text => src,
            Kind::Variant => {
                let ok = self.is_kind(src, Kind::Text, e.pos)?;
                self.emit(
                    e.pos,
                    Op::Require(ok, "JSON.parse expects one string".into()),
                );
                self.unbox(src, Kind::Text, e.pos)?
            }
            _ => return Err(e.pos.error("JSON.parse expects one string")),
        };
        let dst = self.slot(target, e.pos)?;
        self.emit(
            e.pos,
            Op::JsonParse(
                dst,
                src,
                arrays::container(Kind::Variant, None, e.pos)?,
                binding,
            ),
        );
        self.leave(e.pos, mark, true);
        Ok(dst)
    }
    fn result_value(&mut self, e: &Expr, sig: &Signature, pos: Pos) -> Result<Slot> {
        if sig.result == Kind::LeaseChoice {
            let value = self.expr_with_tail(e, None, Wide::No)?;
            if value.1 == Kind::LeaseChoice {
                return Ok(value);
            }
            if !value.1.lease_result() {
                return Err(pos.error("expected fixed lease array"));
            }
            let dst = self.slot(Kind::LeaseChoice, pos)?;
            self.emit(pos, Op::BoxValue(dst, value));
            return Ok(dst);
        }
        if sig.result == Kind::Variant {
            let tail = (self.pending == self.drops.len()).then_some(sig.result);
            let value = self.expr_with_tail(e, tail, Wide::No)?;
            return self.box_value(value, pos);
        }
        let value = if (matches!(sig.result, Kind::Record(_)) || sig.result.array())
            && self.parse_target(e)
        {
            self.json_parse(e, sig.result, pos)?
        } else if sig.result.record_choice(e)
            || sig.result.array() && matches!(e.kind, E::Spread(..))
        {
            // A pending defer keeps both arms in this frame until cleanup.
            self.typed_expr(e, sig.result)?
        } else if let E::Array(items) = &e.kind {
            self.literal(Some(sig.result), items, e.pos, LiteralContext::Declared)?
        } else {
            self.expr_with_tail(
                e,
                (self.pending == self.drops.len()).then_some(sig.result),
                Wide::of(sig.result, !sig.inferred_result),
            )?
        };
        // A declared array return from the same declared contract already
        // carries its constraint. Keep a direct call eligible for transfer.
        let constrained_call = sig.result.fixed_numeric_array()
            && matches!(&e.kind, E::Call(name, _) | E::MethodCall { method: name, .. }
                if (self.resolve)(name, e).is_some_and(|f| !f.inferred_result && f.result == sig.result));
        if constrained_call || sig.inferred_result && !matches!(sig.result, Kind::Record(_)) {
            value.expect(sig.result, e.pos)
        } else {
            self.convert(value, sig.result, pos)
        }
    }
    // Overloads widen the already evaluated operands. In particular, a
    // wider bound cannot change overflow checks inside an i32 expression.
    fn builtin_inputs(
        &mut self,
        builtin: &mut Builtin,
        args: &[Expr],
        pos: Pos,
    ) -> Result<Vec<Slot>> {
        if matches!(
            *builtin,
            Builtin::Numeric(_) | Builtin::Regex(_) | Builtin::Tui(_)
        ) {
            // Kernels validate the original values after all argument effects.
            return args
                .iter()
                .map(|arg| {
                    if let E::Array(items) = &arg.kind {
                        return self.service_literal(items, arg.pos);
                    }
                    self.expr(arg)
                })
                .collect();
        }
        if matches!(*builtin, Builtin::Abs | Builtin::Clamp) {
            let mut values = Vec::with_capacity(args.len());
            let mut types = Vec::with_capacity(args.len());
            for arg in args {
                let value = self.expr(arg)?;
                types.push(match value.1 {
                    Kind::Int => Type::I32,
                    Kind::Long => Type::I64,
                    Kind::Float => Type::Number,
                    Kind::Variant => Type::Dynamic,
                    _ => return Err(builtin.wrong_type(pos)),
                });
                values.push(value);
            }
            *builtin = builtin.math_overload(&types, pos)?;
            let target = kind(&builtin.signature().1, pos)?;
            if target == Kind::Int && types.contains(&Type::Dynamic) {
                // Only a runtime tag can now determine the result width.
                return Ok(values);
            }
            for value in &mut values {
                if target == Kind::Long && value.1 == Kind::Variant {
                    self.reject_layout(
                        *value,
                        Kind::Float,
                        pos,
                        "i64 and f64 require an explicit conversion",
                    )?;
                    if self.u64s() {
                        self.reject_layout(
                            *value,
                            Kind::ULong,
                            pos,
                            &builtin.wrong_type(pos).message,
                        )?;
                    }
                }
                *value = self.convert(*value, target, pos)?;
            }
            Ok(values)
        } else {
            let mut values = args
                .iter()
                .zip(builtin.signature().0)
                .map(|(arg, ty)| self.builtin_arg(arg, ty))
                .collect::<Result<Vec<_>>>()?;
            // A mismatched projection must not suppress later argument effects.
            if matches!(*builtin, Builtin::Read | Builtin::Write | Builtin::Release)
                && values[0].1 == Kind::LeaseChoice
            {
                let valid = self.is_kind(values[0], Kind::Lease, pos)?;
                self.emit(
                    pos,
                    Op::Require(valid, builtin.wrong_type(pos).message.into()),
                );
                values[0] = self.unbox(values[0], Kind::Lease, pos)?;
                self.scope_drop(values[0], pos, true);
            }
            Ok(values)
        }
    }
    fn builtin_arg(&mut self, arg: &Expr, ty: &Type) -> Result<Slot> {
        if *ty == Type::Dynamic {
            self.expr(arg)
        } else if *ty == Type::Lease {
            let value = self.expr(arg)?;
            if value.1 == Kind::LeaseChoice {
                Ok(value)
            } else {
                value.expect(Kind::Lease, arg.pos)
            }
        } else if *ty == Type::Number {
            let value = self.expr(arg)?;
            self.convert(value, Kind::Float, arg.pos)
        } else {
            self.typed_expr(arg, kind(ty, arg.pos)?)
        }
    }
    // Only a dynamic index needs a test of its value.
    fn subscript(&mut self, e: &Expr, text: bool, pos: Pos) -> Result<Slot> {
        let index = self.expr(e)?;
        if index.1 == Kind::Variant {
            self.checked_subscript(index, text, pos)
        } else {
            index.expect(Kind::Int, e.pos)
        }
    }
    // The right operand of an update. A dynamic one mixes as the operator
    // does. Any other widens to the target first.
    fn update_operand(&mut self, e: &Expr, ty: Kind, at: Pos) -> Result<Slot> {
        let value = self.expr(e)?;
        match (value.1, ty) {
            (Kind::Variant, _) => Ok(value),
            (_, Kind::Long) => self.convert_operand(value, ty, at),
            (_, Kind::Float) => self.convert(value, ty, at),
            _ => value.expect(ty, e.pos),
        }
    }
    fn typed_expr(&mut self, e: &Expr, ty: Kind) -> Result<Slot> {
        self.expected_expr(e, ty, LiteralContext::Declared)
    }
    fn expected_expr(&mut self, e: &Expr, ty: Kind, literals: LiteralContext) -> Result<Slot> {
        // Join both branches at the declared contract. The first branch
        // need not be the common base, and [] has no layout of its own.
        if (ty.wide()
            || ty.element() == Some(Kind::Float)
            || self.module.is_some()
                && (matches!(ty, Kind::Record(_) | Kind::Variant)
                    || ty.array() && !self.scoped(ty)))
            && let E::Choose(cond, a, b) = &e.kind
        {
            let other = self.condition(cond)?;
            let mark = self.pending;
            let yes = self.expected_expr(a, ty, literals)?;
            let dst = self.snapshot(yes, e.pos)?;
            self.leave(e.pos, mark, true);
            let end = self.emit(e.pos, Op::Jump(0));
            self.bind(other);
            let no = self.expected_expr(b, ty, literals)?;
            self.emit(e.pos, Op::Copy(dst, no));
            self.leave(e.pos, mark, true);
            self.bind(end);
            // A write copies the joined record again. Retire this snapshot
            // after the write, including at each nested conditional.
            if literals == LiteralContext::Write && self.scoped(ty) {
                self.scope_drop(dst, e.pos, true);
            }
            return Ok(dst);
        }
        if ty.array()
            && let E::Spread(kind @ crate::syntax::SpreadKind::Array(_), values) = &e.kind
        {
            let result = self.spread_literal(kind, values, Some(ty), e.pos)?;
            if self.scoped(result.1) {
                self.scope_drop(result, e.pos, true);
            }
            return Ok(result);
        }
        if let E::Array(items) = &e.kind
            && ty != Kind::Variant
        {
            let v = self.literal(Some(ty), items, e.pos, literals)?;
            if self.scoped(v.1) {
                self.scope_drop(v, e.pos, true);
            }
            return Ok(v);
        }
        // A write to a u64 adapts literals too: no other value could fit.
        let declared = literals == LiteralContext::Declared || ty == Kind::ULong;
        let value = self.contextual_expr(e, Wide::of(ty, declared))?;
        if value.1 == Kind::Variant
            || matches!(
                ty,
                Kind::Record(_) | Kind::Long | Kind::ULong | Kind::Variant
            )
        {
            if literals == LiteralContext::Write {
                self.convert_operand(value, ty, e.pos)
            } else {
                self.convert(value, ty, e.pos)
            }
        } else if ty == Kind::Float {
            self.widen(value, e.pos)
        } else {
            value.expect(ty, e.pos)
        }
    }
    // A non-negative integer literal next to a u64 becomes a u64, like the
    // VM. Its constant was already materialized, without any effect.
    fn adapt_literals(
        &mut self,
        pos: Pos,
        (a, left): (&Expr, Slot),
        (b, right): (&Expr, Slot),
    ) -> Result<(Slot, Slot)> {
        if left.1 == Kind::ULong
            && right.1 != Kind::ULong
            && let Some(n) = unsigned_literal(b)
        {
            return Ok((left, self.ulong(pos, n)?));
        }
        if right.1 == Kind::ULong
            && left.1 != Kind::ULong
            && let Some(n) = unsigned_literal(a)
        {
            return Ok((self.ulong(pos, n)?, right));
        }
        Ok((left, right))
    }
    // A non-negative integer literal where a u64 is expected.
    fn unsigned_operand(&mut self, e: &Expr) -> Result<Slot> {
        match unsigned_literal(e) {
            Some(n) => self.ulong(e.pos, n),
            None => self.expr(e),
        }
    }
    // Every operand is a u64 by now, or the program needs a conversion.
    fn ulong_binary(&mut self, pos: Pos, op: &'static str, a: Slot, b: Slot) -> Result<Slot> {
        for side in [a, b] {
            let name = match side.1 {
                Kind::ULong => continue,
                Kind::Int => "i32",
                Kind::Long => "i64",
                Kind::Float => "f64",
                _ => return Err(pos.error("JX backend: unsupported u64 operand")),
            };
            return Err(pos.error(format!("u64 and {name} require an explicit conversion")));
        }
        if op == "/" {
            return Err(pos.error("u64 and f64 require an explicit conversion"));
        }
        let kind =
            unsigned_kind(op).ok_or_else(|| pos.error("unsupported JX backend u64 operation"))?;
        let dst = self.slot(kind, pos)?;
        self.emit(pos, Op::Binary(dst, op, a, b));
        Ok(dst)
    }
    fn long_binary(&mut self, pos: Pos, op: &'static str, a: Slot, b: Slot) -> Result<Slot> {
        if op == "/" {
            return Err(pos.error("i64 and f64 require an explicit conversion"));
        }
        let kind =
            long_kind(op).ok_or_else(|| pos.error("unsupported JX backend i64 operation"))?;
        let left = self.convert(a, Kind::Long, pos)?;
        let right = self.convert(b, Kind::Long, pos)?;
        let dst = self.slot(kind, pos)?;
        self.emit(pos, Op::Binary(dst, op, left, right));
        Ok(dst)
    }
    // An element or field write evaluates the RHS first. Unlike a typed
    // initializer it widens only the result, not intermediate literals.
    // A value that does not fit a u64 fails at the write itself, like the VM.
    fn store_expr(&mut self, e: &Expr, ty: Kind, at: Pos) -> Result<Slot> {
        if ty == Kind::ULong {
            let wide = Wide::of(ty, crate::unsigned::adapts(e));
            let value = self.contextual_expr(e, wide)?;
            return self.convert_operand(value, ty, at);
        }
        self.expected_expr(e, ty, LiteralContext::Write)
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
        self.contextual_expr(e, Wide::No)
    }
    // Preserve the original expression addresses used by specialization.
    // The i64 context reaches operands, never a nested call's arguments.
    fn contextual_expr(&mut self, e: &Expr, wide: Wide) -> Result<Slot> {
        let v = self.expr_with_tail(e, None, wide)?;
        if self.scoped(v.1) && !matches!(&e.kind, E::Name(name) if self.locals.contains_key(name)) {
            self.scope_drop(v, e.pos, true);
        }
        Ok(v)
    }
    fn scoped(&self, ty: Kind) -> bool {
        ty.scoped()
            || ty.record_leaf().is_some_and(|id| {
                self.module
                    .is_some_and(|(prepared, _)| prepared.scoped_record(id))
            })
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
    fn boxed_expr(&self, e: &Expr) -> bool {
        self.module.is_some_and(|(prepared, module)| {
            prepared.boxed_expr(module, self.current.and_then(|s| s.instance), e)
        })
    }

    // Keep child operands alive together, but release their temporary permits
    // before evaluating a sibling of this expression. The result itself is
    // owned by the caller (binding, return, capture, or another expression).
    fn expr_with_tail(&mut self, e: &Expr, tail: Option<Kind>, wide: Wide) -> Result<Slot> {
        let mark = self.pending;
        let value = self.expression(e, tail, wide)?;
        self.leave(e.pos, mark, true);
        // Keep the statement-only calling convention. Materialize null only
        // when a caller actually consumes the result of a method.
        if value.1 == Kind::Unit {
            return self.imm(e.pos, Kind::Variant, 0);
        }
        Ok(value)
    }
    fn expression(&mut self, e: &Expr, tail: Option<Kind>, wide: Wide) -> Result<Slot> {
        let p = e.pos;
        match &e.kind {
            E::Name(name) | E::Call(name, _)
                if self.module.is_some() && matches!(self.locals.get(name), Some(None)) =>
            {
                // No callee or argument is evaluated on a failed name read.
                let message = self.slot(Kind::Text, p)?;
                self.emit(
                    p,
                    Op::Text(message, crate::scope::uninitialized(name, p).message.into()),
                );
                self.emit(p, Op::Throw(message));
                self.imm(p, Kind::Variant, 0)
            }
            E::Literal(Value::Null) if self.module.is_some() => self.imm(p, Kind::Variant, 0),
            E::Literal(Value::Int(i)) if wide == Wide::Long => self.long(p, i64::from(*i)),
            E::Literal(Value::Int(i @ 0..)) if wide == Wide::Unsigned => self.ulong(p, *i as u64),
            E::Literal(Value::Int(i)) => self.imm(p, Kind::Int, *i),
            E::Literal(Value::Long(i @ 0..)) if wide == Wide::Unsigned => self.ulong(p, *i as u64),
            E::Literal(Value::Long(i)) => self.long(p, *i),
            E::Literal(Value::ULong(n)) => self.ulong(p, *n),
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
            E::Spread(kind, values) => self.spread_literal(kind, values, None, p),
            E::Array(items) => {
                let expected = if let Some((prepared, module)) = self.module
                    && let Some(id) = prepared.lambda_element(
                        module,
                        self.current.and_then(|s| s.instance),
                        crate::native::LambdaSite::Literal(e),
                    ) {
                    Some(arrays::container(Kind::Record(id), Some(items.len()), p)?)
                } else if self.boxed_expr(e) {
                    Some(arrays::container(Kind::Variant, Some(items.len()), p)?)
                } else {
                    None
                };
                // Literals before the first u64 element are u64 as well.
                let element = self
                    .module
                    .is_some_and(|(prepared, module)| {
                        prepared.u64_array(module, self.current.and_then(|s| s.instance), e)
                    })
                    .then_some(Kind::ULong);
                self.literal_from(expected, element, items, p, LiteralContext::Declared)
            }
            E::Record(kind, fields) => self.record(kind, fields, p),
            E::Property(base, name) => {
                let src = self.expr(base)?;
                self.property(src, name, p)
            }
            E::Index(base, index) => {
                let receiver = self.expr(base)?;
                if receiver.1 == Kind::LeaseChoice {
                    let index = self.typed_expr(index, Kind::Int)?;
                    return self.lease_projection(receiver, Some(index), p);
                }
                if receiver.1 == Kind::Variant {
                    let index = self.expr(index)?;
                    return self.dynamic_index(receiver, index, p);
                }
                let index = self.subscript(index, receiver.1 == Kind::Text, p)?;
                let dst = if receiver.1 == Kind::Text {
                    let dst = self.slot(Kind::Text, p)?;
                    self.emit(p, Op::Slice(dst, receiver, index, None));
                    dst
                } else {
                    let kind = receiver
                        .1
                        .element()
                        .ok_or_else(|| base.pos.error("cannot index non-array"))?;
                    let dst = self.slot(kind, p)?;
                    self.emit(p, Op::Index(dst, receiver, index));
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
                if self.module.is_some()
                    && let [receiver, explicit @ ..] = args.values.as_slice()
                    && matches!(&receiver.kind, E::Name(name) if name == "JSON")
                    && !self.locals.contains_key("JSON")
                    && self.capture("JSON").is_none()
                {
                    match (method.as_str(), explicit) {
                        ("parse", [_]) => return self.json_parse(e, Kind::Variant, p),
                        ("has", [object, key]) => return self.json_has(object, key, p),
                        ("stringify", [value]) => {
                            let src = self.expr(value)?;
                            if !src.1.reusable() {
                                return Err(p.error("JSON.stringify unsupported value"));
                            }
                            let dst = self.slot(Kind::Text, p)?;
                            self.emit(p, Op::JsonStringify(dst, src));
                            return Ok(dst);
                        }
                        _ => return Err(p.error("dynamic JSON operations require the VM")),
                    }
                }
                if method == "pop"
                    && let [base] = args.values.as_slice()
                {
                    let array = self.expr(base)?;
                    if array.1 == Kind::Variant {
                        return self.resize_dynamic(array, None, p);
                    }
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
                        if array.1 == Kind::Variant {
                            let boxed = self.dynamic_store(value, array, Place::Push, p)?;
                            return self.resize_dynamic(array, Some(boxed), p);
                        }
                        if !array.1.dynamic() {
                            return Err(p.error("JX backend: push requires a dynamic array"));
                        }
                        let value = self.store_expr(value, array.1.element().unwrap(), p)?;
                        Op::Push(dst, array, value)
                    }
                    _ if self.receiver.is_some_and(|v| v.1 == Kind::Variant)
                        && matches!(&args.values[0].kind, E::Name(n) if n == "#receiver") =>
                    {
                        // A dynamic null skips even the lookup of an otherwise
                        // unknown method. Evaluate arguments only on this path.
                        for arg in &args.values[1..] {
                            self.expr(arg)?;
                        }
                        let never = self.imm(p, Kind::Bool, 0)?;
                        self.emit(
                            p,
                            Op::Require(never, format!("unknown method '{method}'").into()),
                        );
                        return self.imm(p, Kind::Variant, 0);
                    }
                    _ => return Err(p.error(format!("unsupported JX backend method '{method}'"))),
                };
                self.emit(p, op);
                Ok(dst)
            }
            E::Unary(op, arg) if crate::syntax::nullable::cast(op).is_some() => {
                let (scalar, optional) = crate::syntax::nullable::cast(op).unwrap();
                let ty = kind(&scalar, p)?;
                // Only an i64 cast widens its literals; u64 converts after.
                let wide = if ty == Kind::Long {
                    Wide::Long
                } else {
                    Wide::No
                };
                let value = self.contextual_expr(arg, wide)?;
                if optional {
                    self.nullable(value, ty, p)
                } else {
                    self.convert(value, ty, p)
                }
            }
            E::Unary("#bool", arg) => self.logical_operand(arg),
            E::Unary("#loan_i32", arg) => {
                let value = self.typed_expr(arg, Kind::Int)?;
                self.snapshot(value, p)
            }
            E::Unary(op @ ("!" | "~" | "-"), arg) => {
                // A u64 context does not reach through a unary operator.
                let wide = if wide == Wide::Long { wide } else { Wide::No };
                let input = self.contextual_expr(arg, wide)?;
                self.unary(op, input, arg.pos, p)
            }
            E::Name(n) if n == "#receiver" => Ok(self.receiver.expect("optional suffix")),
            E::Name(n) => self.read_name(n, p),
            E::Binary(op, ..) | E::Arithmetic(op, _) => {
                let (a, b) = e.kind.operands();
                // Only fold successful closed operations. An overflow or a bad
                // shift must still fail at runtime, and only on the selected path.
                if wide == Wide::No
                    && let (E::Literal(x @ Value::Int(_)), E::Literal(y @ Value::Int(_))) =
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
                let left = self.contextual_expr(a, wide)?;
                if matches!(left.1, Kind::Record(_))
                    && let E::Arithmetic(op, _) = e.kind
                    && let Some(method) = crate::syntax::infix_method(op)
                {
                    return Err(p.error(format!("unknown method '{method}'")));
                }
                let right = self.contextual_expr(b, wide)?;
                let (left, right) = self.adapt_literals(p, (a, left), (b, right))?;
                let literal = unsigned_literal(b).or_else(|| unsigned_literal(a));
                if matches!(*op, "==" | "!=") {
                    return self.literal_equality(p, op, left, right, literal);
                }
                if left.1 == Kind::Variant || right.1 == Kind::Variant {
                    return self.dynamic_binary(p, op, left, right, literal);
                }
                if *op == "+" && left.1 == Kind::Text {
                    return self.concat(p, left, right);
                }
                if left.1 == Kind::ULong || right.1 == Kind::ULong {
                    return self.ulong_binary(p, op, left, right);
                }
                if left.1 == Kind::Long || right.1 == Kind::Long {
                    return self.long_binary(p, op, left, right);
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
            E::ShortCircuit(op @ ("&&" | "||"), left, right) => {
                let left = self.logical_operand(left)?;
                let result = self.snapshot(left, p)?;
                let take = if *op == "&&" {
                    left
                } else {
                    let zero = self.imm(p, Kind::Bool, 0)?;
                    self.equality(p, "==", left, zero)?
                };
                let end = self.emit(p, Op::Unless(take, 0));
                let value = self.logical_operand(right)?;
                self.emit(p, Op::Copy(result, value));
                self.bind(end);
                Ok(result)
            }
            E::ShortCircuit(op, left, right) => {
                if self.module.is_none() {
                    return Err(p.error("nullish expressions require the default Linux backend"));
                }
                let base = self.expr(left)?;
                let optional = *op == "?.";
                if !optional && base.1 != Kind::Variant {
                    return Ok(base);
                }
                let null = self.imm(p, Kind::Variant, 0)?;
                let take = if base.1 == Kind::Variant {
                    self.equality(p, if optional { "!=" } else { "==" }, base, null)?
                } else {
                    self.imm(p, Kind::Bool, i32::from(optional))?
                };
                let initial = if optional { null } else { base };
                let result = self.snapshot(initial, p)?;
                let end = self.emit(p, Op::Unless(take, 0));
                let mark = self.pending;
                let outer = self.receiver.replace(base);
                let selected = self.expr(right)?;
                self.receiver = outer;
                let value = self.box_value(selected, right.pos)?;
                self.emit(p, Op::Copy(result, value));
                self.leave(p, mark, true);
                self.bind(end);
                Ok(result)
            }
            E::Choose(..) if wide == Wide::Long => self.typed_expr(e, Kind::Long),
            E::Choose(..) if wide == Wide::Unsigned => self.typed_expr(e, Kind::ULong),
            E::Choose(c, a, b) => {
                let test = self.typed_expr(c, Kind::Bool)?;
                let no = self.emit(p, Op::Unless(test, 0));
                let mark = self.pending;
                let yes = self.expr(a)?;
                // Select the merge slot after both branches are known. Each
                // branch boxes only its own value, before leaving its scope.
                let store_yes = self.emit(p, Op::Jump(0));
                self.leave(p, mark, true);
                let end = self.emit(p, Op::Jump(0));
                self.bind(no);
                let other = self.expr(b)?;
                let ty = if yes.1 == Kind::Variant || other.1 == Kind::Variant || self.boxed_expr(e)
                {
                    Kind::Variant
                } else if yes.1 != other.1 && yes.1.lease_result() && other.1.lease_result() {
                    Kind::LeaseChoice
                } else {
                    yes.1
                };
                let dst = self.slot(ty, p)?;
                let store = |value: Slot, pos| -> Result<Op> {
                    if value.1 != ty
                        && (ty == Kind::LeaseChoice
                            || ty == Kind::Variant && value.1.reusable() && !self.scoped(value.1))
                    {
                        Ok(Op::BoxValue(dst, value))
                    } else {
                        Ok(Op::Copy(dst, value.expect(ty, pos)?))
                    }
                };
                let yes_op = store(yes, a.pos)?;
                let no_op = store(other, b.pos)?;
                self.f.ops[store_yes].1 = yes_op;
                self.emit(p, no_op);
                self.leave(p, mark, true);
                self.bind(end);
                Ok(dst)
            }
            E::Call(n, args) if !self.locals.contains_key(n) => {
                if let Some(loan) = crate::vm::loan::Kind::from_name(n) {
                    return self.loan(p, loan, args);
                }
                let Some(sig) = (self.resolve)(n, e) else {
                    if let Some(target) = Type::numeric_target(n)
                        && self
                            .module
                            .is_none_or(|(prepared, m)| prepared.has_builtin(m, n))
                    {
                        let name = n.strip_prefix('#').unwrap_or(n);
                        return self.numeric_cast(name, kind(&target, p)?, args, p);
                    }
                    if let Some((prepared, module)) = self.module
                        && let Some(mut b) = prepared.builtin_target(module, n)
                    {
                        if !supported_builtin(b) {
                            return Err(p.error(format!("unsupported JX backend builtin '{n}'")));
                        }
                        b.check(args.values.len(), !args.named.is_empty(), p)?;
                        let values = if matches!(b, Builtin::Min | Builtin::Max) {
                            let a = self.expr(&args.values[0])?;
                            let b_arg = self.expr(&args.values[1])?;
                            if a.1 == Kind::Variant || b_arg.1 == Kind::Variant {
                                return self.dynamic_extreme(b, a, b_arg, p);
                            }
                            if a.1 == Kind::ULong || b_arg.1 == Kind::ULong {
                                // Like the VM, no literal adapts in a call to min or max.
                                if a.1 != b_arg.1 {
                                    return Err(
                                        p.error("u64 and f64 require an explicit conversion")
                                    );
                                }
                                let op = if b == Builtin::Min { "min" } else { "max" };
                                return self.ulong_binary(p, op, a, b_arg);
                            }
                            if a.1 == Kind::Long || b_arg.1 == Kind::Long {
                                let op = if b == Builtin::Min { "min" } else { "max" };
                                return self.long_binary(p, op, a, b_arg);
                            }
                            let values = vec![a, b_arg];
                            for v in &values {
                                v.expect(Kind::Int, p)?;
                            }
                            values
                        } else {
                            self.builtin_inputs(&mut b, &args.values, p)?
                        };
                        if matches!(b, Builtin::Abs | Builtin::Clamp)
                            && values.iter().any(|v| v.1 == Kind::Variant)
                        {
                            return self.dynamic_math(b, &values, p);
                        }
                        let dst = self.slot(builtin_result(b, p)?, p)?;
                        self.emit(p, Op::Builtin(dst, b, values));
                        return Ok(dst);
                    }
                    if (n == "#String"
                        || (n == "String"
                            && self
                                .module
                                .is_some_and(|(prepared, m)| prepared.has_builtin(m, n))))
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
    // Like `equality`, where one operand may be written as a literal.
    fn literal_equality(
        &mut self,
        pos: Pos,
        op: &'static str,
        left: Slot,
        right: Slot,
        literal: Option<u64>,
    ) -> Result<Slot> {
        let Some((value, n)) = self.next_to_literal(left, right, literal) else {
            return self.equality(pos, op, left, right);
        };
        let dst = self.slot(Kind::Bool, pos)?;
        let test = self.is_kind(value, Kind::ULong, pos)?;
        let other = self.emit(pos, Op::Unless(test, 0));
        let value = self.unbox(value, Kind::ULong, pos)?;
        let n = self.ulong(pos, n)?;
        self.emit(pos, Op::Binary(dst, op, value, n));
        let end = self.emit(pos, Op::Jump(0));
        self.bind(other);
        let same = self.equality(pos, op, left, right)?;
        self.emit(pos, Op::Copy(dst, same));
        self.bind(end);
        Ok(dst)
    }
    fn equality(&mut self, pos: Pos, op: &'static str, left: Slot, right: Slot) -> Result<Slot> {
        if (left.1 == Kind::ULong) != (right.1 == Kind::ULong) {
            match (left.1, right.1) {
                (Kind::Int | Kind::Long | Kind::Float, _)
                | (_, Kind::Int | Kind::Long | Kind::Float) => {
                    return self.ulong_binary(pos, op, left, right);
                }
                _ => (),
            }
        }
        if left.1 == Kind::Variant || right.1 == Kind::Variant {
            let left = self.box_value(left, pos)?;
            let right = self.box_value(right, pos)?;
            let dst = self.slot(Kind::Bool, pos)?;
            self.emit(pos, Op::Binary(dst, op, left, right));
            return Ok(dst);
        }
        if matches!(
            (left.1, right.1),
            (Kind::Long, Kind::Int | Kind::Float) | (Kind::Int | Kind::Float, Kind::Long)
        ) {
            return self.long_binary(pos, op, left, right);
        }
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
            if self.scoped(value.1) && matches!(e.kind, E::Name(_)) {
                value = self.snapshot(value, pos)?;
            }
            self.leave(pos, 0, false);
            self.emit(pos, Op::Return(value));
            return Ok(());
        }
        match &e.kind {
            E::Choose(test, yes, no) => {
                let cond = self.typed_expr(test, Kind::Bool)?;
                let other = self.emit(e.pos, Op::Unless(cond, 0));
                self.tail(pos, yes)?;
                self.bind(other);
                self.tail(pos, no)?;
            }
            E::Call(n, args)
                if !self.locals.contains_key(n)
                    && !sig.args.iter().any(|&k| self.scoped(k))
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

    fn logical_operand(&mut self, expr: &Expr) -> Result<Slot> {
        let mark = self.pending;
        let src = self.expr(expr)?;
        let value = self.require_bool(src, expr.pos)?;
        self.leave(expr.pos, mark, true);
        Ok(value)
    }

    fn require_bool(&mut self, src: Slot, pos: Pos) -> Result<Slot> {
        Ok(match src.1 {
            Kind::Bool => src,
            Kind::Variant => self.convert(src, Kind::Bool, pos)?,
            _ => {
                // Type errors in a skipped operand must remain unreachable.
                let never = self.imm(pos, Kind::Bool, 0)?;
                self.emit(pos, Op::Require(never, "expected bool".into()));
                never
            }
        })
    }

    fn condition(&mut self, test: &Expr) -> Result<usize> {
        let flag = self.typed_expr(test, Kind::Bool)?;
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
                constrained: false,
                module_scope: false,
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
    fn iteration_length(&mut self, value: Slot, pos: Pos) -> Result<Slot> {
        if value.1 != Kind::Variant {
            if value.1 != Kind::Text && !value.1.array() {
                return Err(pos.error("unsupported JX backend iteration source"));
            }
            return self.length(value, pos);
        }
        let layouts = self
            .dynamic_layouts(pos)?
            .into_iter()
            .filter(|k| k.array() || *k == Kind::Text);
        let dst = self.slot(Kind::Int, pos)?;
        self.dynamic_branches(
            value,
            layouts,
            pos,
            "for in expects an array, string or i32 range",
            |s, source| {
                let n = s.length(source, pos)?;
                s.emit(pos, Op::Copy(dst, n));
                Ok(())
            },
        )?;
        Ok(dst)
    }

    fn iterate(&mut self, pos: Pos, source: &Expr, indexed: bool, body: &[Stmt]) -> Result<()> {
        let outer = self.locals.clone();
        let mark = self.pending;
        let value = self.expr(source)?;
        let array = self.snapshot(value, source.pos)?;
        if self.scoped(array.1) {
            self.scope_drop(array, pos, false);
        }
        let limit = self.iteration_length(array, source.pos)?;
        let cursor = self.imm(pos, Kind::Int, 0)?;
        let one = self.imm(pos, Kind::Int, 1)?;
        let test = self.slot(Kind::Bool, pos)?;
        let head = self.emit(pos, Op::Binary(test, "<", cursor, limit));
        let exit = self.emit(pos, Op::Unless(test, 0));
        // Read through the original descriptor on every step. Shrinking can
        // stop the loop early, but growth never extends the initial limit.
        let shrink = if array.1.dynamic() || array.1 == Kind::Variant {
            let current = self.iteration_length(array, source.pos)?;
            self.emit(pos, Op::Binary(test, "<", cursor, current));
            Some(self.emit(pos, Op::Unless(test, 0)))
        } else {
            None
        };
        let item = if array.1 == Kind::Variant {
            self.dynamic_index(array, cursor, source.pos)?
        } else if array.1 == Kind::Text {
            let item = self.slot(Kind::Text, pos)?;
            self.emit(pos, Op::Slice(item, array, cursor, None));
            item
        } else {
            let element = array
                .1
                .element()
                .ok_or_else(|| source.pos.error("unsupported JX backend iteration source"))?;
            let item = self.slot(element, pos)?;
            self.emit(pos, Op::Index(item, array, cursor));
            item
        };
        let local = |slot| {
            Some(Binding {
                slot,
                mutable: false,
                constrained: false,
                module_scope: false,
            })
        };
        if self.scoped(item.1) {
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
                let (lhs, rhs) = self.adapt_literals(test.pos, (expr, value), (test, rhs))?;
                let literal = unsigned_literal(test);
                let different = self.literal_equality(test.pos, "!=", lhs, rhs, literal)?;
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
            && let Some(mut b) = prepared
                .builtin_target(m, name)
                .filter(|&b| supported_builtin(b))
        {
            b.check(actual.values.len(), !actual.named.is_empty(), pos)?;
            let mut args = Vec::new();
            for value in self.builtin_inputs(&mut b, &actual.values, pos)? {
                if matches!(b, Builtin::Abs | Builtin::Clamp) && value.1 == Kind::Variant {
                    return Err(pos.error("deferred math on a dynamic property requires an explicit numeric conversion"));
                }
                let copy = self.snapshot(value, pos)?;
                if self.scoped(copy.1) {
                    self.scope_drop(copy, pos, false);
                }
                args.push(copy);
            }
            let dst = self.slot(builtin_result(b, pos)?, pos)?;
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
        let mut adapter = None;
        let mut args = if let Some(s) = sig {
            if !actual.spreads.is_empty() || s.rest {
                let layout = s
                    .layout
                    .ok_or_else(|| pos.error("JX backend: parameter list exceeds frame limits"))?;
                let packed = self.pack_arguments(actual, s, pos)?;
                let mut thunk = Lower::new(self.resolve, None, self.module);
                thunk.f.params = packed.len();
                thunk.f.result = Some(s.result);
                let input = packed
                    .iter()
                    .map(|slot| thunk.slot(slot.1, pos))
                    .collect::<Result<Vec<_>>>()?;
                let values = thunk.unpack_arguments(name, input, s, layout.masks, pos)?;
                thunk.emit(pos, Op::Call(None, s.index, values));
                adapter = Some(thunk.f);
                packed
            } else {
                self.arguments(name, actual, s, pos, Mode::Deferred)?
            }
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
            if self.scoped(value.1) {
                self.scope_drop(*value, pos, false);
            }
        }
        let pc = self.emit(
            pos,
            Op::Defer {
                on_error,
                target: sig.map(|s| s.index),
                args,
            },
        );
        if let Some(adapter) = adapter {
            self.adapters.push((pc, adapter));
        }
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
        // Restore only declarations in this scope. Straight-line writes
        // can replace the slot of an outer variable, even in a nested block.
        let shadowed: Vec<_> = body
            .iter()
            .flat_map(|s| s.kind.declared_names())
            .map(|name| (name, self.locals.get(name).copied()))
            .collect();
        let mark = self.pending;
        let versions = self.scoped_versions.len();
        self.statements(body, false)?;
        if let Some(last) = body.last() {
            // Destructuring assignments use an inner block for their reads.
            // Carry a replacement of an outer binding past that block, but
            // let shadowed and superseded versions expire here.
            let mut carry = Vec::new();
            for (name, slot) in self.scoped_versions.split_off(versions) {
                if self
                    .locals
                    .get(&name)
                    .is_some_and(|b| b.is_some_and(|b| b.slot.0 == slot.0))
                    && !shadowed.iter().any(|(local, _)| *local == name)
                {
                    carry.push((name, self.snapshot(slot, last.pos)?));
                }
            }
            self.leave(last.pos, mark, true);
            for (name, slot) in carry {
                let binding = self.binding(&name, last.pos)?;
                self.locals
                    .insert(name.clone(), Some(Binding { slot, ..binding }));
                self.scope_drop(slot, last.pos, false);
                self.scoped_versions.push((name, slot));
            }
        }
        for (name, old) in shadowed {
            if let Some(binding) = old {
                self.locals.insert(name.into(), binding);
            } else {
                self.locals.remove(name);
            }
        }
        Ok(())
    }
    fn replace_binding(&mut self, name: &str, target: Binding, slot: Slot, mark: usize, p: Pos) {
        if self.scoped(target.slot.1) {
            self.scope_drop(target.slot, p, true);
        }
        self.locals
            .insert(name.into(), Some(Binding { slot, ..target }));
        self.leave(p, mark, true);
        if self.scoped(slot.1) {
            self.scope_drop(slot, p, false);
            self.scoped_versions.push((name.into(), slot));
        }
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
            if let Some((prepared, module)) = self.module {
                for join in
                    prepared.lambda_joins(module, self.current.and_then(|s| s.instance), stmt)
                {
                    let target = self.binding(&join.name, p)?;
                    if target.slot.1 == Kind::Variant || target.slot.1 == Kind::Record(join.view) {
                        continue;
                    }
                    let mark = self.pending;
                    let slot = self.convert(target.slot, Kind::Record(join.view), p)?;
                    self.replace_binding(&join.name, target, slot, mark, p);
                }
            }
            match &stmt.kind {
                S::DefinePattern(pattern, mutable, expr) => {
                    if let E::Array(items) = &expr.kind
                        && matches!(pattern.kind, crate::syntax::PatternKind::Array)
                        && !pattern.requires_reads()
                        && items.len() == pattern.bindings.len()
                    {
                        // The parser lowers parallel assignment to a temporary
                        // pattern. Capture all RHS values before any rebinding.
                        let mark = self.pending;
                        let mut snapshots = Vec::new();
                        for (item, binding) in items.iter().zip(&pattern.bindings) {
                            let v = if matches!(item.kind, E::Array(_) | E::Choose(..))
                                && let Some(name) = &binding.assignment_target
                                && let Some(ty) = self.assignment_layout(name, binding.pos)?
                                && (ty.record_choice(item) || ty.array())
                            {
                                self.store_expr(item, ty, item.pos)?
                            } else {
                                self.expr(item)?
                            };
                            let saved = self.snapshot(v, item.pos)?;
                            if self.scoped(saved.1) {
                                self.scope_drop(saved, item.pos, true);
                            }
                            snapshots.push(saved);
                        }
                        let snapshots = self.finish_pattern_reads(snapshots, mark, p)?;
                        for (b, slot) in pattern.bindings.iter().zip(snapshots) {
                            self.define(
                                &b.name,
                                Binding {
                                    slot,
                                    mutable: *mutable,
                                    constrained: false,
                                    module_scope,
                                },
                                module_scope,
                                b.pos,
                            )?;
                        }
                        continue;
                    }
                    let mark = self.pending;
                    let base = self.expr(expr)?;
                    self.pattern(pattern, base, *mutable, module_scope, mark)?;
                }
                S::Define(param, mutable, expr) => {
                    let join = match &param.ty {
                        Type::Named(name) => Some(self.annotation(name, p)?),
                        Type::Dynamic if module_scope => self
                            .module
                            .and_then(|(prepared, m)| prepared.global_record(m, &param.name)),
                        _ => None,
                    };
                    let mut slot = if matches!(
                        param.ty,
                        Type::Named(_) | Type::Array(..) | Type::DynArray(_)
                    ) && self.parse_target(expr)
                    {
                        self.json_parse(expr, self.declared_kind(&param.ty, p)?, p)?
                    } else if let Some(id) = join
                        && matches!(expr.kind, E::Choose(..))
                    {
                        self.typed_expr(expr, Kind::Record(id))?
                    } else if matches!(param.ty, Type::Array(..) | Type::DynArray(_))
                        && matches!(expr.kind, E::Choose(..) | E::Spread(..))
                    {
                        self.typed_expr(expr, self.declared_kind(&param.ty, p)?)?
                    } else if param.ty != Type::Dynamic
                        && let E::Array(items) = &expr.kind
                    {
                        let expected = self.declared_kind(&param.ty, p)?;
                        self.literal(Some(expected), items, expr.pos, LiteralContext::Declared)?
                    } else {
                        let wide = match param.ty {
                            Type::I64 => Wide::Long,
                            Type::U64 => Wide::Unsigned,
                            _ => Wide::No,
                        };
                        self.expr_with_tail(expr, None, wide)?
                    };
                    if matches!(param.ty, Type::Array(..) | Type::DynArray(_)) {
                        slot = self.convert(slot, self.declared_kind(&param.ty, p)?, p)?;
                    } else if let Type::Named(name) = &param.ty {
                        let ty = Kind::Record(self.annotation(name, p)?);
                        let checked = self.convert(slot, ty, p)?;
                        if *mutable || slot.1 == Kind::Variant {
                            slot = checked;
                        }
                    } else if param.ty != Type::Dynamic {
                        slot = self.convert(slot, kind(&param.ty, p)?, p)?;
                    }
                    // Expressions other than a bare name already produce a fresh
                    // temporary. Never share storage with a writable binding.
                    if let E::Name(name) = &expr.kind
                        && self.locals.contains_key(name)
                        && (self.scoped(slot.1)
                            || *mutable
                            || self.binding(name, expr.pos)?.mutable)
                    {
                        slot = self.snapshot(slot, p)?;
                    }
                    let constrained = param.ty != Type::Dynamic
                        || !*mutable
                            && slot.1.element().is_some_and(|k| k.fixed_leaf().wide())
                            && self.constrained_target(expr);
                    self.define(
                        &param.name,
                        Binding {
                            slot,
                            mutable: *mutable,
                            constrained,
                            module_scope,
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
                    if self.module.is_none() && target.slot.1.array() {
                        return Err(p.error("unsupported JX backend inline array rebinding"));
                    }
                    let mark = self.pending;
                    // An inferred dynamic array argument is not a declaration
                    // constraint on the next value assigned to that name.
                    let value = if target.constrained
                        && (target.slot.1.array()
                            || target.slot.1.record_choice(expr)
                            || target.slot.1 == Kind::ULong
                            || !target.module_scope && target.slot.1 == Kind::Long)
                    {
                        if target.module_scope {
                            self.store_expr(expr, target.slot.1, p)?
                        } else if target.slot.1 == Kind::ULong {
                            self.contextual_expr(expr, Wide::Unsigned)?
                        } else {
                            self.typed_expr(expr, target.slot.1)?
                        }
                    } else {
                        self.expr(expr)?
                    };
                    // Evaluate before replacing the binding. A new version
                    // owns its snapshot even if the RHS was another name.
                    if !target.constrained
                        && self.module.is_some_and(|(prepared, module)| {
                            prepared.fresh_slot(module, self.current.and_then(|s| s.instance), name)
                        })
                    {
                        let storage = self.binding_storage(name, value, p)?;
                        let slot = if storage.0 != value.0 && self.scoped(storage.1) {
                            storage
                        } else {
                            self.snapshot(storage, p)?
                        };
                        self.replace_binding(name, target, slot, mark, p);
                        continue;
                    }
                    let value = if target.constrained
                        || target.slot.1 == Kind::Variant
                        || value.1 == Kind::LeaseChoice && target.slot.1 == Kind::Lease
                    {
                        self.convert(value, target.slot.1, p)?
                    } else if value.1 == Kind::Variant {
                        self.unbox(value, target.slot.1, p)?
                    } else if matches!(target.slot.1, Kind::Record(_)) {
                        self.convert_operand(value, target.slot.1, p)?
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
                    let array = self.expr(target)?;
                    if array.1 == Kind::Variant {
                        let index = self.expr(index)?;
                        self.set_dynamic_index(array, index, rhs, update.as_ref(), p)?;
                        self.leave(p, mark, true);
                        continue;
                    }
                    let index = self.subscript(index, false, p)?;
                    let element = array
                        .1
                        .element()
                        .ok_or_else(|| target.pos.error("JX backend: expected an array"))?;
                    let value = if let Some(update) = update {
                        // Check and snapshot the old element before RHS effects.
                        // The final store must reload the descriptor and check again.
                        let old = self.slot(element, update.index_pos)?;
                        self.emit(update.index_pos, Op::Index(old, array, index));
                        if matches!(update.op, "??" | "&&" | "||") {
                            self.conditional_store(old, update.op, update.op_pos, |s| {
                                let value = s.store_expr(rhs, element, p)?;
                                s.emit(p, Op::Store(array, index, value));
                                Ok(())
                            })?;
                            self.leave(p, mark, true);
                            continue;
                        }
                        if element == Kind::Variant {
                            let right = self.expr(rhs)?;
                            let literal = unsigned_literal(rhs);
                            self.dynamic_binary(update.op_pos, update.op, old, right, literal)?
                        } else if element == Kind::ULong {
                            let right = self.unsigned_operand(rhs)?;
                            if right.1 == Kind::Variant {
                                let v = self.dynamic_binary(
                                    update.op_pos,
                                    update.op,
                                    old,
                                    right,
                                    None,
                                )?;
                                self.convert(v, element, p)?
                            } else {
                                self.ulong_binary(update.op_pos, update.op, old, right)?
                            }
                        } else {
                            let right = self.update_operand(rhs, element, update.op_pos)?;
                            let valid = match element {
                                Kind::Float => float_kind(update.op) == Some(Kind::Float),
                                Kind::Int | Kind::Long => binary_kind(update.op) == Some(Kind::Int),
                                Kind::Text => update.op == "+",
                                _ => false,
                            };
                            if !valid {
                                return Err(update
                                    .op_pos
                                    .error("unsupported JX backend array update"));
                            }
                            if right.1 == Kind::Variant {
                                let v = self.dynamic_binary(
                                    update.op_pos,
                                    update.op,
                                    old,
                                    right,
                                    None,
                                )?;
                                self.convert(v, element, p)?
                            } else {
                                let dst = self.slot(element, update.op_pos)?;
                                self.emit(update.op_pos, Op::Binary(dst, update.op, old, right));
                                dst
                            }
                        }
                    } else if array.1.fixed_len().is_some()
                        && element.fixed_leaf().wide()
                        && !self.constrained_target(target)
                    {
                        // A raw VM array accepts a different scalar or row.
                        // Widening its elements changes later arithmetic.
                        self.expr(rhs)?.expect(element, rhs.pos)?
                    } else if array.1.fixed_len().is_some()
                        && element.fixed_leaf().dynamic()
                        && !self.constrained_target(target)
                    {
                        let value = self.expr(rhs)?;
                        if value.1 != element {
                            return Err(p.error("strict AOT cannot prove the nested array constraint; add an explicit array type"));
                        }
                        value
                    } else {
                        self.store_expr(rhs, element, p)?
                    };
                    self.emit(p, Op::Store(array, index, value));
                    self.leave(p, mark, true);
                }
                S::Evaluate(expr) => {
                    let mark = self.pending;
                    // This is the only context that can discard Unit. Nested
                    // arguments still pass through the ordinary value check.
                    let v = self.expression(expr, None, Wide::No)?;
                    self.leave(p, mark, true);
                    if self.scoped(v.1) && !matches!(expr.kind, E::Name(_)) {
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
                        && matches!(e.kind, E::Literal(Value::Null)) =>
                {
                    self.leave(p, 0, false);
                    let unit = self.imm(p, Kind::Unit, 0)?;
                    self.emit(p, Op::Return(unit));
                }
                S::Return(e) => self.tail(p, e)?,
                S::Throw(expr) => {
                    let mut message = self.expr(expr)?;
                    if message.1 == Kind::Variant {
                        let valid = self.is_kind(message, Kind::Text, p)?;
                        self.emit(p, Op::Require(valid, "throw expects a string".into()));
                        message = self.unbox(message, Kind::Text, p)?;
                    } else if message.1 != Kind::Text {
                        message = self.slot(Kind::Text, p)?;
                        self.emit(p, Op::Text(message, "throw expects a string".into()));
                    }
                    self.emit(p, Op::Throw(message));
                }
                S::Try(body, handler) => {
                    let mark = self.pending;
                    let enter = self.emit(p, Op::Protect(0));
                    self.pending += 1;
                    self.protected += 1;
                    self.block(body)?;
                    self.protected -= 1;
                    self.leave(p, mark, true);
                    let end = self.emit(p, Op::Jump(0));
                    self.bind(enter);
                    let slot = self.slot(Kind::Text, p)?;
                    self.emit(p, Op::Caught(slot));
                    let outer = self.locals.clone();
                    self.locals.insert(
                        "#caught".into(),
                        Some(Binding {
                            slot,
                            mutable: false,
                            constrained: false,
                            module_scope: false,
                        }),
                    );
                    self.block(handler)?;
                    self.locals = outer;
                    self.bind(end);
                }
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
                    let test = self.typed_expr(cond, Kind::Bool)?;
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
    shadowed_casts: &[&str],
) -> Result<(Function, CleanupAdapters)> {
    let mut lower = Lower::new(resolve, Some(sig), module);
    for &name in shadowed_casts {
        lower.locals.insert(name.into(), None);
    }
    lower.parameters(params, sig, pos)?;
    lower.f.result = Some(sig.result);
    lower.block(body)?;
    // Destructured parameters can install drops before the body scope.
    // Close that outer scope too, including the pads for exceptional exits.
    lower.leave(pos, 0, true);
    if sig.result == Kind::Unit || sig.result == Kind::Variant && crate::syntax::falls_through(body)
    {
        let empty = lower.imm(pos, sig.result, 0)?;
        lower.emit(pos, Op::Return(empty));
        return Ok((lower.f, lower.adapters));
    }
    // Self tail calls become jumps to the entry, with no Return instruction.
    // Verify source completion here and check exits on the linked graph.
    if !crate::syntax::returns_on_all_paths(body) {
        return Err(pos.error("JX backend requires a return on every path"));
    }
    Ok((lower.f, lower.adapters))
}

pub(super) struct Candidate {
    pub args: Vec<Kind>,
    pub result: Kind,
    // The entry comes first. Original module IDs remain stable for relocations.
    pub group: Vec<(usize, Rc<Function>)>,
}

enum ExitPolicy {
    Value,
    ValueOrError,
}

// A standalone tail cycle can report a checked fault even if it never returns
// a value. The JIT still requires a possible value exit. Neither policy admits
// a cycle of pure tail transfers, or relies on dead code after a transfer.
fn missing_exit<'a>(
    functions: impl Iterator<Item = (usize, &'a Function)> + Clone,
    policy: ExitPolicy,
) -> Option<usize> {
    let mut callers: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut exits = HashSet::new();
    let mut pending = Vec::new();
    for (id, f) in functions.clone() {
        // As in verify_edges, every reachable loop header has a forward
        // entry. A backedge (including a self tail jump) adds no new paths.
        let mut reachable = vec![false; f.ops.len() + 1];
        reachable[0] = true;
        for (pc, (_, op)) in f.ops.iter().enumerate() {
            if !reachable[pc] {
                continue;
            }
            let effects = op.effects();
            if matches!(op, Op::Return(_))
                || matches!(policy, ExitPolicy::ValueOrError) && effects.may_fail
            {
                exits.insert(id);
                pending.push(id);
                break;
            }
            match op {
                Op::Call(None, target, _) | Op::TailView(_, _, target, _) => {
                    callers.entry(*target).or_default().push(id);
                }
                Op::Route(arms) => {
                    for (_, target) in arms {
                        callers.entry(*target).or_default().push(id);
                    }
                }
                _ => {}
            }
            if effects.flow.falls_through() {
                reachable[pc + 1] = true;
            }
            if let Some(to) = effects.flow.target()
                && let Some(slot) = reachable.get_mut(to)
            {
                *slot = true;
            }
        }
    }
    while let Some(target) = pending.pop() {
        if let Some(ids) = callers.remove(&target) {
            for id in ids {
                if exits.insert(id) {
                    pending.push(id);
                }
            }
        }
    }
    functions.map(|(id, _)| id).find(|id| !exits.contains(id))
}

// An export retains only its closed IR graph, never a VM frame, executable
// address or a reference to a dependency's hot counter. A transitive call
// still needs the original module for diagnostics, even after inlining.
pub(super) struct Definition {
    signature: Signature,
    pub candidate: Candidate,
    pub modules: HashMap<usize, usize>,
}

#[cfg(test)]
pub(super) fn candidates(body: &[Stmt], abi: Convention) -> Vec<(String, Candidate)> {
    jit_definitions(body, abi, 0, 0, |_| false, HashMap::new())
        .into_iter()
        .map(|(name, definition)| (name, definition.candidate))
        .collect()
}

// A rejected callee disqualifies its callers, not unrelated functions, and
// never becomes a VM callback from RX code. Imports are resolved by their
// local alias exactly once. Their IR already names globally unique targets.
pub(super) fn jit_definitions(
    body: &[Stmt],
    abi: Convention,
    module: usize,
    first: usize,
    shadows: impl Fn(&str) -> bool,
    imports: HashMap<&str, &Definition>,
) -> Vec<(String, Definition)> {
    let mut symbols = HashMap::new();
    for (id, stmt) in body.iter().enumerate() {
        if let S::Function(name, params, result, _) = &stmt.kind
            && !name.starts_with('#')
            // The VM entry ABI carries four arguments and no omission mask.
            && params.len() <= abi.registers.len() && Param::required_count(params) == params.len()
            && let Ok(sig) = signature(abi, first + id, params, params.iter().map(|p| &p.ty), Some(result), stmt.pos)
            // VM references are not native pool offsets or ELF descriptors.
            && sig.args.iter().chain([&sig.result]).all(|ty| matches!(ty, Kind::Int | Kind::Long | Kind::Bool | Kind::Float))
        {
            symbols.insert(name.clone(), sig);
        }
    }
    // Never reinterpret an unsupported module declaration or imported
    // binding as a numeric conversion in an otherwise eligible function.
    let shadowed_casts = Type::NUMERIC_CONVERSIONS
        .into_iter()
        .filter(|&name| {
            !symbols.contains_key(name)
                && !imports.contains_key(name)
                && (shadows(name)
                    || body
                        .iter()
                        .any(|s| s.kind.declared_names().any(|n| n == name)))
        })
        .collect::<Vec<_>>();
    let mut lowered = HashMap::new();
    for import in imports.values() {
        for (id, function) in &import.candidate.group {
            lowered
                .entry(*id)
                .or_insert_with(|| (import.modules[id], Rc::clone(function)));
        }
    }
    for sig in symbols.values() {
        let stmt = &body[sig.index - first];
        let S::Function(_, params, _, inner) = &stmt.kind else {
            unreachable!()
        };
        // JIT cannot rule out a non-scalar or imported binding named String.
        if let Ok((f, _)) = lower(
            &|n, _| {
                symbols
                    .get(n)
                    .or_else(|| imports.get(n).map(|def| &def.signature))
            },
            sig,
            params,
            inner,
            stmt.pos,
            None,
            &shadowed_casts,
        ) && f.verify_inline_arrays().is_ok()
            && !f.ops.iter().any(|(_, op)| {
                op.allocates()
                    || matches!(
                        op,
                        Op::Print(_) | Op::Defer { .. } | Op::Protect(_) | Op::Throw(_)
                    )
            })
        {
            lowered.insert(sig.index, (module, Rc::new(f)));
        }
    }
    body.iter()
        .filter_map(|stmt| {
            let S::Function(name, ..) = &stmt.kind else {
                return None;
            };
            let sig = symbols.remove(name)?;
            let mut group = Vec::new();
            let mut modules = HashMap::new();
            let mut pending = vec![sig.index];
            let mut seen = HashSet::from([sig.index]);
            while let Some(id) = pending.pop() {
                let (owner, f) = lowered.get(&id)?;
                modules.insert(id, *owner);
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
            if missing_exit(
                group.iter().map(|(id, f)| (*id, f.as_ref())),
                ExitPolicy::Value,
            )
            .is_some()
            {
                return None;
            }
            Some((
                name.clone(),
                Definition {
                    candidate: Candidate {
                        args: sig.args.clone(),
                        result: sig.result,
                        group,
                    },
                    signature: sig,
                    modules,
                },
            ))
        })
        .collect()
}

pub(super) struct DisplayLayout {
    pub name: String,
    pub fields: Vec<(String, Kind)>,
}

/// The fields of a record type that some function uses.
pub(super) struct RecordLayout {
    pub id: usize,
    pub name: String,
    /// Inherited fields come first, in the order of the parent.
    pub fields: Vec<(String, Kind)>,
    pub parent: Option<crate::value::StructId>,
    /// The types of the instances that a slot of this type can hold.
    pub variants: Vec<crate::value::StructId>,
}

/// An exported function with fixed argument types.
#[derive(Clone, Copy)]
pub(super) struct Export {
    pub id: usize,
    /// Declared parameters. Any slots after them are masks of omitted ones.
    pub params: usize,
    /// Parameters without a default. They come first.
    pub required: usize,
}

pub(super) struct Program<'a> {
    pub entry: Option<usize>,
    /// Names exported by the entry module, in order, with the functions that
    /// an outside caller can reach.
    pub exports: Vec<(String, Option<Export>)>,
    pub displays: std::collections::BTreeMap<usize, DisplayLayout>,
    /// Every record type of a slot, and those its fields and parents lead to.
    /// An interface has no fields. A type with a dynamic field is missing.
    pub records: HashMap<crate::value::StructId, RecordLayout>,
    pub functions: Vec<Function>,
    pub sources: Vec<&'a str>,
    pub initializers: usize,
}

impl Program<'_> {
    /// Functions that can run, starting from the module bodies and `roots`. A
    /// module may define more than the program uses.
    pub(super) fn reachable(
        &self,
        roots: impl Iterator<Item = usize>,
    ) -> std::collections::BTreeSet<usize> {
        let mut live = std::collections::BTreeSet::new();
        let mut next = (0..self.initializers).chain(roots).collect::<Vec<_>>();
        while let Some(id) = next.pop() {
            if !live.insert(id) {
                continue;
            }
            for (_, op) in &self.functions[id].ops {
                match op {
                    Op::Call(_, target, _)
                    | Op::TailView(_, _, target, _)
                    | Op::Defer {
                        target: Some(target),
                        ..
                    } => next.push(*target),
                    Op::Route(arms) => next.extend(arms.iter().map(|arm| arm.1)),
                    _ => {}
                }
            }
        }
        live
    }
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
    let mut attach = |f: &mut Function, adapters: CleanupAdapters, source| {
        for (pc, adapter) in adapters {
            let Op::Defer { target, .. } = &mut f.ops[pc].1 else {
                unreachable!()
            };
            *target = Some(route_base + routes.len());
            routes.push((source, adapter));
        }
    };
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
        attach(&mut main.f, main.adapters, m.source.as_str());
        functions.push(main.f);
        sources.push(m.source.as_str());
    }
    for instance in prepared.instances() {
        let source = graph.modules[instance.module].source.as_str();
        let resolve = |name: &str, e: &Expr| target(instance.module, Some(instance.id), name, e);
        let sig = &signatures[&instance.id];
        let (mut function, adapters) = lower(
            &resolve,
            sig,
            instance.params,
            instance.body,
            instance.pos,
            Some((&prepared, instance.module)),
            &[],
        )
        .map_err(|e| ModuleError::new(source, e))?;
        if sig.layout.is_some() {
            debug_assert_eq!(sig.index, functions.len());
            attach(&mut function, adapters, source);
            functions.push(function);
            sources.push(source);
        }
    }
    for (source, f) in routes {
        sources.push(source);
        functions.push(f);
    }
    let mut displays = std::collections::BTreeMap::new();
    let mut json_records = HashSet::new();
    let mut offsets = HashMap::new();
    for (f, source) in functions.iter_mut().zip(&sources) {
        for (pos, op) in &mut f.ops {
            records::verify(&prepared, *pos, op, &mut offsets)
                .map_err(|e| ModuleError::new(source, e))?;
            if let Op::JsonParse(dst, ..) = op {
                records::json_layouts(&prepared, dst.1, *pos, &mut json_records, &mut displays)
                    .map_err(|e| ModuleError::new(source, e))?;
            }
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
    if let Some(id) = missing_exit(
        functions.iter().enumerate().skip(initializers),
        ExitPolicy::ValueOrError,
    ) {
        let pos = functions[id]
            .ops
            .iter()
            .find(|(_, op)| {
                matches!(
                    op,
                    Op::Jump(0) | Op::Call(None, ..) | Op::TailView(..) | Op::Route(_)
                )
            })
            .or_else(|| functions[id].ops.first())
            .expect("a lowered function has at least one instruction")
            .0;
        return Err(ModuleError::new(
            sources[id],
            pos.error("JX backend: tail call cycle without a value or error exit"),
        ));
    }
    let export = |name: &str| {
        prepared
            .local_function(initializers - 1, name)
            .and_then(|id| signatures.get(&id))
            .filter(|sig| sig.layout.is_some() && !sig.rest)
            .map(|sig| Export {
                id: sig.index,
                params: sig.args.len(),
                required: sig.required,
            })
    };
    let mut exports = graph.modules[initializers - 1]
        .exports
        .iter()
        .map(|name| (name.clone(), export(name)))
        .collect::<Vec<_>>();
    exports.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(Program {
        entry: name
            .and_then(export)
            .filter(|e| e.required == e.params)
            .map(|e| e.id),
        exports,
        displays,
        records: records::layouts(&prepared, &functions),
        functions,
        sources,
        initializers,
    })
}
