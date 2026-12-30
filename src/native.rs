//! Strict MVP backend: emit typed Rust and use the host Rust
//! toolchain to produce a Linux/musl ELF. No JX source or VM in the output.
mod hints;
mod infer;
mod inherit;
mod poly;
mod tail;

use crate::lexer::{Pos, Result};
use crate::module::{Module, ModuleError, ModuleGraph, ModuleResult};
use crate::scope::{Local, Scope as SlotScope};
use crate::syntax::{
    CallArgs, Expr, Expression, NESTING_LIMIT, Param, Pattern, PatternKind, PatternRead,
    RecordDecl, RecordKind, Statement, Stmt, bind_named,
};
use crate::value::{
    ArrayMethod, BuiltinMethod, StringMethod, StructDef, StructId, Type, Unsigned, Value,
};
use crate::vm::loan;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::{self, Command, Stdio};

struct FunctionDecl<'a> {
    name: &'a str,
    params: &'a [Param],
    body: &'a [Stmt],
    pos: Pos,
}

impl<'a> FunctionDecl<'a> {
    // A test at entry reads the parameter before any possible reassignment.
    // Both exits must be single returns, with no fallthrough or cleanup.
    fn array_exits(&self) -> Option<(&'a str, &'a [Stmt], &'a [Stmt])> {
        let (first, tail) = self.body.split_first()?;
        let Statement::If(test, yes, no) = &first.kind else {
            return None;
        };
        let Expression::Name(name) = &test.kind else {
            return None;
        };
        let other = match (no.is_empty(), tail.is_empty()) {
            (true, false) => tail,
            (false, true) => no,
            _ => return None,
        };
        for arm in [yes.as_slice(), other] {
            let [stmt] = arm else { return None };
            let Statement::Return(Expr {
                kind: Expression::Array(_),
                ..
            }) = &stmt.kind
            else {
                return None;
            };
        }
        Some((name, yes, other))
    }

    fn instance_body(&self, branch: Option<bool>) -> &'a [Stmt] {
        match branch {
            None => self.body,
            Some(taken) => {
                let (_, yes, no) = self.array_exits().expect("specialized array exits");
                if taken { yes } else { no }
            }
        }
    }
}

// Inherited defaults from different files can have identical positions in
// the same body. Use AST identity (never dereferenced), plus the instance.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Owner {
    Module(usize),
    Function(usize),
}

type Sites = HashMap<(Owner, *const Expr), usize>;

#[derive(Clone)]
struct Signature {
    rest: bool,
    module: usize,
    decl: usize,
    // The declaring class stays fixed when the receiver is specialized.
    method_of: Option<StructId>,
    template: bool,
    // Only a literal boolean at the call site may select a single exit.
    array_branch: Option<bool>,
    // Supplied unannotated optional arguments need not match their defaults.
    supplied: HashSet<usize>,
    // A reassigned nominal parameter keeps its declared bound instead of
    // narrowing to the incoming layout. Shadowed names are conservative here.
    rebound: HashSet<usize>,
    inferred_result: bool,
    // Methods without a payload use the unit calling convention. The JX
    // backend materializes null at value uses. Rust AOT only allows discard.
    unit: bool,
    params: Vec<Type>,
    param_names: Vec<String>,
    required: usize,
    result: Type,
    // A class annotation may admit several layouts. Emission still requires
    // one exact result layout per specialization, proved by its return paths.
    result_bound: Option<Type>,
    tail_group: Option<usize>,
}

impl Signature {
    fn specializes_input(&self, defs: &Definitions, i: usize) -> bool {
        self.params[i] == Type::Dynamic
            || !self.rebound.contains(&i) && defs.open_class(&self.params[i])
    }

    fn param_type(&self, i: usize) -> String {
        let ty = rust_type(&self.params[i]);
        if i < self.required {
            ty
        } else {
            format!("Option<{ty}>")
        }
    }
}

struct Global {
    captured: bool,   // function, import or read before initialization
    ty: Option<Type>, // Filled in before lowering any function body.
    class_bound: Option<Type>,
    annotated: bool,
    constrained_alias: bool,
    mutable: bool,
}

// Keep the shared lexical slot layout, but track which static slot types are
// only for code generation and do not correspond to a VM cast boundary.
#[derive(Default)]
struct Scope<'a> {
    layout: SlotScope<'a>,
    parent: Option<&'a Self>,
    inferred: HashSet<usize>,
    drop_slots: Vec<usize>,
    drop_cursor: Option<usize>,
}

fn element_leaf(mut ty: &Type) -> &Type {
    while let Type::Array(inner, _) | Type::DynArray(inner) = ty {
        ty = inner;
    }
    ty
}

impl<'a> Scope<'a> {
    fn new(parent: Option<&'a Self>, body: &'a [Stmt]) -> Self {
        Self {
            layout: SlotScope::new(parent.map(|s| &s.layout), body),
            parent,
            ..Self::default()
        }
    }

    fn tail_drops(&self) -> String {
        let mut drops = String::new();
        let mut scope = Some(self);
        while let Some(current) = scope {
            for slot in &current.drop_slots {
                write!(drops, "drop(v{slot});").unwrap();
            }
            if let Some(slot) = current.drop_cursor {
                write!(drops, "drop(cursor{slot});").unwrap();
            }
            scope = current.parent;
        }
        drops
    }

    fn define(
        &mut self,
        defs: &Definitions,
        name: &'a str,
        ty: Type,
        mutable: bool,
        annotated: bool,
    ) -> usize {
        if defs.observable_drop(&ty) {
            self.drop_slots.push(self.layout.slots);
        }
        let index = self.layout.define(name, ty, mutable);
        if !annotated {
            self.inferred.insert(index);
        }
        index
    }

    fn lookup(&self, name: &str, pos: Pos) -> Result<Option<Local>> {
        self.layout.lookup(name, pos)
    }

    fn annotated(&self, index: usize) -> bool {
        match self.parent {
            Some(parent) if index < parent.layout.slots => parent.annotated(index),
            _ => !self.inferred.contains(&index),
        }
    }
}

#[derive(Clone, Copy)]
enum Symbol {
    Function(usize),
    Builtin(crate::stdlib::Builtin),
    Struct {
        id: StructId,
        constructor: Option<usize>,
    },
    Global(usize),
}

impl Symbol {
    fn function_id(self) -> Option<usize> {
        match self {
            Self::Function(id) => Some(id),
            Self::Struct { constructor, .. } => constructor,
            Self::Global(_) | Self::Builtin(_) => None,
        }
    }
}

#[derive(Clone, Copy)]
struct Binding {
    symbol: Symbol,
    imported: bool,
}

type Symbols<'a> = HashMap<&'a str, Binding>;

#[derive(Default)]
struct Definitions {
    machine: bool,
    u64s: bool, // a dynamic value can hold a u64
    // Possible receivers of a chained property access, in discovery order.
    dynamic_layouts: Vec<Type>,
    // Stable AST name addresses, like expression addresses in `sites`.
    // An assignment can start a new version. Only versions shared by
    // paths carrying different layouts need a tagged storage slot.
    fresh_slots: HashSet<(Owner, *const str)>,
    boxed_slots: HashSet<(Owner, *const str)>,
    // A conditional or an array literal can need tags in just one specialization.
    boxed_exprs: HashSet<(Owner, *const Expr)>,
    // Array literals with a u64 element, whose literal elements are u64 too.
    u64_arrays: HashSet<(Owner, *const Expr)>,
    // Literals, pattern reads and mutable bindings can see different
    // closure classes in each specialization.
    lambda_views: HashMap<(Owner, LambdaSite), StructId>,
    lambda_joins: HashMap<(Owner, *const Stmt), Vec<LambdaJoin>>,
    resources: bool,
    tasks: bool,
    cleanup: bool,
    reusable: HashSet<(Owner, *const Expr)>,
    tail_exits: HashSet<(Owner, *const Expr)>,
    functions: Vec<Signature>,
    // Specializations of direct calls, and all resolved instance method calls.
    sites: Sites,
    dispatch_sites: Sites,
    dispatches: Vec<poly::Dispatch>,
    interfaces: HashSet<StructId>,
    interface_methods: HashMap<(StructId, String), usize>,
    contracts: Vec<poly::Contract>,
    implements: HashMap<StructId, HashSet<StructId>>,
    // Record virtual helpers referenced by emitted bodies, not by inference.
    virtual_fields: RefCell<HashSet<(usize, usize)>>,
    used_dispatches: RefCell<BTreeSet<(usize, Option<usize>)>>,
    tail_groups: Vec<Vec<usize>>,
    // IDs index the entire graph, not the spelling or the importing module.
    structs: Vec<StructDef>,
    // Only synthetic cells and closure environments can omit field types.
    // One literal has one layout, even in a specialized factory.
    capture_fields: std::collections::BTreeMap<(usize, usize), (usize, Pos)>,
    // An inferred capture does not impose a VM array constraint.
    capture_reads: HashSet<*const Expr>,
    scoped_records: HashSet<StructId>,
    // An entry even for a class with no methods; plain structs keep their
    // existing builtin-method diagnostics.
    class_methods: HashMap<usize, HashMap<String, usize>>,
    forwards: HashMap<StructId, HashMap<String, String>>,
    parents: HashMap<StructId, StructId>,
    classes_with_children: HashSet<StructId>,
    globals: Vec<Global>,
}

#[derive(Clone, Copy, Default)]
enum Jump {
    #[default]
    Absent,
    Local,
    Relay,
}

impl Jump {
    fn protected(self) -> Self {
        match self {
            Self::Absent => Self::Absent,
            _ => Self::Relay,
        }
    }
}

struct Context<'a> {
    protected: bool,
    on_break: Jump,
    on_continue: Jump,
    source: &'a str,
    symbols: &'a Symbols<'a>,
    defs: &'a Definitions,
    inferring_globals: bool,
    numeric_cast: bool,
    owner: Owner,
    tail_group: Option<usize>,
}

impl Context<'_> {
    fn in_loop(&self) -> Self {
        Self {
            on_break: Jump::Local,
            on_continue: Jump::Local,
            ..*self
        }
    }

    fn can_reuse(&self, expr: &Expr) -> bool {
        self.defs
            .reusable
            .contains(&(self.owner, expr as *const Expr))
    }

    // Rust can extend a borrowed temporary to the end of the enclosing
    // statement. In JX a consumed operand (possibly containing a lease)
    // is gone before evaluation of the next sibling expression.
    fn consume(&self, text: String) -> String {
        if self.defs.resources {
            format!("{{ let result = {text}; result }}")
        } else {
            text
        }
    }

    fn target(&self, name: &str, expr: &Expr) -> Option<usize> {
        let id = self.symbols.get(name)?.symbol.function_id()?;
        self.specialization(id, expr)
    }

    fn specialization(&self, decl: usize, expr: &Expr) -> Option<usize> {
        self.site(expr)
            .filter(|&id| self.defs.functions[id].decl == decl)
            .or_else(|| (!self.defs.functions[decl].template).then_some(decl))
    }

    fn site(&self, expr: &Expr) -> Option<usize> {
        self.defs
            .sites
            .get(&(self.owner, expr as *const Expr))
            .copied()
    }

    fn dispatch(&self, expr: &Expr) -> Option<usize> {
        self.defs
            .dispatch_sites
            .get(&(self.owner, expr as *const Expr))
            .copied()
    }

    fn result_hint<'a>(&self, result: &'a Type) -> Option<&'a Type> {
        match self.owner {
            Owner::Function(id) if self.defs.functions[id].inferred_result => None,
            _ => Some(result),
        }
    }

    fn location(&self, pos: Pos) -> String {
        // Emit a Rust string literal, including when the path needs escaping.
        format!("{:?}", format!("{}:{pos}", self.source))
    }

    fn field(&self, id: StructId, name: &str, pos: Pos) -> Result<(usize, &Type)> {
        let def = &self.defs.structs[poly::layout(id).0];
        let slot = def.slot(name).ok_or_else(|| missing_property(name, pos))?;
        Ok((slot, &def.field_types()[slot]))
    }
}

fn resolve_type(symbols: &Symbols, ty: &Type, pos: Pos) -> Result<Type> {
    Ok(match ty {
        Type::Named(name) => match symbols.get(name.as_str()).map(|b| b.symbol) {
            Some(Symbol::Struct { id, .. }) => Type::Struct(id),
            _ => return Err(pos.error(format!("unknown type '{name}'"))),
        },
        Type::Array(elem, len) => Type::Array(Box::new(resolve_type(symbols, elem, pos)?), *len),
        Type::DynArray(elem) => Type::DynArray(Box::new(resolve_type(symbols, elem, pos)?)),
        Type::Nullable(_) => {
            return Err(pos.error("nullable scalars require the VM or JX machine backend"));
        }
        Type::Dynamic | Type::Number => {
            return Err(pos.error(
                "strict AOT requires an i32, i64, bool, string, array or struct signature",
            ));
        }
        _ => ty.clone(),
    })
}

// Only direct fields and nonempty fixed arrays require another struct to
// exist before construction. Match the VM's constructibility check.
fn required_field_cycle(defs: &[StructDef], base: usize) -> Option<usize> {
    let mut required = vec![0; defs.len()];
    let mut dependents = vec![Vec::new(); defs.len()];
    for (i, def) in defs.iter().enumerate() {
        for mut ty in def.field_types() {
            while let Type::Array(elem, len) = ty {
                if *len == 0 {
                    break;
                }
                ty = elem;
            }
            // Imported structs cannot depend on this module.
            if let Type::Struct(StructId(id)) = ty
                && *id >= base
            {
                required[i] += 1;
                dependents[id - base].push(i);
            }
        }
    }
    let mut ready: Vec<_> = (0..defs.len()).filter(|&i| required[i] == 0).collect();
    while let Some(id) = ready.pop() {
        for &parent in &dependents[id] {
            required[parent] -= 1;
            if required[parent] == 0 {
                ready.push(parent);
            }
        }
    }
    required.iter().position(|&count| count != 0)
}

// Count every array wrapper and the leaf type, as in the parser.
fn type_depth(mut ty: &Type) -> usize {
    let mut depth = 1;
    while let Type::Array(elem, _) | Type::DynArray(elem) = ty {
        depth += 1;
        ty = elem;
    }
    depth
}

fn rust_type(ty: &Type) -> String {
    match ty {
        Type::I32 => "i32".into(),
        Type::I64 => "i64".into(),
        Type::Number => "f64".into(),
        Type::Bool => "bool".into(),
        Type::String => "Rc<str>".into(),
        Type::Buffer => "resource::Buffer".into(),
        Type::Lease => "resource::Lease".into(),
        Type::TaskSlot => "task::Slot".into(),
        Type::Ticket => "task::Ticket".into(),
        Type::Process => unreachable!("VM-only process"),
        Type::Socket => unreachable!("VM-only socket"),
        Type::Regex => unreachable!("VM-only regex"),
        Type::Device => unreachable!("VM-only register bank"),
        Type::Work => "worker::Work".into(),
        Type::Kernel => "simd::Map<fn(i32) -> Result<i32, &'static str>>".into(),
        Type::Array(elem, len) => format!("Array<{}, {len}>", rust_type(elem)),
        Type::DynArray(elem) => format!("DynArray<{}>", rust_type(elem)),
        Type::Struct(_) if poly::bound_id(ty).is_some() => "Poly".into(),
        Type::Struct(StructId(id)) => format!("S{id}"),
        _ => unreachable!("only resolved static types can be emitted"),
    }
}

fn missing_property(name: &str, pos: Pos) -> crate::lexer::Error {
    pos.error(format!("property '{name}' not found"))
}

fn type_label(ty: &Type) -> String {
    match ty {
        Type::I32 => "I32".into(),
        Type::I64 => "I64".into(),
        Type::U64 => "U64".into(),
        Type::Number => "Number".into(),
        Type::Bool => "Bool".into(),
        Type::String => "String".into(),
        Type::Buffer => "buffer".into(),
        Type::Lease => "buffer lease".into(),
        Type::TaskSlot => "task slot".into(),
        Type::Ticket => "task ticket".into(),
        Type::Process => "process".into(),
        Type::Socket => "socket".into(),
        Type::Regex => "regex".into(),
        Type::Device => "register bank".into(),
        Type::Work => "worker handle".into(),
        Type::Kernel => "scalar function".into(),
        Type::Array(elem, len) => format!("Array({}, {len})", type_label(elem)),
        Type::DynArray(elem) => format!("DynArray({})", type_label(elem)),
        Type::Struct(_) => "struct".into(),
        Type::Nullable(inner) => format!("?{}", type_label(inner)),
        Type::Dynamic => "Dynamic".into(),
        Type::Named(name) => name.clone(),
    }
}

fn require(actual: &Type, expected: &Type, pos: Pos) -> Result<()> {
    if actual == expected {
        return Ok(());
    }
    // A nominal mismatch can also sit under identical array wrappers.
    let (mut a, mut e) = (actual, expected);
    loop {
        match (a, e) {
            (_, Type::Struct(_)) => return Err(pos.error("expected matching struct type")),
            (Type::Array(a_elem, a_len), Type::Array(e_elem, e_len)) if a_len == e_len => {
                (a, e) = (a_elem, e_elem);
            }
            (Type::DynArray(a_elem), Type::DynArray(e_elem)) => (a, e) = (a_elem, e_elem),
            _ => break,
        }
    }
    Err(pos.error(format!(
        "strict AOT expected {}, got {}",
        type_label(expected),
        type_label(actual)
    )))
}

fn require_cast(actual: &Type, expected: &Type, pos: Pos) -> Result<()> {
    if actual == expected {
        return Ok(());
    }
    let message = match (expected, actual) {
        (Type::I32, _) => "expected an in-range i32 integer",
        (Type::I64, _) => "expected an in-range i64 integer",
        (Type::Bool, _) => "expected bool",
        (Type::String, _) => "expected string",
        (Type::Array(elem, n), Type::Array(actual_elem, len)) => {
            if n != len {
                return Err(pos.error(format!("expected array of length {n}, got {len}")));
            }
            return require_cast(actual_elem, elem, pos);
        }
        (Type::DynArray(elem), Type::DynArray(actual_elem)) => {
            return require_cast(actual_elem, elem, pos);
        }
        (Type::Array(elem, _), Type::DynArray(actual_elem))
        | (Type::DynArray(elem), Type::Array(actual_elem, _)) => {
            // Strict AOT does not retag aliases, but a mismatched element
            // type is a cast error independently of the array kind.
            require_cast(actual_elem, elem, pos)?;
            return require(actual, expected, pos);
        }
        (Type::Array(..) | Type::DynArray(_), _) => "expected array",
        _ => return require(actual, expected, pos),
    };
    Err(pos.error(message))
}

fn lower_binary(
    op: &str,
    (ty, a): (Type, String),
    (other, b): (Type, String),
    pos: Pos,
    ctx: &Context,
) -> Result<(Type, String)> {
    if matches!(ty, Type::Struct(_)) && crate::syntax::infix_method(op).is_some() {
        return Err(pos.error(crate::value::RESTRICTED_ARITHMETIC));
    }
    let integer = |t: &Type| matches!(t, Type::I32 | Type::I64);
    let numeric = |t: &Type| integer(t) || *t == Type::Number;
    let bitwise = matches!(op, "&" | "|" | "^" | "<<" | ">>" | ">>>");
    if bitwise && !(integer(&ty) && integer(&other)) {
        return Err(pos.error("bitwise operators require integer operands"));
    }
    if matches!(
        (&ty, &other),
        (Type::I64, Type::Number) | (Type::Number, Type::I64)
    ) {
        return Err(pos.error("i64 and f64 require an explicit conversion"));
    }
    if !numeric(&ty) || !numeric(&other) {
        if matches!(op, "==" | "!=") {
            if ty == other {
                return Ok((Type::Bool, format!("({a} {op} {b})")));
            }
            if matches!((&ty, &other), (Type::Struct(_), Type::Struct(_)))
                && (poly::bound_id(&ty).is_some() || poly::bound_id(&other).is_some())
            {
                let not = if op == "!=" { "!" } else { "" };
                return Ok((Type::Bool, format!("{not}same_node(&({a}), &({b}))")));
            }
            return Ok((
                Type::Bool,
                format!("{{ let _ = (&({a}), &({b})); {} }}", op == "!="),
            ));
        }
        if op == "+" && ty == Type::String && other == Type::String {
            return Ok((Type::String, format!("str_concat(&({a}), &({b}))")));
        }
        require(&other, &ty, pos)?;
        return Err(pos.error("expected I32 or I64"));
    }
    let result = if ty == Type::Number || other == Type::Number {
        Type::Number
    } else if ty == Type::I64 || other == Type::I64 {
        Type::I64
    } else {
        require(&other, &ty, pos)?;
        Type::I32
    };
    let convert = |ty: &Type, text: String| match (&result, ty) {
        (Type::I64, Type::I32) => format!("i64::from({text})"),
        (Type::Number, Type::I32) => format!("f64::from({text})"),
        _ => text,
    };
    let (a, b) = (convert(&ty, a), convert(&other, b));
    if bitwise {
        let text = match op {
            "&" | "|" | "^" => format!("({a} {op} {b})"),
            _ => {
                let at = ctx.location(pos);
                let count = if result == Type::I64 {
                    format!("shift_count_i64({b}, {at})")
                } else {
                    format!("shift_count({b}, {at})")
                };
                if op == ">>>" && result == Type::I64 {
                    format!("((({a}) as u64 >> {count}) as i64)")
                } else if op == ">>>" {
                    format!("((({a}) as u32 >> {count}) as i32)")
                } else {
                    format!("({a} {op} {count})")
                }
            }
        };
        return Ok((result, text));
    }
    Ok(match op {
        "==" | "!=" | "<" | ">" | "<=" | ">=" => (Type::Bool, format!("({a} {op} {b})")),
        "/" if result != Type::I64 && !ctx.numeric_cast => {
            return Err(pos.error("unsupported strict AOT operator '/'"));
        }
        "/" if result != Type::I64 => {
            let a = if result == Type::I32 {
                format!("f64::from({a})")
            } else {
                a
            };
            let b = if result == Type::I32 {
                format!("f64::from({b})")
            } else {
                b
            };
            (Type::Number, format!("({a} / {b})"))
        }
        "+" | "-" | "*" | "%" if result == Type::Number => (result, format!("({a} {op} {b})")),
        "/" => return Err(pos.error("i64 and f64 require an explicit conversion")),
        _ => {
            let at = ctx.location(pos);
            if op == "#loan_add" {
                return Ok((result, format!("({a} + {b})")));
            }
            if op == "%" {
                let function = if result == Type::I64 {
                    "i64_rem"
                } else {
                    "int_rem"
                };
                return Ok((result, format!("{function}({a}, {b}, {at})")));
            }
            let method = match op {
                "+" => "checked_add",
                "-" => "checked_sub",
                "*" => "checked_mul",
                _ => return Err(pos.error(format!("unsupported strict AOT operator '{op}'"))),
            };
            let check = if result == Type::I64 {
                "check_i64"
            } else {
                "check"
            };
            (result, format!("{check}({a}.{method}({b}), {at})"))
        }
    })
}

fn lower_index(
    (ty, target): (&Type, &str),
    index: &str,
    target_pos: Pos,
    pos: Pos,
    ctx: &Context,
) -> Result<(Type, String)> {
    let at = ctx.location(pos);
    match ty {
        Type::Array(elem, _) | Type::DynArray(elem) => Ok((
            elem.as_ref().clone(),
            ctx.consume(format!("({target}).get({index}, {at})")),
        )),
        Type::String => Ok((
            Type::String,
            format!("str_index(&({target}), {index}, {at})"),
        )),
        _ => Err(target_pos.error("cannot index non-array in strict AOT")),
    }
}

fn lower_property(
    (ty, target): (&Type, &str),
    prop: &str,
    pos: Pos,
    ctx: &Context,
) -> Result<(Type, String)> {
    match (ty, prop) {
        (Type::Struct(id), _) => {
            let (slot, ty) = ctx.field(*id, prop, pos)?;
            let text = if id != &poly::layout(*id) {
                let bound = poly::layout(*id).0;
                if !ctx.inferring_globals {
                    ctx.defs.virtual_fields.borrow_mut().insert((bound, slot));
                }
                format!("get_b{bound}_f{slot}(&({target}))")
            } else {
                format!("({target}).get_f{slot}()")
            };
            Ok((ty.clone(), text))
        }
        (Type::Array(..) | Type::DynArray(_), "length") => Ok((
            Type::I32,
            ctx.consume(format!("({target}).length({})", ctx.location(pos))),
        )),
        (Type::String, "length") => Ok((
            Type::I32,
            format!("str_len(&({target}), {})", ctx.location(pos)),
        )),
        _ => Err(missing_property(prop, pos)),
    }
}

fn lower_pattern(
    pattern: &Pattern,
    rhs: &Expr,
    vars: &Scope,
    ctx: &Context,
) -> Result<(Vec<Type>, String)> {
    if pattern.options() {
        return Err(pattern
            .pos
            .error("destructuring defaults and rest require the default Linux backend"));
    }
    // For exact-size literal assignments, the fresh outer array cannot escape.
    // Lower its elements to a tuple so each retains its own target annotation
    // (including T[]), with all RHS evaluations still preceding all writes.
    if let (PatternKind::Array, Expression::Array(items)) = (pattern.kind, &rhs.kind)
        && !pattern.nested()
        && items.len() == pattern.bindings.len()
        && pattern
            .bindings
            .iter()
            .all(|b| b.assignment_target.is_some())
    {
        let mut types = Vec::with_capacity(items.len());
        let mut text = String::from("(");
        for (binding, item) in pattern.bindings.iter().zip(items) {
            let name = binding.assignment_target.as_deref().unwrap();
            let local = vars.lookup(name, binding.pos)?;
            let expected = if let Some(field) = name.strip_prefix("#this.") {
                // Implicit fields were resolved before introducing write
                // temporaries. Never take a hint from a same-named global.
                let Some(Local {
                    ty: Type::Struct(id),
                    ..
                }) = vars.lookup("#this", binding.pos)?
                else {
                    unreachable!("field pattern belongs to a method")
                };
                Some(ctx.field(id, field, binding.pos)?.1)
            } else if let Some(var) = &local {
                vars.annotated(var.index).then_some(&var.ty)
            } else if let Some(Symbol::Global(id)) = ctx.symbols.get(name).map(|b| b.symbol) {
                let global = &ctx.defs.globals[id];
                global.ty.as_ref().filter(|_| global.annotated)
            } else {
                None
            };
            let (ty, value) =
                lower_with_context(item, vars, ctx, expected, None, LiteralContext::Write)?;
            types.push(ty);
            write!(text, "{value},").unwrap();
        }
        text.push(')');
        return Ok((types, text));
    }
    let (ty, target) = lower(rhs, vars, ctx)?;
    let validate = |kind: PatternKind, ty: &Type, at: Pos| {
        if matches!(
            (kind, ty),
            (PatternKind::Array, Type::Array(..) | Type::DynArray(_))
                | (PatternKind::Object, Type::Struct(_))
        ) {
            Ok(())
        } else {
            Err(at.error(kind.expected()))
        }
    };
    validate(pattern.kind, &ty, pattern.pos)?;
    // Give each read its own temporary. This includes empty subpatterns,
    // whose parent lookup can fail even though no leaf consumes the value.
    let mut text = format!("{{\nlet target = {target};\n");
    let mut next = 0usize;
    let leaves = crate::syntax::PatternRead::select(
        &pattern.reads,
        (ty, String::from("target")),
        |(parent, name), step| {
            let target = (parent, name.as_str());
            let (ty, read) = if let Some(field) = &step.field {
                lower_property(target, field, step.pos, ctx)?
            } else {
                lower_index(
                    target,
                    &format!("{}i32", step.index),
                    rhs.pos,
                    step.pos,
                    ctx,
                )?
            };
            if let Some((kind, at)) = step.nested {
                validate(kind, &ty, at)?;
            }
            let name = format!("part_{next}");
            next += 1;
            writeln!(text, "let {name} = {read};").unwrap();
            Ok((ty, name))
        },
    )?;
    text.push('(');
    let mut types = Vec::with_capacity(leaves.len());
    for (i, (ty, name)) in leaves.into_iter().enumerate() {
        if i == 0 && pattern.fallible == Some(crate::syntax::PairValue::ByteLength) {
            types.push(Type::I32);
            write!(text, "{name}.len() as i32,").unwrap();
        } else {
            types.push(ty);
            write!(text, "{name},").unwrap();
        }
    }
    text.push_str(")\n}");
    Ok((types, text))
}

fn lower(expr: &Expr, vars: &Scope, ctx: &Context) -> Result<(Type, String)> {
    lower_expected(expr, vars, ctx, None)
}

// Keep the original numeric value until a formatting boundary, including
// the value captured by a deferred print.
fn display_value((ty, value): (Type, String)) -> String {
    if ty == Type::Number {
        format!("JxNumber({value})")
    } else {
        value
    }
}

// Infer numeric overloads from the original expressions before widening
// their results. A defer must capture exactly the same values as a call.
fn builtin_inputs(
    function: &mut crate::stdlib::Builtin,
    args: &[Expr],
    pos: Pos,
    vars: &Scope,
    ctx: &Context,
) -> Result<Vec<(Type, String)>> {
    use crate::stdlib::Builtin;
    let overloaded = matches!(*function, Builtin::Abs | Builtin::Clamp);
    let mut values = args
        .iter()
        .zip(function.signature().0)
        .map(|(arg, ty)| {
            let contextual = !overloaded && !matches!(ty, Type::Dynamic | Type::Number);
            lower_expected(arg, vars, ctx, contextual.then_some(ty))
        })
        .collect::<Result<Vec<_>>>()?;
    if overloaded {
        let types = values.iter().map(|v| v.0.clone()).collect::<Vec<_>>();
        *function = function.math_overload(&types, pos)?;
    }
    for ((actual, value), expected) in values.iter_mut().zip(function.signature().0) {
        match (&*actual, expected) {
            (Type::I32, Type::I64 | Type::Number) => {
                *value = format!("{}::from({value})", rust_type(expected));
                *actual = expected.clone();
            }
            (Type::I64, Type::Number) => {
                return Err(pos.error("i64 and f64 require an explicit conversion"));
            }
            _ => {}
        }
    }
    Ok(values)
}

fn is_component_field(name: &str) -> bool {
    name.starts_with(crate::value::COMPONENT_PREFIX)
}

fn unknown_call(
    defs: &Definitions,
    symbols: &Symbols,
    name: &str,
    pos: Pos,
) -> crate::lexer::Error {
    if matches!(symbols.get(name).map(|b| b.symbol), Some(Symbol::Struct { id, .. }) if defs.interfaces.contains(&id))
    {
        pos.error(format!("cannot construct interface '{name}'"))
    } else {
        pos.error(format!("unknown function '{name}' in strict AOT"))
    }
}

fn call_slots(name: &str, args: &CallArgs, f: &Signature, pos: Pos) -> Result<Vec<usize>> {
    let got = args.values.len();
    if args.named.is_empty() {
        if !(f.required..=f.params.len()).contains(&got) {
            return Err(Param::call_arity_error(
                name,
                &f.param_names,
                f.required,
                got,
                pos,
            ));
        }
        return Ok((0..got).collect());
    }
    bind_named(name, &f.param_names, f.required, got, &args.named, pos)
}

fn capture_names(count: usize) -> String {
    (0..count)
        .map(|i| format!("captured{i}"))
        .collect::<Vec<_>>()
        .join(",")
}

// Evaluate all arguments before checking the call limit, as the VM does.
// A trampoline transition or deferred registration does not enter a frame.
fn invoke(
    ctx: &Context,
    vars: &Scope,
    expr: &Expr,
    target: String,
    count: usize,
    values: &str,
) -> String {
    // Trampoline transitions already drop locals. For ordinary Rust calls
    // in tail position, keep only the newly evaluated arguments alive.
    let drops = if ctx
        .defs
        .tail_exits
        .contains(&(ctx.owner, expr as *const Expr))
    {
        vars.tail_drops()
    } else {
        String::new()
    };
    let frame = if ctx.can_reuse(expr) {
        if drops.is_empty() {
            return format!("{target}(env,{values})");
        }
        String::new()
    } else {
        format!("let _frame = CallFrame::enter({});", ctx.location(expr.pos))
    };
    let names = capture_names(count);
    format!("{{ let ({names}) = ({values}); {frame}{drops} {target}(env,{names}) }}")
}

enum Callee<'a> {
    Direct(&'a str),
    Method(&'a str, (Type, String)),
    Virtual(&'a str, (Type, String), &'a [Type]),
}

fn lower_call(
    callee: Callee,
    args: &CallArgs,
    f: &Signature,
    pos: Pos,
    vars: &Scope,
    ctx: &Context,
    invoke: impl FnOnce(&str) -> String,
) -> Result<String> {
    let (name, mut receiver, hints) = match callee {
        Callee::Direct(name) => (name, None, &ctx.defs.functions[f.decl].params[..]),
        Callee::Method(name, receiver) => {
            (name, Some(receiver), &ctx.defs.functions[f.decl].params[..])
        }
        Callee::Virtual(name, receiver, hints) => (name, Some(receiver), hints),
    };
    let binding = call_slots(name, args, f, pos)?;
    let named = !args.named.is_empty();
    let mut slots = vec![String::from("None"); f.params.len()];
    let mut values = String::new();
    let mut temps = String::new();
    for (i, (arg, slot)) in args.values.iter().zip(binding).enumerate() {
        let expected = &f.params[slot];
        let (actual, text) = if let Some(value) = receiver.take() {
            // The receiver was already lowered to select its nominal method.
            value
        } else {
            let hint = (hints[slot] != Type::Dynamic).then_some(expected);
            lower_expr(arg, vars, ctx, hint, Some(pos))?
        };
        let text = ctx
            .defs
            .convert(&actual, expected, text, pos)
            .map_err(|err| {
                if i == 1 && name.starts_with("operator ") {
                    pos.error(format!("right operand of {name}: {}", err.message))
                } else {
                    err
                }
            })?;
        let value = if named {
            // The tuple evaluates in source order before any temp is bound,
            // including the receiver and arguments with nested named calls.
            write!(values, "{text},").unwrap();
            let temp = format!("arg{i}");
            write!(temps, "{temp},").unwrap();
            temp
        } else {
            text
        };
        slots[slot] = if slot < f.required {
            value
        } else {
            format!("Some({value})")
        };
    }
    let call = invoke(&slots.join(","));
    Ok(if named {
        format!("{{ let ({temps}) = ({values}); {call} }}")
    } else {
        call
    })
}

fn lower_expected(
    expr: &Expr,
    vars: &Scope,
    ctx: &Context,
    expected: Option<&Type>,
) -> Result<(Type, String)> {
    lower_expr(expr, vars, ctx, expected, None)
}

// A fixed Rust layout is not proof of a VM constraint: [typed_row] is
// initially unconstrained even when typed_row has a dynamic-array type.
fn constrained_target(expr: &Expr, vars: &Scope, ctx: &Context) -> Result<bool> {
    Ok(match &expr.kind {
        Expression::Name(name) => match vars.lookup(name, expr.pos)? {
            Some(v) => vars.annotated(v.index),
            None => matches!(ctx.symbols.get(name.as_str()).map(|b| b.symbol),
                Some(Symbol::Global(id)) if ctx.defs.globals[id].annotated
                    || ctx.defs.globals[id].constrained_alias),
        },
        Expression::Property(..) => !ctx.defs.capture_reads.contains(&(expr as *const Expr)),
        Expression::Call(name, _) => ctx
            .target(name, expr)
            .is_some_and(|id| !ctx.defs.functions[id].inferred_result),
        Expression::MethodCall { .. } | Expression::Arithmetic(..) => {
            ctx.site(expr)
                .is_some_and(|id| !ctx.defs.functions[id].inferred_result)
                || ctx
                    .dispatch(expr)
                    .is_some_and(|id| !ctx.defs.dispatches[id].sig.inferred_result)
        }
        Expression::Index(base, _) => constrained_target(base, vars, ctx)?,
        Expression::Choose(_, a, b) => {
            constrained_target(a, vars, ctx)? && constrained_target(b, vars, ctx)?
        }
        _ => false,
    })
}

fn fixed_leaf(mut ty: &Type) -> &Type {
    while let Type::Array(inner, _) = ty {
        ty = inner;
    }
    ty
}

// Immutable aliases preserve an existing array constraint. A mutable
// binding can be rebound to an unconstrained literal of the same shape.
fn constrained_i64_alias(ty: &Type, init: &Expr, vars: &Scope, ctx: &Context) -> Result<bool> {
    Ok(matches!(ty, Type::Array(..))
        && *fixed_leaf(ty) == Type::I64
        && constrained_target(init, vars, ctx)?)
}

// Declarations give integer literals a width. A write still needs the
// destination array shape for [] and dynamic rows, but converts each leaf
// only after evaluating it at the width of the original expression.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiteralContext {
    Declared,
    Write,
}

fn lower_array_write_value(
    expr: &Expr,
    vars: &Scope,
    ctx: &Context,
    expected: &Type,
    pos: Pos,
) -> Result<String> {
    let mut leaf = expected;
    while let Type::Array(elem, _) | Type::DynArray(elem) = leaf {
        leaf = elem;
    }
    if matches!(leaf, Type::Struct(_)) {
        // The VM casts the entire element at the write or push site.
        let (actual, text) = lower_expr(expr, vars, ctx, Some(expected), Some(pos))?;
        if !ctx.defs.accepts(&actual, expected) {
            require_cast(&actual, expected, pos)?;
        }
        ctx.defs.convert(&actual, expected, text, pos)
    } else {
        let (actual, text) =
            lower_with_context(expr, vars, ctx, Some(expected), None, LiteralContext::Write)?;
        if *expected == Type::I64 {
            return ctx.defs.convert(&actual, expected, text, pos);
        }
        require(&actual, expected, expr.pos)?;
        Ok(text)
    }
}

fn lower_loan(
    kind: loan::Kind,
    args: &CallArgs,
    pos: Pos,
    vars: &Scope,
    ctx: &Context,
) -> Result<(Type, String)> {
    let (operands, message) = kind.operands(args, pos)?;
    if matches!(kind, loan::Kind::Scalar) {
        let value = lower(&operands[0], vars, ctx)?;
        if !matches!(value.0, Type::I32 | Type::I64 | Type::Bool | Type::String) {
            return Err(pos.error(loan::SCALAR_ERROR));
        }
        return Ok(value);
    }
    // Like other calls with known results, operand dependencies and checks
    // are not needed to infer a global's type. Emission checks them all.
    if ctx.inferring_globals && !matches!(kind, loan::Kind::Move | loan::Kind::FieldGuard) {
        return Ok((Type::I32, String::new()));
    }
    let source = crate::module::diagnostic_text(ctx.source);
    let at = format!("{:?}", format!("{source}:{pos}"));
    let index = |e| {
        let (ty, text) = lower_expected(e, vars, ctx, Some(&Type::I32))?;
        if ty != Type::I32 {
            return Err(pos.error(loan::INDEX_ERROR));
        }
        Ok(text)
    };
    if matches!(kind, loan::Kind::Offset) {
        let lo = index(&operands[0])?;
        let hi = index(&operands[1])?;
        let i = index(&operands[2])?;
        let error = loan::OFFSET_ERROR;
        return Ok((
            Type::I32,
            format!(
                "{{ let (lo, hi, i) = ({lo}, {hi}, {i}); if i < 0 || i >= hi - lo {{ fail({at}, {error:?}); }} lo + i }}"
            ),
        ));
    }
    let (old_ty, old) = lower(&operands[0], vars, ctx)?;
    let array = |ty: &Type| matches!(ty, Type::Array(..) | Type::DynArray(_));
    if matches!(kind, loan::Kind::Index | loan::Kind::Range) {
        if !matches!(old_ty, Type::Array(elem, _) | Type::DynArray(elem) if *elem == Type::I32) {
            return Err(pos.error(loan::ARRAY_ERROR));
        }
        let i = index(&operands[1])?;
        if matches!(kind, loan::Kind::Range) {
            let end = index(&operands[2])?;
            let error = loan::RANGE_ERROR;
            return Ok((
                Type::I32,
                format!(
                    "{{ let (a, lo, hi) = ({old}, {i}, {end}); if lo < 0 || hi < lo || hi as usize > a.iter_len() {{ fail({at}, {error:?}); }} hi }}"
                ),
            ));
        }
        // The element is statically i32, but even fixed arrays must check
        // the captured index now, before any access through the loan.
        return Ok((
            Type::I32,
            format!("{{ let (a, i) = ({old}, {i}); check_index(i, a.iter_len(), {at}); i }}"),
        ));
    }
    let (new_ty, bindings, values, overlap) = if let loan::Kind::Guard { left, right } = kind {
        // The last operand is the original index or the checked end of the
        // new range. Evaluate it once, then pass it back to the caller.
        let other = 2 + usize::from(left);
        let mut values = vec![old];
        for e in &operands[1..other] {
            values.push(index(e)?);
        }
        let (ty, new) = lower(&operands[other], vars, ctx)?;
        values.push(new);
        for e in &operands[other + 1..] {
            values.push(index(e)?);
        }
        let (bindings, test) = match (left, right) {
            (false, false) => ("a, i, b, j", "i == j && "),
            (true, false) => ("a, i, end, b, j", "i <= j && j < end && "),
            (false, true) => ("a, i, b, start, j", "start <= i && i < j && "),
            (true, true) => ("a, i, end, b, start, j", "i.max(start) < end.min(j) && "),
        };
        (ty, bindings, values.join(", "), test)
    } else {
        let (ty, new) = lower(&operands[1], vars, ctx)?;
        (ty, "a, b", format!("{old}, {new}"), "")
    };
    // Compare backing nodes, not contents, even across different layouts.
    // For arrays do not re-check the captured bounds.
    let comparable = if matches!(kind, loan::Kind::FieldGuard) {
        matches!((&old_ty, &new_ty), (Type::Struct(_), Type::Struct(_)))
    } else {
        array(&old_ty) && array(&new_ty)
    };
    let conflict = if comparable {
        format!("{overlap}same_node(&a, &b)")
    } else {
        "false".into()
    };
    let message = crate::module::diagnostic_text(message.unwrap());
    let (ty, result) = if matches!(kind, loan::Kind::Guard { .. }) {
        (Type::I32, "j")
    } else {
        (new_ty, "b")
    };
    Ok((
        ty,
        format!(
            "{{ let ({bindings}) = ({values}); if {conflict} {{ fail({at}, {message:?}); }} {result} }}"
        ),
    ))
}

// Never splice user identifiers, unvalidated operators or unescaped strings into Rust.
fn lower_expr(
    expr: &Expr,
    vars: &Scope,
    ctx: &Context,
    expected: Option<&Type>,
    cast_pos: Option<Pos>,
) -> Result<(Type, String)> {
    lower_with_context(
        expr,
        vars,
        ctx,
        expected,
        cast_pos,
        LiteralContext::Declared,
    )
}

fn numeric_argument<'a>(name: &str, args: &'a CallArgs, pos: Pos) -> Result<&'a Expr> {
    // Inherited defaults can carry a linker-only #u8 spelling.
    let name = name.strip_prefix('#').unwrap_or(name);
    if !args.named.is_empty() {
        return Err(pos.error(format!("{name} does not accept named arguments")));
    }
    let [arg] = args.values.as_slice() else {
        return Err(pos.error(format!("{name} expects one argument")));
    };
    Ok(arg)
}

fn lower_with_context(
    expr: &Expr,
    vars: &Scope,
    ctx: &Context,
    expected: Option<&Type>,
    cast_pos: Option<Pos>,
    literals: LiteralContext,
) -> Result<(Type, String)> {
    let expected = expected.filter(|ty| {
        literals == LiteralContext::Declared
            || **ty != Type::I64
            || matches!(expr.kind, Expression::Choose(..))
    });
    let pos = expr.pos;
    let sub = |e: &Expr| lower(e, vars, ctx);
    Ok(match &expr.kind {
        Expression::Literal(v) => match v {
            Value::JsonNamespace => {
                return Err(pos.error("dynamic JSON values require the VM"));
            }
            Value::Null => return Err(pos.error("strict AOT does not support null")),
            Value::ULong(_) => return Err(pos.error(crate::value::U64_BACKEND)),
            Value::Buffer(_)
            | Value::Lease(_)
            | Value::TaskSlot(_)
            | Value::Ticket(_)
            | Value::Process(_)
            | Value::Socket(_)
            | Value::Regex(_)
            | Value::Device(_)
            | Value::Work(_) => {
                return Err(pos.error("resource handles cannot be literals"));
            }
            Value::Kernel(kernel) => (Type::Kernel, kernel.native_map()),
            Value::Int(n) if expected == Some(&Type::I64) => (Type::I64, format!("({n}i64)")),
            Value::Int(n) => (Type::I32, format!("({n}i32)")),
            Value::Long(n) => (Type::I64, format!("({n}i64)")),
            Value::Bool(b) => (Type::Bool, b.to_string()),
            Value::Text(s) => (Type::String, format!("std::rc::Rc::<str>::from({s:?})")),
            Value::Number(n) if ctx.numeric_cast || ctx.defs.machine => {
                (Type::Number, format!("({n:?}f64)"))
            }
            Value::Number(_) => return Err(pos.error(
                "strict AOT requires an explicit numeric conversion for floating-point literals",
            )),
            Value::Array(_) => {
                return Err(pos.error("array literal expressions must be lowered directly"));
            }
            Value::Object(_) => {
                return Err(pos.error("strict AOT does not support dynamic object values"));
            }
        },
        Expression::Record(kind, fields) => {
            let name = match kind {
                RecordKind::Named(name) => name,
                RecordKind::Struct(def) => &def.name,
                RecordKind::Object => {
                    return Err(pos.error("strict AOT does not support dynamic object literals"));
                }
            };
            let Some(Symbol::Struct { id, .. }) = ctx.symbols.get(name.as_str()).map(|b| b.symbol)
            else {
                return Err(pos.error(format!("unknown struct '{name}'")));
            };
            if ctx.defs.interfaces.contains(&id) {
                return Err(pos.error(format!("cannot construct interface '{name}'")));
            }
            let def = &ctx.defs.structs[id.0];
            crate::syntax::require_component_initializers(def, name, fields, pos)?;
            if ctx.inferring_globals {
                return Ok((Type::Struct(id), String::new()));
            }
            let mut slots = Vec::with_capacity(fields.len());
            let mut initializers = vec![None; def.field_names().len()];
            for (i, field) in fields.iter().enumerate() {
                let slot = def.slot(&field.name).ok_or_else(|| {
                    field
                        .pos
                        .error(format!("unknown field '{}' in struct '{name}'", field.name))
                })?;
                if initializers[slot].replace(i).is_some() {
                    return Err(field.pos.error(format!("duplicate field '{}'", field.name)));
                }
                slots.push(slot);
            }
            if let Some(slot) = initializers.iter().position(Option::is_none) {
                let field = &def.field_names()[slot];
                return Err(pos.error(format!("missing field '{field}' in struct '{name}'")));
            }

            let mut text = String::from("{\n");
            for (i, (field, slot)) in fields.iter().zip(slots).enumerate() {
                let expected = &def.field_types()[slot];
                let (actual, value) =
                    lower_expr(&field.value, vars, ctx, Some(expected), Some(field.pos))?;
                if !ctx.defs.accepts(&actual, expected) {
                    require_cast(&actual, expected, field.pos)?;
                }
                let value = ctx.defs.convert(&actual, expected, value, field.pos)?;
                writeln!(text, "let t{i} = {value};").unwrap();
            }
            let id_num = id.0;
            let fields = initializers
                .into_iter()
                .enumerate()
                .map(|(slot, i)| format!("f{slot}: t{}", i.unwrap()))
                .collect::<Vec<_>>()
                .join(", ");
            write!(
                text,
                "S{id_num}(container(S{id_num}Data {{ {fields} }}))\n}}"
            )
            .unwrap();
            (Type::Struct(id), text)
        }
        Expression::Name(name) => {
            if let Some(v) = vars.layout.resolve(name, pos)? {
                if v.initialized {
                    (v.ty, format!("v{}.clone()", v.index))
                } else {
                    let text = format!(
                        "read_uninitialized::<{}>({}, {name:?})",
                        rust_type(&v.ty),
                        ctx.location(pos)
                    );
                    (v.ty, text)
                }
            } else if let Some(Symbol::Global(id)) =
                ctx.symbols.get(name.as_str()).map(|b| b.symbol)
            {
                (
                    ctx.defs.globals[id].ty.as_ref().unwrap().clone(),
                    format!("get_global(&env.g{id}, {}, {name:?})", ctx.location(pos)),
                )
            } else {
                if name == "JSON" && !ctx.symbols.contains_key("JSON") {
                    return Err(pos.error("dynamic JSON operations require the VM"));
                }
                return Err(pos.error(format!("unknown variable '{name}'")));
            }
        }
        Expression::Unary("#bool", value) => {
            let (ty, text) = lower(value, vars, ctx)?;
            require(&ty, &Type::Bool, value.pos)?;
            (ty, text)
        }
        Expression::Unary(op, e) => {
            let hint = if *op == "!" {
                Some(&Type::Bool)
            } else {
                expected.filter(|t| **t == Type::I64)
            };
            let (ty, value) = lower_expected(e, vars, ctx, hint)?;
            if *op == "!" {
                require(&ty, &Type::Bool, pos)?;
                (Type::Bool, format!("(!{value})"))
            } else if *op == "~" {
                if !matches!(ty, Type::I32 | Type::I64) {
                    return Err(pos.error("bitwise operators require integer operands"));
                }
                (ty, format!("(!{value})"))
            } else if *op == "#loan_i32" {
                require(&ty, &Type::I32, pos)?;
                (ty, value)
            } else if ty == Type::Number {
                (ty, format!("(-{value})"))
            } else if ty == Type::I64 {
                (
                    ty,
                    format!("check_i64({value}.checked_neg(), {})", ctx.location(pos)),
                )
            } else {
                require(&ty, &Type::I32, pos)?;
                (
                    ty,
                    format!("check({value}.checked_neg(), {})", ctx.location(pos)),
                )
            }
        }
        Expression::Arithmetic(op, args)
            if ctx.site(expr).is_some() || ctx.dispatch(expr).is_some() =>
        {
            let name = crate::syntax::infix_method(op).unwrap();
            let (ty, call) = lower_method(name, args, expr, vars, ctx, MethodUse::Value)?;
            if name == "compareTo" {
                if ty != Type::I32 {
                    return Err(pos.error("compareTo must return i32"));
                }
                (Type::Bool, format!("(({call}) {op} 0i32)"))
            } else {
                (ty, call)
            }
        }
        Expression::ShortCircuit(op @ ("&&" | "||"), left, right) => {
            let (a, lhs) = lower(left, vars, ctx)?;
            let (b, rhs) = lower(right, vars, ctx)?;
            require(&a, &Type::Bool, left.pos)?;
            require(&b, &Type::Bool, right.pos)?;
            (Type::Bool, format!("(({lhs}) {op} ({rhs}))"))
        }
        Expression::ShortCircuit(..) => {
            return Err(expr
                .pos
                .error("nullish expressions require the default Linux backend"));
        }
        Expression::Binary(op, ..) | Expression::Arithmetic(op, _) => {
            let (lhs, rhs) = expr.kind.operands();
            // Equality accepts unlike types. Arithmetic has a known operand
            // type, even when a call in a default argument can only trap.
            let hint = match *op {
                "==" | "!=" => None,
                "+" => expected
                    .filter(|ty| matches!(ty, Type::String | Type::I32 | Type::I64 | Type::Number)),
                _ => expected.filter(|ty| matches!(ty, Type::I32 | Type::I64 | Type::Number)),
            };
            // Diagnose an i64/float mismatch before the Rust-only restriction
            // on bare float literals, independent of operand order.
            let operand = |e: &Expr| {
                if let Expression::Literal(Value::Number(n)) = e.kind {
                    Ok((Type::Number, format!("({n:?}f64)")))
                } else {
                    lower_expected(e, vars, ctx, hint)
                }
            };
            let a = operand(lhs)?;
            if matches!(a.0, Type::Struct(_)) && matches!(expr.kind, Expression::Arithmetic(..)) {
                let method = crate::syntax::infix_method(op).unwrap();
                return Err(pos.error(format!("unknown method '{method}'")));
            }
            let b = operand(rhs)?;
            if matches!((&a.0, &b.0), (Type::I64, Type::Number)) {
                return Err(rhs.pos.error("i64 and f64 require an explicit conversion"));
            }
            if matches!((&a.0, &b.0), (Type::Number, Type::I64)) {
                return Err(lhs.pos.error("i64 and f64 require an explicit conversion"));
            }
            if !ctx.numeric_cast
                && !ctx.defs.machine
                && (a.0 == Type::Number || b.0 == Type::Number)
            {
                return Err(pos.error("strict AOT requires an explicit numeric conversion for floating-point literals"));
            }
            let (ty, text) = lower_binary(op, a, b, pos, ctx)?;
            if matches!(*op, "==" | "!=") {
                (ty, ctx.consume(text))
            } else {
                (ty, text)
            }
        }
        Expression::Choose(test, yes, no) => {
            let (cond, test) = lower_expected(test, vars, ctx, Some(&Type::Bool))?;
            require(&cond, &Type::Bool, pos)?;
            let (ty, a) = lower_with_context(yes, vars, ctx, expected, cast_pos, literals)?;
            let (other, b) = lower_with_context(no, vars, ctx, expected, cast_pos, literals)?;
            if expected.is_none()
                && matches!(
                    (&ty, &other),
                    (Type::I32, Type::I64) | (Type::I64, Type::I32)
                )
            {
                return Err(
                    pos.error("strict AOT requires an explicit type for mixed integer branches")
                );
            }
            let joined = ctx
                .defs
                .join_expected(&ty, &other, expected)
                .unwrap_or_else(|| ty.clone());
            let a = ctx.defs.convert(&ty, &joined, a, pos)?;
            let b = ctx.defs.convert(&other, &joined, b, pos)?;
            (joined, format!("(if {test} {{ {a} }} else {{ {b} }})"))
        }
        Expression::Template(parts) => {
            if ctx.inferring_globals {
                return Ok((Type::String, String::new()));
            }
            let mut text =
                String::from("{ use std::fmt::Write as _; let mut buf = String::new();\n");
            for part in parts {
                if let Expression::Literal(Value::Text(literal)) = &part.kind {
                    writeln!(text, "buf.push_str({literal:?});").unwrap();
                } else {
                    let value = display_value(sub(part)?);
                    writeln!(text, "write!(&mut buf, \"{{}}\", {value}).unwrap();").unwrap();
                }
            }
            text.push_str("Rc::<str>::from(buf) }");
            (Type::String, text)
        }
        Expression::Call(name, args) => {
            if let Some(kind) = loan::Kind::from_name(name) {
                return lower_loan(kind, args, pos, vars, ctx);
            }
            if let Some(v) = vars.layout.resolve(name, pos)? {
                if v.initialized {
                    return Err(pos.error(format!("'{name}' is not callable")));
                }
                // A shadowed call fails while reading the callee, before its arguments.
                // The parameter's own type says nothing about the result of a
                // call that can never happen. Pick a contextual result type.
                let ty = expected.cloned().unwrap_or_else(|| {
                    match ctx.symbols.get(name.as_str()).map(|b| b.symbol) {
                        Some(Symbol::Builtin(f)) => f.signature().1,
                        Some(_) => ctx
                            .target(name, expr)
                            .map_or(Type::I32, |id| ctx.defs.functions[id].result.clone()),
                        None if name == "String" => Type::String,
                        _ => Type::I32,
                    }
                });
                let text = format!(
                    "read_uninitialized::<{}>({}, {name:?})",
                    rust_type(&ty),
                    ctx.location(pos)
                );
                return Ok((ty, text));
            }
            if name == "#String" || (name == "String" && !ctx.symbols.contains_key(name.as_str())) {
                if !args.named.is_empty() {
                    return Err(pos.error("String does not accept named arguments"));
                }
                let [arg] = args.values.as_slice() else {
                    return Err(pos.error("String expects one argument"));
                };
                if ctx.inferring_globals {
                    return Ok((Type::String, String::new()));
                }
                let (ty, value) = sub(arg)?;
                let text = if ty == Type::String {
                    value
                } else {
                    let value = display_value((ty, value));
                    ctx.consume(format!("Rc::<str>::from(({value}).to_string())"))
                };
                return Ok((Type::String, text));
            }
            if let Some(target) = Type::numeric_target(name)
                && !ctx.symbols.contains_key(name.as_str())
            {
                let arg = numeric_argument(name, args, pos)?;
                if ctx.inferring_globals {
                    return Ok((target, String::new()));
                }
                let (actual, value) = lower(
                    arg,
                    vars,
                    &Context {
                        numeric_cast: true,
                        ..*ctx
                    },
                )?;
                let at = ctx.location(pos);
                let name = name.strip_prefix('#').unwrap_or(name);
                if let Some(width) = Unsigned::parse(name) {
                    let error = width.error();
                    let checked = match actual {
                        Type::I32 | Type::I64 => format!(
                            "{name}::try_from({value}).unwrap_or_else(|_| fail({at}, {error:?}))"
                        ),
                        // Every value through u32::MAX is exactly representable
                        // in f64. The round trip rejects fractions and saturation.
                        Type::Number => format!(
                            "{{ let n = {value}; let v = n as {name}; \
                             if f64::from(v) != n {{ fail({at}, {error:?}) }} v }}"
                        ),
                        _ => return Err(pos.error("numeric conversion expects a number")),
                    };
                    let carrier = rust_type(&target);
                    return Ok((target, format!("{carrier}::from({checked})")));
                }
                let text = match (&target, actual) {
                    (Type::I32, Type::I32)
                    | (Type::I64, Type::I64)
                    | (Type::Number, Type::Number) => value,
                    (Type::I32, Type::I64) => format!("to_i32({value}, {at})"),
                    (Type::I32, Type::Number) => format!("f64_to_i32({value}, {at})"),
                    (Type::I64, Type::I32) => format!("i64::from({value})"),
                    (Type::I64, Type::Number) => format!("f64_to_i64({value}, {at})"),
                    (Type::Number, Type::I32) => format!("f64::from({value})"),
                    (Type::Number, Type::I64) => format!("({value} as f64)"),
                    _ => return Err(pos.error("numeric conversion expects a number")),
                };
                return Ok((target, text));
            }
            if let Some(Symbol::Builtin(mut f)) = ctx.symbols.get(name.as_str()).map(|b| b.symbol) {
                let result = f.check(args.values.len(), !args.named.is_empty(), pos)?;
                if matches!(f, crate::stdlib::Builtin::Min | crate::stdlib::Builtin::Max) {
                    let [left, right] = args.values.as_slice() else {
                        unreachable!()
                    };
                    let a = lower(left, vars, ctx)?;
                    let b = lower(right, vars, ctx)?;
                    let ty = if a.0 == Type::I64 || b.0 == Type::I64 {
                        Type::I64
                    } else {
                        Type::I32
                    };
                    if !matches!(a.0, Type::I32 | Type::I64)
                        || !matches!(b.0, Type::I32 | Type::I64)
                    {
                        if a.0 == Type::Number || b.0 == Type::Number {
                            return Err(
                                pos.error("strict AOT requires integer operands for min/max")
                            );
                        }
                        return Err(f.wrong_type(pos));
                    }
                    if ctx.inferring_globals {
                        return Ok((ty, String::new()));
                    }
                    let a = if a.0 == Type::I32 && ty == Type::I64 {
                        format!("i64::from({})", a.1)
                    } else {
                        a.1
                    };
                    let b = if b.0 == Type::I32 && ty == Type::I64 {
                        format!("i64::from({})", b.1)
                    } else {
                        b.1
                    };
                    let suffix = if ty == Type::I64 { "_i64" } else { "" };
                    return Ok((ty, format!("jx_std::{}{suffix}({a}, {b})", f.name())));
                }
                if ctx.inferring_globals
                    && !matches!(
                        f,
                        crate::stdlib::Builtin::Abs | crate::stdlib::Builtin::Clamp
                    )
                {
                    return Ok((result, String::new()));
                }
                let values = builtin_inputs(&mut f, &args.values, pos, vars, ctx)?;
                let result = f.signature().1;
                if ctx.inferring_globals {
                    return Ok((result, String::new()));
                }
                return Ok((result, f.lower(&values, &ctx.location(pos), pos)?));
            }
            let Some(id) = ctx.target(name, expr) else {
                return Err(unknown_call(ctx.defs, ctx.symbols, name, pos));
            };
            let f = &ctx.defs.functions[id];
            if ctx.inferring_globals {
                return Ok((f.result.clone(), String::new()));
            }
            let text = lower_call(Callee::Direct(name), args, f, pos, vars, ctx, |values| {
                invoke(
                    ctx,
                    vars,
                    expr,
                    format!("m{}_f{id}", f.module),
                    f.params.len(),
                    values,
                )
            })?;
            (f.result.clone(), text)
        }
        Expression::Spread(..) => {
            return Err(expr
                .pos
                .error("literal spread requires the default Linux backend"));
        }
        Expression::Array(elements) => {
            let len = elements.len();
            let (expected_elem, dynamic) = match expected {
                Some(Type::DynArray(elem)) => (Some(elem.as_ref()), true),
                Some(Type::Array(elem, n)) => {
                    if len != *n {
                        return Err(cast_pos
                            .unwrap_or(pos)
                            .error(format!("expected array of length {n}, got {len}")));
                    }
                    (Some(elem.as_ref()), false)
                }
                _ => (None, false),
            };
            let mut elem_ty = expected_elem.cloned();
            let mut values = Vec::with_capacity(len);
            for elem in elements {
                let (ty, text) =
                    lower_with_context(elem, vars, ctx, expected_elem, cast_pos, literals)?;
                if let Some(known) = &elem_ty {
                    if expected_elem.is_none()
                        && matches!(
                            (&ty, known),
                            (Type::I32, Type::I64) | (Type::I64, Type::I32)
                        )
                    {
                        return Err(elem.pos.error(
                            "strict AOT requires an explicit type for mixed integer elements",
                        ));
                    }
                    if expected_elem.is_none()
                        && let Some(joined) = ctx.defs.join(&ty, known)
                    {
                        elem_ty = Some(joined);
                    } else if !ctx.defs.accepts(&ty, known) {
                        if let Some(at) = cast_pos.filter(|_| expected_elem.is_some()) {
                            require_cast(&ty, known, at)?;
                        } else {
                            require(&ty, known, elem.pos)?;
                        }
                    }
                } else {
                    elem_ty = Some(ty.clone());
                }
                values.push((ty, text, elem.pos));
            }
            let elem_ty = elem_ty.ok_or_else(|| {
                pos.error("strict AOT requires an element type for an empty array literal; supply an explicit array type")
            })?;
            // Unlike annotations, literals can build on previously inferred
            // types and so are not bounded by the parser's syntax depth alone.
            if type_depth(&elem_ty) >= NESTING_LIMIT {
                return Err(pos.error(format!(
                    "strict AOT type nesting limit exceeded (maximum {NESTING_LIMIT} levels)"
                )));
            }
            let elem_ty = Box::new(elem_ty);
            let list = values
                .into_iter()
                .map(|(ty, text, pos)| ctx.defs.convert(&ty, &elem_ty, text, pos))
                .collect::<Result<Vec<_>>>()?
                .join(", ");
            if dynamic {
                let constructor = if len == 0 {
                    format!("DynArray::<{}>", rust_type(&elem_ty))
                } else {
                    "DynArray".into()
                };
                (
                    Type::DynArray(elem_ty),
                    format!("{constructor}::new(vec![{list}])"),
                )
            } else {
                let constructor = if len == 0 {
                    format!("Array::<{}, 0>", rust_type(&elem_ty))
                } else {
                    "Array".into()
                };
                (
                    Type::Array(elem_ty, len),
                    format!("{constructor}::new([{list}])"),
                )
            }
        }
        Expression::Index(target, idx) => {
            let (ty, text) = sub(target)?;
            let (idx_ty, idx_str) = sub(idx)?;
            require(&idx_ty, &Type::I32, idx.pos)?;
            lower_index((&ty, &text), &idx_str, target.pos, pos, ctx)?
        }
        Expression::Property(target, prop) => {
            let (ty, text) = sub(target)?;
            lower_property((&ty, &text), prop, pos, ctx)?
        }
        Expression::MethodCall { method, args } => {
            lower_method(method, args, expr, vars, ctx, MethodUse::Value)?
        }
    })
}

#[derive(Clone, Copy)]
enum MethodUse {
    Value,
    Discard,
    Tail(usize),
}

impl MethodUse {
    fn complete(self, text: String) -> String {
        match self {
            Self::Tail(g) => format!("Tail{g}::Done({text})"),
            _ => text,
        }
    }
}

fn unit_method_value(method: &str, pos: Pos) -> crate::lexer::Error {
    pos.error(format!(
        "strict AOT method '{method}' does not return a value"
    ))
}

fn lower_method(
    method: &str,
    args: &CallArgs,
    expr: &Expr,
    vars: &Scope,
    ctx: &Context,
    use_as: MethodUse,
) -> Result<(Type, String)> {
    let pos = expr.pos;
    let display = inherit::display_method(method);
    // The probe has already selected a concrete method. Its result type can
    // break an initializer cycle even when the receiver itself is that global.
    // Actual code generation still evaluates and validates the whole call.
    let dispatch = ctx.dispatch(expr);
    if ctx.inferring_globals
        && let Some(f) = dispatch
            .map(|id| &ctx.defs.dispatches[id].sig)
            .or_else(|| ctx.site(expr).map(|id| &ctx.defs.functions[id]))
    {
        if f.unit {
            return Err(unit_method_value(display, pos));
        }
        return Ok((f.result.clone(), String::new()));
    }
    let [receiver, explicit @ ..] = args.values.as_slice() else {
        unreachable!("method calls carry a receiver")
    };
    let receiver = lower(receiver, vars, ctx)?;
    if poly::bound_id(&receiver.0).is_some() {
        let id = dispatch.ok_or_else(|| {
            pos.error(format!(
                "strict AOT cannot resolve polymorphic method '{display}'"
            ))
        })?;
        let dispatch = &ctx.defs.dispatches[id];
        let f = &dispatch.sig;
        if f.unit && !matches!(use_as, MethodUse::Discard) {
            return Err(unit_method_value(display, pos));
        }
        let text = lower_call(
            Callee::Virtual(display, receiver, &dispatch.hints),
            args,
            f,
            pos,
            vars,
            ctx,
            |values| {
                let group = match use_as {
                    MethodUse::Tail(group)
                        if dispatch.arms.iter().any(|arm| {
                            let callee = &ctx.defs.functions[arm.target];
                            callee.tail_group == Some(group) && callee.result == f.result
                        }) =>
                    {
                        Some(group)
                    }
                    _ => None,
                };
                ctx.defs.used_dispatches.borrow_mut().insert((id, group));
                match group {
                    Some(group) => format!("dispatch{id}_step{group}(env,{values})"),
                    None => use_as.complete(invoke(
                        ctx,
                        vars,
                        expr,
                        format!("dispatch{id}"),
                        f.params.len(),
                        values,
                    )),
                }
            },
        )?;
        return Ok((f.result.clone(), text));
    }
    if let Type::Struct(layout) = receiver.0
        && let Some(target) = ctx.defs.method(layout, method, ctx.owner, pos)?
    {
        let id = ctx.specialization(target.decl, expr).ok_or_else(|| {
            pos.error(format!(
                "strict AOT cannot infer call to method '{display}'"
            ))
        })?;
        let f = &ctx.defs.functions[id];
        if f.unit && !matches!(use_as, MethodUse::Discard) {
            return Err(unit_method_value(display, pos));
        }
        if ctx.inferring_globals {
            return Ok((f.result.clone(), String::new()));
        }
        let receiver = (
            Type::Struct(target.receiver),
            inherit::project_receiver(receiver.1, &target.fields),
        );
        let text = lower_call(
            Callee::Method(display, receiver),
            args,
            f,
            pos,
            vars,
            ctx,
            |values| {
                if let MethodUse::Tail(group) = use_as
                    && f.tail_group == Some(group)
                {
                    format!("Tail{group}::F{id}({values})")
                } else {
                    use_as.complete(invoke(
                        ctx,
                        vars,
                        expr,
                        format!("m{}_f{id}", f.module),
                        f.params.len(),
                        values,
                    ))
                }
            },
        )?;
        return Ok((f.result.clone(), text));
    }
    if !args.named.is_empty() {
        return Err(pos.error(format!("method '{method}' does not accept named arguments")));
    }
    let (ty, text) = lower_builtin_method(method, receiver, explicit, pos, vars, ctx)?;
    Ok((ty, use_as.complete(ctx.consume(text))))
}

fn lower_builtin_method(
    method: &str,
    (target_ty, target_str): (Type, String),
    args: &[Expr],
    pos: Pos,
    vars: &Scope,
    ctx: &Context,
) -> Result<(Type, String)> {
    let at = ctx.location(pos);
    Ok(match BuiltinMethod::resolve(method, args.len(), pos)? {
        BuiltinMethod::String(builtin) => {
            if target_ty != Type::String {
                return Err(pos.error(format!("method '{method}' requires a string")));
            }
            let arg = |i: usize, expected: &Type| {
                let (ty, text) = lower(&args[i], vars, ctx)?;
                require(&ty, expected, args[i].pos)?;
                Ok(text)
            };
            match builtin {
                StringMethod::Slice => {
                    let start = arg(0, &Type::I32)?;
                    let end = arg(1, &Type::I32)?;
                    (
                        Type::String,
                        format!("str_slice(&({target_str}), {start}, {end}, {at})"),
                    )
                }
                StringMethod::IndexOf => {
                    let needle = arg(0, &Type::String)?;
                    (
                        Type::I32,
                        format!("str_index_of(&({target_str}), &({needle}), {at})"),
                    )
                }
            }
        }
        BuiltinMethod::Array(builtin) => {
            let elem_ty = match target_ty {
                Type::DynArray(elem_ty) => elem_ty,
                Type::Array(..) => {
                    return Err(
                        pos.error(format!("cannot call '{method}' on a fixed-length array"))
                    );
                }
                _ => return Err(pos.error(format!("method '{method}' requires an array"))),
            };
            match builtin {
                ArrayMethod::Push => {
                    let text = lower_array_write_value(&args[0], vars, ctx, &elem_ty, pos)?;
                    (Type::I32, format!("({target_str}).push({text}, {at})"))
                }
                ArrayMethod::Pop => (*elem_ty, format!("({target_str}).pop({at})")),
            }
        }
    })
}

// The erased graph handles below are temporary views for identity,
// reachability, formatting and drop, not the storage for nominal dispatch.
const RUNTIME: &str = r#"
// Each JX array adds several Rust wrapper types to rustc's drop check.
// Leave enough room for all 64 JX type levels, including the leaf struct.
#![recursion_limit = "512"]
use std::{cell::RefCell, collections::HashSet, fmt, marker::PhantomData, rc::Rc};

type Node = Rc<dyn Graph>;
type Cell<D> = Rc<RefCell<Storage<D>>>;

struct JxNumber(f64);
impl fmt::Display for JxNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            x if x.is_infinite() => f.write_str(if x > 0.0 { "Infinity" } else { "-Infinity" }),
            0.0 => f.write_str("0"),
            x => write!(f, "{x}"),
        }
    }
}

trait Graph {
    fn record(&self) -> Option<&'static str>;
    fn shape(&self) -> (Option<usize>, usize);
    fn child(&self, index: usize) -> Option<Item>;
    fn item(&self, index: usize) -> Option<(&'static str, Item)>;
    fn edges(&self, pending: &mut Vec<Node>);
    fn drain(&self, pending: &mut Vec<Node>);
}

trait Layout: 'static {
    const RECORD: Option<&'static str> = None;
    fn shape(&self) -> (Option<usize>, usize);
    fn child(&self, index: usize) -> Option<Item> { self.item(index).map(|(_, item)| item) }
    fn item(&self, index: usize) -> Option<(&'static str, Item)>;
    fn edges(&self, pending: &mut Vec<Node>);
}

struct Storage<D: Layout>(Option<D>);
impl<D: Layout> Storage<D> {
    fn data(&self) -> &D { self.0.as_ref().unwrap() }
    fn data_mut(&mut self) -> &mut D { self.0.as_mut().unwrap() }
    fn drain(&mut self, pending: &mut Vec<Node>) {
        if let Some(data) = self.0.take() {
            // Keep one reference to each child edge while the typed data drops.
            data.edges(pending);
        }
    }
}
impl<D: Layout> Drop for Storage<D> {
    fn drop(&mut self) {
        let mut pending = Vec::new();
        self.drain(&mut pending);
        while let Some(node) = pending.pop() {
            // Single-threaded Rc: only the last owner can empty a node. Its
            // Storage::drop will then see None, not recurse into descendants.
            if Rc::strong_count(&node) == 1 {
                node.drain(&mut pending);
            }
        }
    }
}
impl<D: Layout> Graph for RefCell<Storage<D>> {
    fn record(&self) -> Option<&'static str> { D::RECORD }
    fn shape(&self) -> (Option<usize>, usize) { self.borrow().data().shape() }
    fn child(&self, index: usize) -> Option<Item> { self.borrow().data().child(index) }
    fn item(&self, index: usize) -> Option<(&'static str, Item)> {
        self.borrow().data().item(index)
    }
    fn edges(&self, pending: &mut Vec<Node>) { self.borrow().data().edges(pending); }
    fn drain(&self, pending: &mut Vec<Node>) { self.borrow_mut().drain(pending); }
}
fn container<D: Layout>(data: D) -> Cell<D> {
    Rc::new(RefCell::new(Storage(Some(data))))
}

// Item is a temporary graph view. Keep handles typed until the consumer
// decides whether to display them or compare their identities.
enum Item { Int(i32), Long(i64), Number(f64), Bool(bool), Text(Rc<str>), Node(Node), Handle(Box<dyn Handle>) }
trait Handle: std::any::Any + fmt::Display {
    fn same(&self, other: &dyn std::any::Any) -> bool;
}
impl<T: 'static + fmt::Display + PartialEq> Handle for T {
    fn same(&self, other: &dyn std::any::Any) -> bool {
        other.downcast_ref::<Self>() == Some(self)
    }
}
trait NativeValue: Clone + 'static {
    fn node(&self) -> Option<Node> { None }
    fn item(&self) -> Item;
}
impl NativeValue for i32 { fn item(&self) -> Item { Item::Int(*self) } }
impl NativeValue for i64 { fn item(&self) -> Item { Item::Long(*self) } }
impl NativeValue for f64 { fn item(&self) -> Item { Item::Number(*self) } }
impl NativeValue for bool { fn item(&self) -> Item { Item::Bool(*self) } }
impl NativeValue for Rc<str> { fn item(&self) -> Item { Item::Text(self.clone()) } }

fn same_node<A: NativeValue, B: NativeValue>(a: &A, b: &B) -> bool {
    match (a.node(), b.node()) {
        (Some(a), Some(b)) => Rc::ptr_eq(&a, &b),
        _ => false,
    }
}

fn check_write<T: NativeValue, D: Layout>(target: &Cell<D>, value: &T, pos: &str, message: &str) {
    let Some(root) = value.node() else { return };
    let target = Rc::as_ptr(target).cast::<()>();
    let mut visited = HashSet::new();
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        // Erase vtable metadata: the allocation address identifies any node.
        let id = Rc::as_ptr(&node).cast::<()>();
        if id == target { fail(pos, message); }
        if visited.insert(id) { node.edges(&mut pending); }
    }
}

fn open(node: &Node, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match node.record() {
        Some(name) => write!(f, "{name} {{"),
        None => f.write_str("["),
    }
}
fn display(root: Node, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    open(&root, f)?;
    // One frame per ancestor; no RefCell borrow crosses into a child.
    let mut frames = vec![(root, 0)];
    while let Some((node, index)) = frames.last_mut() {
        let Some((name, item)) = node.item(*index) else {
            f.write_str(if node.record().is_some() { "}" } else { "]" })?;
            frames.pop();
            continue;
        };
        if *index != 0 { f.write_str(", ")?; }
        *index += 1;
        if node.record().is_some() { write!(f, "{name}: ")?; }
        match item {
            Item::Int(x) => write!(f, "{x}")?,
            Item::Long(x) => write!(f, "{x}")?,
            Item::Number(x) => write!(f, "{}", JxNumber(x))?,
            Item::Bool(x) => write!(f, "{x}")?,
            Item::Text(x) => f.write_str(&x)?,
            Item::Handle(x) => write!(f, "{x}")?,
            Item::Node(child) => {
                open(&child, f)?;
                frames.push((child, 0));
            }
        }
    }
    Ok(())
}

// Every typed container wrapper has the same graph view and identity semantics.
macro_rules! container_traits {
    ([$($params:tt)*] $ty:ty) => {
        impl<$($params)*> PartialEq for $ty {
            fn eq(&self, other: &Self) -> bool { Rc::ptr_eq(&self.0, &other.0) }
        }
        impl<$($params)*> NativeValue for $ty {
            fn node(&self) -> Option<Node> { Some(self.0.clone()) }
            fn item(&self) -> Item { Item::Node(self.0.clone()) }
        }
        impl<$($params)*> fmt::Display for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                display(self.0.clone(), f)
            }
        }
    };
}

struct Elements<T, A>(A, PhantomData<T>);
impl<T: NativeValue, A: AsRef<[T]> + 'static> Layout for Elements<T, A> {
    fn shape(&self) -> (Option<usize>, usize) { (None, self.0.as_ref().len()) }
    fn item(&self, index: usize) -> Option<(&'static str, Item)> {
        self.0.as_ref().get(index).map(|item| ("", item.item()))
    }
    fn edges(&self, pending: &mut Vec<Node>) {
        pending.extend(self.0.as_ref().iter().filter_map(NativeValue::node));
    }
}
#[derive(Clone)]
struct Array<T: NativeValue, const N: usize>(Cell<Elements<T, [T; N]>>);
container_traits!([T: NativeValue, const N: usize] Array<T, N>);
impl<T: NativeValue, const N: usize> Array<T, N> {
    fn new(values: [T; N]) -> Self { Self(container(Elements(values, PhantomData))) }
    fn get(&self, index: i32, pos: &str) -> T {
        self.0.borrow().data().0[check_index(index, N, pos)].clone()
    }
    fn set(&self, index: i32, value: T, pos: &str) {
        let index = check_index(index, N, pos);
        check_write(&self.0, &value, pos, "array assignment would create a cycle");
        self.0.borrow_mut().data_mut().0[index] = value;
    }
    fn length(&self, pos: &str) -> i32 { check_length(N, pos) }
    fn iter_len(&self) -> usize { N }
    fn iter_get(&self, index: usize) -> Option<T> {
        self.0.borrow().data().0.get(index).cloned()
    }
}
#[derive(Clone)]
struct DynArray<T: NativeValue>(Cell<Elements<T, Vec<T>>>);
container_traits!([T: NativeValue] DynArray<T>);
impl<T: NativeValue> DynArray<T> {
    fn new(values: Vec<T>) -> Self { Self(container(Elements(values, PhantomData))) }
    fn get(&self, index: i32, pos: &str) -> T {
        let data = self.0.borrow();
        let values = &data.data().0;
        values[check_index(index, values.len(), pos)].clone()
    }
    fn set(&self, index: i32, value: T, pos: &str) {
        let index = check_index(index, self.0.borrow().data().0.len(), pos);
        check_write(&self.0, &value, pos, "array assignment would create a cycle");
        self.0.borrow_mut().data_mut().0[index] = value;
    }
    fn length(&self, pos: &str) -> i32 { check_length(self.iter_len(), pos) }
    fn iter_len(&self) -> usize { self.0.borrow().data().0.len() }
    fn iter_get(&self, index: usize) -> Option<T> {
        self.0.borrow().data().0.get(index).cloned()
    }
    fn push(&self, value: T, pos: &str) -> i32 {
        let len = self.0.borrow().data().0.len().checked_add(1)
            .unwrap_or_else(|| fail(pos, "length out of range"));
        let len = check_length(len, pos);
        check_write(&self.0, &value, pos, "array push would create a cycle");
        self.0.borrow_mut().data_mut().0.push(value);
        len
    }
    fn pop(&self, pos: &str) -> T {
        self.0.borrow_mut().data_mut().0.pop()
            .unwrap_or_else(|| fail(pos, "cannot pop an empty array"))
    }
}
fn uninitialized(pos: &str, name: &str) -> ! {
    fail(pos, &format!("cannot access '{name}' before initialization"))
}
fn read_uninitialized<T>(pos: &str, name: &str) -> T { uninitialized(pos, name) }
fn get_global<T: Clone>(slot: &RefCell<Option<T>>, pos: &str, name: &str) -> T {
    slot.borrow().as_ref().cloned().unwrap_or_else(|| uninitialized(pos, name))
}
fn set_global<T>(slot: &RefCell<Option<T>>, value: T, pos: &str, name: &str) {
    let mut slot = slot.borrow_mut();
    if slot.is_none() { uninitialized(pos, name); }
    *slot = Some(value);
}
fn check_length(len: usize, pos: &str) -> i32 {
    i32::try_from(len).unwrap_or_else(|_| fail(pos, "length out of range"))
}
fn str_len(s: &Rc<str>, pos: &str) -> i32 {
    check_length(text_index::length(s), pos)
}
fn str_index(s: &Rc<str>, i: i32, pos: &str) -> std::rc::Rc<str> {
    let c = usize::try_from(i).ok().and_then(|i| text_index::at(s, i))
        .unwrap_or_else(|| fail(pos, "index out of bounds"));
    char_string(c)
}
fn char_string(c: char) -> Rc<str> {
    Rc::from(c.encode_utf8(&mut [0; 4]) as &str)
}
fn str_slice(s: &str, start: i32, end: i32, pos: &str) -> std::rc::Rc<str> {
    if start < 0 || start > end {
        fail(pos, "slice bounds out of range");
    }
    let (start, end) = (start as usize, end as usize);
    let bounds_error = || fail(pos, "slice bounds out of range");
    let mut bytes = s.char_indices().map(|(byte, _)| byte).chain([s.len()]);
    let from = bytes.nth(start).unwrap_or_else(bounds_error);
    let to = if start == end {
        from
    } else {
        bytes.nth(end - start - 1).unwrap_or_else(bounds_error)
    };
    s[from..to].into()
}
fn str_index_of(s: &str, sub: &str, pos: &str) -> i32 {
    match s.find(sub) {
        Some(byte) => i32::try_from(s[..byte].chars().count())
            .unwrap_or_else(|_| fail(pos, "string position out of range")),
        None => -1,
    }
}
fn str_concat(a: &str, b: &str) -> std::rc::Rc<str> {
    format!("{a}{b}").into()
}
fn check(value: Option<i32>, pos: &str) -> i32 {
    value.unwrap_or_else(|| fail(pos, "i32 overflow"))
}
fn check_i64(value: Option<i64>, pos: &str) -> i64 {
    value.unwrap_or_else(|| fail(pos, "i64 overflow"))
}
fn shift_count(n: i32, pos: &str) -> u32 {
    if (n as u32) >= i32::BITS { fail(pos, "shift count must be in 0..31"); }
    n as u32
}
fn shift_count_i64(n: i64, pos: &str) -> u32 {
    if (n as u64) >= i64::BITS as u64 { fail(pos, "shift count must be in 0..63"); }
    n as u32
}
fn int_rem(a: i32, b: i32, pos: &str) -> i32 {
    if b == 0 { fail(pos, "remainder by zero"); }
    check(a.checked_rem(b), pos)
}
fn i64_rem(a: i64, b: i64, pos: &str) -> i64 {
    if b == 0 { fail(pos, "remainder by zero"); }
    if a == i64::MIN && b == -1 { 0 } else { a % b }
}
fn to_i32(n: i64, pos: &str) -> i32 {
    i32::try_from(n).unwrap_or_else(|_| fail(pos, "expected an in-range i32 integer"))
}
fn f64_to_i32(n: f64, pos: &str) -> i32 {
    let value = n as i32;
    if n == f64::from(value) { value } else { fail(pos, "expected an in-range i32 integer") }
}
fn f64_to_i64(n: f64, pos: &str) -> i64 {
    if n.is_finite() && n.fract() == 0.0 && n >= i64::MIN as f64 && n < 2.0_f64.powi(63) {
        n as i64
    } else {
        fail(pos, "expected an in-range i64 integer")
    }
}
fn check_index(value: i32, len: usize, pos: &str) -> usize {
    if value < 0 || (value as usize) >= len { fail(pos, "index out of bounds"); }
    value as usize
}
"#;

fn emit_struct(code: &mut String, def: &StructDef) {
    let StructId(id) = def.id;
    writeln!(code, "struct S{id}Data {{").unwrap();
    for (slot, ty) in def.field_types().iter().enumerate() {
        writeln!(code, "f{slot}: {},", rust_type(ty)).unwrap();
    }
    writeln!(
        code,
        "}}\n#[derive(Clone)]\nstruct S{id}(Cell<S{id}Data>);\n\
        container_traits!([] S{id});\nimpl S{id} {{"
    )
    .unwrap();
    for (slot, ty) in def.field_types().iter().enumerate() {
        let ty = rust_type(ty);
        writeln!(
            code,
            "fn get_f{slot}(&self) -> {ty} {{ self.0.borrow().data().f{slot}.clone() }}\n\
            fn set_f{slot}(&self, value: {ty}, pos: &str) {{\n\
                check_write(&self.0, &value, pos, \"property assignment would create a cycle\");\n\
                self.0.borrow_mut().data_mut().f{slot} = value;\n\
            }}"
        )
        .unwrap();
    }
    writeln!(
        code,
        "}}\nimpl Layout for S{id}Data {{\nconst RECORD: Option<&'static str> = Some({:?});\n\
        fn shape(&self) -> (Option<usize>, usize) {{ (Some({id}), {}) }}\n\
        fn item(&self, index: usize) -> Option<(&'static str, Item)> {{ match index {{",
        crate::value::record_label(&def.name),
        def.field_types().len()
    )
    .unwrap();
    for (index, (slot, name)) in def
        .field_names()
        .iter()
        .enumerate()
        .filter(|(_, name)| !crate::value::private_field(name))
        .enumerate()
    {
        writeln!(code, "{index} => Some(({name:?}, self.f{slot}.item())),").unwrap();
    }
    code.push_str("_ => None,\n}}\n");
    // A display index skips private fields. Comparison always uses the full
    // concrete layout, including hidden fields at their original positions.
    if def
        .field_names()
        .iter()
        .any(|name| crate::value::private_field(name))
    {
        code.push_str("fn child(&self, index: usize) -> Option<Item> { match index {\n");
        for slot in 0..def.field_types().len() {
            writeln!(code, "{slot} => Some(self.f{slot}.item()),").unwrap();
        }
        code.push_str("_ => None,\n}}\n");
    }
    code.push_str("fn edges(&self, pending: &mut Vec<Node>) {\n");
    for (slot, _) in def.field_types().iter().enumerate() {
        writeln!(code, "pending.extend(self.f{slot}.node());").unwrap();
    }
    code.push_str("}\n}\n");
}

pub(crate) struct Prepared<'a> {
    defs: Definitions,
    modules: Vec<Linked<'a>>,
    declarations: Vec<FunctionDecl<'a>>,
}

fn prepare(graph: &ModuleGraph) -> ModuleResult<Prepared<'_>> {
    prepare_for(graph, false)
}

pub(crate) fn prepare_machine(graph: &ModuleGraph) -> ModuleResult<Prepared<'_>> {
    prepare_for(graph, true)
}

fn prepare_for(graph: &ModuleGraph, machine: bool) -> ModuleResult<Prepared<'_>> {
    for module in &graph.modules {
        // Check the original export, even for unused imports and aliases.
        for import in &module.imports {
            let Some(crate::stdlib::StandardModule::Builtins(ops)) =
                import.target.to_str().and_then(crate::stdlib::lookup)
            else {
                continue;
            };
            for item in &import.names {
                if ops
                    .iter()
                    .any(|op| op.vm_process_io() && op.name() == item.exported)
                {
                    return Err(ModuleError::new(
                        &module.source,
                        item.pos.error(format!("{} requires the VM", item.exported)),
                    ));
                }
            }
        }
        if let Some(import) = module.imports.iter().find(|item| {
            item.target.to_str() == Some("std.net")
                || (!machine
                    && matches!(
                        item.target.to_str(),
                        Some("std.tui" | "std.numeric" | "std.regex")
                    ))
                || item
                    .target
                    .to_str()
                    .and_then(crate::stdlib::industrial::lookup)
                    .is_some()
        }) {
            return Err(ModuleError::new(
                &module.source,
                import
                    .names
                    .first()
                    .map_or(Pos { line: 1, col: 1 }, |n| n.pos)
                    .error(format!("{} requires the VM", import.target.display())),
            ));
        }
    }
    let includes = |builtin| graph.modules.iter().any(|m| m.builtins.contains(&builtin));
    let tasks = includes(crate::stdlib::Builtin::Slot);
    let mut defs = Definitions {
        machine,
        u64s: machine && crate::unsigned::used(graph),
        resources: tasks || includes(crate::stdlib::Builtin::Buffer),
        tasks,
        cleanup: graph.modules.iter().any(|m| tail::has_cleanup(&m.body)),
        ..Definitions::default()
    };
    let mut linked = HashMap::<&Path, usize>::new();
    let mut modules: Vec<Linked> = Vec::new();
    let mut declarations = Vec::new();
    for (index, module) in graph.modules.iter().enumerate() {
        let located = |e| ModuleError::new(&module.source, e);
        let mut symbols = Symbols::new();
        for &function in module.builtins {
            symbols.insert(
                function.name(),
                Binding {
                    symbol: Symbol::Builtin(function),
                    imported: false,
                },
            );
        }
        for import in &module.imports {
            let dependency = &modules[linked[import.target.as_path()]];
            let source = &dependency.module.source;
            for item in &import.names {
                let binding = dependency
                    .symbols
                    .get(item.exported.as_str())
                    .filter(|_| dependency.module.exports.contains(&item.exported))
                    .ok_or_else(|| {
                        located(item.pos.error(format!(
                            "module '{source}' does not export '{}'",
                            item.exported
                        )))
                    })?;
                if matches!(binding.symbol, Symbol::Struct { .. }) {
                    item.check_struct_name().map_err(located)?;
                }
                symbols.insert(
                    item.name.as_str(),
                    Binding {
                        imported: true,
                        ..*binding
                    },
                );
            }
        }
        modules.push(
            defs.link_module(
                module,
                index,
                symbols,
                (&linked, &modules),
                &mut declarations,
            )
            .map_err(located)?,
        );
        if let Some(path) = &module.path {
            linked.insert(path.as_path(), index);
        }
    }

    let constructors = modules
        .iter()
        .flat_map(|m| m.symbols.values())
        .filter_map(|b| {
            if let Symbol::Struct { constructor, .. } = b.symbol {
                constructor
            } else {
                None
            }
        })
        .collect();
    defs.normalize_annotations(&constructors);
    // An importing module may request a new specialization in a dependency.
    // Resolve the whole graph before computing tail cycles or emitting bodies.
    infer::resolve(&mut defs, &modules, &declarations)?;
    if defs.resources && !defs.capture_fields.is_empty() {
        defs.find_scoped_records();
    }
    // The native IR checks every initializer in order and links its own tail
    // edges. Do not run the Rust expression emitter to infer machine globals.
    if !machine {
        tail::group_cycles(&mut defs, &modules, &declarations);
    }
    let vars = Scope::default();
    for (index, linked) in modules.iter().enumerate() {
        let located = |e| ModuleError::new(&linked.module.source, e);
        if !machine {
            defs.resolve_globals(index, linked).map_err(located)?;
        }
        // Both backends now know this module's global types. Propagate
        // constraints in declaration order, including through imports.
        for decl in &linked.globals {
            if let Statement::Define(_, false, init) = &decl.stmt.kind
                && !defs.globals[decl.first].annotated
                && let Some(ty) = &defs.globals[decl.first].ty
            {
                let ctx = linked.context(&defs, Owner::Module(index));
                defs.globals[decl.first].constrained_alias =
                    constrained_i64_alias(ty, init, &vars, &ctx).map_err(located)?;
            }
        }
    }
    Ok(Prepared {
        defs,
        modules,
        declarations,
    })
}

pub(crate) struct Captured<'a> {
    pub id: usize,
    pub ty: &'a Type,
    pub annotated: bool,
    pub mutable: bool,
}

pub(crate) struct Route<'a> {
    pub id: usize,
    pub module: usize,
    pub pos: Pos,
    pub params: &'a [Type],
    pub names: &'a [String],
    pub result: &'a Type,
    pub unit: bool,
    pub required: usize,
    pub arms: Vec<RouteArm<'a>>,
}

pub(crate) struct RouteArm<'a> {
    pub layout: StructId,
    pub target: usize,
    pub fields: &'a [usize],
    pub order: &'a [usize],
    pub box_result: bool,
}

/// A read-only view of one specialization. Both backends use the same
/// declaration identity, inferred types and call-site selection. No Rust is
/// emitted to build this view; unsupported layouts are rejected by the IR.
pub(crate) struct Instance<'a> {
    pub id: usize,
    pub module: usize,
    pub params: &'a [Param],
    pub inputs: &'a [Type],
    pub result: &'a Type,
    pub unit: bool,
    pub inferred_result: bool,
    pub body: &'a [Stmt],
    pub pos: Pos,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum LambdaSite {
    Literal(*const Expr),
    Pattern(*const PatternRead),
    Binding(*const str),
}

pub(crate) struct LambdaJoin {
    declaration: *const str,
    pub name: String,
    pub view: StructId,
}

impl Prepared<'_> {
    pub(crate) fn lambda_joins(
        &self,
        module: usize,
        caller: Option<usize>,
        stmt: &Stmt,
    ) -> &[LambdaJoin] {
        let owner = caller.map_or(Owner::Module(module), Owner::Function);
        self.defs
            .lambda_joins
            .get(&(owner, stmt))
            .map_or(&[], Vec::as_slice)
    }

    pub(crate) fn lambda_element(
        &self,
        module: usize,
        caller: Option<usize>,
        site: LambdaSite,
    ) -> Option<StructId> {
        let owner = caller.map_or(Owner::Module(module), Owner::Function);
        self.defs.lambda_views.get(&(owner, site)).copied()
    }

    pub(crate) fn boxed_expr(&self, module: usize, caller: Option<usize>, e: &Expr) -> bool {
        let owner = caller.map_or(Owner::Module(module), Owner::Function);
        self.defs.boxed_exprs.contains(&(owner, e))
    }

    pub(crate) fn u64s(&self) -> bool {
        self.defs.u64s
    }

    pub(crate) fn u64_array(&self, module: usize, caller: Option<usize>, e: &Expr) -> bool {
        let owner = caller.map_or(Owner::Module(module), Owner::Function);
        self.defs.u64_arrays.contains(&(owner, e))
    }

    pub(crate) fn fresh_slot(
        &self,
        module: usize,
        caller: Option<usize>,
        assignment: &str,
    ) -> bool {
        let owner = caller.map_or(Owner::Module(module), Owner::Function);
        self.defs.fresh_slots.contains(&(owner, assignment))
    }

    pub(crate) fn boxed_slot(
        &self,
        module: usize,
        caller: Option<usize>,
        declaration: &str,
    ) -> bool {
        let owner = caller.map_or(Owner::Module(module), Owner::Function);
        self.defs.boxed_slots.contains(&(owner, declaration))
    }

    pub(crate) fn instances(&self) -> impl Iterator<Item = Instance<'_>> {
        self.defs
            .functions
            .iter()
            .enumerate()
            .filter(|(_, sig)| !sig.template)
            .map(|(id, sig)| {
                let decl = &self.declarations[sig.decl];
                Instance {
                    id,
                    module: sig.module,
                    params: decl.params,
                    inputs: &sig.params,
                    result: &sig.result,
                    unit: sig.unit,
                    inferred_result: sig.inferred_result,
                    body: decl.instance_body(sig.array_branch),
                    pos: decl.pos,
                }
            })
    }

    // Explicitly supplied unannotated arguments can have a different layout
    // from the default. Such specializations have no default expression to emit.
    pub(crate) fn supplied(&self, instance: usize, index: usize) -> bool {
        self.defs.functions[instance].supplied.contains(&index)
    }

    // A board entry is selected by linked declaration, never by source order
    // or a same-named import. Templates have no standalone machine address.
    pub(crate) fn local_function(&self, module: usize, name: &str) -> Option<usize> {
        let Symbol::Function(id) = self.modules[module].symbols.get(name)?.symbol else {
            return None;
        };
        let sig = &self.defs.functions[id];
        (sig.module == module && !sig.template).then_some(id)
    }

    pub(crate) fn builtin_target(
        &self,
        module: usize,
        name: &str,
    ) -> Option<crate::stdlib::Builtin> {
        match self.modules[module].symbols.get(name)?.symbol {
            Symbol::Builtin(b) => Some(b),
            _ => None,
        }
    }

    pub(crate) fn source_module(&self, path: &std::path::Path) -> Option<usize> {
        self.modules
            .iter()
            .position(|linked| linked.module.path.as_deref() == Some(path))
    }

    pub(crate) fn dynamic_layouts(&self) -> &[Type] {
        &self.defs.dynamic_layouts
    }

    pub(crate) fn has_builtin(&self, module: usize, name: &str) -> bool {
        !self.modules[module].symbols.contains_key(name)
    }

    pub(crate) fn is_import(&self, module: usize, name: &str) -> bool {
        self.modules[module]
            .symbols
            .get(name)
            .is_some_and(|b| b.imported)
    }
    pub(crate) fn global_record(&self, module: usize, name: &str) -> Option<StructId> {
        let Symbol::Global(id) = self.modules[module].symbols.get(name)?.symbol else {
            return None;
        };
        match self.defs.globals[id].ty {
            Some(Type::Struct(layout)) => Some(layout),
            _ => None,
        }
    }
    pub(crate) fn captured(&self, module: usize, name: &str) -> Option<Captured<'_>> {
        let binding = self.modules[module].symbols.get(name)?;
        let Symbol::Global(id) = binding.symbol else {
            return None;
        };
        let g = &self.defs.globals[id];
        if !g.captured {
            return None;
        }
        Some(Captured {
            id,
            ty: g.ty.as_ref()?,
            // A captured const alias keeps the same element constraints
            // when accessed from a different function or module.
            annotated: g.annotated || g.constrained_alias,
            mutable: g.mutable,
        })
    }

    pub(crate) fn routes(&self) -> impl Iterator<Item = Route<'_>> {
        let used: BTreeSet<_> = self.defs.dispatch_sites.values().copied().collect();
        used.into_iter().map(|id| {
            let d = &self.defs.dispatches[id];
            Route {
                id: self.defs.functions.len() + id,
                module: d.module,
                pos: d.pos,
                params: &d.sig.params,
                names: &d.sig.param_names,
                result: &d.sig.result,
                unit: d.sig.unit,
                required: d.sig.required,
                arms: d
                    .arms
                    .iter()
                    .map(|a| RouteArm {
                        layout: a.layout,
                        target: a.target,
                        fields: &a.fields,
                        order: &a.order,
                        box_result: a.box_result,
                    })
                    .collect(),
            }
        })
    }
    pub(crate) fn annotation_id(&self, module: usize, name: &str) -> Option<StructId> {
        let Symbol::Struct { id, .. } = self.modules[module].symbols.get(name)?.symbol else {
            return None;
        };
        let Type::Struct(id) = self.defs.annotation_type(Type::Struct(id)) else {
            unreachable!()
        };
        Some(id)
    }
    pub(crate) fn projection(
        &self,
        receiver: StructId,
        method: &str,
        caller: Option<usize>,
        module: usize,
        pos: Pos,
    ) -> Result<Vec<usize>> {
        if poly::layout(receiver) != receiver {
            return Ok(Vec::new());
        }
        let owner = caller.map_or(Owner::Module(module), Owner::Function);
        Ok(self
            .defs
            .method(receiver, method, owner, pos)?
            .map(|m| m.fields)
            .unwrap_or_default())
    }
    pub(crate) fn accepts_record(&self, actual: StructId, expected: StructId) -> bool {
        self.defs
            .accepts(&Type::Struct(actual), &Type::Struct(expected))
    }
    /// The layouts that a value of this type can have.
    pub(crate) fn record_variants(&self, id: StructId) -> Vec<StructId> {
        match poly::bound_id(&Type::Struct(id)) {
            Some(expected) => self.defs.layouts(expected).collect(),
            None => vec![id],
        }
    }
    pub(crate) fn record_parent(&self, id: StructId) -> Option<StructId> {
        self.defs.parents.get(&poly::layout(id)).copied()
    }
    pub(crate) fn interface(&self, id: StructId) -> Option<&StructDef> {
        let id = poly::layout(id);
        self.defs
            .structs
            .get(id.0)
            .filter(|_| self.defs.interfaces.contains(&id))
    }
    pub(crate) fn scoped_record(&self, id: StructId) -> bool {
        self.defs.scoped_records.contains(&poly::layout(id))
    }
    pub(crate) fn inferred_capture_read(&self, expr: &Expr) -> bool {
        self.defs.capture_reads.contains(&(expr as *const Expr))
    }
    pub(crate) fn inferred_field(&self, id: StructId, slot: usize) -> bool {
        self.defs.capture_fields.contains_key(&(id.0, slot))
    }
    pub(crate) fn record_id(&self, module: usize, name: &str) -> Option<StructId> {
        match self.modules[module].symbols.get(name)?.symbol {
            Symbol::Struct { id, .. } if !self.defs.interfaces.contains(&id) => Some(id),
            _ => None,
        }
    }

    // Inherited fields retain their base offsets. A nominal bound may read
    // its declared fields, but is not an implicit cast to an exact layout.
    pub(crate) fn record_fields(&self, id: StructId) -> Option<&StructDef> {
        let id = poly::layout(id);
        self.defs
            .structs
            .get(id.0)
            .filter(|_| !self.defs.interfaces.contains(&id))
    }

    pub(crate) fn direct_target(
        &self,
        module: usize,
        caller: Option<usize>,
        name: &str,
        expr: &Expr,
    ) -> Option<usize> {
        let owner = caller.map_or(Owner::Module(module), Owner::Function);
        let ctx = self.modules[module].context(&self.defs, owner);
        if matches!(
            expr.kind,
            Expression::MethodCall { .. } | Expression::Arithmetic(..)
        ) {
            // Append dispatch IDs after all ordinary specialization IDs.
            return ctx
                .site(expr)
                .or_else(|| ctx.dispatch(expr).map(|id| self.defs.functions.len() + id));
        }
        // A class constructor is an ordinary linked function with a nominal
        // record result. A plain struct has no callable symbol.
        ctx.target(name, expr)
    }
}

impl Prepared<'_> {
    fn lower_bodies(&self, code: &mut String) -> ModuleResult<()> {
        for (id, sig) in self
            .defs
            .functions
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.template)
        {
            let ctx = self.modules[sig.module].context(&self.defs, Owner::Function(id));
            let decl = &self.declarations[sig.decl];
            emit_function(code, &ctx, id, decl.params, decl.body)
                .map_err(|e| ModuleError::new(ctx.source, e))?;
        }
        for (index, linked) in self.modules.iter().enumerate() {
            self.defs
                .emit_init(code, index, linked)
                .map_err(|e| ModuleError::new(&linked.module.source, e))?;
        }
        Ok(())
    }
}

/// Report strict-AOT observations for the entry of an inheritance-linked graph.
pub(crate) fn type_hints(graph: &ModuleGraph) -> ModuleResult<Vec<(Pos, String)>> {
    let prepared = prepare(graph)?;
    // Inference probes do not validate every expression. Use the same lowering
    // checks as `generate`, but do not build or run the generated program.
    let mut scratch = String::new();
    prepared.lower_bodies(&mut scratch)?;
    scratch.clear();
    prepared
        .defs
        .emit_dispatches(&mut scratch, &prepared.modules)?;
    Ok(hints::collect(&prepared))
}

// The build command supplies a complete, uncached graph from ModuleGraph::from_file.
#[cfg(test)]
fn generate(graph: &ModuleGraph) -> ModuleResult<String> {
    generate_with_diagnostics(graph, None)
}

pub fn generate_with_diagnostics(
    graph: &ModuleGraph,
    header: Option<&str>,
) -> ModuleResult<String> {
    let prepared = prepare(graph)?;
    let defs = &prepared.defs;
    let mut code = String::from(RUNTIME);
    code.push_str("mod text_index {\n");
    code.push_str(include_str!("value/text_index.rs"));
    code.push_str("}\n");
    if let Some(header) = header {
        writeln!(
            code,
            "mod diagnostic {{\n{}\n}}\nconst HEADER: &str = {header:?};",
            include_str!("diagnostic.rs")
        )
        .unwrap();
        code.push_str(
            r#"
fn report(pos: &str, message: &str) -> String {
    // location() emits file:line:column. Split only the two numeric suffixes,
    // never a user message or the colons inside a file name.
    let location = pos.rsplit_once(':').and_then(|(left, col)| {
        let (file, line) = left.rsplit_once(':')?;
        Some((file, (line.parse().ok()?, col.parse().ok()?)))
    });
    HEADER.to_owned() + &diagnostic::source(location.map(|l| l.0))
        + &diagnostic::detail(location.map(|l| l.1), message)
}
"#,
        );
    } else {
        code.push_str(
            r#"fn report(pos: &str, message: &str) -> String { format!("{pos}: {message}") }
"#,
        );
    }
    if prepared
        .modules
        .iter()
        .flat_map(|m| m.symbols.values())
        .any(|binding| {
            binding.imported
                && matches!(
                    binding.symbol,
                    Symbol::Builtin(crate::stdlib::Builtin::Elementary(_))
                )
        })
    {
        writeln!(
            code,
            "mod jx_elementary {{ core::arch::global_asm!({:?}, options(raw));",
            include_str!("stdlib/elementary.S")
        )
        .unwrap();
        code.push_str(include_str!("stdlib/elementary_call.rs"));
        code.push_str("}\n");
    }
    if graph.modules.iter().any(|m| !m.builtins.is_empty()) {
        code.push_str("mod jx_std {\n");
        code.push_str(include_str!("stdlib/ops.rs"));
        code.push_str("}\n");
    }
    #[cfg(feature = "c-abi-probe")]
    if graph
        .modules
        .iter()
        .any(|m| m.builtins.contains(&crate::stdlib::Builtin::ProbeMix))
    {
        code.push_str("mod jx_abi {\n");
        code.push_str(include_str!("stdlib/abi_probe.rs"));
        code.push_str("}\n");
    }
    if graph.modules.iter().flat_map(|m| m.builtins).any(|b| {
        use crate::stdlib::Builtin::*;
        matches!(b, UnixMillis | MonotonicNanos | SecureI32)
    }) {
        code.push_str("mod system_io {\n");
        code.push_str(include_str!("stdlib/system_io.rs"));
        code.push_str("\n}\nmod jx_system {\n");
        code.push_str(include_str!("stdlib/system.rs"));
        code.push_str("\n}\n");
    }
    let file_tools = graph.modules.iter().flat_map(|m| m.builtins).any(|b| {
        use crate::stdlib::Builtin;
        b.pair().is_some() || matches!(b, Builtin::ArgCount | Builtin::SetExitCode)
    });
    if file_tools {
        code.push_str("mod file_io {\n");
        code.push_str(include_str!("stdlib/file_io.rs"));
        code.push_str("\n}\n");
        code.push_str("#[allow(dead_code)] mod jx_fs {\n");
        code.push_str(include_str!("stdlib/fs.rs"));
        code.push_str("\n}\n");
    }
    code.push_str(if file_tools && header.is_some() {
        "fn before_diagnostic() { jx_fs::ensure_diagnostic_line(); }\n"
    } else {
        "fn before_diagnostic() {}\n"
    });
    code.push_str(if file_tools {
        "fn exit_status() -> std::process::ExitCode { jx_fs::exit_code().into() }\n"
    } else {
        "fn exit_status() -> std::process::ExitCode { std::process::ExitCode::SUCCESS }\n"
    });
    if graph
        .modules
        .iter()
        .any(|m| m.builtins.contains(&crate::stdlib::Builtin::DeepEqual))
    {
        code.push_str("mod compare {\n");
        code.push_str(include_str!("stdlib/compare.rs"));
        code.push_str("\n}\n");
        code.push_str(include_str!("native/compare_runtime.rs"));
    }
    for (enabled, module, source, types) in [
        (
            defs.resources,
            "resource",
            include_str!("stdlib/resource.rs"),
            &["Buffer", "Lease"][..],
        ),
        (
            defs.tasks,
            "task",
            include_str!("stdlib/task.rs"),
            &["Slot", "Ticket"][..],
        ),
        (
            defs.tasks,
            "scheduling",
            include_str!("stdlib/scheduling.rs"),
            &[][..],
        ),
        (
            defs.tasks,
            "waits",
            include_str!("stdlib/waits.rs"),
            &[][..],
        ),
        (defs.tasks, "simd", include_str!("stdlib/simd.rs"), &[][..]),
        (
            defs.tasks,
            "worker",
            include_str!("stdlib/worker.rs"),
            &["Work"][..],
        ),
    ] {
        if !enabled {
            continue;
        }
        writeln!(code, "mod {module} {{\n{source}\n}}").unwrap();
        for ty in types {
            writeln!(code, "impl NativeValue for {module}::{ty} {{ fn item(&self) -> Item {{ Item::Handle(Box::new(self.clone())) }} }}").unwrap();
        }
    }
    for def in &defs.structs {
        if !defs.interfaces.contains(&def.id) {
            emit_struct(&mut code, def);
        }
    }
    prepared.lower_bodies(&mut code)?;
    defs.emit_tail_groups(&mut code);
    defs.emit_poly(&mut code);
    defs.emit_dispatches(&mut code, &prepared.modules)?;

    // One slot per defining module's declaration; imports never allocate slots.
    // Allocating the entire environment first lets forward reads fail at runtime.
    code.push_str("#[derive(Default)]\nstruct Env {\n");
    for (id, global) in defs.globals.iter().enumerate() {
        let ty = rust_type(global.ty.as_ref().unwrap());
        writeln!(code, "g{id}: RefCell<Option<{ty}>>,").unwrap();
    }
    code.push_str("}\n");
    writeln!(
        code,
        "const MAX_DEPTH: usize = {};",
        crate::machine::MAX_DEPTH
    )
    .unwrap();
    code.push_str(include_str!("native/depth_runtime.rs"));
    if defs.cleanup {
        code.push_str(if defs.tasks {
            "use worker::{stop_unwinding,protect_groups};\n"
        } else {
            "fn protect_groups() {} fn stop_unwinding() {}\n"
        });
        code.push_str(include_str!("native/cleanup_runtime.rs"));
        code.push_str("fn program() {\n");
    } else {
        code.push_str(
            r#"fn fail(pos: &str, message: &str) -> ! {
    before_diagnostic();
    eprintln!("{}", report(pos, message));
    std::process::exit(1)
}
fn main() -> std::process::ExitCode {
"#,
        );
    }
    code.push_str("let env = Env::default();\n");
    for index in 0..graph.modules.len() {
        writeln!(code, "init_m{index}(&env);").unwrap();
    }
    if !defs.cleanup {
        code.push_str("exit_status()\n");
    }
    code.push_str("}\n");
    Ok(code)
}

struct GlobalDecl<'a> {
    stmt: &'a Stmt,
    first: usize,
}

struct Linked<'a> {
    module: &'a Module,
    symbols: Symbols<'a>,
    first_global: usize,
    globals: Vec<GlobalDecl<'a>>,
}

impl Linked<'_> {
    fn context<'a>(&'a self, defs: &'a Definitions, owner: Owner) -> Context<'a> {
        Context {
            protected: false,
            on_break: Jump::Absent,
            on_continue: Jump::Absent,
            source: &self.module.source,
            symbols: &self.symbols,
            defs,
            owner,
            inferring_globals: false,
            numeric_cast: false,
            tail_group: None,
        }
    }
}

impl Definitions {
    // Dropping the last lease permits closing; dropping the last task slot
    // discards its queued payload. Both effects are visible to a tail callee.
    fn observable_drop(&self, ty: &Type) -> bool {
        match element_leaf(ty) {
            Type::Lease | Type::TaskSlot => true,
            Type::Struct(id) => self.scoped_records.contains(&poly::layout(*id)),
            _ => false,
        }
    }

    fn capture_field(&self, id: StructId, name: &str) -> Option<(usize, Pos)> {
        if self.capture_fields.is_empty() || !name.starts_with('#') {
            return None;
        }
        let id = poly::layout(id);
        let slot = self.structs[id.0].slot(name)?;
        let &(_, pos) = self.capture_fields.get(&(id.0, slot))?;
        Some((slot, pos))
    }

    // Propagate observable drops through arrays, captured cells, containing
    // records and nominal views. Cyclic type graphs need only one visit.
    fn find_scoped_records(&mut self) {
        let mut owners = vec![Vec::new(); self.structs.len()];
        let mut pending = Vec::new();
        for def in &self.structs {
            for ty in def.field_types() {
                match element_leaf(ty) {
                    Type::Lease | Type::TaskSlot => pending.push(def.id),
                    Type::Struct(id) => owners[poly::layout(*id).0].push(def.id),
                    _ => {}
                }
            }
            owners[def.id.0].extend(self.parents.get(&def.id).copied());
            if let Some(interfaces) = self.implements.get(&def.id) {
                owners[def.id.0].extend(interfaces);
            }
        }
        while let Some(id) = pending.pop() {
            if self.scoped_records.insert(id) {
                pending.extend_from_slice(&owners[id.0]);
            }
        }
    }

    fn scalar_annotation(&self, symbols: &Symbols, ty: &Type, pos: Pos) -> Result<Type> {
        if self.machine {
            match ty {
                Type::Nullable(_) => return Ok(Type::Named("#variant".into())),
                Type::Number => return Ok(Type::Number),
                Type::Array(elem, len) => {
                    return Ok(Type::Array(
                        Box::new(self.scalar_annotation(symbols, elem, pos)?),
                        *len,
                    ));
                }
                Type::DynArray(elem) => {
                    return Ok(Type::DynArray(Box::new(
                        self.scalar_annotation(symbols, elem, pos)?,
                    )));
                }
                _ => {}
            }
        }
        resolve_type(symbols, ty, pos)
    }

    fn link_module<'a>(
        &mut self,
        module: &'a Module,
        index: usize,
        mut symbols: Symbols<'a>,
        dependencies: (&HashMap<&Path, usize>, &[Linked<'a>]),
        declarations: &mut Vec<FunctionDecl<'a>>,
    ) -> Result<Linked<'a>> {
        let first_struct = self.structs.len();
        let first_function = self.functions.len();
        let first_global = self.globals.len();
        let mut structs = Vec::new();
        let mut functions = Vec::new();
        let mut globals = Vec::new();
        // Reserve every local symbol before resolving types. The parser has
        // already checked that the module's declarations and imports are unique.
        for stmt in &module.body {
            let (name, symbol) = match &stmt.kind {
                Statement::StructDecl(name, fields, kind) => {
                    let id = StructId(first_struct + structs.len());
                    if *kind == RecordDecl::Class {
                        self.class_methods.insert(id.0, HashMap::new());
                    }
                    structs.push((name, fields, stmt.pos, *kind));
                    (
                        name,
                        Symbol::Struct {
                            id,
                            constructor: None,
                        },
                    )
                }
                Statement::Function(name, params, result, body) => {
                    let id = first_function + functions.len();
                    declarations.push(FunctionDecl {
                        name: name.strip_prefix('#').unwrap_or(name),
                        params,
                        body,
                        pos: stmt.pos,
                    });
                    functions.push((name, params, result, body, stmt.pos));
                    if inherit::method_name(name, params).is_some() {
                        // A method is only reachable through its receiver's
                        // nominal type, never via the module's lexical names.
                        continue;
                    }
                    // Only a class expansion can share a local struct's name.
                    let symbol = match symbols.get(name.as_str()) {
                        Some(Binding {
                            symbol: Symbol::Struct { id: layout, .. },
                            imported: false,
                        }) => Symbol::Struct {
                            id: *layout,
                            constructor: Some(id),
                        },
                        _ => Symbol::Function(id),
                    };
                    (name, symbol)
                }
                Statement::Define(_, mutable, _) | Statement::DefinePattern(_, mutable, _) => {
                    globals.push(GlobalDecl {
                        stmt,
                        first: self.globals.len(),
                    });
                    let annotated =
                        matches!(&stmt.kind, Statement::Define(p, ..) if p.ty != Type::Dynamic);
                    for name in stmt.kind.declared_names() {
                        symbols.insert(
                            name,
                            Binding {
                                symbol: Symbol::Global(self.globals.len()),
                                imported: false,
                            },
                        );
                        self.globals.push(Global {
                            captured: false,
                            ty: None,
                            class_bound: None,
                            annotated,
                            constrained_alias: false,
                            mutable: *mutable,
                        });
                    }
                    continue;
                }
                _ => continue,
            };
            symbols.insert(
                name,
                Binding {
                    symbol,
                    imported: false,
                },
            );
        }
        inherit::link_hidden(module, &mut symbols, dependencies.0, dependencies.1)?;
        self.link_parents(module, &symbols)?;
        self.link_interfaces(module, &symbols, index)?;
        for (i, (name, fields, _, kind)) in structs.iter().enumerate() {
            let id = StructId(first_struct + i);
            let fields = fields
                .iter()
                .enumerate()
                .map(|(slot, field)| {
                    if field.ty == Type::Dynamic && crate::value::capture_layout(name) {
                        self.capture_fields.insert((id.0, slot), (index, field.pos));
                        return Ok((field.name.clone(), Type::Dynamic));
                    }
                    if *kind == RecordDecl::Class && field.ty == Type::Dynamic {
                        return Err(field.pos.error(format!(
                            "strict AOT requires explicit types for all fields of class '{name}'"
                        )));
                    }
                    let ty = self.scalar_annotation(&symbols, &field.ty, field.pos)?;
                    Ok((field.name.clone(), ty))
                })
                .collect::<Result<_>>()?;
            if let Some(forwards) = module.forwards.get(*name) {
                self.forwards.insert(id, forwards.clone());
            }
            self.structs
                .push(StructDef::new(id, (*name).clone(), fields));
        }
        let new_structs = &self.structs[first_struct..];
        if let Some(i) = required_field_cycle(new_structs, first_struct) {
            let (name, _, pos, kind) = structs[i];
            return Err(pos.error(format!(
                "{} '{name}' has a required field cycle",
                kind.keyword()
            )));
        }
        for (name, params, result, body, pos) in functions {
            let annotation = |ty: &Type, pos| {
                if *ty == Type::Dynamic {
                    Ok(Type::Dynamic)
                } else {
                    self.scalar_annotation(&symbols, ty, pos)
                }
            };
            for default in params.iter().filter_map(|p| p.default.as_deref()) {
                self.check_default_records(default, &symbols)?;
            }
            let types = params
                .iter()
                .map(|p| annotation(&p.ty, p.pos))
                .collect::<Result<Vec<_>>>()?;
            let result = annotation(result, pos)?;
            let id = self.functions.len();
            // A function that can only throw has no return operand from
            // which to infer a type. Use the statement-only convention.
            let mut unit = result == Type::Dynamic && crate::syntax::returns_on_all_paths(body);
            if unit {
                crate::syntax::visit_returns(body, &mut |_| unit = false);
            }
            let method_of = if let Some(method) = inherit::method_name(name, params) {
                let Type::Struct(layout) = types[0] else {
                    unreachable!("method receiver has a resolved class type")
                };
                self.class_methods
                    .get_mut(&layout.0)
                    .expect("method of a class")
                    .insert(method.into(), id);
                if result == Type::Dynamic {
                    unit = true;
                    crate::syntax::visit_returns(body, &mut |expr| unit &= empty_return(expr));
                }
                Some(layout)
            } else {
                None
            };
            self.functions.push(Signature {
                rest: params.last().is_some_and(|p| p.rest),
                module: index,
                decl: id,
                method_of,
                template: types.contains(&Type::Dynamic),
                array_branch: None,
                supplied: HashSet::new(),
                rebound: poly::rebound_params(params, body),
                inferred_result: result == Type::Dynamic && !unit,
                unit,
                params: types,
                param_names: params.iter().map(|p| p.label().to_owned()).collect(),
                required: Param::required_count(params),
                result,
                result_bound: None,
                tail_group: None,
            });
        }
        for decl in &globals {
            if let Statement::Define(param, _, _) = &decl.stmt.kind
                && self.globals[decl.first].annotated
            {
                self.globals[decl.first].ty =
                    Some(self.scalar_annotation(&symbols, &param.ty, decl.stmt.pos)?);
            }
        }
        Ok(Linked {
            module,
            symbols,
            first_global,
            globals,
        })
    }

    // Unannotated optional parameters may be specialized for an explicit
    // argument only. Keep the VM's eager validation without running defaults.
    fn check_default_records(&self, expr: &Expr, symbols: &Symbols) -> Result<()> {
        let mut stack = vec![expr];
        while let Some(e) = stack.pop() {
            match &e.kind {
                Expression::Literal(_) | Expression::Name(_) => {}
                Expression::Unary(_, a) | Expression::Property(a, _) => stack.push(a),
                Expression::ShortCircuit(_, a, b)
                | Expression::Binary(_, a, b)
                | Expression::Index(a, b) => stack.extend([b.as_ref(), a.as_ref()]),
                Expression::Choose(t, a, b) => stack.extend([b.as_ref(), a.as_ref(), t.as_ref()]),
                Expression::Spread(_, values)
                | Expression::Array(values)
                | Expression::Template(values) => stack.extend(values.iter().rev()),
                Expression::Call(_, args)
                | Expression::MethodCall { args, .. }
                | Expression::Arithmetic(_, args) => {
                    stack.extend(args.values.iter().rev());
                }
                Expression::Record(kind, fields) => {
                    if let RecordKind::Named(name) = kind {
                        let Some(Symbol::Struct { id, .. }) =
                            symbols.get(name.as_str()).map(|b| b.symbol)
                        else {
                            return Err(e.pos.error(format!("unknown struct '{name}'")));
                        };
                        if self.interfaces.contains(&id) {
                            return Err(e
                                .pos
                                .error(format!("cannot construct interface '{name}'")));
                        }
                        let def = &self.structs[id.0];
                        crate::syntax::check_fields(def, name, fields, e.pos)?
                    }
                    stack.extend(fields.iter().rev().map(|f| &f.value));
                }
            }
        }
        Ok(())
    }

    fn emit_init(&self, code: &mut String, index: usize, linked: &Linked) -> Result<()> {
        let ctx = linked.context(self, Owner::Module(index));
        let symbols = &linked.symbols;
        let module = linked.module;
        writeln!(code, "fn init_m{index}(env: &Env) {{").unwrap();
        let mut vars = Scope::default();
        for stmt in &module.body {
            match &stmt.kind {
                Statement::StructDecl(..) | Statement::Function(..) => {}
                Statement::Define(param, _, expr) => {
                    let Symbol::Global(id) = symbols[param.name.as_str()].symbol else {
                        unreachable!("top-level variable must have a global slot");
                    };
                    let global = &self.globals[id];
                    let expected = global.ty.as_ref().unwrap();
                    let hint = global.class_bound.as_ref().unwrap_or(expected);
                    let (ty, text) =
                        lower_expected(expr, &vars, &ctx, global.annotated.then_some(hint))?;
                    if let Some(bound) = &global.class_bound {
                        self.require_subtype(&ty, bound, stmt.pos)?;
                    }
                    let text = self.convert(&ty, expected, text, stmt.pos)?;
                    writeln!(
                        code,
                        "let value = {text};\n*env.g{id}.borrow_mut() = Some(value);"
                    )
                    .unwrap();
                }
                Statement::DefinePattern(pattern, _, rhs) => {
                    let (_, text) = lower_pattern(pattern, rhs, &vars, &ctx)?;
                    code.push_str("{\nlet (");
                    for i in 0..pattern.bindings.len() {
                        write!(code, "t{i},").unwrap();
                    }
                    writeln!(code, ") = {text};").unwrap();
                    for (i, binding) in pattern.bindings.iter().enumerate() {
                        let Symbol::Global(id) = symbols[binding.name.as_str()].symbol else {
                            unreachable!("top-level binding must have a global slot");
                        };
                        writeln!(code, "*env.g{id}.borrow_mut() = Some(t{i});").unwrap();
                    }
                    code.push_str("}\n");
                }
                _ => statement(code, &ctx, &mut vars, stmt, &Type::Dynamic)?,
            }
        }
        code.push_str("}\n");
        Ok(())
    }

    fn emit_tail_groups(&self, code: &mut String) {
        for (group, ids) in self.tail_groups.iter().enumerate() {
            let ty = rust_type(&self.functions[ids[0]].result);
            writeln!(code, "enum Tail{group} {{ Done({ty}),").unwrap();
            for &id in ids {
                let f = &self.functions[id];
                let types = (0..f.params.len())
                    .map(|i| f.param_type(i))
                    .collect::<Vec<_>>()
                    .join(",");
                writeln!(code, "F{id}({types}),").unwrap();
            }
            writeln!(code, "}}\nimpl Tail{group} {{\nfn run(env: &Env, mut step: Self) -> {ty} {{\nloop {{ step = match step {{\nSelf::Done(value) => return value,").unwrap();
            for &id in ids {
                let f = &self.functions[id];
                let args = (0..f.params.len())
                    .map(|i| format!("v{i}"))
                    .collect::<Vec<_>>()
                    .join(",");
                writeln!(
                    code,
                    "Self::F{id}({args}) => m{}_step{id}(env,{args}),",
                    f.module
                )
                .unwrap();
            }
            code.push_str("}; }\n}\n}\n");
        }
    }

    fn resolve_globals(&mut self, index: usize, linked: &Linked) -> Result<()> {
        let declarations = &linked.globals;
        let base = linked.first_global;
        let symbols = &linked.symbols;
        // Only static types are resolved here. In particular, an explicitly
        // typed variable or a function's return type can break an inference
        // dependency, but reading its *value* may still fail during init.
        // One dependency node per initializer, with possibly several output slots.
        let mut owners = Vec::new();
        for (i, decl) in declarations.iter().enumerate() {
            owners.extend(decl.stmt.kind.declared_names().map(|_| i));
        }
        let mut required = vec![0; declarations.len()];
        let mut dependents = vec![Vec::new(); declarations.len()];
        let mut ready = Vec::new();
        for (i, decl) in declarations.iter().enumerate() {
            let init = match &decl.stmt.kind {
                Statement::Define(_, _, init) if self.globals[decl.first].ty.is_none() => init,
                Statement::DefinePattern(pattern, _, init) if !pattern.bindings.is_empty() => init,
                // An empty pattern has no types to infer, but is still emitted.
                _ => continue,
            };
            let ctx = linked.context(self, Owner::Module(index));
            visit_type_dependencies(init, &ctx, |name| {
                if let Some(Symbol::Global(id)) = symbols.get(name).map(|b| b.symbol)
                    && id >= base
                    && self.globals[id].ty.is_none()
                {
                    required[i] += 1;
                    dependents[owners[id - base]].push(i);
                }
            });
            if required[i] == 0 {
                ready.push(i);
            }
        }
        while let Some(i) = ready.pop() {
            let ctx = Context {
                inferring_globals: true,
                ..linked.context(self, Owner::Module(index))
            };
            let decl = &declarations[i];
            let vars = Scope::default();
            let types = match &decl.stmt.kind {
                Statement::Define(_, _, init) => vec![lower(init, &vars, &ctx)?.0],
                Statement::DefinePattern(pattern, _, init) => {
                    lower_pattern(pattern, init, &vars, &ctx)?.0
                }
                _ => unreachable!("only variable initializers are inferred"),
            };
            for (global, ty) in self.globals[decl.first..].iter_mut().zip(types) {
                global.ty = Some(ty);
            }
            for &parent in &dependents[i] {
                required[parent] -= 1;
                if required[parent] == 0 {
                    ready.push(parent);
                }
            }
        }
        if let Some(i) = required.iter().position(|&n| n != 0) {
            let decl = &declarations[i];
            let name = decl.stmt.kind.declared_names().next().unwrap();
            return Err(decl.stmt.pos.error(format!(
                "strict AOT cannot infer the type of '{name}'; add a type annotation",
            )));
        }
        Ok(())
    }
}

// A constructor or a known function determines its result type without
// its fields or arguments. Leave those checks to initializer emission, even
// when the constructor or call is nested in a larger inferred expression.
fn visit_type_dependencies(expr: &Expr, ctx: &Context, mut visit: impl FnMut(&str)) {
    let mut pending = vec![expr];
    while let Some(expr) = pending.pop() {
        match &expr.kind {
            Expression::Name(name) => visit(name),
            Expression::Literal(_)
            | Expression::Call(..)
            | Expression::Record(..)
            | Expression::Template(..) => {}
            Expression::Unary(_, e) | Expression::Property(e, _) => pending.push(e),
            Expression::ShortCircuit(_, lhs, rhs)
            | Expression::Binary(_, lhs, rhs)
            | Expression::Index(lhs, rhs) => {
                pending.extend([lhs.as_ref(), rhs.as_ref()]);
            }
            Expression::Choose(test, yes, no) => {
                pending.extend([test.as_ref(), yes.as_ref(), no.as_ref()]);
            }
            Expression::Array(elements) | Expression::Spread(_, elements) => {
                pending.extend(elements)
            }
            Expression::MethodCall { args, .. } | Expression::Arithmetic(_, args) => {
                // Resolved method signatures suffice during type inference.
                // Builtins still inspect the receiver and argument types.
                if ctx.site(expr).is_none() && ctx.dispatch(expr).is_none() {
                    pending.extend(&args.values);
                }
            }
        }
    }
}

fn emit_function(
    code: &mut String,
    ctx: &Context,
    id: usize,
    params: &[Param],
    body: &[Stmt],
) -> Result<()> {
    let sig = &ctx.defs.functions[id];
    let ctx = &Context {
        tail_group: sig.tail_group,
        ..*ctx
    };
    let module = sig.module;
    if let Some(group) = sig.tail_group {
        write!(code, "fn m{module}_f{id}(env: &Env").unwrap();
        for i in 0..params.len() {
            write!(code, ", v{i}: {}", sig.param_type(i)).unwrap();
        }
        writeln!(code, ") -> {} {{", rust_type(&sig.result)).unwrap();
        write!(code, "Tail{group}::run(env, m{module}_step{id}(env").unwrap();
        for i in 0..params.len() {
            write!(code, ", v{i}").unwrap();
        }
        writeln!(code, "))\n}}\nfn m{module}_step{id}(env: &Env").unwrap();
    } else {
        write!(code, "fn m{module}_f{id}(env: &Env").unwrap();
    }
    for i in 0..params.len() {
        let binding = if i < sig.required {
            format!("mut v{i}")
        } else {
            format!("p{i}")
        };
        write!(code, ", {binding}: {}", sig.param_type(i)).unwrap();
    }
    let rust_result = if sig.unit {
        "()".into()
    } else {
        sig.tail_group
            .map_or_else(|| rust_type(&sig.result), |g| format!("Tail{g}"))
    };
    writeln!(code, ") -> {rust_result} {{").unwrap();

    let mut param_scope = Scope {
        layout: SlotScope::with_params(
            params
                .iter()
                .zip(&sig.params)
                .map(|(p, ty)| (p.name.as_str(), ty.clone())),
            sig.required,
        ),
        ..Scope::default()
    };
    for (i, p) in params.iter().enumerate() {
        if ctx.defs.observable_drop(&sig.params[i]) {
            param_scope.drop_slots.push(i);
        }
        if p.ty == Type::Dynamic {
            param_scope.inferred.insert(i);
        }
    }
    for p in &params[..sig.required] {
        if let Some(pattern) = &p.pattern {
            define_pattern(
                code,
                ctx,
                &mut param_scope,
                pattern,
                true,
                &p.pattern_source(),
            )?;
        }
    }
    for (i, p) in params.iter().enumerate().skip(sig.required) {
        if sig.supplied.contains(&i) {
            writeln!(code, "let mut v{i} = p{i}.unwrap();").unwrap();
            param_scope.layout.initialize_param(&p.name);
            continue;
        }
        let default = p.default.as_ref().unwrap();
        let expected = &sig.params[i];
        let source = p
            .default_source
            .as_deref()
            .map(|path| crate::module::diagnostic_text(&path.to_string_lossy()));
        let initializer = Context {
            source: source.as_deref().unwrap_or(ctx.source),
            ..*ctx
        };
        let (actual, text) = lower_expr(
            default,
            &param_scope,
            &initializer,
            // A scalar hint can type a lazy TDZ trap, but an inferred array
            // hint would silently constrain nested array literals.
            (p.ty != Type::Dynamic || !matches!(expected, Type::Array(..) | Type::DynArray(_)))
                .then_some(expected),
            Some(default.pos),
        )?;
        if !ctx.defs.accepts(&actual, expected) {
            require_cast(&actual, expected, default.pos)?;
        }
        let text = ctx.defs.convert(&actual, expected, text, default.pos)?;
        writeln!(
            code,
            "let mut v{i} = match p{i} {{ Some(value) => value, None => {{ {text} }} }};"
        )
        .unwrap();
        param_scope.layout.initialize_param(&p.name);
    }
    // Do not move a lease into Rust's return place before a fallible
    // cleanup. An initialized local survives the guards and is dropped on
    // unwind before the caller runs its own cleanups.
    if ctx.defs.cleanup && !sig.unit {
        code.push_str("let jx_result; 'jx_return: {\n");
    }
    let mut vars = Scope::new(Some(&param_scope), body);
    for stmt in body {
        statement(code, ctx, &mut vars, stmt, &sig.result)?;
    }
    if !sig.unit {
        // JX proves value functions return on all paths. Rust cannot infer
        // that from the lowered case guards or first-iteration flags.
        code.push_str("unreachable!();\n");
        if ctx.defs.cleanup {
            code.push_str("}\njx_result\n");
        }
    }
    code.push_str("}\n");
    Ok(())
}

fn empty_return(expr: &Expr) -> bool {
    // `return;` and a literal `null` both reach this backend as the
    // same operand. Only an entirely statement-only method can discard it.
    matches!(expr.kind, Expression::Literal(Value::Null))
}

// Produce a typed continuation only in tail position. In particular, calls
// inside arguments, tests and default expressions still need a normal result.
fn lower_tail(
    expr: &Expr,
    vars: &Scope,
    ctx: &Context,
    result: &Type,
    group: usize,
) -> Result<(Type, String)> {
    let pos = expr.pos;
    if let Expression::Call(name, args) = &expr.kind
        && ctx.can_reuse(expr)
        && vars.lookup(name, pos)?.is_none()
        && let Some(id) = ctx.target(name, expr)
        && ctx.defs.functions[id].tail_group == Some(group)
    {
        let text = lower_call(
            Callee::Direct(name),
            args,
            &ctx.defs.functions[id],
            pos,
            vars,
            ctx,
            |values| format!("Tail{group}::F{id}({values})"),
        )?;
        return Ok((result.clone(), text));
    }
    match &expr.kind {
        Expression::MethodCall { args, .. } | Expression::Arithmetic(_, args)
            if !matches!(&expr.kind, Expression::Arithmetic(op, _) if crate::syntax::infix_method(op) == Some("compareTo"))
                && ctx.can_reuse(expr)
                && ctx
                    .dispatch(expr)
                    .map(|id| &ctx.defs.dispatches[id].sig)
                    .or_else(|| ctx.site(expr).map(|id| &ctx.defs.functions[id]))
                    .is_some_and(|f| &f.result == result) =>
        {
            let method = match &expr.kind {
                Expression::MethodCall { method, .. } => method.as_str(),
                Expression::Arithmetic(op, _) => crate::syntax::operator_method(op).unwrap(),
                _ => unreachable!(),
            };
            lower_method(method, args, expr, vars, ctx, MethodUse::Tail(group))
        }
        Expression::Choose(test, yes, no) => {
            let (cond, test) = lower(test, vars, ctx)?;
            require(&cond, &Type::Bool, pos)?;
            let (_, yes) = lower_tail(yes, vars, ctx, result, group)?;
            let (_, no) = lower_tail(no, vars, ctx, result, group)?;
            Ok((
                result.clone(),
                format!("if {test} {{ {yes} }} else {{ {no} }}"),
            ))
        }
        _ => {
            let (ty, text) = lower_expected(expr, vars, ctx, ctx.result_hint(result))?;
            let text = ctx.defs.convert(&ty, result, text, pos)?;
            Ok((result.clone(), format!("Tail{group}::Done({text})")))
        }
    }
}

fn protected_block(
    code: &mut String,
    ctx: &Context,
    vars: &Scope,
    body: &[Stmt],
    handler: &[Stmt],
    result: &Type,
) -> Result<()> {
    let inner = Context {
        protected: true,
        on_break: ctx.on_break.protected(),
        on_continue: ctx.on_continue.protected(),
        ..*ctx
    };
    let unit = !matches!(ctx.owner, Owner::Function(id) if !ctx.defs.functions[id].unit);
    let ty = if unit {
        "()".to_owned()
    } else {
        ctx.tail_group
            .map_or_else(|| rust_type(result), |g| format!("Tail{g}"))
    };
    writeln!(code, "match protect::<{ty}>(|| {{").unwrap();
    block(code, &inner, vars, body, result)?;
    code.push_str("Transfer::Next }) { Ok(Transfer::Next) => (),\n");
    if matches!(ctx.owner, Owner::Function(_)) {
        code.push_str("Ok(Transfer::Return(v)) => {");
        code.push_str(if ctx.protected {
            "return Transfer::Return(v);"
        } else if unit {
            "return ();"
        } else {
            "jx_result = v; break 'jx_return;"
        });
        code.push_str("}\n");
    }
    for (kind, target, direct) in [
        ("Break", ctx.on_break, "break 'jx_exit"),
        ("Continue", ctx.on_continue, "continue 'jx_loop"),
    ] {
        match target {
            Jump::Absent => (),
            Jump::Local => writeln!(code, "Ok(Transfer::{kind}) => {direct},").unwrap(),
            Jump::Relay => {
                writeln!(code, "Ok(Transfer::{kind}) => return Transfer::{kind},").unwrap()
            }
        }
    }
    let mut header = Scope::new(Some(vars), &[]);
    let slot = header.define(ctx.defs, "#caught", Type::String, false, false);
    writeln!(code, "Ok(_) => unreachable!(), Err(v{slot}) =>").unwrap();
    block(code, ctx, &header, handler, result)?;
    code.push_str("}\n");
    Ok(())
}

fn block(
    code: &mut String,
    ctx: &Context,
    parent: &Scope,
    body: &[Stmt],
    result: &Type,
) -> Result<()> {
    let mut vars = Scope::new(Some(parent), body);
    code.push_str("{\n");
    for stmt in body {
        statement(code, ctx, &mut vars, stmt, result)?;
    }
    code.push_str("}\n");
    Ok(())
}

// An unindexed range or string needs no counter. Arrays always need a
// cursor, but it stays private and is only converted to i32 on request.
fn for_in_scope<'a>(
    code: &mut String,
    ctx: &Context,
    vars: &'a Scope<'a>,
    source: &Expr,
    end: Option<&Expr>,
    indexed: bool,
) -> Result<Scope<'a>> {
    let pos = source.pos;
    let type_error = || {
        pos.error(if end.is_some() {
            "range endpoints must be i32"
        } else {
            "for in expects an array, string or i32 range"
        })
    };
    let lower_operand = |expr: &Expr| match &expr.kind {
        // These have no native representation, but their type is already
        // known to be wrong here. Other expression errors still propagate.
        Expression::Literal(Value::Number(_) | Value::Null | Value::Object(_))
        | Expression::Record(RecordKind::Object, _) => Err(type_error()),
        Expression::Array(_) if end.is_some() => Err(type_error()),
        _ => lower(expr, vars, ctx),
    };
    let (source_ty, text) = lower_operand(source)?;
    writeln!(code, "'jx_exit: {{\nlet iter_source = {text};").unwrap();

    let mut iteration = Scope::new(Some(vars), &[]);
    let (item_ty, item) = if let Some(end) = end {
        if source_ty != Type::I32 {
            return Err(type_error());
        }
        let (end_ty, text) = lower_operand(end)?;
        if end_ty != Type::I32 {
            return Err(type_error());
        }
        writeln!(code, "let iter_end = {text};").unwrap();
        for_in_header(code, "iter_source..iter_end", indexed);
        (Type::I32, "iter_item")
    } else {
        match source_ty {
            Type::Array(elem, _) | Type::DynArray(elem) => {
                // Range captures the initial length. Clone just the current
                // element, dropping the RefCell borrow before the body runs.
                let source = if ctx.defs.observable_drop(&elem) {
                    let slot = vars.layout.slots;
                    iteration.drop_cursor = Some(slot);
                    writeln!(code, "let cursor{slot} = iter_source;").unwrap();
                    format!("cursor{slot}")
                } else {
                    "iter_source".into()
                };
                writeln!(code, "'jx_loop: for iter_index in 0..{source}.iter_len() {{\n\
                     let Some(iter_item) = {source}.iter_get(iter_index) else {{ break 'jx_loop; }};").unwrap();
                (*elem, "iter_item")
            }
            Type::String => {
                for_in_header(code, "iter_source.chars()", indexed);
                (Type::String, "char_string(iter_item)")
            }
            _ => return Err(type_error()),
        }
    };

    let slot = iteration.define(ctx.defs, "#item", item_ty, false, false);
    writeln!(code, "let v{slot} = {item};").unwrap();
    if indexed {
        let slot = iteration.define(ctx.defs, "#index", Type::I32, false, false);
        writeln!(
            code,
            "let v{slot} = i32::try_from(iter_index).unwrap_or_else(|_| fail({}, \"iteration index exceeds i32\"));",
            ctx.location(pos)
        )
        .unwrap();
    }
    Ok(iteration)
}

fn for_in_header(code: &mut String, iterator: &str, indexed: bool) {
    if indexed {
        writeln!(
            code,
            "'jx_loop: for (iter_index, iter_item) in ({iterator}).enumerate() {{"
        )
        .unwrap();
    } else {
        writeln!(code, "'jx_loop: for iter_item in {iterator} {{").unwrap();
    }
}

fn define_pattern<'a>(
    code: &mut String,
    ctx: &Context,
    vars: &mut Scope<'a>,
    pattern: &'a Pattern,
    mutable: bool,
    rhs: &Expr,
) -> Result<()> {
    let (types, text) = lower_pattern(pattern, rhs, vars, ctx)?;
    code.push_str("let (");
    for (binding, ty) in pattern.bindings.iter().zip(types) {
        let index = vars.define(ctx.defs, &binding.name, ty, mutable, false);
        write!(code, "mut v{index},").unwrap();
    }
    writeln!(code, ") = {text};").unwrap();
    Ok(())
}

// Each guard captures already evaluated values, never a reference to a local
// slot. The generated lexical scopes also cover break/continue and return.
fn deferred_call(call: &Expr, on_error: bool, vars: &Scope, ctx: &Context) -> Result<String> {
    let Expression::Call(name, args) = &call.kind else {
        unreachable!()
    };
    let pos = call.pos;
    if name == "#parallelAll" || name == "#parallel" {
        let fast = name == "#parallel";
        // Without std.task in the graph there is nothing to launch.
        if !ctx.defs.tasks {
            return Ok("()".into());
        }
        let at = ctx.location(pos);
        return Ok(format!(
            "{{ let mut group = worker::Group::enter({fast}); Cleanup(false, Some(move |failing| {{ if let Err(e) = group.finish(failing) {{ fail({at}, &e); }} }})) }}"
        ));
    }
    let capture = |values: &str, count: usize, invoke: &dyn Fn(&str) -> String| {
        let names = capture_names(count);
        let action = invoke(&names);
        format!(
            "{{ let ({names}) = ({values}); Cleanup({on_error}, Some(move |_| {{ {action} }})) }}"
        )
    };
    if name == "#print" {
        let values = args
            .values
            .iter()
            .map(|e| lower(e, vars, ctx).map(display_value))
            .collect::<Result<Vec<_>>>()?;
        let format = vec!["{}"; values.len()].join(" ");
        return Ok(capture(&values.join(","), values.len(), &|names| {
            format!(
                "output({}, format_args!({format:?},{names}));",
                ctx.location(pos)
            )
        }));
    }
    if vars.layout.resolve(name, pos)?.is_some() {
        return Err(pos.error(format!("'{name}' is not callable")));
    }
    if let Some(Symbol::Builtin(mut f)) = ctx.symbols.get(name.as_str()).map(|b| b.symbol) {
        f.check(args.values.len(), !args.named.is_empty(), pos)?;
        let mut inputs = Vec::new();
        let mut captured = Vec::new();
        for (i, (actual, value)) in builtin_inputs(&mut f, &args.values, pos, vars, ctx)?
            .into_iter()
            .enumerate()
        {
            inputs.push(value);
            captured.push((actual, format!("captured{i}")));
        }
        let at = ctx.location(pos);
        let body = f.lower(&captured, &at, pos)?;
        return Ok(capture(&inputs.join(","), inputs.len(), &|_| {
            format!("cleanup_call({at}, || {{ let _ = {body}; }});")
        }));
    }
    let id = ctx
        .target(name, call)
        .ok_or_else(|| pos.error("defer requires a direct JX function or print"))?;
    let f = &ctx.defs.functions[id];
    let at = ctx.location(pos);
    lower_call(Callee::Direct(name), args, f, pos, vars, ctx, |values| {
        capture(values, f.params.len(), &|names| {
            format!(
                "cleanup_call({at}, || {{ let _ = m{}_f{id}(env,{names}); }});",
                f.module
            )
        })
    })
}

fn statement<'a>(
    code: &mut String,
    ctx: &Context,
    vars: &mut Scope<'a>,
    Stmt { pos, kind }: &'a Stmt,
    result: &Type,
) -> Result<()> {
    match kind {
        Statement::StructDecl(..) => {
            return Err(pos.error("structs must be declared at the top level"));
        }
        Statement::Function(..) => {
            return Err(pos.error("functions must be declared at the top level"));
        }
        Statement::Define(param, mutable, expr) => {
            let expected = if param.ty == Type::Dynamic {
                None
            } else {
                Some(
                    ctx.defs
                        .annotation_type(resolve_type(ctx.symbols, &param.ty, *pos)?),
                )
            };
            let (mut ty, mut text) = lower_expected(expr, vars, ctx, expected.as_ref())?;
            if let Some(expected) = &expected {
                if *mutable || !ctx.defs.open_class(expected) {
                    text = ctx.defs.convert(&ty, expected, text, *pos)?;
                    ty = expected.clone();
                } else {
                    ctx.defs.require_subtype(&ty, expected, *pos)?;
                }
            }
            let constrained =
                expected.is_some() || !*mutable && constrained_i64_alias(&ty, expr, vars, ctx)?;
            let index = vars.define(ctx.defs, &param.name, ty, *mutable, constrained);
            code.push_str(&format!("let mut v{index} = {text};\n"));
        }
        Statement::DefinePattern(pattern, mutable, rhs) => {
            define_pattern(code, ctx, vars, pattern, *mutable, rhs)?;
        }
        Statement::Assign(name, expr) => {
            let const_error = || pos.error(format!("cannot assign to const '{name}'"));
            if let Some(var) = vars.lookup(name, *pos)? {
                if !var.mutable {
                    return Err(const_error());
                }
                let expected = vars.annotated(var.index).then_some(&var.ty);
                let (ty, text) = lower_expected(expr, vars, ctx, expected)?;
                if expected.is_none() && var.ty == Type::I64 && ty == Type::I32 {
                    return Err(pos.error("strict AOT requires an explicit i64 annotation for a changing integer type"));
                }
                let text = ctx.defs.convert(&ty, &var.ty, text, *pos)?;
                writeln!(code, "v{} = {text};", var.index).unwrap();
            } else {
                let unknown = || pos.error(format!("unknown variable '{name}'"));
                let binding = ctx.symbols.get(name.as_str()).ok_or_else(unknown)?;
                if binding.imported {
                    return Err(pos.error(format!("cannot assign to read-only import '{name}'")));
                }
                let Symbol::Global(id) = binding.symbol else {
                    return Err(unknown());
                };
                let global = &ctx.defs.globals[id];
                if !global.mutable {
                    return Err(const_error());
                }
                let expected = global.ty.as_ref().unwrap();
                let (ty, text) = lower_with_context(
                    expr,
                    vars,
                    ctx,
                    global.annotated.then_some(expected),
                    None,
                    LiteralContext::Write,
                )?;
                if !global.annotated && *expected == Type::I64 && ty == Type::I32 {
                    return Err(pos.error("strict AOT requires an explicit i64 annotation for a changing integer type"));
                }
                let text = ctx.defs.convert(&ty, expected, text, *pos)?;
                writeln!(
                    code,
                    "set_global(&env.g{id}, {text}, {}, {name:?});",
                    ctx.location(*pos)
                )
                .unwrap();
            }
        }
        Statement::AssignProperty {
            target,
            name,
            access_pos,
            rhs,
            update,
        } => {
            let (target_ty, target_str) = lower(target, vars, ctx)?;
            let Type::Struct(id) = target_ty else {
                if name == "length"
                    && matches!(
                        target_ty,
                        Type::Array(..) | Type::DynArray(_) | Type::String
                    )
                {
                    return Err(access_pos.error("cannot assign to read-only property 'length'"));
                }
                return Err(missing_property(name, *access_pos));
            };
            let (slot, field_ty) = ctx.field(id, name, *access_pos)?;
            let value = if ctx.defs.capture_fields.contains_key(&(id.0, slot)) {
                lower(rhs, vars, ctx)?
            } else {
                lower_with_context(
                    rhs,
                    vars,
                    ctx,
                    Some(field_ty),
                    Some(*access_pos),
                    LiteralContext::Write,
                )?
            };
            writeln!(code, "{{\nlet target = {target_str};").unwrap();
            let (ty, text) = if let Some((op, at)) = update {
                // Clone the old field and release the borrow before the RHS runs.
                let (_, read) =
                    lower_property((&Type::Struct(id), "target"), name, *access_pos, ctx)?;
                writeln!(code, "let old = {read};").unwrap();
                lower_binary(op, (field_ty.clone(), "old".into()), value, *at, ctx)?
            } else {
                value
            };
            if !ctx.defs.accepts(&ty, field_ty) {
                require_cast(&ty, field_ty, *access_pos)?;
            }
            let text = ctx.defs.convert(&ty, field_ty, text, *access_pos)?;
            let at = ctx.location(*access_pos);
            let set = if id != poly::layout(id) {
                let bound = poly::layout(id).0;
                ctx.defs.virtual_fields.borrow_mut().insert((bound, slot));
                format!("set_b{bound}_f{slot}(&target, value, {at})")
            } else {
                format!("target.set_f{slot}(value, {at})")
            };
            writeln!(code, "let value = {text};\n{set};\n}}").unwrap();
        }
        Statement::AssignIndex {
            target,
            index,
            rhs,
            update,
        } => {
            let (target_ty, target_str) = lower(target, vars, ctx)?;
            if target_ty == Type::String {
                return Err(pos.error("cannot assign to string index"));
            }
            let (idx_ty, idx_str) = lower(index, vars, ctx)?;
            require(&idx_ty, &Type::I32, index.pos)?;
            let fixed = matches!(target_ty, Type::Array(..));
            let (Type::Array(elem_ty, _) | Type::DynArray(elem_ty)) = target_ty else {
                return Err(target.pos.error("cannot index non-array in strict AOT"));
            };
            let set_at = ctx.location(*pos);
            if let Some(update) = update {
                let value =
                    lower_expected(rhs, vars, ctx, (*elem_ty != Type::I64).then_some(&elem_ty))?;
                let (ty, text) = lower_binary(
                    update.op,
                    ((*elem_ty).clone(), "old".into()),
                    value,
                    update.op_pos,
                    ctx,
                )?;
                require(&ty, &elem_ty, update.op_pos)?;
                let at = ctx.location(update.index_pos);
                code.push_str(&format!(
                    "{{\nlet target = {target_str};\nlet index = {idx_str};\n\
                         let old = target.get(index, {at});\nlet value = {text};\n\
                         target.set(index, value, {set_at});\n}}\n"
                ));
            } else {
                let nested = fixed_leaf(&elem_ty);
                let val_str = if fixed
                    && matches!(nested, Type::I64 | Type::DynArray(_))
                    && !constrained_target(target, vars, ctx)?
                {
                    // Inferred storage cannot turn an i32 into an i64 or
                    // a fixed row into a dynamic one. Check the RHS on its own.
                    let (actual, text) = lower(rhs, vars, ctx)?;
                    if *nested == Type::I64 {
                        require(&actual, &elem_ty, rhs.pos)?;
                    } else if actual != *elem_ty {
                        return Err(pos.error("strict AOT cannot prove the nested array constraint; add an explicit array type"));
                    }
                    text
                } else {
                    lower_array_write_value(rhs, vars, ctx, &elem_ty, *pos)?
                };
                code.push_str(&format!(
                    "({target_str}).set({idx_str}, {val_str}, {set_at});\n"
                ));
            }
        }
        Statement::Block(inner) => block(code, ctx, vars, inner, result)?,
        Statement::Try(body, handler) => protected_block(code, ctx, vars, body, handler, result)?,
        Statement::Throw(expr) => {
            let (ty, value) = lower(expr, vars, ctx)?;
            let at = ctx.location(*pos);
            if ty == Type::String {
                writeln!(code, "fail({at}, &({value}));").unwrap();
            } else {
                writeln!(
                    code,
                    r#"let _ = {value}; fail({at}, "throw expects a string");"#
                )
                .unwrap();
            }
        }
        Statement::If(test, yes, no) => {
            let (ty, condition) = lower(test, vars, ctx)?;
            require(&ty, &Type::Bool, test.pos)?;
            code.push_str(&format!("if {condition} "));
            block(code, ctx, vars, yes, result)?;
            if !no.is_empty() {
                code.push_str("else ");
                block(code, ctx, vars, no, result)?;
            }
        }
        Statement::While(test, inner) => {
            let (ty, condition) = lower(test, vars, ctx)?;
            require(&ty, &Type::Bool, test.pos)?;
            writeln!(code, "'jx_exit: {{ 'jx_loop: while {condition} ").unwrap();
            block(code, &ctx.in_loop(), vars, inner, result)?;
            code.push_str("}\n");
        }
        Statement::DoWhile(test, inner) => {
            let (ty, condition) = lower(test, vars, ctx)?;
            require(&ty, &Type::Bool, test.pos)?;
            // Let Rust's continue re-enter at the condition, skipping the
            // condition only on the first entry. Break leaves both behind.
            writeln!(code, "'jx_exit: {{\nlet mut first = true;\n'jx_loop: while {{\nif first {{ first = false; true }} else {{ {condition} }}\n}} ").unwrap();
            block(code, &ctx.in_loop(), vars, inner, result)?;
            code.push_str("}\n");
        }
        Statement::Switch(value, arms) => {
            let (ty, value) = lower(value, vars, ctx)?;
            let end = arms.len();
            writeln!(
                code,
                "'jx_exit: {{\nlet entry = {{\nlet switch_value = {value};\nlet mut entry = {end}usize;"
            )
            .unwrap();
            let mut fallback = end;
            // Find the entry before executing any body, even when default
            // occurs before the last test. Rust's && skips subsequent tests.
            for (i, arm) in arms.iter().enumerate() {
                if let Some(test) = &arm.test {
                    let rhs = lower(test, vars, ctx)?;
                    let (_, eq) = lower_binary(
                        "==",
                        (ty.clone(), "switch_value".into()),
                        rhs,
                        test.pos,
                        ctx,
                    )?;
                    writeln!(code, "if entry == {end} && {eq} {{ entry = {i}; }}").unwrap();
                } else {
                    fallback = i;
                }
            }
            if fallback != end {
                writeln!(code, "if entry == {end} {{ entry = {fallback}; }}").unwrap();
            }
            code.push_str("entry\n};\n");
            // Once selected, all following bodies run unless control jumps out.
            for (i, arm) in arms.iter().enumerate() {
                write!(code, "if entry <= {i} ").unwrap();
                block(
                    code,
                    &Context {
                        on_break: Jump::Local,
                        ..*ctx
                    },
                    vars,
                    &arm.body,
                    result,
                )?;
            }
            code.push_str("}\n");
        }
        Statement::For {
            init,
            test,
            step,
            body,
        } => {
            let init = init
                .as_deref()
                .map(std::slice::from_ref)
                .unwrap_or_default();
            let mut header = Scope::new(Some(vars), init);
            code.push_str("'jx_exit: {\n");
            for stmt in init {
                statement(code, ctx, &mut header, stmt, result)?;
            }
            let (ty, condition) = lower(test, &header, ctx)?;
            require(&ty, &Type::Bool, test.pos)?;
            if let Some(step) = step {
                // Re-enter the condition after normal completion or continue.
                // Only the first evaluation skips the step; break and return leave the loop.
                code.push_str(
                    "let mut first = true;\n'jx_loop: while {\nif first { first = false; } else {\n",
                );
                statement(code, ctx, &mut header, step, result)?;
                code.push_str(&format!("}}\n{condition}\n}} "));
            } else {
                code.push_str(&format!("'jx_loop: while {condition} "));
            }
            block(code, &ctx.in_loop(), &header, body, result)?;
            code.push_str("}\n");
        }
        Statement::ForIn {
            source,
            end,
            indexed,
            body,
        } => {
            let iteration = for_in_scope(code, ctx, vars, source, end.as_ref(), *indexed)?;
            block(code, &ctx.in_loop(), &iteration, body, result)?;
            code.push_str("}\n}\n");
        }
        Statement::Return(expr) if matches!(ctx.owner, Owner::Function(id) if ctx.defs.functions[id].unit) =>
        {
            debug_assert!(empty_return(expr));
            code.push_str(if ctx.protected {
                "return Transfer::Return(());\n"
            } else {
                "return ();\n"
            });
        }
        Statement::Return(expr) => {
            let (ty, text) = if let Some(group) = ctx.tail_group {
                lower_tail(expr, vars, ctx, result, group)?
            } else {
                lower_expected(expr, vars, ctx, ctx.result_hint(result))?
            };
            if let Owner::Function(id) = ctx.owner
                && let Some(bound) = &ctx.defs.functions[id].result_bound
            {
                ctx.defs.require_subtype(&ty, bound, *pos)?;
            }
            let text = ctx.defs.convert(&ty, result, text, *pos)?;
            if ctx.protected {
                writeln!(code, "return Transfer::Return({text});").unwrap();
            } else if ctx.defs.cleanup {
                writeln!(code, "jx_result = {text}; break 'jx_return;").unwrap();
            } else {
                writeln!(code, "return {text};").unwrap();
            }
        }
        // Rust resolves these lexically: every breakable construct shadows
        // jx_exit, but only loops shadow jx_loop.
        Statement::Break if matches!(ctx.on_break, Jump::Relay) => {
            code.push_str("return Transfer::Break;\n")
        }
        Statement::Continue if matches!(ctx.on_continue, Jump::Relay) => {
            code.push_str("return Transfer::Continue;\n")
        }
        Statement::Break => code.push_str("break 'jx_exit;\n"),
        Statement::Continue => code.push_str("continue 'jx_loop;\n"),
        Statement::Evaluate(expr) => {
            let (_, text) = if let Expression::MethodCall { method, args } = &expr.kind {
                lower_method(method, args, expr, vars, ctx, MethodUse::Discard)?
            } else {
                lower(expr, vars, ctx)?
            };
            code.push_str(&format!("let _ = {text};\n"));
        }
        Statement::Defer { on_error, call } => {
            let guard = deferred_call(call, *on_error, vars, ctx)?;
            writeln!(code, "let _cleanup = {guard};").unwrap();
        }
        Statement::Print(args) if args.is_empty() && !ctx.defs.cleanup => {
            code.push_str("println!();\n")
        }
        Statement::Print(args) => {
            let mut formats = Vec::new();
            let mut values = Vec::new();
            for e in args {
                formats.push("{}");
                values.push(display_value(lower(e, vars, ctx)?));
            }
            let format = formats.join(" ");
            let values = values.join(",");
            if ctx.defs.cleanup {
                writeln!(
                    code,
                    "output({}, format_args!({format:?}, {values}));",
                    ctx.location(*pos)
                )
                .unwrap();
            } else {
                writeln!(code, "println!({format:?}, {values});").unwrap();
            }
        }
    }
    Ok(())
}

pub fn build(code: &str, output: &Path) -> io::Result<()> {
    if output.try_exists()? {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "output already exists",
        ));
    }
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let dir = parent
        .canonicalize()?
        .join(format!(".jx-build-{}", process::id()));
    fs::create_dir(&dir)?;
    let binary = dir.join("program");
    let result = (|| {
        let mut compiler = Command::new("rustc");
        #[cfg(feature = "c-abi-probe")]
        {
            // Use the exact object from this compiler build, independent of
            // the current directory and of any system library search path.
            let object = dir.join("probe.o");
            fs::write(
                &object,
                include_bytes!(concat!(env!("OUT_DIR"), "/probe.o")),
            )?;
            let mut arg = std::ffi::OsString::from("link-arg=");
            arg.push(object);
            compiler.arg("-C").arg(arg);
        }
        let mut child = compiler
            .args([
                "--edition=2021",
                "--crate-name=jx_program",
                "--target=x86_64-unknown-linux-musl",
                "-Copt-level=2",
                "-Awarnings",
                "--error-format=short",
                "-o",
            ])
            .arg(&binary)
            .arg("-")
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| io::Error::new(e.kind(), format!("cannot launch rustc: {e}")))?;
        // Drain compiler diagnostics while sending code. A failing tool may
        // fill its pipe before it reads stdin. Never mix its output with JSON.
        let mut input = child.stdin.take().unwrap();
        let (result, sent) = std::thread::scope(|s| {
            let writer = s.spawn(move || input.write_all(code.as_bytes()));
            (child.wait_with_output(), writer.join().unwrap())
        });
        let result = result?;
        if !result.status.success() {
            let stderr = String::from_utf8_lossy(&result.stderr);
            let first = stderr
                .lines()
                .find(|s| s.contains("error"))
                .or_else(|| stderr.lines().next())
                .unwrap_or("no diagnostic");
            let summary =
                crate::module::diagnostic_text(&first.chars().take(320).collect::<String>());
            return Err(io::Error::other(format!(
                "rustc failed ({}): {summary}",
                result.status
            )));
        }
        sent?;
        // Publish only a finished ELF. Never overwrite a source file or symlink.
        fs::hard_link(&binary, output)
    })();
    fs::remove_dir_all(dir)?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::parse;

    fn generate_source(source: &str) -> ModuleResult<String> {
        let program = parse(source).unwrap();
        let graph =
            ModuleGraph::from_program(program, "test.jx", Path::new(""), None, |_| None).unwrap();
        generate(&graph)
    }

    // The parser cannot spell these names; simulate the frontend's AST output.
    fn loan_graph(source: &str) -> ModuleGraph {
        fn inject(body: &mut [Stmt]) {
            for stmt in body {
                let expr = match &mut stmt.kind {
                    Statement::Define(_, _, expr) | Statement::Evaluate(expr) => expr,
                    Statement::Function(_, _, _, body) => {
                        inject(body);
                        continue;
                    }
                    _ => continue,
                };
                if let Expression::Call(name, _) = &mut expr.kind
                    && matches!(name.as_str(), "loan_index" | "loan_guard" | "loan_move")
                {
                    name.insert(0, '#');
                }
            }
        }
        let mut program = parse(source).unwrap();
        inject(&mut program.body);
        ModuleGraph::from_program(program, "loans.jx", Path::new(""), None, |_| None).unwrap()
    }

    #[test]
    fn range_loop_keeps_admission_and_alias_guards_but_not_proven_offsets() {
        let source = include_str!("../examples/bench/ranges.jx");
        let code = generate_source(source).unwrap();
        // src and dst are unrelated inputs. The inner loop can nevertheless
        // use both equal-width spans and its rotated neighbor without checks.
        assert!(code.contains(loan::RANGE_ERROR));
        assert!(code.contains("borrow conflict"));
        assert!(!code.contains(loan::OFFSET_ERROR));

        let shorter = generate_source(&source.replace("dst + 8", "dst + 7")).unwrap();
        assert!(shorter.contains(loan::OFFSET_ERROR));
        let split = generate_source(include_str!("../examples/ranges.jx")).unwrap();
        assert!(split.contains(loan::RANGE_ERROR));
        assert!(!split.contains("borrow conflict"));
    }

    #[test]
    fn internal_array_loans_match_vm_and_strict_aot() {
        let prefix = r#"
            const a:i32[] = [10, 20]
            const alias = a
            const copy:i32[] = [10, 20]
            const fixed:[i32;2] = [10, 20]
            fn index(n, add:i32=0) { print(n); return n+add }
            fn capture(arr:i32[], n:i32) {
                const captured = loan_index(arr, index(n, add:0))
                return captured
            }
            const i = capture(a, 1)
            const j = loan_index(fixed, 0)
            loan_guard(a, i, alias, j, "different indices")
            loan_guard(a, i, copy, i, "different containers")
            loan_move(a, fixed, "different layouts")
            loan_move(a, copy, "different containers")
            print(i, j)
        "#;
        for (case, (suffix, printed, failure)) in [
            ("", "1\n1 0\n", None),
            (
                r#"loan_guard(a, i, alias, i, 'same "slot"\n')"#,
                "1\n1 0\n",
                Some("same \"slot\"\\n"),
            ),
            (
                "loan_move(a, alias, 'same array')",
                "1\n1 0\n",
                Some("same array"),
            ),
            ("capture(a, 2)", "1\n1 0\n2\n", Some("index out of bounds")),
            (
                "capture(a, -1)",
                "1\n1 0\n-1\n",
                Some("index out of bounds"),
            ),
            (
                "const bad = loan_index(fixed, 2)",
                "1\n1 0\n",
                Some("index out of bounds"),
            ),
            (
                "a.pop(); loan_guard(a, i, alias, j, 'different indices'); print(99); print(a[i])",
                "1\n1 0\n99\n",
                Some("index out of bounds"),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let source = format!("{prefix}\n{suffix}");
            let graph = loan_graph(&source);
            let code = generate(&graph).unwrap();
            assert!(
                type_hints(&graph)
                    .unwrap()
                    .iter()
                    .any(|(_, text)| text == "fn capture(arr: i32[], n: i32): i32")
            );
            let mut vm_output = Vec::new();
            let vm_result = crate::vm::Vm::default().execute_graph(graph, false, &mut vm_output);
            assert_eq!(vm_output, printed.as_bytes());

            let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
            fs::create_dir_all(&dir).unwrap();
            let binary = dir.join(format!("array-loans-{}-{case}", process::id()));
            build(&code, &binary).unwrap();
            let aot = Command::new(&binary).output();
            fs::remove_file(&binary).unwrap();
            let aot = aot.unwrap();
            assert_eq!(aot.stdout, vm_output);
            if let Some(message) = failure {
                let err = vm_result.unwrap_err();
                assert_eq!(err.error.message, message);
                assert_eq!(aot.stderr, format!("{err}\n").as_bytes());
                assert_eq!(aot.status.code(), Some(1));
            } else {
                vm_result.unwrap();
                assert!(aot.status.success());
                assert!(aot.stderr.is_empty());
            }
        }
    }

    #[test]
    fn parent_panic_survives_defer_failure_and_joins_before_outer_cleanup() {
        // An ordinary Rust panic does not pass through JX fail(). Inject one
        // in a subprocess so a double panic cannot abort the test harness.
        let code = generate_source(
            r#"
            import { buffer } from 'std.resource'
            import { slot, submit, startScan, planScan, join, joined } from 'std.task'
            fn inspect(w) { print(join(w)); return 0 }
            fn seed(q) { parallel all { submit(q, buffer(0)); return startScan(q) } }
            fn report(a) { print(joined(a[0])); return 0 }
            fn secondary() { return 1%0 }
            const q = slot()
            const jobs = [seed(q)]
            errdefer report(jobs)
            parallel all {
                submit(q, buffer(1048576))
                jobs[0] = planScan(q)
                errdefer inspect(jobs[0])
                defer secondary()
                print("inject")
            }
        "#,
        )
        .unwrap()
        .replace(
            "use std::io::Write;\n    if let Err(error) = writeln!",
            r#"use std::io::Write;
    if line.to_string() == "inject" { panic!("injected parent fault"); }
    if let Err(error) = writeln!"#,
        );
        // build() stages in a per-process directory next to the output.
        // Isolate this test from other native builds in the same process.
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("worker-unwind-{}", process::id()));
        fs::create_dir_all(&dir).unwrap();
        let binary = dir.join("app");
        build(&code, &binary).unwrap();
        let result = Command::new(&binary).output();
        fs::remove_file(&binary).unwrap();
        fs::remove_dir(dir).unwrap();
        let out = result.unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(101), "{err}");
        assert!(err.contains("injected parent fault"), "{err}");
        assert_eq!(out.stdout, b"cancelled\ntrue\n");
    }

    #[test]
    fn internal_array_loan_index_validates_types() {
        for (array, index, message) in [
            ("'text'", "0", loan::ARRAY_ERROR),
            ("[false]", "0", loan::ARRAY_ERROR),
            ("[5]", "false", loan::INDEX_ERROR),
        ] {
            let graph = loan_graph(&format!(
                "const a = {array}; const i = loan_index(a, {index})"
            ));
            let strict = generate(&graph).unwrap_err();
            let vm = crate::vm::Vm::default()
                .execute_graph(graph, false, &mut Vec::new())
                .unwrap_err();
            assert_eq!(vm.error.message, message);
            assert_eq!(strict.to_string(), vm.to_string());
        }
    }

    #[test]
    fn specializations_are_shared_by_argument_types_not_call_order() {
        let code = generate_source(
            r#"
            fn add(a, b) => a + b
            print(add(1, 2), add("a", "b"), add(b: 4, a: 3), add("甲", "乙"))
        "#,
        )
        .unwrap();
        assert_eq!(code.matches("fn m0_f").count(), 2);
        assert!(code.contains("mut v0: i32, mut v1: i32) -> i32"));
        assert!(code.contains("mut v0: Rc<str>, mut v1: Rc<str>) -> Rc<str>"));
        assert!(code.contains("v0.clone().checked_add(v1.clone())"));
        assert!(code.contains("str_concat(&(v0.clone()), &(v1.clone()))"));
    }

    #[test]
    fn specialization_limits_are_per_declaration_and_fail_before_rustc() {
        let mut source = String::from("fn id(x) => x; fn other(x) => x; other(false);");
        for i in 1..=64 {
            writeln!(source, "id([{}1]);", "1,".repeat(i - 1)).unwrap();
        }
        generate_source(&source).unwrap();
        source.push_str("id(true)");
        let err = generate_source(&source).unwrap_err();
        assert!(
            err.error
                .message
                .contains("specialization limit exceeded for 'id'")
        );
    }

    #[test]
    fn named_calls_keep_source_order_and_bind_constructor_and_tail_slots() {
        let code = generate_source(
            r#"
            fn walk(n: i32, middle: i32 = 3, items: i32[] = []): Pair {
                return n == 0 ? Pair(items: items, x: n) : walk(items: [], n: n - 1);
            }
            class Pair(x: i32, weight: i32 = 1, items: i32[] = [])
            print(walk(items: [], n: 2).x);
            "#,
        )
        .unwrap();
        assert!(code.contains(
            "let (arg0,arg1,) = (v2.clone(),v0.clone(),); m0_f1(env,arg1,None,Some(arg0))"
        ));
        assert!(code.contains("let (arg0,arg1,) = (DynArray::<i32>::new(vec![]),check("));
        assert!(code.contains("Tail0::F0(arg1,None,Some(arg0))"));
        assert!(code.contains("let (captured0,captured1,captured2) = (arg1,None,Some(arg0)); let _frame = CallFrame::enter("));
        assert!(code.contains("m0_f0(env,captured0,captured1,captured2)"));
    }

    fn generate_importing(
        lib: crate::syntax::Program,
        entry: crate::syntax::Program,
    ) -> ModuleResult<String> {
        let target = Path::new("lib.jx").to_path_buf();
        generate(&ModuleGraph {
            modules: vec![
                Module {
                    path: Some(target.clone()),
                    source: "lib.jx".into(),
                    imports: vec![],
                    exports: lib.exports,
                    loans: Default::default(),
                    trust: Default::default(),
                    builtins: &[],
                    parents: Default::default(),
                    interfaces: Default::default(),
                    implements: Default::default(),
                    components: Default::default(),
                    forwards: Default::default(),
                    hidden: Default::default(),
                    shape: None,
                    body: lib.body,
                },
                Module {
                    path: None,
                    source: "test.jx".into(),
                    imports: vec![crate::module::Import {
                        target,
                        names: entry.imports.into_iter().next().unwrap().names,
                    }],
                    exports: entry.exports,
                    loans: Default::default(),
                    trust: Default::default(),
                    builtins: &[],
                    parents: Default::default(),
                    interfaces: Default::default(),
                    implements: Default::default(),
                    components: Default::default(),
                    forwards: Default::default(),
                    hidden: Default::default(),
                    shape: None,
                    body: entry.body,
                },
            ],
        })
    }

    #[test]
    fn imported_class_alias_is_both_a_type_and_a_constructor() {
        let lib = parse("export class Pair(x: i32, items: i32[] = [])").unwrap();
        let entry = parse(
            r#"
            import {Pair as Alias} from './lib.jx';
            fn make(): Alias { return Alias(7, items: []); }
            const value: Alias = make();
            print(value.x);
            "#,
        )
        .unwrap();
        let code = generate_importing(lib, entry).unwrap();
        assert!(code.contains("fn m1_f1(env: &Env) -> S0"));
        assert!(code.contains("m0_f0(env,arg0,Some(arg1))"));
    }

    #[test]
    fn strict_class_fields_and_builtin_arguments_are_checked() {
        for (source, message) in [
            (
                "class Pair(x, y: i32 = 1)",
                "strict AOT requires explicit types for all fields of class 'Pair'",
            ),
            (
                "String(value: 1);",
                "String does not accept named arguments",
            ),
            (
                "struct Pair { x: i32 }\nPair(x: 1);",
                "unknown function 'Pair' in strict AOT",
            ),
        ] {
            assert_eq!(generate_source(source).unwrap_err().error.message, message);
        }
    }

    #[test]
    fn resolved_method_signatures_do_not_reorder_global_initialization() {
        let code = generate_source(
            r#"
            class Box(x: i32) { read(ignored: i32): i32 => x }
            const value = box.read(later)
            const box = Box(7)
            const later = value
            "#,
        )
        .unwrap();
        assert!(code.contains("fn m0_f1(env: &Env, mut v0: S0, mut v1: i32) -> i32"));
        // Inferring types must not reorder initialization or skip the read.
        let init = code.split_once("fn init_m0").unwrap().1;
        assert!(init.starts_with(
            "(env: &Env) {\nlet value = { let (captured0,captured1) = (get_global(&env.g1"
        ));
        let (arguments, call) = init.split_once("let _frame = CallFrame::enter(").unwrap();
        assert!(arguments.contains("get_global(&env.g2"));
        assert!(call.contains("m0_f1(env,captured0,captured1)"));
    }

    #[test]
    fn methods_without_values_are_statement_only() {
        let code = generate_source(
            r#"
            class Counter(x: i32 = 0) {
                add(n = 1) { if n == 0 { return; } x += n }
                get() => x
            }
            const c = Counter()
            c.add(); c.add(n: 2); print(c.get())
            "#,
        )
        .unwrap();
        assert_eq!(code.matches(") -> () {").count(), 2);
        assert!(code.contains("return ();"));
        for (source, expected) in [
            (
                "class C { run() {} }\nprint(C().run())",
                "does not return a value",
            ),
            (
                "class C { run() => null }\nconst x = C().run()",
                "does not return a value",
            ),
            (
                "class C { run(b: bool) { if b { return 1 } return null } }\nC().run(true)",
                "does not support null",
            ),
            (
                "fn run() {}\nrun()",
                "requires a value on every return path",
            ),
            ("class C\nC().push(1)", "unknown method 'push'"),
            (
                "struct C {}\nC {}.push(1)",
                "method 'push' requires an array",
            ),
        ] {
            let err = generate_source(source).unwrap_err();
            assert!(
                err.error.message.contains(expected),
                "{}",
                err.error.message
            );
        }
    }

    #[test]
    fn deep_method_chains_lower_each_receiver_once() {
        let chain = ".same()".repeat(NESTING_LIMIT - 1);
        let source =
            format!("class C {{ same(): C => this }}\nconst c = C();\nconst end = c{chain};");
        let code = generate_source(&source).unwrap();
        assert_eq!(code.matches("m0_f1(env,").count(), NESTING_LIMIT - 1);
    }

    #[test]
    fn method_tail_cycle_can_reenter_an_importing_module() {
        let lib = parse("export fn bounce(x, n: i32): i32 => x.run(n)").unwrap();
        let entry = parse(
            r#"
            import {bounce} from './lib.jx';
            class Runner { run(n: i32): i32 => n == 0 ? n : bounce(this, n - 1) }
            print(Runner().run(500000));
            "#,
        )
        .unwrap();
        let code = generate_importing(lib, entry).unwrap();
        assert!(code.contains("return Tail0::F2(v0.clone(),v1.clone());"));
        assert!(code.contains("else { Tail0::F3(v0.clone(),check("));
        assert!(code.contains("Self::F2(v0,v1) => m1_step2(env,v0,v1)"));
        assert!(code.contains("Self::F3(v0,v1) => m0_step3(env,v0,v1)"));
    }

    fn generate_linked(path: &Path) -> ModuleResult<String> {
        let mut graph = ModuleGraph::from_file(path)?;
        crate::inheritance::link_graph(&mut graph)?;
        generate(&graph)
    }

    #[test]
    fn inheritance_keeps_identity_lexical_super_and_cross_module_tail_calls() {
        let fixture = crate::module::tests::Fixture::new();
        fixture.write("seed.jx", "export class Seed(n: i32)");
        fixture.write(
            "base.jx",
            r#"
            import {Seed as S} from './seed.jx'
            let count = 0
            fn bump(delta: i32): i32 { count += 1; return delta + count }
            fn seed(): S => S(bump(4))
            class Private(x: i32 = bump(5))
            export class Root(value: S = seed(), local: Private = Private(), seen: i32 = count) {
                speak(prefix: string = "r"): string => prefix + String(value.n)
                chain(n: i32 = bump(5)): Root { value.n += n; return this }
                dispatch(): string => speak()
                step(n: i32, sum: i32 = 0): i32 => n == 0 ? sum : bounce(sum: sum + 1, n: n - 1)
                bounce(n: i32, sum: i32 = 0): i32 => step(n, sum)
            }
            "#,
        );
        fixture.write(
            "middle.jx",
            r#"
            import {Root as Alias} from './base.jx'
            export class Mid : Alias {
                override speak(prefix: string = "m"): string => super.speak(prefix: prefix) + "M"
                override bounce(n: i32, sum: i32 = 0): i32 => super.bounce(n, sum: sum)
            }
            "#,
        );
        let source = fixture.write(
            "main.jx",
            r#"
            import {Root as Animal} from './base.jx'
            import {Mid as Parent} from './middle.jx'
            class Dog(extra: i32 = 7) : Parent {
                override speak(prefix: string = "d"): string => super.speak(prefix: prefix) + "D"
            }
            fn greet(who: Animal, suffix: string = "!") => who.dispatch() + suffix
            fn prefer(who: Animal = Dog()): Animal => who
            const dog: Animal = Dog()
            const same = dog.chain(n: 2)
            print(dog == same, dog.value.n, same.extra, dog.local.x, dog.seen)
            print(greet(same), greet(Animal()), prefer().extra, prefer(dog) == dog, dog.step(200000))
            "#,
        );
        let code = generate_linked(&source).unwrap();
        let executable = fixture.0.join("app");
        build(&code, &executable).unwrap();
        let output = Command::new(executable).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"true 7 7 7 2\nd7MD! r7! 7 true 200000\n");
    }

    #[test]
    fn inheritance_infers_unannotated_overrides_and_omitted_defaults() {
        let fixture = crate::module::tests::Fixture::new();
        let source = fixture.write(
            "inferred.jx",
            r#"
            class Base { repeat(value = "B") => value + value }
            class Derived : Base { override repeat(value = "D") => value + value }
            print(Derived().repeat(), Derived().repeat(value: 2))
            "#,
        );
        let code = generate_linked(&source).unwrap();
        assert!(code.contains("v1.clone().checked_add(v1.clone())"));
        assert!(code.contains("str_concat(&(v1.clone()), &(v1.clone()))"));
    }

    #[test]
    fn copied_defaults_at_equal_positions_keep_distinct_specializations() {
        let fixture = crate::module::tests::Fixture::new();
        fixture.write(
            "base.jx",
            "export fn id(x) => x\nexport class Base(text: string = id('base'))",
        );
        let source = fixture.write(
            "main.jx",
            "import {Base, id} from './base.jx'\nclass Derived(num: i32 =         id(17)) : Base\nprint(Derived())",
        );
        let mut graph = ModuleGraph::from_file(&source).unwrap();
        crate::inheritance::link_graph(&mut graph).unwrap();
        let [_, ctor, ..] = graph.modules[1].body.as_slice() else {
            panic!()
        };
        let Statement::Function(_, params, ..) = &ctor.kind else {
            panic!()
        };
        assert_eq!(
            params[0].default.as_ref().unwrap().pos,
            params[1].default.as_ref().unwrap().pos
        );
        generate(&graph).unwrap();
    }

    #[test]
    fn inheritance_joins_parent_layouts_and_rejects_inferred_override_conflicts() {
        let fixture = crate::module::tests::Fixture::new();
        let source = fixture.write(
            "mixed.jx",
            "class A\nclass B : A\nfn pick(flag: bool): A => flag ? A() : B()\nprint(pick(true))",
        );
        let code = generate_linked(&source).unwrap();
        assert!(code.contains("enum Poly {"));
        for id in [0, 1] {
            let arm = format!("Poly::S{id}({{ let () = (); let _frame = CallFrame::enter(");
            let (_, body) = code.split_once(&arm).expect("guarded constructor");
            assert!(
                body.split_once('}')
                    .unwrap()
                    .0
                    .contains(&format!("m0_f{id}(env,"))
            );
        }

        let source = fixture.write(
            "override.jx",
            "class A { f() => 1 + 2 }\nclass B : A { override f() => 'x' + 'y' }",
        );
        let error = generate_linked(&source).unwrap_err().error;
        assert_eq!(error.pos.line, 2);
        assert!(
            error
                .message
                .contains("incompatible return type for override 'f'")
        );
    }

    fn run_linked(path: &Path) -> process::Output {
        let code = generate_linked(path).unwrap();
        let executable = path.with_extension("aot");
        build(&code, &executable).unwrap();
        Command::new(executable).output().unwrap()
    }

    #[test]
    fn composition_dispatch_preserves_component_identity_and_callee_signatures() {
        let fixture = crate::module::tests::Fixture::new();
        fixture.write(
            "engine.jx",
            r#"
            let counter = 0
            fn next():i32 { counter += 1; return counter }
            export interface Meter { read(scale:i32):i32; plus(amount:i32):i32 }
            export class Engine(power:i32 = next()) {
                read(scale:i32):i32 => power * scale
                plus(amount) => power + amount
                adjust(delta:i32 = next(), extra:i32 = 0) { power += delta + extra }
                identity() => this
                sum([a,b]:[i32;2], bonus:i32 = next()):i32 => a + b + power + bonus
            }
            export class Turbo(tag:string = "T") : Engine { override read(scale:i32):i32 => 900 }
            "#,
        );
        let source = fixture.write(
            "main.jx",
            r#"
            import {Engine as Motor, Meter, Turbo} from './engine.jx'
            class Deck(name:string, ...Motor as engine) : Meter {
                set(p:i32) { engine.power = p }
            }
            class Shell(...Deck("inside"))
            class Wrapped(...Turbo)
            class WrappedChild : Wrapped { override identity() => super.identity() }
            class Car(extra:i32) : Deck {
                override read(scale:i32):i32 => super.read(scale) + 100
            }
            let trace = 0
            fn mark(n:i32):i32 { trace = trace*10+n; return n }
            fn get():Shell { trace = trace*10+3; return shell }
            const a = Deck("a")
            const b = Car("b",7)
            const shell = Shell()
            const bases:Deck[] = [a,b]
            const meters:Meter[] = [a,b]
            const snapshot = shell.identity()
            print(a.read(2), b.read(2), bases[1].read(2), meters[0].read(2), meters[1].read(2))
            print(meters[1].plus(amount:4), shell.read(2), shell.plus(4))
            get().adjust(extra:mark(2), delta:mark(1))
            bases[1].adjust()
            print(trace, shell.sum([1,2]), b.read(2), snapshot.power)
            bases[0].set(8)
            print(shell.identity() == snapshot, a.identity() == snapshot, a.read(1))
            print(a,b,shell,bases)
            const wrapped = WrappedChild()
            print(wrapped.read(1), wrapped.identity().tag)
            "#,
        );
        let out = run_linked(&source);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, b"2 104 104 2 104\n6 6 7\n321 14 112 6\ntrue false 8\nDeck {name: a} Car {name: b, extra: 7} Shell {} [Deck {name: a}, Car {name: b, extra: 7}]\n900 T\n");
    }

    #[test]
    fn composition_override_results_use_the_exact_component_receiver() {
        let fixture = crate::module::tests::Fixture::new();
        let source = fixture.write(
            "override.jx",
            r#"
            class Core { identity() => this }
            class Exact : Core
            class Outer(...Exact)
            class Derived : Outer { override identity() => Core() }
            "#,
        );
        let error = generate_linked(&source).unwrap_err().error;
        assert!(
            error
                .message
                .contains("incompatible return type for override 'identity'"),
            "{error:?}"
        );
    }

    #[test]
    fn composition_direct_and_virtual_tail_steps_project_the_receiver() {
        let fixture = crate::module::tests::Fixture::new();
        let source = fixture.write(
            "tail.jx",
            r#"
            interface Step { go(steps:Step[], n:i32):i32 }
            fn again(steps:Step[], n:i32):i32 => steps[0].go(n:n, steps:steps)
            fn direct(outer:Outer, n:i32):i32 => outer.run(outer,n)
            class Core {
                go(steps:Step[], n:i32):i32 => n==0 ? 23 : again(steps,n-1)
                run(outer:Outer, n:i32):i32 => n==0 ? 42 : direct(outer,n-1)
            }
            class Mid(...Core)
            class Outer(...Mid) : Step
            const steps:Step[] = [Outer()]
            print(again(steps,200000), direct(Outer(),200000))
            "#,
        );
        let out = run_linked(&source);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, b"23 42\n");
    }

    #[test]
    fn composition_hidden_fields_remain_cycle_edges_but_require_constructors() {
        let fixture = crate::module::tests::Fixture::new();
        let source = fixture.write(
            "cycle.jx",
            r#"
            class Engine(owners:Car[] = []) { add(owner:Car) { owners.push(owner) } }
            class Car(n:i32 = 1, ...Engine)
            const car = Car()
            car.add(car)
            "#,
        );
        let out = run_linked(&source);
        assert!(!out.status.success(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("would create a cycle"),
            "{out:?}"
        );
        for statement in [
            "const value = Car {}",
            "fn f(x = Child { n: 1 }) => x\nf(1)",
        ] {
            let source = fixture.write(
                "literal.jx",
                &format!(
                    "class Engine\nclass Car(n:i32, ...Engine)\nclass Child : Car\n{statement}"
                ),
            );
            let message = generate_linked(&source).unwrap_err().error.message;
            assert!(message.contains("requires constructor call"), "{message}");
            assert!(!message.contains("#component:"), "{message}");
        }
    }

    #[test]
    fn composition_forwarding_handles_the_maximum_component_depth() {
        let fixture = crate::module::tests::Fixture::new();
        let mut text = String::from("class C0 { value():i32 => 11 }\n");
        for i in 1..NESTING_LIMIT {
            writeln!(text, "class C{i}(...C{})", i - 1).unwrap();
        }
        writeln!(text, "print(C{}().value())", NESTING_LIMIT - 1).unwrap();
        let source = fixture.write("depth.jx", &text);
        let out = run_linked(&source);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, b"11\n");
    }

    #[test]
    fn interface_parameters_specialize_direct_calls_but_keep_runtime_dispatch() {
        let fixture = crate::module::tests::Fixture::new();
        let source = fixture.write(
            "speakers.jx",
            r#"
            interface I { value():i32 }
            class A:I { value()=>1 }
            class B:I { value()=>2 }
            fn read(x:I):i32=>x.value()
            let xs:I[]=[A(),B()]
            print(read(A()),read(xs[1]))
        "#,
        );
        let code = generate_linked(&source).unwrap();
        // A and B contribute one constructor and method each. The original
        // read accepts a tagged value; the specialized read calls A directly.
        let body = |id| {
            code.split_once(&format!("fn m0_f{id}(env: &Env,"))
                .unwrap()
                .1
                .split_once("\n}")
                .unwrap()
                .0
        };
        assert!(body(4).contains("v0: Poly") && body(4).contains("dispatch0("));
        assert!(body(5).contains("v0: S1") && body(5).contains("m0_f1("));
        assert!(!body(5).contains("dispatch"));
    }

    #[test]
    fn nominal_collections_keep_identity_across_interfaces_parents_and_fields() {
        let fixture = crate::module::tests::Fixture::new();
        let source = fixture.write(
            "mixed.jx",
            r#"
            interface Label { label(a:i32, b:i32):string }
            class Base(n:i32) : Label { label(a,b) => `B${n+a+b}` }
            class Derived : Base { label(a,b) => `D${n+a+b}` }
            class Plain(n:i32)
            class Other : Plain, Label { label(a,b) => `O${n+a+b}` }
            class Extra : Plain, Label { label(a,b) => `E${n+a+b}` }
            class Holder(value:Label, parents:Base[])
            let trace = 0
            fn mark(n:i32):i32 { trace = trace*10+n; return n }
            fn from(flag:bool):Label => flag ? Other(3) : Extra(4)
            fn read(items:Label[]):string => items[0].label(b:mark(2), a:mark(1))
            fn fixed(items:[Label;2]):string => items[1].label(0,0)
            fn replace(x:Base):Base { x = Derived(x.n+1); return x }
            const child = Derived(10)
            const inferred = [child, Other(20)]
            print(inferred[1].label(0,0))
            const box = Holder(child, [Base(1),child])
            let items:Label[] = [child, Other(20)]
            let current:Label = items[0]
            print(read(items:items), trace, fixed([Other(0),child]), child == current)
            current = from(true)
            items[0] = current
            print(items.push(from(false)), items.pop().label(0,0), current == items[0])
            for item, i in items { print(i, item.label(0,0)) }
            box.parents[1].n += 5
            print(box.parents[1].label(0,0), child.n, box.value == box.parents[1], box.value)
            let base:Base = child
            base = Base(2)
            box.value = base
            print(box.value.label(0,0), base, child, replace(base))
        "#,
        );
        let out = run_linked(&source);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, b"O20\nD13 21 D10 true\n3 E4 true\n0 O3\n1 O20\nD15 15 true Derived {n: 15}\nB2 Base {n: 2} Derived {n: 15} Derived {n: 3}\n");
    }

    #[test]
    fn dispatch_links_private_implementations_and_unannotated_ancestor_methods() {
        let fixture = crate::module::tests::Fixture::new();
        fixture.write(
            "base.jx",
            r#"
            export interface Work { run(n:i32):i32; copy(): Work }
            class Ancestor {
                run(n) => helper(this, n)
                seed() => 1
                copy() => Private()
            }
            fn helper(x, n:i32):i32 => n + x.seed()
            class Private : Ancestor, Work { seed() => 5 }
            export fn value():Work => Private()
        "#,
        );
        let source = fixture.write(
            "main.jx",
            r#"
            import {Work as Job, value} from './base.jx'
            class Local : Job { run(n) => n * 2; copy() => this }
            fn run(x:Job, n:i32):i32 => x.copy().run(n:n)
            const jobs:Job[] = [value(), Local()]
            for job in jobs { print(run(n:8, x:job)) }
        "#,
        );
        let out = run_linked(&source);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, b"13\n16\n");
    }

    #[test]
    fn parent_dispatch_uses_the_selected_default_and_infers_unannotated_arguments() {
        let fixture = crate::module::tests::Fixture::new();
        let source = fixture.write(
            "main.jx",
            r#"
            class A(v:i32) {
                format(text='A', add:i32=1) => `${text}:${v+add}`
                set(x:i32) { v = x }
            }
            class B : A { format(text='B', add=2) => `${text}:${v+add}` }
            const values:A[] = [A(5), B(10)]
            for item in values {
                print(item.format(add:3), item.format(text:7), item.format())
                item.set(0)
            }
            print(values)
        "#,
        );
        let out = run_linked(&source);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            out.stdout,
            b"A:8 7:6 A:6\nB:13 7:12 B:12\n[A {v: 0}, B {v: 0}]\n"
        );
    }

    #[test]
    fn dispatch_codegen_emits_only_referenced_helper_variants() {
        let fixture = crate::module::tests::Fixture::new();
        let source = fixture.write(
            "dispatch.jx",
            r#"
            interface Step { go(n:i32):i32; count(n:i32):i32; unused():i32 }
            class Counter : Step {
                go(n:i32):i32 {
                    if n == 0 { return 7 }
                    const items:Step[] = [this]
                    return again(items[0], n-1)
                }
                count(n:i32):i32 => n==0 ? 9 : count(n-1)
                unused():i32 => 11
            }
            fn again(s:Step, n:i32):i32 => s.go(n)
            const items:Step[] = [Counter()]
            print(again(items[0],200000), items[0].count(200000), Counter().unused())
            "#,
        );
        let code = generate_linked(&source).unwrap();
        let helpers: Vec<_> = code
            .lines()
            .filter_map(|line| line.strip_prefix("fn dispatch"))
            .map(|signature| signature.split_once('(').unwrap().0)
            .collect();
        assert_eq!(helpers.len(), 2, "{helpers:?}");
        assert!(helpers[0].starts_with("0_step"), "{helpers:?}");
        assert_eq!(helpers[1], "1");
        let out = run_linked(&source);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, b"7 9 11\n");
    }

    #[test]
    fn polymorphic_calls_preserve_tail_cycles_and_enforce_signatures_before_rustc() {
        let fixture = crate::module::tests::Fixture::new();
        let source = fixture.write(
            "tail.jx",
            r#"
            interface Step { go(n:i32):i32 }
            class Counter : Step { go(n) => n==0 ? 7 : again(this,n-1) }
            fn again(s:Step, n:i32):i32 => s.go(n)
            print(again(Counter(),200000))
        "#,
        );
        let out = run_linked(&source);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, b"7\n");
        let source = fixture.write(
            "bad.jx",
            r#"
            interface I { get(x:i32):i32 }
            class A { get(x) => x > 0 }
            class B : A, I
        "#,
        );
        // This unused implementation still goes through full body lowering.
        let err = generate_linked(&source).unwrap_err();
        assert_eq!(err.error.message, "strict AOT expected I32, got Bool");
        let source = fixture.write(
            "alias.jx",
            r#"
            interface I { label():i32 }
            class A : I { label() => 1 }
            const concrete:A[] = [A()]
            const erased:I[] = concrete
        "#,
        );
        assert!(generate_linked(&source).is_err());
    }

    #[test]
    fn for_in_codegen_uses_lazy_cursors_and_finds_tail_calls() {
        let code = generate_source(
            r#"
            class Pair(x: i32, y: i32)
            fn walk(n: i32): i32 {
                for x, i in 0..n {
                    switch (i) {
                        case 1: continue;
                        case 2: break;
                    }
                    return walk(n - 1);
                }
                return 0;
            }
            let n = 9;
            for n in n..10 { n += 1; print(n); }
            for {x, y: second}, i in [Pair(1, 2)] { print(x, second, i); }
            let rows: [i32; 2][] = [[1, 2]];
            for [a, b], i in rows { rows.pop(); i = 10; print(a, b, i); }
            for c in 'aé😀' { print(c); }
            print(walk(n));
            "#,
        )
        .unwrap();
        assert_eq!(code.matches(".enumerate()").count(), 1);
        assert_eq!(code.matches("i32::try_from(iter_index)").count(), 3);
        assert_eq!(code.matches("0..iter_source.iter_len()").count(), 2);
        assert_eq!(code.matches("iter_source.iter_get(iter_index)").count(), 2);
        assert!(code.contains("for iter_item in iter_source..iter_end"));
        assert!(code.contains("for iter_item in iter_source.chars()"));
        assert!(code.contains("return Tail0::F1("));
        assert!(code.contains("continue 'jx_loop;"));
        assert!(code.contains("break 'jx_exit;"));
    }

    #[test]
    fn for_in_type_diagnostics_point_at_the_source() {
        for (source, message) in [
            (
                "for n in true {}",
                "for in expects an array, string or i32 range",
            ),
            (
                "for n in 1.0 {}",
                "for in expects an array, string or i32 range",
            ),
            ("for n in 'x'..2 {}", "range endpoints must be i32"),
            ("for n in 0..false {}", "range endpoints must be i32"),
            ("for n in 0..2.5 {}", "range endpoints must be i32"),
        ] {
            let error = generate_source(source).unwrap_err().error;
            assert_eq!(error.message, message);
            assert_eq!((error.pos.line, error.pos.col), (1, 10));
        }
        let error = generate_source("for n in [] {}").unwrap_err().error;
        assert!(error.message.contains("element type for an empty array"));
    }

    #[test]
    fn inferred_types_obey_the_type_nesting_limit() {
        for is_local in [false, true] {
            let mut source = String::from("struct Point {}\n");
            if is_local {
                source.push_str("{\n");
            }
            source.push_str("const a0 = Point {};\n");
            let end = if is_local { "}" } else { "" };
            for i in 1..64 {
                writeln!(source, "const a{i} = [a{}];", i - 1).unwrap();
            }
            generate_source(&format!("{source}{end}")).unwrap();
            let err = generate_source(&format!("{source}const a64 = [a63];{end}")).unwrap_err();
            assert_eq!(
                err.error.message,
                "strict AOT type nesting limit exceeded (maximum 64 levels)"
            );
        }
    }
}
