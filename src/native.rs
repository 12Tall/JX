//! Strict MVP backend: emit typed Rust and use the host Rust
//! toolchain to produce a Linux/musl ELF. No JX source or VM in the output.
use crate::lexer::{Pos, Result};
use crate::scope::Scope;
use crate::syntax::{Expr, Expression, Param, Statement, Stmt};
use crate::value::{ArrayMethod, BuiltinMethod, StringMethod, Type, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::{self, Command, Stdio};

struct Signature {
    index: usize,
    params: Vec<Type>,
    result: Type,
}

type Functions = HashMap<String, Signature>;

fn rust_type(ty: &Type, pos: Pos) -> Result<String> {
    match ty {
        Type::I32 => Ok("i32".to_string()),
        Type::Bool => Ok("bool".to_string()),
        Type::String => Ok("std::rc::Rc<str>".to_string()),
        Type::Array(elem, len) => {
            let inner = rust_type(elem, pos)?;
            Ok(format!("Array<{inner}, {len}>"))
        }
        Type::DynArray(elem) => {
            let inner = rust_type(elem, pos)?;
            Ok(format!("DynArray<{inner}>"))
        }
        _ => Err(pos.error("strict AOT requires an i32, bool, string or array signature")),
    }
}

fn require(actual: &Type, expected: &Type, pos: Pos) -> Result<()> {
    if actual != expected {
        return Err(pos.error(format!("strict AOT expected {expected:?}, got {actual:?}")));
    }
    Ok(())
}

fn lower_binary(
    op: &str,
    (ty, a): (Type, String),
    (other, b): (Type, String),
    pos: Pos,
) -> Result<(Type, String)> {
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
            let method = match op {
                "+" => "checked_add",
                "-" => "checked_sub",
                "*" => "checked_mul",
                "%" => "checked_rem",
                _ => return Err(pos.error(format!("unsupported strict AOT operator '{op}'"))),
            };
            (ty, format!("check({a}.{method}({b}), \"{pos}\")"))
        }
    })
}

fn lower(expr: &Expr, vars: &Scope, functions: &Functions) -> Result<(Type, String)> {
    lower_expected(expr, vars, functions, None)
}

// Never splice user identifiers, unvalidated operators or unescaped strings into Rust.
fn lower_expected(
    expr: &Expr,
    vars: &Scope,
    functions: &Functions,
    expected: Option<&Type>,
) -> Result<(Type, String)> {
    let pos = expr.pos;
    let sub = |e: &Expr| lower(e, vars, functions);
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
        },
        Expression::Name(name) => {
            let v = vars.lookup(name, pos)?.ok_or_else(|| {
                pos.error(format!(
                    "unknown or captured variable '{name}' in strict AOT"
                ))
            })?;
            (v.ty.clone(), format!("v{}.clone()", v.index))
        }
        Expression::Unary(op, e) => {
            let (ty, value) = sub(e)?;
            if *op == "!" {
                require(&ty, &Type::Bool, pos)?;
                (ty, format!("(!{value})"))
            } else {
                require(&ty, &Type::I32, pos)?;
                (ty, format!("check({value}.checked_neg(), \"{pos}\")"))
            }
        }
        Expression::Binary(op, lhs, rhs) => lower_binary(op, sub(lhs)?, sub(rhs)?, pos)?,
        Expression::Choose(test, yes, no) => {
            let (cond, test) = sub(test)?;
            require(&cond, &Type::Bool, pos)?;
            let (ty, a) = lower_expected(yes, vars, functions, expected)?;
            let (other, b) = lower_expected(no, vars, functions, expected)?;
            require(&other, &ty, pos)?;
            (ty, format!("(if {test} {{ {a} }} else {{ {b} }})"))
        }
        Expression::Call(name, args) => {
            if vars.lookup(name, pos)?.is_some() {
                return Err(pos.error(format!("'{name}' is not callable")));
            }
            let f = functions
                .get(name)
                .ok_or_else(|| pos.error(format!("unknown function '{name}' in strict AOT")))?;
            if args.len() != f.params.len() {
                return Err(pos.error(format!("wrong number of arguments for '{name}'")));
            }
            let mut values = Vec::new();
            for (arg, expected) in args.iter().zip(&f.params) {
                let (actual, text) = lower_expected(arg, vars, functions, Some(expected))?;
                require(&actual, expected, arg.pos)?;
                values.push(text);
            }
            (
                f.result.clone(),
                format!("f{}({})", f.index, values.join(",")),
            )
        }
        Expression::Array(elements) => {
            let len = elements.len();
            let (expected_elem, dynamic) = match expected {
                Some(Type::DynArray(elem)) => (Some(elem.as_ref()), true),
                Some(Type::Array(elem, n)) => {
                    if len != *n {
                        return Err(pos.error(format!("expected array of length {n}, got {len}")));
                    }
                    (Some(elem.as_ref()), false)
                }
                _ => (None, false),
            };
            let mut elem_ty = expected_elem.cloned();
            let mut values = Vec::with_capacity(len);
            for elem in elements {
                let (ty, text) = lower_expected(elem, vars, functions, expected_elem)?;
                if let Some(known) = &elem_ty {
                    require(&ty, known, elem.pos)?;
                } else {
                    elem_ty = Some(ty);
                }
                values.push(text);
            }
            let elem_ty = Box::new(elem_ty.ok_or_else(|| {
                pos.error("strict AOT requires an element type for an empty array literal")
            })?);
            let list = values.join(", ");
            if dynamic {
                let constructor = if len == 0 {
                    format!("DynArray::<{}>", rust_type(&elem_ty, pos)?)
                } else {
                    "DynArray".into()
                };
                (
                    Type::DynArray(elem_ty),
                    format!("{constructor}::new(vec![{list}])"),
                )
            } else {
                let constructor = if len == 0 {
                    format!("Array::<{}, 0>", rust_type(&elem_ty, pos)?)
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
            let (target_ty, target_str) = sub(target)?;
            let (idx_ty, idx_str) = sub(idx)?;
            require(&idx_ty, &Type::I32, idx.pos)?;
            match target_ty {
                Type::Array(elem_ty, _) | Type::DynArray(elem_ty) => (
                    *elem_ty,
                    format!("({target_str}).get({idx_str}, \"{pos}\")"),
                ),
                Type::String => (
                    Type::String,
                    format!("str_index(&({target_str}), {idx_str}, \"{pos}\")"),
                ),
                _ => return Err(target.pos.error("cannot index non-array in strict AOT")),
            }
        }
        Expression::Property(target, prop) => {
            let (target_ty, target_str) = sub(target)?;
            if prop == "length" {
                match target_ty {
                    Type::Array(..) | Type::DynArray(_) => {
                        (Type::I32, format!("({target_str}).length(\"{pos}\")"))
                    }
                    Type::String => (Type::I32, format!("str_len(&({target_str}), \"{pos}\")")),
                    _ => {
                        return Err(target.pos.error(
                            "property 'length' only supported on arrays and strings in strict AOT",
                        ));
                    }
                }
            } else {
                return Err(pos.error(format!("property '{prop}' not found in strict AOT")));
            }
        }
        Expression::MethodCall {
            target,
            method,
            args,
        } => {
            let (target_ty, target_str) = sub(target)?;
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
                                format!("str_slice(&({target_str}), {start}, {end}, \"{pos}\")"),
                            )
                        }
                        StringMethod::IndexOf => {
                            let needle = arg(0, &Type::String)?;
                            (
                                Type::I32,
                                format!("str_index_of(&({target_str}), &({needle}), \"{pos}\")"),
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
                    let arg = &args[0];
                    let (ty, text) = lower_expected(arg, vars, functions, Some(&elem_ty))?;
                    require(&ty, &elem_ty, arg.pos)?;
                    (Type::I32, format!("({target_str}).push({text}, \"{pos}\")"))
                }
                ArrayMethod::Pop => (*elem_ty, format!("({target_str}).pop(\"{pos}\")")),
            }
        }
    })
}

pub fn generate(program: &[Stmt]) -> Result<String> {
    let mut code = String::from(
        r#"
#[derive(Clone)]
struct Array<T, const N: usize>(std::rc::Rc<std::cell::RefCell<[T; N]>>);
impl<T: Clone, const N: usize> Array<T, N> {
    fn new(values: [T; N]) -> Self {
        Self(std::rc::Rc::new(std::cell::RefCell::new(values)))
    }
    fn get(&self, index: i32, pos: &str) -> T {
        self.0.borrow()[check_index(index, N, pos)].clone()
    }
    fn set(&self, index: i32, value: T, pos: &str) {
        self.0.borrow_mut()[check_index(index, N, pos)] = value;
    }
    fn length(&self, pos: &str) -> i32 { check_length(N, pos) }
}
impl<T, const N: usize> PartialEq for Array<T, N> {
    fn eq(&self, other: &Self) -> bool { std::rc::Rc::ptr_eq(&self.0, &other.0) }
}
impl<T: std::fmt::Display, const N: usize> std::fmt::Display for Array<T, N> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        display_array(self.0.borrow().as_slice(), f)
    }
}
#[derive(Clone)]
struct DynArray<T>(std::rc::Rc<std::cell::RefCell<Vec<T>>>);
impl<T: Clone> DynArray<T> {
    fn new(values: Vec<T>) -> Self {
        Self(std::rc::Rc::new(std::cell::RefCell::new(values)))
    }
    fn get(&self, index: i32, pos: &str) -> T {
        let values = self.0.borrow();
        values[check_index(index, values.len(), pos)].clone()
    }
    fn set(&self, index: i32, value: T, pos: &str) {
        let mut values = self.0.borrow_mut();
        let index = check_index(index, values.len(), pos);
        values[index] = value;
    }
    fn length(&self, pos: &str) -> i32 { check_length(self.0.borrow().len(), pos) }
    fn push(&self, value: T, pos: &str) -> i32 {
        let mut values = self.0.borrow_mut();
        let len = values.len().checked_add(1).unwrap_or_else(|| fail(pos, "length out of range"));
        let len = check_length(len, pos);
        values.push(value);
        len
    }
    fn pop(&self, pos: &str) -> T {
        self.0.borrow_mut().pop().unwrap_or_else(|| fail(pos, "cannot pop an empty array"))
    }
}
impl<T> PartialEq for DynArray<T> {
    fn eq(&self, other: &Self) -> bool { std::rc::Rc::ptr_eq(&self.0, &other.0) }
}
impl<T: std::fmt::Display> std::fmt::Display for DynArray<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        display_array(self.0.borrow().as_slice(), f)
    }
}
fn display_array<T: std::fmt::Display>(values: &[T], f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    write!(f, "[")?;
    for (i, value) in values.iter().enumerate() {
        if i > 0 { write!(f, ", ")?; }
        write!(f, "{value}")?;
    }
    write!(f, "]")
}
fn fail(pos: &str, message: &str) -> ! {
    eprintln!("{pos}: {message}");
    std::process::exit(1)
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
    value.unwrap_or_else(|| {
        eprintln!("{pos}: i32 overflow or zero divisor");
        std::process::exit(1)
    })
}
fn check_index(value: i32, len: usize, pos: &str) -> usize {
    if value < 0 || (value as usize) >= len {
        eprintln!("{pos}: index out of bounds");
        std::process::exit(1)
    }
    value as usize
}
fn main()
"#,
    );
    let mut functions = Functions::new();
    for stmt in program {
        if let Statement::Function(name, params, result, _) = &stmt.kind {
            let index = functions.len();
            for param in params {
                rust_type(&param.ty, stmt.pos)?;
            }
            rust_type(result, stmt.pos)?;
            functions.insert(
                name.clone(),
                Signature {
                    index,
                    result: result.clone(),
                    params: params.iter().map(|p| p.ty.clone()).collect(),
                },
            );
        }
    }
    block(&mut code, &functions, None, &[], program, &Type::Dynamic)?;
    Ok(code)
}

fn block(
    code: &mut String,
    functions: &Functions,
    parent: Option<&Scope>,
    params: &[Param],
    body: &[Stmt],
    result: &Type,
) -> Result<()> {
    let mut vars = Scope::new(parent, params, body);
    code.push_str("{\n");
    for stmt in body {
        statement(code, functions, &mut vars, stmt, result)?;
    }
    code.push_str("}\n");
    Ok(())
}

fn statement<'a>(
    code: &mut String,
    functions: &Functions,
    vars: &mut Scope<'a>,
    Stmt { pos, kind }: &'a Stmt,
    result: &Type,
) -> Result<()> {
    match kind {
        Statement::Function(name, params, result, body) => {
            let sig = &functions[name];
            let index = sig.index;
            let mut declarations = Vec::new();
            for (i, param) in params.iter().enumerate() {
                declarations.push(format!("mut v{i}: {}", rust_type(&param.ty, *pos)?));
            }
            let ret = rust_type(result, *pos)?;
            code.push_str(&format!(
                "fn f{index}({}) -> {ret} ",
                declarations.join(",")
            ));
            // Inside function bodies, top-level functions can be called recursively.
            // Variables in parent scope are not captured (parent is None).
            block(code, functions, None, params, body, result)?;
        }
        Statement::Define(param, mutable, expr) => {
            let (ty, text) = lower_expected(expr, vars, functions, Some(&param.ty))?;
            if param.ty != Type::Dynamic {
                require(&ty, &param.ty, *pos)?;
            }
            let index = vars.define(&param.name, ty, *mutable);
            code.push_str(&format!("let mut v{index} = {text};\n"));
        }
        Statement::Assign(name, expr) => {
            let var = vars
                .lookup(name, *pos)?
                .ok_or_else(|| pos.error(format!("unknown variable '{name}'")))?;
            if !var.mutable {
                return Err(pos.error(format!("cannot assign to const '{name}'")));
            }
            let (ty, text) = lower_expected(expr, vars, functions, Some(&var.ty))?;
            require(&ty, &var.ty, *pos)?;
            code.push_str(&format!("v{} = {text};\n", var.index));
        }
        Statement::AssignIndex {
            target,
            index,
            rhs,
            update,
        } => {
            let (target_ty, target_str) = lower(target, vars, functions)?;
            if target_ty == Type::String {
                return Err(pos.error("cannot assign to string index"));
            }
            let (idx_ty, idx_str) = lower(index, vars, functions)?;
            require(&idx_ty, &Type::I32, index.pos)?;
            let (Type::Array(elem_ty, _) | Type::DynArray(elem_ty)) = target_ty else {
                return Err(target.pos.error("cannot index non-array in strict AOT"));
            };
            let value = lower_expected(rhs, vars, functions, Some(&elem_ty))?;
            if let Some(update) = update {
                let (ty, text) = lower_binary(
                    update.op,
                    ((*elem_ty).clone(), "old".into()),
                    value,
                    update.op_pos,
                )?;
                require(&ty, &elem_ty, update.op_pos)?;
                let at = update.index_pos;
                code.push_str(&format!(
                    "{{\nlet target = {target_str};\nlet index = {idx_str};\n\
                         let old = target.get(index, \"{at}\");\nlet value = {text};\n\
                         target.set(index, value, \"{pos}\");\n}}\n"
                ));
            } else {
                let (val_ty, val_str) = value;
                require(&val_ty, &elem_ty, rhs.pos)?;
                code.push_str(&format!(
                    "({target_str}).set({idx_str}, {val_str}, \"{pos}\");\n"
                ));
            }
        }
        Statement::Block(inner) => block(code, functions, Some(vars), &[], inner, result)?,
        Statement::If(test, yes, no) => {
            let (ty, condition) = lower(test, vars, functions)?;
            require(&ty, &Type::Bool, test.pos)?;
            code.push_str(&format!("if {condition} "));
            block(code, functions, Some(vars), &[], yes, result)?;
            if !no.is_empty() {
                code.push_str("else ");
                block(code, functions, Some(vars), &[], no, result)?;
            }
        }
        Statement::While(test, inner) => {
            let (ty, condition) = lower(test, vars, functions)?;
            require(&ty, &Type::Bool, test.pos)?;
            code.push_str(&format!("while {condition} "));
            block(code, functions, Some(vars), &[], inner, result)?;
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
            let mut header = Scope::new(Some(vars), &[], init);
            code.push_str("{\n");
            for stmt in init {
                statement(code, functions, &mut header, stmt, result)?;
            }
            let (ty, condition) = lower(test, &header, functions)?;
            require(&ty, &Type::Bool, test.pos)?;
            if let Some(step) = step {
                // Re-enter the condition after normal completion or continue.
                // Only the first evaluation skips the step; break and return leave the loop.
                code.push_str(
                    "let mut first = true;\nwhile {\nif first { first = false; } else {\n",
                );
                statement(code, functions, &mut header, step, result)?;
                code.push_str(&format!("}}\n{condition}\n}} "));
            } else {
                code.push_str(&format!("while {condition} "));
            }
            block(code, functions, Some(&header), &[], body, result)?;
            code.push_str("}\n");
        }
        Statement::Return(expr) => {
            let (ty, text) = lower_expected(expr, vars, functions, Some(result))?;
            require(&ty, result, expr.pos)?;
            code.push_str(&format!("return {text};\n"));
        }
        Statement::Break => code.push_str("break;\n"),
        Statement::Continue => code.push_str("continue;\n"),
        Statement::Evaluate(expr) => {
            let (_, text) = lower(expr, vars, functions)?;
            code.push_str(&format!("let _ = {text};\n"));
        }
        Statement::Print(args) => {
            let mut formats = Vec::new();
            let mut values = Vec::new();
            for e in args {
                let (_, s) = lower(e, vars, functions)?;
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
