use crate::lexer::{Error, Kind, Pos, Result, Token, lex};
use crate::value::{Type, Value};
use std::collections::HashSet;

pub struct Param {
    pub name: String,
    pub ty: Type,
}

pub struct Stmt {
    pub pos: Pos,
    pub kind: Statement,
}

pub enum Statement {
    Define(Param, bool, Expr), // binding, mutable, initializer
    Assign(String, Expr),
    Function(String, Vec<Param>, Type, Vec<Stmt>),
    Block(Vec<Stmt>),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    While(Expr, Vec<Stmt>),
    Return(Expr),
    Break,
    Continue,
    Print(Vec<Expr>),
    Evaluate(Expr),
}

// A loop may execute zero times. Do not rely on it to return a typed value.
fn returns(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|stmt| match &stmt.kind {
        Statement::Return(_) => true,
        Statement::Block(body) => returns(body),
        Statement::If(_, yes, no) => returns(yes) && returns(no),
        _ => false,
    })
}

pub struct Expr {
    pub pos: Pos,
    pub kind: Expression,
}

pub enum Expression {
    Literal(Value),
    Name(String),
    Unary(&'static str, Box<Expr>),
    Binary(&'static str, Box<Expr>, Box<Expr>),
    Choose(Box<Expr>, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Js,
    Jx,
}

pub fn parse(source: &str, mode: Mode) -> Result<Vec<Stmt>> {
    let tokens = lex(source)?;
    let mut parser = Parser {
        tokens: &tokens,
        last: &tokens[0],
        mode,
        depth: 0,
        stmt_depth: 0,
        loops: 0,
        function_result: None,
    };
    parser.statements(&[], Kind::End)
}

struct Parser<'a> {
    tokens: &'a [Token],
    last: &'a Token,
    mode: Mode,
    depth: usize,
    stmt_depth: usize,
    loops: usize,
    function_result: Option<Type>,
}

impl<'a> Parser<'a> {
    // The lexer always appends an end marker; it is never consumed.
    fn peek(&self) -> &'a Token {
        &self.tokens[0]
    }

    fn bump(&mut self) -> &'a Token {
        let token = self.peek();
        if token.kind != Kind::End {
            self.last = token;
            self.tokens = &self.tokens[1..];
        }
        token
    }

    fn error(&self, message: impl Into<String>) -> Error {
        Error {
            incomplete: self.peek().kind == Kind::End,
            ..self.peek().pos.error(message)
        }
    }

    fn take(&mut self, text: &str) -> bool {
        let found = match &self.peek().kind {
            Kind::Word(s) => s == text,
            Kind::Symbol(s) => *s == text,
            _ => false,
        };
        if found {
            self.bump();
        }
        found
    }

    fn expect(&mut self, text: &str) -> Result<()> {
        if self.take(text) {
            Ok(())
        } else {
            Err(self.error(format!("expected '{text}'")))
        }
    }

    fn name(&mut self) -> Result<String> {
        let Kind::Word(name) = &self.peek().kind else {
            return Err(self.error("expected identifier"));
        };
        if matches!(
            name.as_str(),
            "const"
                | "let"
                | "function"
                | "return"
                | "true"
                | "false"
                | "print"
                | "console"
                | "if"
                | "else"
                | "while"
                | "break"
                | "continue"
                | "undefined"
                | "null"
                | "var"
        ) {
            return Err(self.error(format!("reserved name '{name}'")));
        }
        self.bump();
        Ok(name.clone())
    }

    fn annotation(&mut self) -> Result<Type> {
        if !self.take(":") {
            return Ok(Type::Dynamic);
        }
        if self.mode == Mode::Js {
            return Err(self.error("type annotations require a .jx file"));
        }
        let pos = self.peek().pos;
        let name = self.name()?;
        match name.as_str() {
            "i32" | "int32" => Ok(Type::I32),
            "f64" | "float64" => Ok(Type::Number),
            "bool" => Ok(Type::Bool),
            "string" => Ok(Type::String),
            _ => Err(pos.error(format!("unknown type '{name}'"))),
        }
    }

    fn param(&mut self) -> Result<Param> {
        Ok(Param {
            name: self.name()?,
            ty: self.annotation()?,
        })
    }

    fn statements(&mut self, params: &[Param], end: Kind) -> Result<Vec<Stmt>> {
        let mut body = Vec::new();
        while self.peek().kind != end {
            if self.peek().kind == Kind::End {
                return Err(self.error("expected '}'"));
            }
            if !self.take(";") {
                body.push(self.statement()?);
            }
        }
        // Redeclarations are syntax errors, even in branches that never execute.
        let mut names: HashSet<_> = params.iter().map(|p| &p.name).collect();
        for stmt in &body {
            let name = match &stmt.kind {
                Statement::Define(p, ..) => &p.name,
                Statement::Function(name, ..) => name,
                _ => continue,
            };
            if !names.insert(name) {
                return Err(stmt.pos.error(format!("'{name}' is already defined")));
            }
        }
        Ok(body)
    }

    fn block(&mut self, params: &[Param]) -> Result<Vec<Stmt>> {
        self.expect("{")?;
        let body = self.statements(params, Kind::Symbol("}"))?;
        self.expect("}")?;
        Ok(body)
    }

    fn control_body(&mut self) -> Result<Vec<Stmt>> {
        if self.peek().kind == Kind::Symbol("{") {
            self.block(&[])
        } else if self.take(";") {
            Ok(Vec::new())
        } else if matches!(&self.peek().kind, Kind::Word(s) if s == "let" || s == "const") {
            Err(self.error("use a block for a lexical declaration"))
        } else {
            Ok(vec![self.statement()?])
        }
    }

    fn condition(&mut self) -> Result<Expr> {
        self.expect("(")?;
        let test = self.expr(0)?;
        self.expect(")")?;
        Ok(test)
    }

    fn statement(&mut self) -> Result<Stmt> {
        if self.stmt_depth >= 64 {
            return Err(self.peek().pos.error("statement nesting limit exceeded"));
        }
        self.stmt_depth += 1;
        let stmt = self.parse_statement();
        self.stmt_depth -= 1;
        stmt
    }

    fn parse_statement(&mut self) -> Result<Stmt> {
        let pos = self.peek().pos;
        let kind = if self.take("function") {
            if self.stmt_depth != 1 {
                return Err(pos.error("functions must be declared at the top level"));
            }
            let name = self.name()?;
            self.expect("(")?;
            let mut params: Vec<Param> = Vec::new();
            if !self.take(")") {
                loop {
                    let at = self.peek().pos;
                    let param = self.param()?;
                    if params.iter().any(|p| p.name == param.name) {
                        return Err(at.error(format!("duplicate parameter '{}'", param.name)));
                    }
                    params.push(param);
                    if self.take(")") {
                        break;
                    }
                    self.expect(",")?;
                }
            }
            let result = self.annotation()?;
            self.function_result = Some(result);
            let body = self.block(&params)?;
            self.function_result = None;
            if result != Type::Dynamic && !returns(&body) {
                return Err(pos.error("typed function must return on all paths"));
            }
            Statement::Function(name, params, result, body)
        } else if self.peek().kind == Kind::Symbol("{") {
            Statement::Block(self.block(&[])?)
        } else if self.take("if") {
            let test = self.condition()?;
            let yes = self.control_body()?;
            let no = if self.take("else") {
                self.control_body()?
            } else {
                Vec::new()
            };
            Statement::If(test, yes, no)
        } else if self.take("while") {
            let test = self.condition()?;
            self.loops += 1;
            let body = self.control_body()?;
            self.loops -= 1;
            Statement::While(test, body)
        } else if self.take("return") {
            let Some(result) = self.function_result else {
                return Err(pos.error("return outside a function"));
            };
            let value = if matches!(self.peek().kind, Kind::Symbol(";" | "}")) {
                if result != Type::Dynamic {
                    return Err(pos.error("typed function must return a value"));
                }
                Expr {
                    pos,
                    kind: Expression::Literal(Value::Undefined),
                }
            } else {
                if pos.line != self.peek().pos.line {
                    return Err(pos.error("return needs an expression on the same line"));
                }
                self.expr(0)?
            };
            Statement::Return(value)
        } else if self.take("break") || self.take("continue") {
            if self.loops == 0 {
                return Err(pos.error("break or continue outside a loop"));
            }
            if matches!(&self.last.kind, Kind::Word(s) if s == "break") {
                Statement::Break
            } else {
                Statement::Continue
            }
        } else if self.take("let") || self.take("const") {
            let mutable = matches!(&self.last.kind, Kind::Word(s) if s == "let");
            let var = self.param()?;
            self.expect("=")?;
            Statement::Define(var, mutable, self.expr(0)?)
        } else if self.take("print") || self.take("console") {
            if matches!(&self.last.kind, Kind::Word(s) if s == "console") {
                self.expect(".")?;
                self.expect("log")?;
            }
            self.expect("(")?;
            Statement::Print(self.args()?)
        } else if matches!(self.peek().kind, Kind::Word(_))
            && let Kind::Symbol(op @ ("=" | "+=" | "-=" | "*=" | "/=" | "%=")) = self.tokens[1].kind
        {
            let name = self.name()?;
            let at = self.bump().pos;
            let mut value = self.expr(0)?;
            if op != "=" {
                // Only identifiers are assignable, so reading the target has no side effects.
                let lhs = Expr {
                    pos,
                    kind: Expression::Name(name.clone()),
                };
                value = Expr {
                    pos: at,
                    kind: Expression::Binary(&op[..1], Box::new(lhs), Box::new(value)),
                };
            }
            Statement::Assign(name, value)
        } else {
            Statement::Evaluate(self.expr(0)?)
        };
        if !matches!(
            kind,
            Statement::Function(..)
                | Statement::Block(_)
                | Statement::If(..)
                | Statement::While(..)
        ) && !self.take(";")
            && !matches!(self.peek().kind, Kind::End | Kind::Symbol("}"))
            && self.peek().pos.line == self.last.pos.line
        {
            return Err(self.error("expected ';' or newline"));
        }
        Ok(Stmt { pos, kind })
    }

    fn args(&mut self) -> Result<Vec<Expr>> {
        let mut args = Vec::new();
        if !self.take(")") {
            loop {
                args.push(self.expr(0)?);
                if self.take(")") {
                    break;
                }
                self.expect(",")?;
            }
        }
        Ok(args)
    }

    fn literal(&self, s: &str, pos: Pos) -> Result<Value> {
        if self.mode == Mode::Jx && !s.contains(['.', 'e']) {
            return s
                .parse()
                .map(Value::Int)
                .map_err(|_| pos.error("integer literal outside MVP i32 range"));
        }
        s.parse()
            .map(Value::Number)
            .map_err(|_| pos.error("invalid number"))
    }

    fn expr(&mut self, precedence: u8) -> Result<Expr> {
        if self.depth >= 64 {
            return Err(self.peek().pos.error("expression nesting limit exceeded"));
        }
        self.depth += 1;
        let initial = self.tokens.len();
        let pos = self.peek().pos;
        let mut lhs = match &self.peek().kind {
            Kind::Number(s) => {
                self.bump();
                Expression::Literal(self.literal(s, pos)?)
            }
            Kind::Text(s) => {
                self.bump();
                Expression::Literal(Value::Text(s.as_str().into()))
            }
            Kind::Word(s) if s == "undefined" => {
                self.bump();
                Expression::Literal(Value::Undefined)
            }
            Kind::Word(s) if s == "true" || s == "false" => {
                self.bump();
                Expression::Literal(Value::Bool(s == "true"))
            }
            Kind::Word(_) => {
                let name = self.name()?;
                if self.take("(") {
                    Expression::Call(name, self.args()?)
                } else {
                    Expression::Name(name)
                }
            }
            Kind::Symbol(op @ ("-" | "!")) => {
                self.bump();
                // Parse the sign with the literal so i32::MIN never needs a
                // positive intermediate that cannot be represented as i32.
                if *op == "-"
                    && let Kind::Number(s) = &self.peek().kind
                {
                    self.bump();
                    Expression::Literal(self.literal(&format!("-{s}"), pos)?)
                } else {
                    Expression::Unary(op, Box::new(self.expr(6)?))
                }
            }
            Kind::Symbol("(") => {
                self.bump();
                let grouped = self.expr(0)?;
                self.expect(")")?;
                grouped.kind
            }
            _ => return Err(self.error("expected expression")),
        };
        let mut at = pos;
        while let Kind::Symbol(op) = self.peek().kind {
            let level = match op {
                "===" | "!==" => 1,
                ">" | "<" | ">=" | "<=" => 2,
                "+" | "-" => 3,
                "*" | "/" | "%" => 4,
                _ => break,
            };
            if level < precedence {
                break;
            }
            // Bound left-nested trees as well as recursive parser calls.
            if initial - self.tokens.len() > 512 {
                return Err(pos.error("expression too long"));
            }
            let left = Expr { pos: at, kind: lhs };
            at = self.bump().pos;
            lhs = Expression::Binary(op, Box::new(left), Box::new(self.expr(level + 1)?));
        }
        let mut expr = Expr { pos: at, kind: lhs };
        if precedence == 0 && self.take("?") {
            let yes = self.expr(0)?;
            self.expect(":")?;
            let no = self.expr(0)?;
            expr = Expr {
                pos,
                kind: Expression::Choose(Box::new(expr), Box::new(yes), Box::new(no)),
            };
        }
        self.depth -= 1;
        Ok(expr)
    }
}
