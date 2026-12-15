//! Strict MVP backend: emit typed Rust and use the host Rust
//! toolchain to produce a Linux/musl ELF. No JX source or VM in the output.
use crate::lexer::{Pos, Result};
use crate::scope::Scope;
use crate::syntax::{Expr, Expression, Param, Statement, Stmt};
use crate::value::{Type, Value};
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
        Type::String => Ok("&'static str".to_string()),
        Type::Array(elem, len) => {
            let inner = rust_type(elem, pos)?;
            Ok(format!("Array<{inner}, {len}>"))
        }
        _ => Err(pos.error("strict AOT requires an i32, bool, string or fixed array signature")),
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

// Never splice user identifiers, unvalidated operators or unescaped strings into Rust.
fn lower(expr: &Expr, vars: &Scope, functions: &Functions) -> Result<(Type, String)> {
    let pos = expr.pos;
    let sub = |e: &Expr| lower(e, vars, functions);
    Ok(match &expr.kind {
        Expression::Literal(v) => match v {
            Value::Undefined => return Err(pos.error("strict AOT does not support undefined")),
            Value::Int(n) => (Type::I32, format!("({n}i32)")),
            Value::Bool(b) => (Type::Bool, b.to_string()),
            Value::Text(s) => (Type::String, format!("{s:?}")),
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
            let (ty, a) = sub(yes)?;
            let (other, b) = sub(no)?;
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
                let (actual, text) = sub(arg)?;
                require(&actual, expected, arg.pos)?;
                values.push(text);
            }
            (
                f.result.clone(),
                format!("f{}({})", f.index, values.join(",")),
            )
        }
        Expression::Array(elements) => {
            if elements.is_empty() {
                return Err(pos.error("strict AOT requires non-empty array literal"));
            }
            let mut values = Vec::new();
            let (first_ty, first_s) = sub(&elements[0])?;
            values.push(first_s);
            for elem in &elements[1..] {
                let (ty, s) = sub(elem)?;
                require(&ty, &first_ty, elem.pos)?;
                values.push(s);
            }
            let len = elements.len();
            let arr_ty = Type::Array(Box::new(first_ty), len);
            (arr_ty, format!("Array::new([{}])", values.join(", ")))
        }
        Expression::Index(target, idx) => {
            let (target_ty, target_str) = sub(target)?;
            let (idx_ty, idx_str) = sub(idx)?;
            require(&idx_ty, &Type::I32, idx.pos)?;
            match target_ty {
                Type::Array(elem_ty, _) => (
                    *elem_ty,
                    format!("({target_str}).get({idx_str}, \"{pos}\")"),
                ),
                _ => return Err(target.pos.error("cannot index non-array in strict AOT")),
            }
        }
        Expression::Property(target, prop) => {
            let (target_ty, target_str) = sub(target)?;
            if prop == "length" {
                match target_ty {
                    Type::Array(_, len) => {
                        (Type::I32, format!("{{ let _ = {target_str}; {len}i32 }}"))
                    }
                    _ => {
                        return Err(target
                            .pos
                            .error("property 'length' only supported on arrays in strict AOT"));
                    }
                }
            } else {
                return Err(pos.error(format!("property '{prop}' not found in strict AOT")));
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
}
impl<T, const N: usize> PartialEq for Array<T, N> {
    fn eq(&self, other: &Self) -> bool { std::rc::Rc::ptr_eq(&self.0, &other.0) }
}
impl<T: std::fmt::Display, const N: usize> std::fmt::Display for Array<T, N> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[")?;
        for (i, value) in self.0.borrow().iter().enumerate() {
            if i > 0 { write!(f, ", ")?; }
            write!(f, "{value}")?;
        }
        write!(f, "]")
    }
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
    block(&mut code, &functions, None, &[], program, Type::Dynamic)?;
    Ok(code)
}

fn block(
    code: &mut String,
    functions: &Functions,
    parent: Option<&Scope>,
    params: &[Param],
    body: &[Stmt],
    result: Type,
) -> Result<()> {
    let mut vars = Scope::new(parent, params, body);
    code.push_str("{\n");
    for Stmt { pos, kind } in body {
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
                block(code, functions, None, params, body, result.clone())?;
            }
            Statement::Define(param, mutable, expr) => {
                let (ty, text) = lower(expr, &vars, functions)?;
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
                let (ty, text) = lower(expr, &vars, functions)?;
                require(&ty, &var.ty, *pos)?;
                code.push_str(&format!("v{} = {text};\n", var.index));
            }
            Statement::AssignIndex {
                target,
                index,
                rhs,
                update,
            } => {
                let (target_ty, target_str) = lower(target, &vars, functions)?;
                let (idx_ty, idx_str) = lower(index, &vars, functions)?;
                require(&idx_ty, &Type::I32, index.pos)?;
                let Type::Array(elem_ty, _) = target_ty else {
                    return Err(target.pos.error("cannot index non-array in strict AOT"));
                };
                let value = lower(rhs, &vars, functions)?;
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
            Statement::Block(inner) => {
                block(code, functions, Some(&vars), &[], inner, result.clone())?
            }
            Statement::If(test, yes, no) => {
                let (ty, condition) = lower(test, &vars, functions)?;
                require(&ty, &Type::Bool, test.pos)?;
                code.push_str(&format!("if {condition} "));
                block(code, functions, Some(&vars), &[], yes, result.clone())?;
                if !no.is_empty() {
                    code.push_str("else ");
                    block(code, functions, Some(&vars), &[], no, result.clone())?;
                }
            }
            Statement::While(test, inner) => {
                let (ty, condition) = lower(test, &vars, functions)?;
                require(&ty, &Type::Bool, test.pos)?;
                code.push_str(&format!("while {condition} "));
                block(code, functions, Some(&vars), &[], inner, result.clone())?;
            }
            Statement::Return(expr) => {
                let (ty, text) = lower(expr, &vars, functions)?;
                require(&ty, &result, expr.pos)?;
                code.push_str(&format!("return {text};\n"));
            }
            Statement::Break => code.push_str("break;\n"),
            Statement::Continue => code.push_str("continue;\n"),
            Statement::Evaluate(expr) => {
                let (_, text) = lower(expr, &vars, functions)?;
                code.push_str(&format!("let _ = {text};\n"));
            }
            Statement::Print(args) => {
                let mut formats = Vec::new();
                let mut values = Vec::new();
                for e in args {
                    let (_, s) = lower(e, &vars, functions)?;
                    formats.push("{}");
                    values.push(s);
                }
                let format = formats.join(" ");
                code.push_str(&format!("println!(\"{format}\", {});\n", values.join(",")));
            }
        }
    }
    code.push_str("}\n");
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
