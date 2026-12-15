//! Strict MVP backend: emit typed Rust expressions and use the host Rust
//! toolchain to produce a Linux/musl ELF. No JX source or VM in the output.
use crate::lexer::{Pos, Result};
use crate::syntax::{Expr, Expression, Statement, Stmt};
use crate::value::{Type, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::{self, Command, Stdio};

struct Variable {
    index: usize,
    ty: Type,
    mutable: bool,
}

struct Signature {
    index: usize,
    params: Vec<Type>,
    result: Type,
}

type Variables = HashMap<String, Variable>;
type Functions = HashMap<String, Signature>;

fn rust_type(ty: Type, pos: Pos) -> Result<&'static str> {
    match ty {
        Type::I32 => Ok("i32"),
        Type::Bool => Ok("bool"),
        Type::String => Ok("&'static str"),
        _ => Err(pos.error("strict AOT requires an i32, bool or string signature")),
    }
}

fn require(actual: Type, expected: Type, pos: Pos) -> Result<()> {
    if actual != expected {
        return Err(pos.error(format!("strict AOT expected {expected:?}, got {actual:?}")));
    }
    Ok(())
}

// Never splice user identifiers, operators or unescaped strings into Rust.
fn lower(expr: &Expr, vars: &Variables, functions: &Functions) -> Result<(Type, String)> {
    let pos = expr.pos;
    let sub = |e: &Expr| lower(e, vars, functions);
    Ok(match &expr.kind {
        Expression::Literal(v) => match v {
            Value::Int(n) => (Type::I32, format!("({n}i32)")),
            Value::Bool(b) => (Type::Bool, b.to_string()),
            Value::Text(s) => (Type::String, format!("{s:?}")),
            Value::Number(_) => {
                return Err(pos.error("strict AOT supports only i32 numeric literals"));
            }
        },
        Expression::Name(name) => {
            let v = vars.get(name).ok_or_else(|| {
                pos.error(format!(
                    "unknown or captured variable '{name}' in strict AOT"
                ))
            })?;
            (v.ty, format!("v{}", v.index))
        }
        Expression::Unary(op, e) => {
            let (ty, value) = sub(e)?;
            if *op == "!" {
                require(ty, Type::Bool, pos)?;
                (ty, format!("(!{value})"))
            } else {
                require(ty, Type::I32, pos)?;
                (ty, format!("check({value}.checked_neg(), \"{pos}\")"))
            }
        }
        Expression::Binary(op, lhs, rhs) => {
            let (ty, a) = sub(lhs)?;
            let (other, b) = sub(rhs)?;
            require(other, ty, pos)?;
            match *op {
                "===" => (Type::Bool, format!("({a} == {b})")),
                "!==" => (Type::Bool, format!("({a} != {b})")),
                "<" | ">" | "<=" | ">=" => {
                    require(ty, Type::I32, pos)?;
                    (Type::Bool, format!("({a} {op} {b})"))
                }
                _ => {
                    require(ty, Type::I32, pos)?;
                    let method = match *op {
                        "+" => "checked_add",
                        "-" => "checked_sub",
                        "*" => "checked_mul",
                        "%" => "checked_rem",
                        _ => {
                            return Err(
                                pos.error(format!("unsupported strict AOT operator '{op}'"))
                            );
                        }
                    };
                    (ty, format!("check({a}.{method}({b}), \"{pos}\")"))
                }
            }
        }
        Expression::Choose(test, yes, no) => {
            let (cond, test) = sub(test)?;
            require(cond, Type::Bool, pos)?;
            let (ty, a) = sub(yes)?;
            let (other, b) = sub(no)?;
            require(other, ty, pos)?;
            (ty, format!("(if {test} {{ {a} }} else {{ {b} }})"))
        }
        Expression::Call(name, args) => {
            if vars.contains_key(name) {
                return Err(pos.error(format!("'{name}' is not callable")));
            }
            let f = functions.get(name).ok_or_else(|| {
                pos.error(format!(
                    "strict AOT requires an earlier non-recursive definition of '{name}'"
                ))
            })?;
            if args.len() != f.params.len() {
                return Err(pos.error(format!("wrong number of arguments for '{name}'")));
            }
            let mut values = Vec::new();
            for (arg, expected) in args.iter().zip(&f.params) {
                let (actual, text) = sub(arg)?;
                require(actual, *expected, arg.pos)?;
                values.push(text);
            }
            (f.result, format!("f{}({})", f.index, values.join(",")))
        }
    })
}

pub fn generate(program: &[Stmt]) -> Result<String> {
    let mut functions = Functions::new();
    let mut vars = Variables::new();
    let mut code = String::from(
        r#"
fn check(value: Option<i32>, pos: &str) -> i32 {
    value.unwrap_or_else(|| {
        eprintln!("{pos}: i32 overflow or zero divisor");
        std::process::exit(1)
    })
}
fn main() {
"#,
    );
    for Stmt { pos, kind } in program {
        let check_name = |name: &str| {
            if vars.contains_key(name) || functions.contains_key(name) {
                return Err(pos.error(format!("'{name}' is already defined")));
            }
            Ok(())
        };
        match kind {
            Statement::Function(name, params, result, body) => {
                check_name(name)?;
                let index = functions.len();
                let mut locals = Variables::new();
                let mut declarations = Vec::new();
                for (i, param) in params.iter().enumerate() {
                    let ty = param.ty;
                    declarations.push(format!("v{i}: {}", rust_type(ty, *pos)?));
                    locals.insert(
                        param.name.clone(),
                        Variable {
                            index: i,
                            ty,
                            mutable: false,
                        },
                    );
                }
                let ret = rust_type(*result, *pos)?;
                let (ty, text) = lower(body, &locals, &functions)?;
                require(ty, *result, body.pos)?;
                code.push_str(&format!(
                    "fn f{index}({}) -> {ret} {{ {text} }}\n",
                    declarations.join(",")
                ));
                functions.insert(
                    name.clone(),
                    Signature {
                        index,
                        result: *result,
                        params: params.iter().map(|p| p.ty).collect(),
                    },
                );
            }
            Statement::Define(param, mutable, expr) => {
                check_name(&param.name)?;
                let (ty, text) = lower(expr, &vars, &functions)?;
                if param.ty != Type::Dynamic {
                    require(ty, param.ty, *pos)?;
                }
                let index = vars.len();
                code.push_str(&format!("let mut v{index} = {text};\n"));
                vars.insert(
                    param.name.clone(),
                    Variable {
                        index,
                        ty,
                        mutable: *mutable,
                    },
                );
            }
            Statement::Assign(name, expr) => {
                let var = vars
                    .get(name)
                    .ok_or_else(|| pos.error(format!("unknown variable '{name}'")))?;
                if !var.mutable {
                    return Err(pos.error(format!("cannot assign to const '{name}'")));
                }
                let (ty, text) = lower(expr, &vars, &functions)?;
                require(ty, var.ty, *pos)?;
                code.push_str(&format!("v{} = {text};\n", var.index));
            }
            Statement::Evaluate(expr) => {
                let (_, text) = lower(expr, &vars, &functions)?;
                code.push_str(&format!("let _ = {text};\n"));
            }
            Statement::Print(args) => {
                let values = args
                    .iter()
                    .map(|e| lower(e, &vars, &functions).map(|(_, s)| s))
                    .collect::<Result<Vec<_>>>()?;
                let format = vec!["{}"; values.len()].join(" ");
                code.push_str(&format!("println!(\"{format}\", {});\n", values.join(",")));
            }
        }
    }
    code.push_str("}\n");
    Ok(code)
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
