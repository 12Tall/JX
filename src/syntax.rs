use crate::lexer::{Error, Kind, Pos, Result, Token, lex};
use crate::value::{Type, Value};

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
    Function(String, Vec<Param>, Type, Expr),
    Print(Vec<Expr>),
    Evaluate(Expr),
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
    };
    let mut program = Vec::new();
    while parser.peek().kind != Kind::End {
        if !parser.take(";") {
            program.push(parser.statement()?);
        }
    }
    Ok(program)
}

struct Parser<'a> {
    tokens: &'a [Token],
    last: &'a Token,
    mode: Mode,
    depth: usize,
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

    fn statement(&mut self) -> Result<Stmt> {
        let pos = self.peek().pos;
        let kind = if self.take("function") {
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
            self.expect("{")?;
            self.expect("return")?;
            if self.last.pos.line != self.peek().pos.line {
                return Err(self
                    .last
                    .pos
                    .error("return needs an expression on the same line"));
            }
            let body = self.expr(0)?;
            self.take(";");
            self.expect("}")?;
            return Ok(Stmt {
                pos,
                kind: Statement::Function(name, params, result, body),
            });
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
            && self.tokens[1].kind == Kind::Symbol("=")
        {
            let name = self.name()?;
            self.expect("=")?;
            Statement::Assign(name, self.expr(0)?)
        } else {
            Statement::Evaluate(self.expr(0)?)
        };
        if !self.take(";")
            && self.peek().kind != Kind::End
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
