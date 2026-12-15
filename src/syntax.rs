use crate::lexer::{Error, Kind, Pos, Result, Token, lex};
use crate::value::{Type, Value};
use std::collections::HashSet;

const NESTING_LIMIT: usize = 64;

pub struct Param {
    pub name: String,
    pub ty: Type,
}

pub struct Stmt {
    pub pos: Pos,
    pub kind: Statement,
}

pub struct IndexUpdate {
    pub op: &'static str,
    pub op_pos: Pos,
    pub index_pos: Pos,
}

pub enum Statement {
    Define(Param, bool, Expr), // binding, mutable, initializer
    Assign(String, Expr),
    AssignIndex {
        target: Box<Expr>,
        index: Box<Expr>,
        rhs: Expr,
        update: Option<IndexUpdate>,
    },
    Function(String, Vec<Param>, Type, Vec<Stmt>),
    Block(Vec<Stmt>),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    While(Expr, Vec<Stmt>),
    For {
        init: Option<Box<Stmt>>,
        test: Expr,
        step: Option<Box<Stmt>>,
        body: Vec<Stmt>,
    },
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
        Statement::While(..) | Statement::For { .. } => false,
        _ => false,
    })
}

#[derive(Clone)]
pub struct Expr {
    pub pos: Pos,
    pub kind: Expression,
}

#[derive(Clone)]
pub enum Expression {
    Literal(Value),
    Name(String),
    Unary(&'static str, Box<Expr>),
    Binary(&'static str, Box<Expr>, Box<Expr>),
    Choose(Box<Expr>, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
    Array(Vec<Expr>),
    Index(Box<Expr>, Box<Expr>),
    Property(Box<Expr>, String),
    MethodCall {
        target: Box<Expr>,
        method: String,
        args: Vec<Expr>,
    },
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
                | "for"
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

    fn parse_type(&mut self, depth: usize) -> Result<(Type, usize)> {
        let pos = self.peek().pos;
        if depth >= NESTING_LIMIT {
            return Err(pos.error("type nesting limit exceeded"));
        }
        let (mut ty, mut height) = if self.take("[") {
            let (elem_ty, height) = self.parse_type(depth + 1)?;
            self.expect(";")?;
            let len_pos = self.peek().pos;
            let Kind::Number(s) = &self.peek().kind else {
                return Err(len_pos.error("expected array length integer"));
            };
            let len: usize = s
                .parse()
                .map_err(|_| len_pos.error("invalid array length"))?;
            self.bump();
            self.expect("]")?;
            (Type::Array(Box::new(elem_ty), len), height + 1)
        } else {
            let name = self.name()?;
            let ty = match name.as_str() {
                "i32" | "int32" => Type::I32,
                "f64" | "float64" => Type::Number,
                "bool" => Type::Bool,
                "string" => Type::String,
                _ => return Err(pos.error(format!("unknown type '{name}'"))),
            };
            (ty, 1)
        };
        while self.take("[") {
            // A suffix wraps the entire type, including any nested fixed array.
            if depth + height >= NESTING_LIMIT {
                return Err(self.last.pos.error("type nesting limit exceeded"));
            }
            self.expect("]")?;
            ty = Type::DynArray(Box::new(ty));
            height += 1;
        }
        Ok((ty, height))
    }

    fn annotation(&mut self) -> Result<Type> {
        if !self.take(":") {
            return Ok(Type::Dynamic);
        }
        if self.mode == Mode::Js {
            return Err(self.error("type annotations require a .jx file"));
        }
        self.parse_type(0).map(|(ty, _)| ty)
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
        if self.stmt_depth >= NESTING_LIMIT {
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
            self.function_result = Some(result.clone());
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
        } else if self.take("for") {
            self.expect("(")?;
            let init = if self.take(";") {
                None
            } else {
                let pos = self.peek().pos;
                let kind = if self.take("let") || self.take("const") {
                    self.declaration()?
                } else {
                    self.expression_statement()?
                };
                self.expect(";")?;
                Some(Box::new(Stmt { pos, kind }))
            };
            let test = if self.take(";") {
                Expr {
                    pos,
                    kind: Expression::Literal(Value::Bool(true)),
                }
            } else {
                let test = self.expr(0)?;
                self.expect(";")?;
                test
            };
            let step = if self.take(")") {
                None
            } else {
                let pos = self.peek().pos;
                let kind = self.expression_statement()?;
                self.expect(")")?;
                Some(Box::new(Stmt { pos, kind }))
            };
            self.loops += 1;
            let body = self.control_body()?;
            self.loops -= 1;
            Statement::For {
                init,
                test,
                step,
                body,
            }
        } else if self.take("return") {
            let Some(ref result) = self.function_result else {
                return Err(pos.error("return outside a function"));
            };
            let value = if matches!(self.peek().kind, Kind::Symbol(";" | "}")) {
                if *result != Type::Dynamic {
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
            self.declaration()?
        } else {
            self.expression_statement()?
        };
        if !matches!(
            kind,
            Statement::Function(..)
                | Statement::Block(_)
                | Statement::If(..)
                | Statement::While(..)
                | Statement::For { .. }
        ) && !self.take(";")
            && !matches!(self.peek().kind, Kind::End | Kind::Symbol("}"))
            && self.peek().pos.line == self.last.pos.line
        {
            return Err(self.error("expected ';' or newline"));
        }
        Ok(Stmt { pos, kind })
    }

    fn declaration(&mut self) -> Result<Statement> {
        let mutable = matches!(&self.last.kind, Kind::Word(s) if s == "let");
        let var = self.param()?;
        self.expect("=")?;
        Ok(Statement::Define(var, mutable, self.expr(0)?))
    }

    fn expression_statement(&mut self) -> Result<Statement> {
        Ok(if self.take("print") || self.take("console") {
            if matches!(&self.last.kind, Kind::Word(s) if s == "console") {
                self.expect(".")?;
                self.expect("log")?;
            }
            self.expect("(")?;
            Statement::Print(self.args()?.0)
        } else {
            let expr = self.expr(0)?;
            if let Kind::Symbol(op @ ("=" | "+=" | "-=" | "*=" | "/=" | "%=")) = self.peek().kind {
                let at = self.bump().pos;
                let rhs = self.expr(0)?;
                let binary = (op != "=").then(|| &op[..1]);
                match expr.kind {
                    Expression::Name(name) => {
                        let value = if let Some(op) = binary {
                            Expr {
                                pos: at,
                                kind: Expression::Binary(
                                    op,
                                    Box::new(Expr {
                                        pos: expr.pos,
                                        kind: Expression::Name(name.clone()),
                                    }),
                                    Box::new(rhs),
                                ),
                            }
                        } else {
                            rhs
                        };
                        Statement::Assign(name, value)
                    }
                    Expression::Index(target, index) => Statement::AssignIndex {
                        target,
                        index,
                        rhs,
                        update: binary.map(|op| IndexUpdate {
                            op,
                            op_pos: at,
                            index_pos: expr.pos,
                        }),
                    },
                    _ => return Err(expr.pos.error("invalid assignment target")),
                }
            } else {
                Statement::Evaluate(expr)
            }
        })
    }

    fn args(&mut self) -> Result<(Vec<Expr>, usize)> {
        let mut args = Vec::new();
        let mut height = 0;
        if !self.take(")") {
            loop {
                let (arg, arg_height) = self.expr_with_height(0)?;
                args.push(arg);
                height = height.max(arg_height);
                if self.take(")") {
                    break;
                }
                self.expect(",")?;
            }
        }
        Ok((args, height))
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
        self.expr_with_height(precedence).map(|(expr, _)| expr)
    }

    fn expr_with_height(&mut self, precedence: u8) -> Result<(Expr, usize)> {
        if self.depth >= NESTING_LIMIT {
            return Err(self.peek().pos.error("expression nesting limit exceeded"));
        }
        self.depth += 1;
        let expr = self.parse_expr(precedence);
        self.depth -= 1;
        expr
    }

    // Bound AST height as well as parser recursion: postfix operators wrap the
    // previous node without recursing, and grouping must not reset the budget.
    fn nest_expr(pos: Pos, child_height: usize) -> Result<usize> {
        if child_height >= NESTING_LIMIT {
            return Err(pos.error("expression nesting limit exceeded"));
        }
        Ok(child_height + 1)
    }

    fn parse_expr(&mut self, precedence: u8) -> Result<(Expr, usize)> {
        let initial = self.tokens.len();
        let pos = self.peek().pos;
        let mut height = 1;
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
                    let (args, args_height) = self.args()?;
                    height = Self::nest_expr(pos, args_height)?;
                    Expression::Call(name, args)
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
                    let (operand, operand_height) = self.expr_with_height(6)?;
                    height = Self::nest_expr(pos, operand_height)?;
                    Expression::Unary(op, Box::new(operand))
                }
            }
            Kind::Symbol("(") => {
                self.bump();
                let (grouped, grouped_height) = self.expr_with_height(0)?;
                self.expect(")")?;
                height = grouped_height;
                grouped.kind
            }
            Kind::Symbol("[") => {
                self.bump();
                let mut elements = Vec::new();
                let mut element_height = 0;
                if !self.take("]") {
                    loop {
                        let (element, h) = self.expr_with_height(0)?;
                        element_height = element_height.max(h);
                        elements.push(element);
                        if self.take("]") {
                            break;
                        }
                        self.expect(",")?;
                    }
                }
                height = Self::nest_expr(pos, element_height)?;
                Expression::Array(elements)
            }
            _ => return Err(self.error("expected expression")),
        };
        let mut at = pos;
        let mut current = Expr { pos: at, kind: lhs };
        loop {
            let suffix_pos = self.peek().pos;
            if self.take("[") {
                let (index, index_height) = self.expr_with_height(0)?;
                self.expect("]")?;
                height = Self::nest_expr(suffix_pos, height.max(index_height))?;
                let idx_pos = self.last.pos;
                current = Expr {
                    pos: idx_pos,
                    kind: Expression::Index(Box::new(current), Box::new(index)),
                };
            } else if self.take(".") {
                let name = self.name()?;
                let member_pos = self.last.pos;
                let kind = if self.take("(") {
                    let (args, args_height) = self.args()?;
                    height = Self::nest_expr(member_pos, height.max(args_height))?;
                    Expression::MethodCall {
                        target: Box::new(current),
                        method: name,
                        args,
                    }
                } else {
                    height = Self::nest_expr(suffix_pos, height)?;
                    Expression::Property(Box::new(current), name)
                };
                current = Expr {
                    pos: member_pos,
                    kind,
                };
            } else {
                break;
            }
        }
        lhs = current.kind;
        at = current.pos;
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
            // Preserve the token budget for infix expressions.
            if initial - self.tokens.len() > 512 {
                return Err(pos.error("expression too long"));
            }
            let left = Expr { pos: at, kind: lhs };
            at = self.bump().pos;
            let (right, right_height) = self.expr_with_height(level + 1)?;
            height = Self::nest_expr(at, height.max(right_height))?;
            lhs = Expression::Binary(op, Box::new(left), Box::new(right));
        }
        let mut expr = Expr { pos: at, kind: lhs };
        if precedence == 0 && self.take("?") {
            let (yes, yes_height) = self.expr_with_height(0)?;
            self.expect(":")?;
            let (no, no_height) = self.expr_with_height(0)?;
            height = Self::nest_expr(pos, height.max(yes_height).max(no_height))?;
            expr = Expr {
                pos,
                kind: Expression::Choose(Box::new(expr), Box::new(yes), Box::new(no)),
            };
        }
        Ok((expr, height))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn array_definition(depth: usize) -> String {
        format!(
            "let a: {}i32{} = 0;",
            "[".repeat(depth),
            "; 1]".repeat(depth)
        )
    }

    fn assert_nesting_error(source: &str, message: &str) {
        let error = parse(source, Mode::Jx)
            .err()
            .expect("expected nesting error");
        assert_eq!(error.message, message);
        assert!(!error.incomplete);
    }

    #[test]
    fn bounds_array_type_nesting() {
        parse(&array_definition(10), Mode::Jx).unwrap();
        parse(&format!("let a: i32{} = [];", "[]".repeat(63)), Mode::Jx).unwrap();
        parse(
            &format!(
                "let a: [i32{}; 0]{} = [];",
                "[]".repeat(31),
                "[]".repeat(31)
            ),
            Mode::Jx,
        )
        .unwrap();
        for source in [
            array_definition(10_000),
            format!("let a: i32{} = [];", "[]".repeat(10_000)),
            format!(
                "let a: [i32{}; 0]{} = [];",
                "[]".repeat(31),
                "[]".repeat(32)
            ),
            format!("let a: [i32{}; 0] = [];", "[]".repeat(63)),
        ] {
            assert_nesting_error(&source, "type nesting limit exceeded");
        }
    }

    #[test]
    fn bounds_postfix_nesting() {
        for source in [
            format!("a{};", "[0]".repeat(10)),
            format!("a{};", ".pop()".repeat(63)),
            format!("a.push(b{});", ".pop()".repeat(62)),
        ] {
            parse(&source, Mode::Jx).unwrap();
        }
        for source in [
            format!("a{};", "[0]".repeat(10_000)),
            format!("a{};", ".length".repeat(10_000)),
            format!("a{};", ".pop()".repeat(10_000)),
            format!("a.push(b{});", ".pop()".repeat(63)),
            format!("(a{}){};", "[0]".repeat(40), ".length".repeat(40)),
            format!("{}0{};", "f(".repeat(100), ")".repeat(100)),
        ] {
            assert_nesting_error(&source, "expression nesting limit exceeded");
        }
    }

    #[test]
    fn nesting_budget_is_per_path() {
        let element = format!("{}a{}{}", "f(".repeat(10), "[0]".repeat(10), ")".repeat(10));
        let statements = format!("{element};").repeat(100);
        let elements = format!("{element},").repeat(100);
        let source = format!("{statements}[{elements}{element}];");
        parse(&source, Mode::Jx).unwrap();
    }
}
