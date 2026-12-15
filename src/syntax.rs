use crate::lexer::{Error, Kind, Pos, Result, Token, lex};
use crate::value::{StructDef, Type, Value};
use std::{collections::HashSet, rc::Rc};

pub(crate) const NESTING_LIMIT: usize = 64;

// The VM resolves Named leaves to Struct before using a TypeRef as a runtime type.
// Both stages share the array wrappers and the primitive types.
pub type TypeRef = Type;

pub struct Param {
    pub name: String,
    pub ty: TypeRef,
}

pub struct FieldDecl {
    pub name: String,
    pub ty: TypeRef,
    pub pos: Pos,
}

#[derive(Clone)]
pub struct FieldInit {
    pub name: String,
    pub value: Expr,
    pub pos: Pos,
}

#[derive(Clone)]
pub enum RecordKind {
    Object,
    Named(String),
    Struct(Rc<StructDef>),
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
    AssignProperty {
        target: Box<Expr>,
        name: String,
        access_pos: Pos,
        rhs: Expr,
        update: Option<(&'static str, Pos)>,
    },
    Function(String, Vec<Param>, TypeRef, Vec<Stmt>),
    StructDecl(String, Vec<FieldDecl>),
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

impl Statement {
    pub fn declared_name(&self) -> Option<&str> {
        match self {
            Self::Define(p, ..) => Some(&p.name),
            Self::Function(name, ..) | Self::StructDecl(name, ..) => Some(name),
            _ => None,
        }
    }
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
    Record(RecordKind, Vec<FieldInit>),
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

pub struct ImportName {
    pub name: String,
    pub pos: Pos,
}

pub struct ImportDecl {
    pub pos: Pos,
    pub path: String,
    pub names: Vec<ImportName>,
}

// Keep module syntax out of the statement AST: imports are linked before
// execution, and export is metadata on an ordinary declaration.
#[derive(Default)]
pub struct Program {
    pub body: Vec<Stmt>,
    pub imports: Vec<ImportDecl>,
    pub exports: HashSet<String>,
}

pub fn parse(source: &str, mode: Mode) -> Result<Program> {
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
    parser.program()
}

struct Parser<'a> {
    tokens: &'a [Token],
    last: &'a Token,
    mode: Mode,
    depth: usize,
    stmt_depth: usize,
    loops: usize,
    function_result: Option<TypeRef>,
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
                | "import"
                | "export"
        ) {
            return Err(self.error(format!("reserved name '{name}'")));
        }
        self.bump();
        Ok(name.clone())
    }

    fn property_name(&mut self) -> Result<(&'a str, Pos)> {
        let token = self.peek();
        let Kind::Word(name) = &token.kind else {
            return Err(self.error("expected property name"));
        };
        self.bump();
        Ok((name, token.pos))
    }

    fn starts_declaration(&self, keyword: &str) -> bool {
        matches!(&self.peek().kind, Kind::Word(word) if word == keyword)
            && matches!(self.tokens.get(1).map(|t| &t.kind), Some(Kind::Word(_)))
    }

    fn primitive_type(name: &str) -> Option<TypeRef> {
        Some(match name {
            "i32" | "int32" => Type::I32,
            "f64" | "float64" => Type::Number,
            "bool" => Type::Bool,
            "string" => Type::String,
            _ => return None,
        })
    }

    fn parse_type(&mut self, depth: usize) -> Result<(TypeRef, usize)> {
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
            let ty = Self::primitive_type(&name).unwrap_or(Type::Named(name));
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

    fn annotation(&mut self) -> Result<TypeRef> {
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

    fn program(&mut self) -> Result<Program> {
        let mut program = Program::default();
        let mut imports = HashSet::new();
        let mut locals = HashSet::new();
        while self.peek().kind != Kind::End {
            if self.take(";") {
                continue;
            }
            let pos = self.peek().pos;
            if self.take("import") {
                let decl = self.import(pos)?;
                for item in &decl.names {
                    if !imports.insert(item.name.clone()) {
                        return Err(item
                            .pos
                            .error(format!("duplicate import name '{}'", item.name)));
                    }
                    if locals.contains(&item.name) {
                        return Err(item
                            .pos
                            .error(format!("'{}' is already defined", item.name)));
                    }
                }
                program.imports.push(decl);
                continue;
            }
            let exported = self.take("export");
            if exported {
                if !matches!(&self.peek().kind, Kind::Word(word)
                    if matches!(word.as_str(), "function" | "let" | "const" | "struct")
                    || (word == "fn" && self.mode == Mode::Jx))
                {
                    return Err(self.error(
                        "expected a function, variable or struct declaration after 'export'",
                    ));
                }
                // `fn` and `struct` are contextual keywords in ordinary
                // statements, but here the declaration must have a name.
                if !matches!(self.tokens[1].kind, Kind::Word(_)) {
                    self.bump();
                    return Err(self.error("expected identifier"));
                }
            }
            let stmt = self.statement()?;
            if let Some(name) = stmt.kind.declared_name() {
                if exported && !program.exports.insert(name.to_owned()) {
                    return Err(pos.error(format!("duplicate export name '{name}'")));
                }
                if imports.contains(name) || !locals.insert(name.to_owned()) {
                    let prefix = if matches!(stmt.kind, Statement::StructDecl(..)) {
                        "struct "
                    } else {
                        ""
                    };
                    return Err(stmt
                        .pos
                        .error(format!("{prefix}'{name}' is already defined")));
                }
            } else if exported {
                return Err(pos.error("expected a declaration after 'export'"));
            }
            program.body.push(stmt);
        }
        Ok(program)
    }

    fn import(&mut self, pos: Pos) -> Result<ImportDecl> {
        self.expect("{")?;
        let mut names = Vec::new();
        while !self.take("}") {
            let pos = self.peek().pos;
            let name = self.name()?;
            names.push(ImportName { name, pos });
            if self.take("}") {
                break;
            }
            self.expect(",")?;
        }
        self.expect("from")?;
        let Kind::Text(path) = &self.peek().kind else {
            return Err(self.error("expected a string import path"));
        };
        self.bump();
        self.expect(";")?;
        Ok(ImportDecl {
            pos,
            path: path.clone(),
            names,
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
        let kind = if self.take("import") || self.take("export") {
            return Err(pos.error("import and export are only allowed at the top level"));
        } else if self.starts_declaration("struct") {
            self.bump();
            if self.mode == Mode::Js {
                return Err(pos.error("struct declarations require a .jx file"));
            }
            if self.stmt_depth != 1 {
                return Err(pos.error("structs must be declared at the top level"));
            }
            let name_pos = self.peek().pos;
            let name = self.name()?;
            if Self::primitive_type(&name).is_some() {
                return Err(name_pos.error(format!("'{name}' is a built-in type")));
            }
            self.expect("{")?;
            let fields = self.fields(|parser, name, pos| {
                let (ty, _) = parser.parse_type(0)?;
                Ok(FieldDecl { name, ty, pos })
            })?;
            Statement::StructDecl(name, fields)
        } else if self.take("function")
            || (self.mode == Mode::Jx && self.starts_declaration("fn") && self.take("fn"))
        {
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
                | Statement::StructDecl(..)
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
                    Expression::Property(target, name) => Statement::AssignProperty {
                        target,
                        name,
                        access_pos: expr.pos,
                        rhs,
                        update: binary.map(|op| (op, at)),
                    },
                    _ => return Err(expr.pos.error("invalid assignment target")),
                }
            } else {
                Statement::Evaluate(expr)
            }
        })
    }

    // A field list accepts an empty body and a trailing comma. Use identifier
    // tokens, not binding names: keywords are valid property names.
    fn fields<T>(
        &mut self,
        mut field: impl FnMut(&mut Self, String, Pos) -> Result<T>,
    ) -> Result<Vec<T>> {
        let mut fields = Vec::new();
        let mut names = HashSet::new();
        while !self.take("}") {
            let (name, pos) = self.property_name()?;
            if !names.insert(name) {
                return Err(pos.error(format!("duplicate field '{name}'")));
            }
            self.expect(":")?;
            fields.push(field(self, name.to_owned(), pos)?);
            if self.take("}") {
                break;
            }
            self.expect(",")?;
        }
        Ok(fields)
    }

    fn record(&mut self, kind: RecordKind, pos: Pos) -> Result<(Expression, usize)> {
        let mut height = 0;
        let fields = self.fields(|parser, name, pos| {
            let (value, h) = parser.expr_with_height(0)?;
            height = height.max(h);
            Ok(FieldInit { name, value, pos })
        })?;
        Ok((
            Expression::Record(kind, fields),
            Self::nest_expr(pos, height)?,
        ))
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
                } else if self.peek().pos.line == pos.line && self.take("{") {
                    if self.mode == Mode::Js {
                        return Err(pos.error("struct construction requires a .jx file"));
                    }
                    let (record, h) = self.record(RecordKind::Named(name), pos)?;
                    height = h;
                    record
                } else {
                    Expression::Name(name)
                }
            }
            Kind::Symbol("{") => {
                if self.mode == Mode::Jx {
                    return Err(
                        pos.error("anonymous object literals are not supported in .jx files")
                    );
                }
                self.bump();
                let (record, h) = self.record(RecordKind::Object, pos)?;
                height = h;
                record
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
                let (name, member_pos) = self.property_name()?;
                let name = name.to_owned();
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
    fn record_syntax_respects_modes_and_identifier_keys() {
        parse(
            "struct Empty {} struct P {fn: i32,} fn make(): P { return P {fn: 1,}; }",
            Mode::Jx,
        )
        .unwrap();
        parse(
            "let struct = {fn: 1, function: 2, return: {},}; struct.fn += struct.function;",
            Mode::Js,
        )
        .unwrap();
        parse("p\n{ print(1); }", Mode::Jx).unwrap();
        for (source, mode) in [
            ("struct P {}", Mode::Js),
            ("let p = P {};", Mode::Js),
            ("let x = {a: 1};", Mode::Jx),
            ("fn f() {}", Mode::Js),
            ("if (false) { struct P {} }", Mode::Jx),
            ("struct P {x: i32, x: i32}", Mode::Jx),
            ("P {x: 1, x: 2}", Mode::Jx),
            ("({x: 1, x: 2})", Mode::Js),
            ("({'x': 1})", Mode::Js),
        ] {
            assert!(parse(source, mode).is_err(), "accepted {source}");
        }
    }

    #[test]
    fn bounds_named_types_records_and_property_targets() {
        parse(
            &format!("struct T {{ x: [T{}; 0] }}", "[]".repeat(62)),
            Mode::Jx,
        )
        .unwrap();
        assert_nesting_error(
            &format!("struct T {{ x: [T{}; 0] }}", "[]".repeat(63)),
            "type nesting limit exceeded",
        );
        for (mode, open) in [(Mode::Js, "{x: "), (Mode::Jx, "T {x: ")] {
            let source = |depth| format!("let a = {}0{};", open.repeat(depth), "}".repeat(depth));
            parse(&source(63), mode).unwrap();
            for depth in [64, 10_000] {
                let error = parse(&source(depth), mode).err().unwrap();
                assert_eq!(error.message, "expression nesting limit exceeded");
                assert!(!error.incomplete);
            }
        }
        parse(&format!("a{}.c += 1;", ".b[0]".repeat(31)), Mode::Jx).unwrap();
        assert_nesting_error(
            &format!("a{}.c += 1;", ".b[0]".repeat(32)),
            "expression nesting limit exceeded",
        );
        let fields = (0..256)
            .map(|i| format!("f{i}: {{x: 0}},"))
            .collect::<String>();
        parse(&format!("let obj = {{{fields}}};"), Mode::Js).unwrap();
    }

    #[test]
    fn module_declarations_are_top_level_and_have_unique_names() {
        let program = parse(
            r#"import {a, b,} from "./dep";
               export fn f() {} export function g() {}
               export const t = 1; export let u = 2; export struct P {}"#,
            Mode::Jx,
        )
        .unwrap();
        assert_eq!(program.imports[0].path, "./dep");
        assert_eq!(program.imports[0].names.len(), 2);
        assert_eq!(
            program.exports,
            ["f", "g", "t", "u", "P"].map(String::from).into()
        );
        for (source, message) in [
            ("import {a, a,} from './x';", "duplicate import name 'a'"),
            (
                "import {a} from './x'; import {a} from './y';",
                "duplicate import name 'a'",
            ),
            (
                "export struct A {} export let A = 0;",
                "duplicate export name 'A'",
            ),
            ("import {a} from './x'; const a = 0;", "already defined"),
            ("let a = 0; import {a} from './x';", "already defined"),
            (
                "if (true) import {a} from './x';",
                "only allowed at the top level",
            ),
            (
                "fn f() { export let a = 0; }",
                "only allowed at the top level",
            ),
            ("export { a };", "expected a function"),
        ] {
            let err = parse(source, Mode::Jx).err().unwrap();
            assert!(err.message.contains(message), "{source}: {err:?}");
        }
        for source in ["import {a,", "import {a} from './x'", "export struct"] {
            assert!(
                parse(source, Mode::Jx).err().unwrap().incomplete,
                "{source}"
            );
        }
        assert!(parse("export function f() {}", Mode::Js).is_ok());
        assert!(parse("export fn f() {}", Mode::Js).is_err());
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
