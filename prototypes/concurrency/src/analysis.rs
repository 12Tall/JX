//! Compile a small, explicitly typed borrow IR. Instruction numbers name
//! values as well as source locations. This is not the JX parser or VM.
use crate::buffer::Access;
use std::ops::Range;

mod check;
mod execute;
pub use crate::flow::Error as FlowError;
pub use execute::scheduled::{Receipt, Report, Schedule};
pub use execute::{Execution, Mode, Payload, Trap};

pub type Pc = usize;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Base {
    /// Fresh storage, not reachable from caller-provided handles.
    Local(usize),
    /// Two different inputs may be aliases. Always check actual storage.
    Input(usize),
    /// No trackable origin, never eligible for a safe borrow.
    Opaque,
}

#[derive(Clone, Debug)]
pub struct Place {
    base: Base,
    range: Range<usize>,
    field: Option<&'static str>,
}
impl Place {
    pub fn new(base: Base, range: Range<usize>) -> Self {
        Self {
            base,
            range,
            field: None,
        }
    }
    /// Field offsets are supplied by the record layout, not inferred from
    /// spelling. Two names can denote the same bytes.
    pub fn field(mut self, name: &'static str, offsets: Range<usize>) -> Option<Self> {
        self = self.slice(offsets)?;
        self.field = Some(name);
        Some(self)
    }
    pub fn slice(mut self, offsets: Range<usize>) -> Option<Self> {
        if self.range.start > self.range.end
            || offsets.start > offsets.end
            || offsets.end > self.range.len()
        {
            return None;
        }
        self.range = self.range.start + offsets.start..self.range.start + offsets.end;
        Some(self)
    }
    pub fn field_name(&self) -> Option<&'static str> {
        self.field
    }
}

/// Synchronous non-retaining function body. The optional result aliases
/// one argument. Parameter numbers here are not caller instruction numbers.
#[derive(Clone, Debug)]
pub struct Function {
    pub arity: usize,
    pub body: Vec<Action>,
    pub returns: Option<usize>,
}
#[derive(Clone, Copy, Debug)]
pub enum Action {
    Read(usize),
    Write(usize, u8),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Transfer {
    Auto,
    Move,
    Copy,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Escape {
    Return,
    Background,
    Foreign,
}

#[derive(Clone, Debug)]
pub enum Op {
    Borrow(Place, Access),
    Alias(Pc),
    Read(Pc),
    Write(Pc, u8),
    Capture(Vec<Pc>),
    Invoke(Pc),
    Call {
        function: usize,
        args: Vec<Pc>,
    },
    DeferRead(Pc),
    ErrDeferRead(Pc),
    /// Scoped read-only child. Join explicitly or at scope exit.
    Spawn(Pc),
    Join(Pc),
    Suspend,
    /// Only the accepted edge consumes the original local (except Copy).
    Submit {
        local: usize,
        how: Transfer,
        accepted: Pc,
        rejected: Pc,
    },
    Branch(Pc, Pc),
    Jump(Pc),
    /// Terminal address escape, not an ordinary byte read.
    Escape(Pc, Escape),
    Cancel,
    End,
}

#[derive(Default, Debug, Clone)]
pub struct Program {
    /// Sizes in bytes; each invocation creates fresh zeroed allocations.
    pub locals: Vec<usize>,
    pub inputs: usize,
    pub functions: Vec<Function>,
    pub ops: Vec<Op>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Diagnostic {
    Limit,
    Flow(FlowError),
    InvalidFunction(usize),
    Invalid(Pc),
    Untracked(Pc),
    ReadOnly { loan: Pc, at: Pc },
    Overlap { loan: Pc, at: Pc },
    Reentered { loan: Pc, at: Pc },
    Borrowed { loan: Pc, at: Pc },
    Moved { transfer: Pc, at: Pc },
    UnsafeEscape(Pc),
    Child(Pc),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Lifetime {
    Local,
    Frame,
    Heap,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Direct,
    Checked,
    ScopedRead,
    Move,
    Copy,
    Promote,
}

#[derive(Debug)]
enum Value {
    Unit,
    Loan(Pc),
    Closure(Vec<Pc>),
    Child,
}
impl Value {
    fn roots(&self) -> &[Pc] {
        match self {
            Self::Loan(id) => std::slice::from_ref(id),
            Self::Closure(ids) => ids,
            _ => &[],
        }
    }
}
#[derive(Debug)]
struct Edge {
    next: usize,
    release: Vec<Pc>,
}
#[derive(Debug)]
struct Step {
    pc: Pc,
    edges: Vec<Edge>,
}

/// The proof and its program cannot be separated or edited after validation.
#[derive(Debug)]
pub struct Compiled {
    program: Program,
    values: Vec<Value>,
    steps: Vec<Step>,
    decisions: Vec<Option<Decision>>,
    lifetimes: Vec<Lifetime>,
}
impl Compiled {
    pub fn decision(&self, pc: Pc) -> Option<Decision> {
        self.decisions.get(pc).copied().flatten()
    }
    pub fn lifetime(&self, local: usize) -> Option<Lifetime> {
        self.lifetimes.get(local).copied()
    }
    pub fn states(&self) -> usize {
        self.steps.len()
    }
}
