//! Strict MVP backend: emit typed Rust and use the host Rust
//! toolchain to produce a Linux/musl ELF. No JX source or VM in the output.
mod tail;

use crate::lexer::{Pos, Result};
use crate::module::{Module, ModuleError, ModuleGraph, ModuleResult};
use crate::scope::{Local, Scope as SlotScope};
use crate::syntax::{
    Expr, Expression, NESTING_LIMIT, Param, Pattern, PatternKind, RecordKind, Statement, Stmt,
};
use crate::value::{ArrayMethod, BuiltinMethod, StringMethod, StructDef, StructId, Type, Value};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::{self, Command, Stdio};

struct Signature {
    module: usize,
    params: Vec<Type>,
    required: usize,
    result: Type,
    tail_group: Option<usize>,
}

impl Signature {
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
    ty: Option<Type>, // Filled in before lowering any function body.
    annotated: bool,
    mutable: bool,
}

// Keep the shared lexical slot layout, but track which static slot types are
// only for code generation and do not correspond to a VM cast boundary.
#[derive(Default)]
struct Scope<'a> {
    layout: SlotScope<'a>,
    parent: Option<&'a Self>,
    inferred: HashSet<usize>,
}

impl<'a> Scope<'a> {
    fn new(parent: Option<&'a Self>, body: &'a [Stmt]) -> Self {
        Self {
            layout: SlotScope::new(parent.map(|s| &s.layout), body),
            parent,
            inferred: HashSet::new(),
        }
    }

    fn define(&mut self, name: &'a str, ty: Type, mutable: bool, annotated: bool) -> usize {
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
    Struct(StructId),
    Global(usize),
}

#[derive(Clone, Copy)]
struct Binding {
    symbol: Symbol,
    imported: bool,
}

type Symbols<'a> = HashMap<&'a str, Binding>;

#[derive(Default)]
struct Definitions {
    functions: Vec<Signature>,
    tail_groups: Vec<Vec<usize>>,
    // IDs index the entire graph, not the spelling or the importing module.
    structs: Vec<StructDef>,
    globals: Vec<Global>,
}

struct Context<'a> {
    source: &'a str,
    symbols: &'a Symbols<'a>,
    defs: &'a Definitions,
    inferring_globals: bool,
    tail_group: Option<usize>,
}

impl Context<'_> {
    fn location(&self, pos: Pos) -> String {
        // Emit a Rust string literal, including when the path needs escaping.
        format!("{:?}", format!("{}:{pos}", self.source))
    }

    fn field(&self, id: StructId, name: &str, pos: Pos) -> Result<(usize, &Type)> {
        let def = &self.defs.structs[id.0];
        let slot = def.slot(name).ok_or_else(|| missing_property(name, pos))?;
        Ok((slot, &def.field_types()[slot]))
    }
}

fn resolve_type(symbols: &Symbols, ty: &Type, pos: Pos) -> Result<Type> {
    Ok(match ty {
        Type::Named(name) => match symbols.get(name.as_str()).map(|b| b.symbol) {
            Some(Symbol::Struct(id)) => Type::Struct(id),
            _ => return Err(pos.error(format!("unknown type '{name}'"))),
        },
        Type::Array(elem, len) => Type::Array(Box::new(resolve_type(symbols, elem, pos)?), *len),
        Type::DynArray(elem) => Type::DynArray(Box::new(resolve_type(symbols, elem, pos)?)),
        Type::Dynamic | Type::Number => {
            return Err(
                pos.error("strict AOT requires an i32, bool, string, array or struct signature")
            );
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
        Type::Bool => "bool".into(),
        Type::String => "Rc<str>".into(),
        Type::Array(elem, len) => format!("Array<{}, {len}>", rust_type(elem)),
        Type::DynArray(elem) => format!("DynArray<{}>", rust_type(elem)),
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
        Type::Bool => "Bool".into(),
        Type::String => "String".into(),
        Type::Array(elem, len) => format!("Array({}, {len})", type_label(elem)),
        Type::DynArray(elem) => format!("DynArray({})", type_label(elem)),
        Type::Struct(_) => "struct".into(),
        Type::Dynamic => "Dynamic".into(),
        Type::Number => "Number".into(),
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
    // Distinct static types (including different StructIds) cannot share an
    // instance. Preserve both operand evaluations even in this case.
    if matches!(op, "===" | "!==") && ty != other {
        return Ok((
            Type::Bool,
            format!("{{ let _ = {a}; let _ = {b}; {} }}", op == "!=="),
        ));
    }
    if matches!(op, "&" | "|" | "^" | "<<" | ">>" | ">>>") {
        if ty != Type::I32 || other != Type::I32 {
            return Err(pos.error("bitwise operators require i32 operands"));
        }
        let text = match op {
            "&" | "|" | "^" => format!("({a} {op} {b})"),
            _ => {
                let count = format!("shift_count({b}, {})", ctx.location(pos));
                if op == ">>>" {
                    format!("((({a}) as u32 >> {count}) as i32)")
                } else {
                    format!("({a} {op} {count})")
                }
            }
        };
        return Ok((Type::I32, text));
    }
    require(&other, &ty, pos)?;
    Ok(match op {
        "===" => (Type::Bool, format!("({a} == {b})")),
        "!==" => (Type::Bool, format!("({a} != {b})")),
        "+" if ty == Type::String => (ty, format!("str_concat(&({a}), &({b}))")),
        "<" | ">" | "<=" | ">=" => {
            require(&ty, &Type::I32, pos)?;
            (Type::Bool, format!("({a} {op} {b})"))
        }
        _ => {
            require(&ty, &Type::I32, pos)?;
            let at = ctx.location(pos);
            let method = match op {
                "+" => "checked_add",
                "-" => "checked_sub",
                "*" => "checked_mul",
                "%" => return Ok((ty, format!("int_rem({a}, {b}, {at})"))),
                _ => return Err(pos.error(format!("unsupported strict AOT operator '{op}'"))),
            };
            (ty, format!("check({a}.{method}({b}), {at})"))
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
            format!("({target}).get({index}, {at})"),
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
            Ok((ty.clone(), format!("({target}).get_f{slot}()")))
        }
        (Type::Array(..) | Type::DynArray(_), "length") => Ok((
            Type::I32,
            format!("({target}).length({})", ctx.location(pos)),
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
    // For exact-size literal assignments, the fresh outer array cannot escape.
    // Lower its elements to a tuple so each retains its own target annotation
    // (including T[]), with all RHS evaluations still preceding all writes.
    if let (PatternKind::Array, Expression::Array(items)) = (pattern.kind, &rhs.kind)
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
            let expected = if let Some(var) = &local {
                vars.annotated(var.index).then_some(&var.ty)
            } else if let Some(Symbol::Global(id)) = ctx.symbols.get(name).map(|b| b.symbol) {
                let global = &ctx.defs.globals[id];
                global.ty.as_ref().filter(|_| global.annotated)
            } else {
                None
            };
            let (ty, value) = lower_expected(item, vars, ctx, expected)?;
            types.push(ty);
            write!(text, "{value},").unwrap();
        }
        text.push(')');
        return Ok((types, text));
    }
    let (ty, target) = lower(rhs, vars, ctx)?;
    if !matches!(
        (pattern.kind, &ty),
        (PatternKind::Array, Type::Array(..) | Type::DynArray(_))
            | (PatternKind::Object, Type::Struct(_))
    ) {
        return Err(pattern.pos.error(pattern.kind.expected()));
    }
    // The tuple carries only the selected values out of the RHS's scope.
    let mut text = format!("{{\nlet target = {target};\n(");
    let mut types = Vec::with_capacity(pattern.bindings.len());
    for (i, binding) in pattern.bindings.iter().enumerate() {
        let target = (&ty, "target");
        let (ty, read) = if let Some(field) = &binding.field {
            lower_property(target, field, binding.pos, ctx)?
        } else {
            lower_index(target, &format!("{i}i32"), rhs.pos, binding.pos, ctx)?
        };
        types.push(ty);
        write!(text, "{read},").unwrap();
    }
    text.push_str(")\n}");
    Ok((types, text))
}

fn lower(expr: &Expr, vars: &Scope, ctx: &Context) -> Result<(Type, String)> {
    lower_expected(expr, vars, ctx, None)
}

fn lower_call_args(
    name: &str,
    args: &[Expr],
    f: &Signature,
    pos: Pos,
    vars: &Scope,
    ctx: &Context,
) -> Result<Vec<String>> {
    let total = f.params.len();
    if !(f.required..=total).contains(&args.len()) {
        return Err(if f.required == total {
            pos.error(format!("wrong number of arguments for '{name}'"))
        } else {
            pos.error(format!(
                "'{name}' expects {} to {total} arguments, got {}",
                f.required,
                args.len()
            ))
        });
    }
    let mut values = Vec::with_capacity(total);
    for (i, (arg, expected)) in args.iter().zip(&f.params).enumerate() {
        let (actual, text) = lower_expected(arg, vars, ctx, Some(expected))?;
        require(&actual, expected, pos)?;
        values.push(if i < f.required {
            text
        } else {
            format!("Some({text})")
        });
    }
    values.extend((args.len()..total).map(|_| "None".into()));
    Ok(values)
}

fn lower_expected(
    expr: &Expr,
    vars: &Scope,
    ctx: &Context,
    expected: Option<&Type>,
) -> Result<(Type, String)> {
    lower_expr(expr, vars, ctx, expected, None)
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
        require_cast(&actual, expected, pos)?;
        Ok(text)
    } else {
        let (actual, text) = lower_expected(expr, vars, ctx, Some(expected))?;
        require(&actual, expected, expr.pos)?;
        Ok(text)
    }
}

// Never splice user identifiers, unvalidated operators or unescaped strings into Rust.
fn lower_expr(
    expr: &Expr,
    vars: &Scope,
    ctx: &Context,
    expected: Option<&Type>,
    cast_pos: Option<Pos>,
) -> Result<(Type, String)> {
    let pos = expr.pos;
    let sub = |e: &Expr| lower(e, vars, ctx);
    Ok(match &expr.kind {
        Expression::Literal(v) => match v {
            Value::Undefined => return Err(pos.error("strict AOT does not support undefined")),
            Value::Int(n) => (Type::I32, format!("({n}i32)")),
            Value::Bool(b) => (Type::Bool, b.to_string()),
            Value::Text(s) => (Type::String, format!("std::rc::Rc::<str>::from({s:?})")),
            Value::Number(_) => {
                return Err(pos.error("strict AOT supports only i32 numeric literals"));
            }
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
            let Some(Symbol::Struct(id)) = ctx.symbols.get(name.as_str()).map(|b| b.symbol) else {
                return Err(pos.error(format!("unknown struct '{name}'")));
            };
            if ctx.inferring_globals {
                return Ok((Type::Struct(id), String::new()));
            }
            let def = &ctx.defs.structs[id.0];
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
                require_cast(&actual, expected, field.pos)?;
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
                return Err(pos.error(format!("unknown variable '{name}'")));
            }
        }
        Expression::Unary(op, e) => {
            let operand = if *op == "!" { Type::Bool } else { Type::I32 };
            let (ty, value) = lower_expected(e, vars, ctx, Some(&operand))?;
            if *op == "~" && ty != Type::I32 {
                return Err(pos.error("bitwise operators require i32 operands"));
            }
            require(&ty, &operand, pos)?;
            if matches!(*op, "!" | "~") {
                // Rust uses ! for both boolean negation and bitwise complement.
                (ty, format!("(!{value})"))
            } else {
                (
                    ty,
                    format!("check({value}.checked_neg(), {})", ctx.location(pos)),
                )
            }
        }
        Expression::Binary(op, lhs, rhs) => {
            // Equality accepts unlike types. Arithmetic has a known operand
            // type, even when a call in a default argument can only trap.
            let hint = match *op {
                "===" | "!==" => None,
                "+" => expected.filter(|ty| matches!(ty, Type::String | Type::I32)),
                _ => Some(&Type::I32),
            };
            let a = lower_expected(lhs, vars, ctx, hint)?;
            let b = lower_expected(rhs, vars, ctx, hint)?;
            lower_binary(op, a, b, pos, ctx)?
        }
        Expression::Choose(test, yes, no) => {
            let (cond, test) = lower_expected(test, vars, ctx, Some(&Type::Bool))?;
            require(&cond, &Type::Bool, pos)?;
            let (ty, a) = lower_expr(yes, vars, ctx, expected, cast_pos)?;
            let (other, b) = lower_expr(no, vars, ctx, expected, cast_pos)?;
            require(&other, &ty, pos)?;
            (ty, format!("(if {test} {{ {a} }} else {{ {b} }})"))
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
                    let (_, value) = sub(part)?;
                    writeln!(text, "write!(&mut buf, \"{{}}\", {value}).unwrap();").unwrap();
                }
            }
            text.push_str("Rc::<str>::from(buf) }");
            (Type::String, text)
        }
        Expression::Call(name, args) => {
            if let Some(v) = vars.layout.resolve(name, pos)? {
                if v.initialized {
                    return Err(pos.error(format!("'{name}' is not callable")));
                }
                // A shadowed call fails while reading the callee, before its arguments.
                // The parameter's own type says nothing about the result of a
                // call that can never happen. Pick a contextual result type.
                let ty = expected.cloned().unwrap_or_else(|| {
                    match ctx.symbols.get(name.as_str()).map(|b| b.symbol) {
                        Some(Symbol::Function(id)) => ctx.defs.functions[id].result.clone(),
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
            if name == "String" && !ctx.symbols.contains_key(name.as_str()) {
                let [arg] = args.as_slice() else {
                    return Err(pos.error("String expects one argument"));
                };
                if ctx.inferring_globals {
                    return Ok((Type::String, String::new()));
                }
                let (ty, value) = sub(arg)?;
                let text = if ty == Type::String {
                    value
                } else {
                    format!("Rc::<str>::from(({value}).to_string())")
                };
                return Ok((Type::String, text));
            }
            let Some(Symbol::Function(id)) = ctx.symbols.get(name.as_str()).map(|b| b.symbol)
            else {
                return Err(pos.error(format!("unknown function '{name}' in strict AOT")));
            };
            let f = &ctx.defs.functions[id];
            if ctx.inferring_globals {
                return Ok((f.result.clone(), String::new()));
            }
            let values = lower_call_args(name, args, f, pos, vars, ctx)?;
            (
                f.result.clone(),
                format!("m{}_f{id}(env,{})", f.module, values.join(",")),
            )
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
                let (ty, text) = lower_expr(elem, vars, ctx, expected_elem, cast_pos)?;
                if let Some(known) = &elem_ty {
                    // The VM casts nested literals at the enclosing boundary.
                    if let Some(at) = cast_pos.filter(|_| expected_elem.is_some()) {
                        require_cast(&ty, known, at)?;
                    } else {
                        require(&ty, known, elem.pos)?;
                    }
                } else {
                    elem_ty = Some(ty);
                }
                values.push(text);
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
            let list = values.join(", ");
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
        Expression::MethodCall {
            target,
            method,
            args,
        } => {
            let (target_ty, target_str) = sub(target)?;
            let at = ctx.location(pos);
            let builtin = match BuiltinMethod::resolve(method, args.len(), pos)? {
                BuiltinMethod::Array(builtin) => builtin,
                BuiltinMethod::String(builtin) => {
                    if target_ty != Type::String {
                        return Err(pos.error(format!("method '{method}' requires a string")));
                    }
                    let arg = |i: usize, expected: &Type| {
                        let (ty, text) = sub(&args[i])?;
                        require(&ty, expected, args[i].pos)?;
                        Ok(text)
                    };
                    return Ok(match builtin {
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
                    });
                }
            };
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

// All program values and fields have static Rust types. The erased graph
// handles below are only temporary views for reachability, formatting and drop.
const RUNTIME: &str = r#"
// Each JX array adds several Rust wrapper types to rustc's drop check.
// Leave enough room for all 64 JX type levels, including the leaf struct.
#![recursion_limit = "512"]
use std::{cell::RefCell, collections::HashSet, fmt, marker::PhantomData, rc::Rc};

type Node = Rc<dyn Graph>;
type Cell<D> = Rc<RefCell<Storage<D>>>;

trait Graph {
    fn record(&self) -> Option<&'static str>;
    fn item(&self, index: usize) -> Option<(&'static str, Item)>;
    fn edges(&self, pending: &mut Vec<Node>);
    fn drain(&self, pending: &mut Vec<Node>);
}

trait Layout: 'static {
    const RECORD: Option<&'static str> = None;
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
    fn item(&self, index: usize) -> Option<(&'static str, Item)> {
        self.borrow().data().item(index)
    }
    fn edges(&self, pending: &mut Vec<Node>) { self.borrow().data().edges(pending); }
    fn drain(&self, pending: &mut Vec<Node>) { self.borrow_mut().drain(pending); }
}
fn container<D: Layout>(data: D) -> Cell<D> {
    Rc::new(RefCell::new(Storage(Some(data))))
}

// Item is only a formatting frame, never the representation of a program value.
enum Item { Int(i32), Bool(bool), Text(Rc<str>), Node(Node) }
trait NativeValue: Clone + 'static {
    fn node(&self) -> Option<Node> { None }
    fn item(&self) -> Item;
}
impl NativeValue for i32 { fn item(&self) -> Item { Item::Int(*self) } }
impl NativeValue for bool { fn item(&self) -> Item { Item::Bool(*self) } }
impl NativeValue for Rc<str> { fn item(&self) -> Item { Item::Text(self.clone()) } }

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
            Item::Bool(x) => write!(f, "{x}")?,
            Item::Text(x) => f.write_str(&x)?,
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
    fn length(&self, pos: &str) -> i32 { check_length(self.0.borrow().data().0.len(), pos) }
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
fn fail(pos: &str, message: &str) -> ! {
    eprintln!("{pos}: {message}");
    std::process::exit(1)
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
fn str_len(s: &str, pos: &str) -> i32 {
    check_length(s.chars().count(), pos)
}
fn str_index(s: &str, i: i32, pos: &str) -> std::rc::Rc<str> {
    let c = usize::try_from(i).ok().and_then(|i| s.chars().nth(i))
        .unwrap_or_else(|| fail(pos, "index out of bounds"));
    std::rc::Rc::from(c.encode_utf8(&mut [0; 4]) as &str)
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
fn shift_count(n: i32, pos: &str) -> u32 {
    if (n as u32) >= i32::BITS { fail(pos, "shift count must be in 0..31"); }
    n as u32
}
fn int_rem(a: i32, b: i32, pos: &str) -> i32 {
    if b == 0 { fail(pos, "remainder by zero"); }
    check(a.checked_rem(b), pos)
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
        fn item(&self, index: usize) -> Option<(&'static str, Item)> {{ match index {{",
        def.name
    )
    .unwrap();
    for (slot, name) in def.field_names().iter().enumerate() {
        writeln!(code, "{slot} => Some(({name:?}, self.f{slot}.item())),").unwrap();
    }
    code.push_str("_ => None,\n}}\nfn edges(&self, pending: &mut Vec<Node>) {\n");
    for (slot, _) in def.field_types().iter().enumerate() {
        writeln!(code, "pending.extend(self.f{slot}.node());").unwrap();
    }
    code.push_str("}\n}\n");
}

// The build command supplies a complete, uncached graph from ModuleGraph::from_file.
pub fn generate(graph: &ModuleGraph) -> ModuleResult<String> {
    let mut code = String::from(RUNTIME);
    let mut defs = Definitions::default();
    let mut linked = HashMap::<&Path, (&str, Symbols)>::new();
    for (index, module) in graph.modules.iter().enumerate() {
        let located = |e| ModuleError::new(&module.source, e);
        let mut symbols = Symbols::new();
        for import in &module.imports {
            let (source, exports) = &linked[import.target.as_path()];
            for item in &import.names {
                let binding = exports.get(item.exported.as_str()).ok_or_else(|| {
                    located(item.pos.error(format!(
                        "module '{source}' does not export '{}'",
                        item.exported
                    )))
                })?;
                if matches!(binding.symbol, Symbol::Struct(_)) {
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
        let mut symbols = defs
            .emit_module(&mut code, module, index, symbols)
            .map_err(located)?;
        symbols.retain(|name, _| module.exports.contains(*name));
        if let Some(path) = &module.path {
            linked.insert(path.as_path(), (&module.source, symbols));
        }
    }

    defs.emit_tail_groups(&mut code);

    // One slot per defining module's declaration; imports never allocate slots.
    // Allocating the entire environment first lets forward reads fail at runtime.
    code.push_str("#[derive(Default)]\nstruct Env {\n");
    for (id, global) in defs.globals.iter().enumerate() {
        let ty = rust_type(global.ty.as_ref().unwrap());
        writeln!(code, "g{id}: RefCell<Option<{ty}>>,").unwrap();
    }
    code.push_str("}\nfn main() {\nlet env = Env::default();\n");
    for index in 0..graph.modules.len() {
        writeln!(code, "init_m{index}(&env);").unwrap();
    }
    code.push_str("}\n");
    Ok(code)
}

struct GlobalDecl<'a> {
    stmt: &'a Stmt,
    first: usize,
}

impl Definitions {
    fn emit_module<'a>(
        &mut self,
        code: &mut String,
        module: &'a Module,
        index: usize,
        mut symbols: Symbols<'a>,
    ) -> Result<Symbols<'a>> {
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
                Statement::StructDecl(name, fields) => {
                    let id = StructId(first_struct + structs.len());
                    structs.push((name, fields, stmt.pos));
                    (name, Symbol::Struct(id))
                }
                Statement::Function(name, params, result, body) => {
                    let id = first_function + functions.len();
                    functions.push((params, result, body, stmt.pos));
                    (name, Symbol::Function(id))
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
                            ty: None,
                            annotated,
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
        for (i, (name, fields, _)) in structs.iter().enumerate() {
            let fields = fields
                .iter()
                .map(|field| {
                    let ty = resolve_type(&symbols, &field.ty, field.pos)?;
                    Ok((field.name.clone(), ty))
                })
                .collect::<Result<_>>()?;
            self.structs.push(StructDef::new(
                StructId(first_struct + i),
                (*name).clone(),
                fields,
            ));
        }
        let new_structs = &self.structs[first_struct..];
        if let Some(i) = required_field_cycle(new_structs, first_struct) {
            let (name, _, pos) = structs[i];
            return Err(pos.error(format!("struct '{name}' has a required field cycle")));
        }
        for def in new_structs {
            emit_struct(code, def);
        }
        for &(params, result, _, pos) in &functions {
            let types = params
                .iter()
                .map(|p| resolve_type(&symbols, &p.ty, p.pos))
                .collect::<Result<_>>()?;
            let result = resolve_type(&symbols, result, pos)?;
            self.functions.push(Signature {
                module: index,
                params: types,
                required: Param::required_count(params),
                result,
                tail_group: None,
            });
        }
        tail::group_cycles(
            &mut self.functions,
            first_function,
            functions.iter().map(|(_, _, body, _)| body.as_slice()),
            &symbols,
            &mut self.tail_groups,
        );
        self.resolve_globals(&module.source, &symbols, first_global, &globals)?;

        let ctx = Context {
            source: &module.source,
            symbols: &symbols,
            defs: self,
            inferring_globals: false,
            tail_group: None,
        };
        for (i, (params, _, body, _)) in functions.into_iter().enumerate() {
            emit_function(code, &ctx, first_function + i, params, body)?;
        }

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
                    let (ty, text) =
                        lower_expected(expr, &vars, &ctx, global.annotated.then_some(expected))?;
                    require(&ty, expected, stmt.pos)?;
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
        Ok(symbols)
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

    fn resolve_globals(
        &mut self,
        source: &str,
        symbols: &Symbols,
        base: usize,
        declarations: &[GlobalDecl],
    ) -> Result<()> {
        // Only static types are resolved here. In particular, an explicitly
        // typed variable or a function's return type can break an inference
        // dependency, but reading its *value* may still fail during init.
        // One dependency node per initializer, with possibly several output slots.
        let mut owners = Vec::new();
        for (i, decl) in declarations.iter().enumerate() {
            owners.extend(decl.stmt.kind.declared_names().map(|_| i));
            if let Statement::Define(param, _, _) = &decl.stmt.kind
                && self.globals[decl.first].annotated
            {
                self.globals[decl.first].ty =
                    Some(resolve_type(symbols, &param.ty, decl.stmt.pos)?);
            }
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
            visit_type_dependencies(init, |name| {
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
                source,
                symbols,
                defs: self,
                inferring_globals: true,
                tail_group: None,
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
fn visit_type_dependencies(expr: &Expr, mut visit: impl FnMut(&str)) {
    let mut pending = vec![expr];
    while let Some(expr) = pending.pop() {
        match &expr.kind {
            Expression::Name(name) => visit(name),
            Expression::Literal(_)
            | Expression::Call(..)
            | Expression::Record(..)
            | Expression::Template(..) => {}
            Expression::Unary(_, e) | Expression::Property(e, _) => pending.push(e),
            Expression::Binary(_, lhs, rhs) | Expression::Index(lhs, rhs) => {
                pending.extend([lhs.as_ref(), rhs.as_ref()]);
            }
            Expression::Choose(test, yes, no) => {
                pending.extend([test.as_ref(), yes.as_ref(), no.as_ref()]);
            }
            Expression::Array(elements) => pending.extend(elements),
            Expression::MethodCall { target, args, .. } => {
                pending.push(target);
                pending.extend(args);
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
    let rust_result = sig
        .tail_group
        .map_or_else(|| rust_type(&sig.result), |g| format!("Tail{g}"));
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
    for (i, p) in params.iter().enumerate().skip(sig.required) {
        let default = p.default.as_ref().unwrap();
        let expected = &sig.params[i];
        let (actual, text) = lower_expr(
            default,
            &param_scope,
            ctx,
            Some(expected),
            Some(default.pos),
        )?;
        require_cast(&actual, expected, default.pos)?;
        writeln!(
            code,
            "let mut v{i} = match p{i} {{ Some(value) => value, None => {{ {text} }} }};"
        )
        .unwrap();
        param_scope.layout.initialize_param(&p.name);
    }
    let mut vars = Scope::new(Some(&param_scope), body);
    for stmt in body {
        statement(code, ctx, &mut vars, stmt, &sig.result)?;
    }
    // The parser proves typed functions return on all paths. Rust cannot
    // infer that from the lowered case guards or first-iteration flags.
    code.push_str("unreachable!();\n}\n");
    Ok(())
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
    match &expr.kind {
        Expression::Call(name, args)
            if vars.lookup(name, pos)?.is_none()
                && let Some(Symbol::Function(id)) =
                    ctx.symbols.get(name.as_str()).map(|b| b.symbol)
                && ctx.defs.functions[id].tail_group == Some(group) =>
        {
            let args = lower_call_args(name, args, &ctx.defs.functions[id], pos, vars, ctx)?;
            Ok((
                result.clone(),
                format!("Tail{group}::F{id}({})", args.join(",")),
            ))
        }
        Expression::Choose(test, yes, no) => {
            let (cond, test) = lower(test, vars, ctx)?;
            require(&cond, &Type::Bool, pos)?;
            let (ty, yes) = lower_tail(yes, vars, ctx, result, group)?;
            let (other, no) = lower_tail(no, vars, ctx, result, group)?;
            require(&other, &ty, pos)?;
            Ok((ty, format!("if {test} {{ {yes} }} else {{ {no} }}")))
        }
        _ => {
            let (ty, text) = lower_expected(expr, vars, ctx, Some(result))?;
            Ok((ty, format!("Tail{group}::Done({text})")))
        }
    }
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
                Some(resolve_type(ctx.symbols, &param.ty, *pos)?)
            };
            let (ty, text) = lower_expected(expr, vars, ctx, expected.as_ref())?;
            if let Some(expected) = &expected {
                require(&ty, expected, *pos)?;
            }
            let index = vars.define(&param.name, ty, *mutable, expected.is_some());
            code.push_str(&format!("let mut v{index} = {text};\n"));
        }
        Statement::DefinePattern(pattern, mutable, rhs) => {
            let (types, text) = lower_pattern(pattern, rhs, vars, ctx)?;
            code.push_str("let (");
            for (binding, ty) in pattern.bindings.iter().zip(types) {
                let index = vars.define(&binding.name, ty, *mutable, false);
                write!(code, "mut v{index},").unwrap();
            }
            writeln!(code, ") = {text};").unwrap();
        }
        Statement::Assign(name, expr) => {
            let const_error = || pos.error(format!("cannot assign to const '{name}'"));
            if let Some(var) = vars.lookup(name, *pos)? {
                if !var.mutable {
                    return Err(const_error());
                }
                let expected = vars.annotated(var.index).then_some(&var.ty);
                let (ty, text) = lower_expected(expr, vars, ctx, expected)?;
                require(&ty, &var.ty, *pos)?;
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
                let (ty, text) =
                    lower_expected(expr, vars, ctx, global.annotated.then_some(expected))?;
                require(&ty, expected, *pos)?;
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
            let value = lower_expr(rhs, vars, ctx, Some(field_ty), Some(*access_pos))?;
            writeln!(code, "{{\nlet target = {target_str};").unwrap();
            let (ty, text) = if let Some((op, at)) = update {
                // Clone the old field and release the borrow before the RHS runs.
                writeln!(code, "let old = target.get_f{slot}();").unwrap();
                lower_binary(op, (field_ty.clone(), "old".into()), value, *at, ctx)?
            } else {
                value
            };
            require_cast(&ty, field_ty, *access_pos)?;
            writeln!(
                code,
                "let value = {text};\ntarget.set_f{slot}(value, {});\n}}",
                ctx.location(*access_pos)
            )
            .unwrap();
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
            let (Type::Array(elem_ty, _) | Type::DynArray(elem_ty)) = target_ty else {
                return Err(target.pos.error("cannot index non-array in strict AOT"));
            };
            let set_at = ctx.location(*pos);
            if let Some(update) = update {
                let value = lower_expected(rhs, vars, ctx, Some(&elem_ty))?;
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
                let val_str = lower_array_write_value(rhs, vars, ctx, &elem_ty, *pos)?;
                code.push_str(&format!(
                    "({target_str}).set({idx_str}, {val_str}, {set_at});\n"
                ));
            }
        }
        Statement::Block(inner) => block(code, ctx, vars, inner, result)?,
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
            block(code, ctx, vars, inner, result)?;
            code.push_str("}\n");
        }
        Statement::DoWhile(test, inner) => {
            let (ty, condition) = lower(test, vars, ctx)?;
            require(&ty, &Type::Bool, test.pos)?;
            // Let Rust's continue re-enter at the condition, skipping the
            // condition only on the first entry. Break leaves both behind.
            writeln!(code, "'jx_exit: {{\nlet mut first = true;\n'jx_loop: while {{\nif first {{ first = false; true }} else {{ {condition} }}\n}} ").unwrap();
            block(code, ctx, vars, inner, result)?;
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
                        "===",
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
                block(code, ctx, vars, &arm.body, result)?;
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
            block(code, ctx, &header, body, result)?;
            code.push_str("}\n");
        }
        Statement::Return(expr) => {
            let (ty, text) = if let Some(group) = ctx.tail_group {
                lower_tail(expr, vars, ctx, result, group)?
            } else {
                lower_expected(expr, vars, ctx, Some(result))?
            };
            require(&ty, result, *pos)?;
            writeln!(code, "return {text};").unwrap();
        }
        // Rust resolves these lexically: every breakable construct shadows
        // jx_exit, but only loops shadow jx_loop.
        Statement::Break => code.push_str("break 'jx_exit;\n"),
        Statement::Continue => code.push_str("continue 'jx_loop;\n"),
        Statement::Evaluate(expr) => {
            let (_, text) = lower(expr, vars, ctx)?;
            code.push_str(&format!("let _ = {text};\n"));
        }
        Statement::Print(args) if args.is_empty() => code.push_str("println!();\n"),
        Statement::Print(args) => {
            let mut formats = Vec::new();
            let mut values = Vec::new();
            for e in args {
                let (_, s) = lower(e, vars, ctx)?;
                formats.push("{}");
                values.push(s);
            }
            let format = formats.join(" ");
            code.push_str(&format!("println!(\"{format}\", {});\n", values.join(",")));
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
        let mut child = Command::new("rustc")
            .args([
                "--edition=2021",
                "--crate-name=jx_program",
                "--target=x86_64-unknown-linux-musl",
                "-Copt-level=2",
                "-Awarnings",
                "-o",
            ])
            .arg(&binary)
            .arg("-")
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| io::Error::new(e.kind(), format!("cannot launch rustc: {e}")))?;
        let sent = child.stdin.take().unwrap().write_all(code.as_bytes());
        let status = child.wait()?;
        sent?;
        if !status.success() {
            return Err(io::Error::other(
                "rustc failed; check the x86_64-unknown-linux-musl target",
            ));
        }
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
            ModuleGraph::from_program(program, "test.jx", Path::new(""), |_| false).unwrap();
        generate(&graph)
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
