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
    pub pos: Pos,
    pub default: Option<Box<Expr>>, // Only function parameters can have defaults.
}

impl Param {
    pub fn required_count(params: &[Self]) -> usize {
        params.iter().take_while(|p| p.default.is_none()).count()
    }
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

#[derive(Clone, Copy)]
pub enum PatternKind {
    Array,
    Object,
}

impl PatternKind {
    pub fn expected(self) -> &'static str {
        match self {
            Self::Array => "array destructuring requires an array",
            Self::Object => "object destructuring requires an object or struct",
        }
    }
}

pub struct PatternBinding {
    pub name: String,
    pub field: Option<String>, // None for array entries, indexed in order.
    // Preserve the cast boundary when the parser introduces read temporaries.
    pub assignment_target: Option<String>,
    pub pos: Pos,
}

pub struct Pattern {
    pub kind: PatternKind,
    pub bindings: Vec<PatternBinding>,
    pub pos: Pos,
}

pub struct SwitchArm {
    pub test: Option<Expr>, // None denotes default.
    pub body: Vec<Stmt>,
}

pub enum Statement {
    Define(Param, bool, Expr), // binding, mutable, initializer
    DefinePattern(Pattern, bool, Expr),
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
    DoWhile(Expr, Vec<Stmt>),
    Switch(Expr, Vec<SwitchArm>),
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
    pub fn declared_names(&self) -> impl Iterator<Item = &str> {
        let single = match self {
            Self::Define(p, ..) => Some(p.name.as_str()),
            Self::Function(name, ..) | Self::StructDecl(name, ..) => Some(name.as_str()),
            _ => None,
        };
        let bindings = match self {
            Self::DefinePattern(pattern, ..) => pattern.bindings.as_slice(),
            _ => &[],
        };
        single
            .into_iter()
            .chain(bindings.iter().map(|b| b.name.as_str()))
    }
}

// Track exits other than return, so a return after a break or continue
// cannot make that path count as returning.
const NEXT: u8 = 1;
const BREAK: u8 = 2;
const CONTINUE: u8 = 4;

fn then(exits: u8, next: u8) -> u8 {
    if exits & NEXT == 0 {
        exits
    } else {
        (exits & !NEXT) | next
    }
}

fn completion(stmts: &[Stmt]) -> u8 {
    let mut exits = NEXT;
    for stmt in stmts {
        if exits & NEXT == 0 {
            break;
        }
        let stmt_exits = match &stmt.kind {
            Statement::Return(_) => 0,
            Statement::Break => BREAK,
            Statement::Continue => CONTINUE,
            Statement::Block(body) => completion(body),
            Statement::If(_, yes, no) => completion(yes) | completion(no),
            Statement::DoWhile(_, body) => {
                if completion(body) == 0 {
                    0
                } else {
                    NEXT
                }
            }
            Statement::Switch(_, arms) => {
                // Work backward: normal exit from an arm enters the next body.
                let mut suffix = NEXT;
                let mut entries = 0;
                let mut has_default = false;
                for arm in arms.iter().rev() {
                    suffix = then(completion(&arm.body), suffix);
                    entries |= suffix;
                    has_default |= arm.test.is_none();
                }
                if !has_default || entries & BREAK != 0 {
                    entries |= NEXT;
                }
                entries & !BREAK
            }
            // Pre-tested loops may execute zero times.
            _ => NEXT,
        };
        exits = then(exits, stmt_exits);
    }
    exits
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
    Template(Vec<Expr>),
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

pub struct ImportName {
    pub exported: String,
    pub name: String, // Local binding; may differ from the exported name.
    pub pos: Pos,
}

impl ImportName {
    pub fn check_struct_name(&self) -> Result<()> {
        if Parser::primitive_type(&self.name).is_some() {
            return Err(self
                .pos
                .error(format!("'{}' is a built-in type", self.name)));
        }
        Ok(())
    }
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

pub fn parse(source: &str) -> Result<Program> {
    let tokens = lex(source)?;
    let mut parser = Parser {
        tokens: &tokens,
        last: &tokens[0],
        depth: 0,
        stmt_depth: 0,
        loops: 0,
        switches: 0,
        function_result: None,
    };
    parser.program()
}

struct Parser<'a> {
    tokens: &'a [Token],
    last: &'a Token,
    depth: usize,
    stmt_depth: usize,
    loops: usize,
    switches: usize,
    function_result: Option<TypeRef>,
}

enum ExprStmtContext {
    Standalone,
    ForInit,
    ForStep,
}

const POSTFIX_UPDATE_CONTEXT: &str =
    "postfix '++' and '--' are only allowed as standalone statements or for steps";
const PREFIX_PRECEDENCE: u8 = 9;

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
                | "do"
                | "for"
                | "switch"
                | "case"
                | "default"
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
            // A fixed length is an unsigned size, not a signed Value::Int.
            let len = match &self.peek().kind {
                Kind::Number(s) => s.parse().ok(),
                Kind::RadixInt(bits) => usize::try_from(*bits).ok(),
                _ => return Err(self.error("expected array length integer")),
            }
            .ok_or_else(|| len_pos.error("invalid array length"))?;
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
        self.parse_type(0).map(|(ty, _)| ty)
    }

    fn param(&mut self) -> Result<Param> {
        let pos = self.peek().pos;
        Ok(Param {
            name: self.name()?,
            ty: self.annotation()?,
            pos,
            default: None,
        })
    }

    fn function_params(&mut self) -> Result<Vec<Param>> {
        self.expect("(")?;
        let mut params = Vec::new();
        let mut names = HashSet::new();
        let mut optional = false;
        if !self.take(")") {
            loop {
                let mut param = self.param()?;
                if !names.insert(param.name.clone()) {
                    return Err(param
                        .pos
                        .error(format!("duplicate parameter '{}'", param.name)));
                }
                if self.take("=") {
                    param.default = Some(Box::new(self.expr(0)?));
                    optional = true;
                } else if optional {
                    return Err(param
                        .pos
                        .error("required parameter cannot follow a default parameter"));
                }
                params.push(param);
                if self.take(")") {
                    break;
                }
                self.expect(",")?;
            }
        }
        Ok(params)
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
                    if matches!(word.as_str(), "fn" | "function" | "let" | "const" | "struct"))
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
            let mut names = stmt.kind.declared_names().peekable();
            if exported && names.peek().is_none() {
                return Err(pos.error("expected a declaration after 'export'"));
            }
            for name in names {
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
            let exported = self.name()?;
            let name = if self.take("as") {
                self.name()?
            } else {
                exported.clone()
            };
            names.push(ImportName {
                exported,
                name,
                pos,
            });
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

    fn at_switch_label(&self) -> bool {
        matches!(&self.peek().kind, Kind::Word(s) if matches!(s.as_str(), "case" | "default"))
    }

    fn statements(&mut self, params: &[Param], switch_arm: bool) -> Result<Vec<Stmt>> {
        let mut body = Vec::new();
        while self.peek().kind != Kind::Symbol("}") && !(switch_arm && self.at_switch_label()) {
            if self.peek().kind == Kind::End {
                return Err(self.error("expected '}'"));
            }
            if !self.take(";") {
                body.push(self.statement()?);
            }
        }
        // Redeclarations are syntax errors, even in branches that never execute.
        let mut names: HashSet<_> = params.iter().map(|p| p.name.as_str()).collect();
        for stmt in &body {
            for name in stmt.kind.declared_names() {
                if !names.insert(name) {
                    return Err(stmt.pos.error(format!("'{name}' is already defined")));
                }
            }
        }
        Ok(body)
    }

    fn block(&mut self, params: &[Param]) -> Result<Vec<Stmt>> {
        self.expect("{")?;
        let body = self.statements(params, false)?;
        self.expect("}")?;
        Ok(body)
    }

    fn switch_arms(&mut self) -> Result<Vec<SwitchArm>> {
        self.expect("{")?;
        let mut arms = Vec::new();
        let mut has_default = false;
        while !self.take("}") {
            let pos = self.peek().pos;
            let test = if self.take("case") {
                Some(self.expr(0)?)
            } else if self.take("default") {
                if has_default {
                    return Err(pos.error("duplicate default in switch"));
                }
                has_default = true;
                None
            } else {
                return Err(self.error("expected 'case', 'default' or '}'"));
            };
            self.expect(":")?;
            arms.push(SwitchArm {
                test,
                body: self.statements(&[], true)?,
            });
        }
        Ok(arms)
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
            if self.stmt_depth != 1 {
                return Err(pos.error("structs must be declared at the top level"));
            }
            let name_pos = self.peek().pos;
            let name = self.name()?;
            if Self::primitive_type(&name).is_some() {
                return Err(name_pos.error(format!("'{name}' is a built-in type")));
            }
            self.expect("{")?;
            let fields = self.fields(false, |parser, name, pos, _| {
                let (ty, _) = parser.parse_type(0)?;
                Ok(FieldDecl { name, ty, pos })
            })?;
            Statement::StructDecl(name, fields)
        } else if self.take("function") || (self.starts_declaration("fn") && self.take("fn")) {
            if self.stmt_depth != 1 {
                return Err(pos.error("functions must be declared at the top level"));
            }
            let name = self.name()?;
            let params = self.function_params()?;
            let result = self.annotation()?;
            self.function_result = Some(result.clone());
            let body = self.block(&params)?;
            self.function_result = None;
            if result != Type::Dynamic && completion(&body) != 0 {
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
        } else if self.take("do") {
            self.loops += 1;
            let body = self.block(&[])?;
            self.loops -= 1;
            self.expect("while")?;
            Statement::DoWhile(self.condition()?, body)
        } else if self.take("switch") {
            let value = self.condition()?;
            self.switches += 1;
            let arms = self.switch_arms()?;
            self.switches -= 1;
            Statement::Switch(value, arms)
        } else if self.take("for") {
            self.expect("(")?;
            let init = if self.take(";") {
                None
            } else {
                let pos = self.peek().pos;
                let kind = if self.take("let") || self.take("const") {
                    self.declaration(false)?
                } else {
                    self.expression_statement(ExprStmtContext::ForInit)?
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
                let kind = self.expression_statement(ExprStmtContext::ForStep)?;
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
            let value = if matches!(self.peek().kind, Kind::Symbol(";" | "}"))
                || (self.at_switch_label() && pos.line != self.peek().pos.line)
            {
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
        } else if self.take("break") {
            if self.loops == 0 && self.switches == 0 {
                return Err(pos.error("break outside a loop or switch"));
            }
            Statement::Break
        } else if self.take("continue") {
            if self.loops == 0 {
                return Err(pos.error("continue outside a loop"));
            }
            Statement::Continue
        } else if self.take("let") || self.take("const") {
            self.declaration(true)?
        } else if let Some(block) = self.destructuring_assignment(pos)? {
            block
        } else {
            self.expression_statement(ExprStmtContext::Standalone)?
        };
        if !matches!(
            kind,
            Statement::Function(..)
                | Statement::StructDecl(..)
                | Statement::Block(_)
                | Statement::If(..)
                | Statement::While(..)
                | Statement::Switch(..)
                | Statement::For { .. }
        ) {
            self.end_statement()?;
        }
        Ok(Stmt { pos, kind })
    }

    fn end_statement(&mut self) -> Result<()> {
        if !self.take(";")
            && !matches!(self.peek().kind, Kind::End | Kind::Symbol("}"))
            && self.peek().pos.line == self.last.pos.line
        {
            return Err(self.error("expected ';' or newline"));
        }
        Ok(())
    }

    fn pattern(&mut self) -> Result<Pattern> {
        let pos = self.peek().pos;
        let (kind, close) = if self.take("[") {
            (PatternKind::Array, "]")
        } else {
            self.expect("{")?;
            (PatternKind::Object, "}")
        };
        let mut bindings = Vec::new();
        while !self.take(close) {
            let pos = self.peek().pos;
            let (name, field) = match kind {
                PatternKind::Array => (self.name()?, None),
                PatternKind::Object
                    if self
                        .tokens
                        .get(1)
                        .is_some_and(|t| t.kind == Kind::Symbol(":")) =>
                {
                    let (field, _) = self.property_name()?;
                    self.expect(":")?;
                    (self.name()?, Some(field.to_owned()))
                }
                PatternKind::Object => {
                    let name = self.name()?;
                    (name.clone(), Some(name))
                }
            };
            bindings.push(PatternBinding {
                name,
                field,
                pos,
                assignment_target: None,
            });
            if self.take(close) {
                break;
            }
            self.expect(",")?;
        }
        Ok(Pattern {
            kind,
            bindings,
            pos,
        })
    }

    fn destructuring_assignment(&mut self, pos: Pos) -> Result<Option<Statement>> {
        let parenthesized =
            self.peek().kind == Kind::Symbol("(") && self.tokens[1].kind == Kind::Symbol("{");
        if !parenthesized && self.peek().kind != Kind::Symbol("[") {
            return Ok(None);
        }
        let saved = (self.tokens, self.last);
        if parenthesized {
            self.bump();
        }
        // These delimiters also start ordinary expressions. Only commit to
        // assignment syntax after a pattern and '=' (outside a for header).
        let mut pattern = match self.pattern() {
            Ok(pattern) if self.take("=") => pattern,
            Err(err) if err.incomplete => return Err(err),
            Ok(_) if parenthesized && self.peek().kind == Kind::End => {
                return Err(self.error("expected '=' or ')'"));
            }
            _ => {
                (self.tokens, self.last) = saved;
                return Ok(None);
            }
        };
        let rhs = self.expr(0)?;
        if parenthesized {
            self.expect(")")?;
        }
        self.end_statement()?;

        // Save all reads in a fresh block before any target is written. These
        // names cannot be spelled in source, and never enter the module scope.
        let mut writes = Vec::with_capacity(pattern.bindings.len() + 1);
        for (i, binding) in pattern.bindings.iter_mut().enumerate() {
            let temp = format!("#destructure{i}");
            let name = std::mem::replace(&mut binding.name, temp.clone());
            binding.assignment_target = Some(name.clone());
            let pos = binding.pos;
            writes.push(Stmt {
                pos,
                kind: Statement::Assign(
                    name,
                    Expr {
                        pos,
                        kind: Expression::Name(temp),
                    },
                ),
            });
        }
        writes.insert(
            0,
            Stmt {
                pos,
                kind: Statement::DefinePattern(pattern, false, rhs),
            },
        );
        Ok(Some(Statement::Block(writes)))
    }

    fn declaration(&mut self, allow_pattern: bool) -> Result<Statement> {
        let mutable = matches!(&self.last.kind, Kind::Word(s) if s == "let");
        if allow_pattern && matches!(self.peek().kind, Kind::Symbol("[" | "{")) {
            let pattern = self.pattern()?;
            self.expect("=")?;
            return Ok(Statement::DefinePattern(pattern, mutable, self.expr(0)?));
        }
        let var = self.param()?;
        self.expect("=")?;
        Ok(Statement::Define(var, mutable, self.expr(0)?))
    }

    fn expression_statement(&mut self, context: ExprStmtContext) -> Result<Statement> {
        Ok(if self.take("print") || self.take("console") {
            if matches!(&self.last.kind, Kind::Word(s) if s == "console") {
                self.expect(".")?;
                self.expect("log")?;
            }
            self.expect("(")?;
            let (args, _) = self.args()?;
            if let Kind::Symbol(op @ ("++" | "--")) = self.peek().kind {
                return Err(self.error(format!("invalid update target for '{op}'")));
            }
            Statement::Print(args)
        } else {
            let (expr, _) = self.parse_expr_with_height(0)?;
            if let Kind::Symbol(
                op @ ("=" | "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "<<=" | ">>="
                | ">>>=" | "++" | "--"),
            ) = self.peek().kind
            {
                let target_end = self.last.pos;
                let at = self.bump().pos;
                let postfix = matches!(op, "++" | "--");
                let (binary, rhs, rhs_height) = if postfix {
                    if target_end.line != at.line {
                        return Err(at.error(format!(
                            "postfix '{op}' must be on the same line as its target"
                        )));
                    }
                    let next = self.peek();
                    let ends_update = match context {
                        ExprStmtContext::ForInit => false,
                        ExprStmtContext::ForStep => {
                            matches!(next.kind, Kind::End | Kind::Symbol(")"))
                        }
                        ExprStmtContext::Standalone => {
                            matches!(next.kind, Kind::End | Kind::Symbol(";" | "}"))
                                || next.pos.line != at.line
                        }
                    };
                    if !ends_update {
                        return Err(at.error(POSTFIX_UPDATE_CONTEXT));
                    }
                    // Use subtraction for both so ++ has the same numeric check
                    // and checked i32 arithmetic as --, never string concatenation.
                    let step = if op == "++" { -1 } else { 1 };
                    (
                        Some("-"),
                        Expr {
                            pos: at,
                            kind: Expression::Literal(Value::Int(step)),
                        },
                        1,
                    )
                } else {
                    let (rhs, height) = self.expr_with_height(0)?;
                    (
                        op.strip_suffix('=').filter(|op| !op.is_empty()),
                        rhs,
                        height,
                    )
                };
                match expr.kind {
                    Expression::Name(name) => {
                        let value = if let Some(op) = binary {
                            Self::nest_expr(at, rhs_height)?;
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
                    _ if postfix => {
                        return Err(expr.pos.error(format!("invalid update target for '{op}'")));
                    }
                    _ => return Err(expr.pos.error("invalid assignment target")),
                }
            } else {
                Statement::Evaluate(expr)
            }
        })
    }

    // A field list accepts an empty body and a trailing comma. Keywords can
    // be explicit property names, but shorthand must name a lexical binding.
    fn fields<T>(
        &mut self,
        allow_shorthand: bool,
        mut field: impl FnMut(&mut Self, String, Pos, bool) -> Result<T>,
    ) -> Result<Vec<T>> {
        let mut fields = Vec::new();
        let mut names = HashSet::new();
        while !self.take("}") {
            let token = self.peek();
            let Kind::Word(name) = &token.kind else {
                return Err(self.error("expected property name"));
            };
            let pos = token.pos;
            if !names.insert(name.as_str()) {
                return Err(pos.error(format!("duplicate field '{name}'")));
            }
            let shorthand =
                allow_shorthand && matches!(self.tokens[1].kind, Kind::Symbol("," | "}"));
            let name = if shorthand {
                self.name()?
            } else {
                self.bump();
                self.expect(":")?;
                name.clone()
            };
            fields.push(field(self, name, pos, shorthand)?);
            if self.take("}") {
                break;
            }
            self.expect(",")?;
        }
        Ok(fields)
    }

    fn record(&mut self, kind: RecordKind, pos: Pos) -> Result<(Expression, usize)> {
        let mut height = 0;
        let fields = self.fields(true, |parser, name, pos, shorthand| {
            let (value, h) = if shorthand {
                (
                    Expr {
                        pos,
                        kind: Expression::Name(name.clone()),
                    },
                    1,
                )
            } else {
                parser.expr_with_height(0)?
            };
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

    fn template(&mut self, start: Pos) -> Result<(Expression, usize)> {
        let mut parts = Vec::new();
        let mut height = 0;
        loop {
            let token = self.peek();
            let Kind::Template { text, tail } = &token.kind else {
                return Err(self.error("expected template continuation"));
            };
            self.bump();
            if !text.is_empty() {
                parts.push(Expr {
                    pos: token.pos,
                    kind: Expression::Literal(Value::Text(text.as_str().into())),
                });
            }
            if *tail {
                return Ok((Expression::Template(parts), Self::nest_expr(start, height)?));
            }
            let (expr, h) = self.expr_with_height(0)?;
            height = height.max(h);
            parts.push(expr);
            self.expect("}")?;
        }
    }

    fn decimal_literal(s: &str, pos: Pos) -> Result<Value> {
        if !s.contains(['.', 'e']) {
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
        let expr = self.parse_expr_with_height(precedence)?;
        if matches!(self.peek().kind, Kind::Symbol("++" | "--")) {
            return Err(self.error(POSTFIX_UPDATE_CONTEXT));
        }
        Ok(expr)
    }

    // Only the outer expression of an expression statement can leave an
    // update token for statement parsing. Recursive expressions use the check above.
    fn parse_expr_with_height(&mut self, precedence: u8) -> Result<(Expr, usize)> {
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
                Expression::Literal(Self::decimal_literal(s, pos)?)
            }
            Kind::RadixInt(bits) => {
                self.bump();
                Expression::Literal(Value::Int(*bits as i32))
            }
            Kind::Text(s) => {
                self.bump();
                Expression::Literal(Value::Text(s.as_str().into()))
            }
            Kind::Template { .. } => {
                let (template, h) = self.template(pos)?;
                height = h;
                template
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
                    let (record, h) = self.record(RecordKind::Named(name), pos)?;
                    height = h;
                    record
                } else {
                    Expression::Name(name)
                }
            }
            Kind::Symbol("{") => {
                self.bump();
                let (record, h) = self.record(RecordKind::Object, pos)?;
                height = h;
                record
            }
            Kind::Symbol(op @ ("++" | "--")) => {
                return Err(pos.error(format!("prefix '{op}' is not allowed; use postfix '{op}' as a standalone statement or for step")));
            }
            Kind::Symbol(op @ ("-" | "!" | "~")) => {
                self.bump();
                // Parse the sign with the literal so i32::MIN never needs a
                // positive intermediate that cannot be represented as i32.
                if *op == "-"
                    && let Kind::Number(s) = &self.peek().kind
                {
                    self.bump();
                    Expression::Literal(Self::decimal_literal(&format!("-{s}"), pos)?)
                } else {
                    let (operand, operand_height) = self.expr_with_height(PREFIX_PRECEDENCE)?;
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
                "|" => 1,
                "^" => 2,
                "&" => 3,
                "===" | "!==" => 4,
                ">" | "<" | ">=" | "<=" => 5,
                "<<" | ">>" | ">>>" => 6,
                "+" | "-" => 7,
                "*" | "/" | "%" => 8,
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
        let error = parse(source).err().expect("expected nesting error");
        assert_eq!(error.message, message);
        assert!(!error.incomplete);
    }

    fn expression(source: &str) -> Expression {
        let stmt = parse(source).unwrap().body.into_iter().next().unwrap();
        let Statement::Evaluate(expr) = stmt.kind else {
            panic!("expected expression: {source}");
        };
        expr.kind
    }

    fn shape(expr: &Expression) -> String {
        match expr {
            Expression::Name(name) => name.clone(),
            Expression::Unary(op, expr) => format!("({op} {})", shape(&expr.kind)),
            Expression::Binary(op, left, right) => {
                format!("({op} {} {})", shape(&left.kind), shape(&right.kind))
            }
            Expression::Choose(test, yes, no) => format!(
                "(? {} {} {})",
                shape(&test.kind),
                shape(&yes.kind),
                shape(&no.kind)
            ),
            _ => panic!("unexpected expression"),
        }
    }

    #[test]
    fn bitwise_precedence_and_associativity() {
        let implicit = "a | b ^ c & d == e < f << g + h * ~i ? j : k";
        let explicit = "(a | (b ^ (c & (d === (e < (f << (g + (h * (~i))))))))) ? j : k";
        assert_eq!(shape(&expression(implicit)), shape(&expression(explicit)));
        assert_eq!(
            shape(&expression("a << b >> c >>> d")),
            "(>>> (>> (<< a b) c) d)"
        );
        assert_eq!(shape(&expression("~-a >> b")), "(>> (~ (- a)) b)");
        assert!(matches!(expression("~a[0]"), Expression::Unary("~", arg)
            if matches!(arg.kind, Expression::Index(..))));
        for source in [
            "a && b",
            "a || b",
            "a ~= b",
            "(a | b) <<= c",
            "let a = b >>>= c",
        ] {
            assert!(
                !parse(source)
                    .err()
                    .expect("expected syntax error")
                    .incomplete,
                "{source}"
            );
        }
    }

    #[test]
    fn bitwise_compounds_use_existing_update_nodes() {
        for op in ["&", "|", "^", "<<", ">>", ">>>"] {
            let program = parse(&format!(
                "a {op}= rhs(); get()[idx()] {op}= rhs(); get().x {op}= rhs();"
            ))
            .unwrap();
            assert!(matches!(
                &program.body[0].kind,
                Statement::Assign(name, Expr { kind: Expression::Binary(binary, left, right), .. })
                    if name == "a" && *binary == op
                    && matches!(&left.kind, Expression::Name(n) if n == "a")
                    && matches!(&right.kind, Expression::Call(n, _) if n == "rhs")
            ));
            assert!(matches!(
                &program.body[1].kind,
                Statement::AssignIndex { target, index, rhs, update: Some(update) }
                    if update.op == op && matches!(&target.kind, Expression::Call(n, _) if n == "get")
                    && matches!(&index.kind, Expression::Call(n, _) if n == "idx")
                    && matches!(&rhs.kind, Expression::Call(n, _) if n == "rhs")
            ));
            assert!(matches!(
                &program.body[2].kind,
                Statement::AssignProperty { target, name, rhs, update: Some((binary, _)), .. }
                    if name == "x" && *binary == op
                    && matches!(&target.kind, Expression::Call(n, _) if n == "get")
                    && matches!(&rhs.kind, Expression::Call(n, _) if n == "rhs")
            ));
        }
        parse("for (a |= 0xF; a > 0; a >>>= 1) {};").unwrap();
    }

    #[test]
    fn numeric_literal_values_and_lengths() {
        for (source, expected) in [
            ("1_000", 1000),
            ("2_147_483_647", i32::MAX),
            ("-2_147_483_648", i32::MIN),
            ("0b10_01", 9),
            ("0B1", 1),
            ("0o377", 255),
            ("0O37_777_777_777", -1),
            ("0xFF_FF", 65535),
            ("0X8000_0000", i32::MIN),
            ("0xFFFF_FFFF", -1),
        ] {
            assert!(
                matches!(expression(source), Expression::Literal(Value::Int(n)) if n == expected),
                "{source}"
            );
        }
        assert!(
            matches!(expression("-0xFFFF_FFFF"), Expression::Unary("-", expr)
            if matches!(expr.kind, Expression::Literal(Value::Int(-1))))
        );
        for (source, expected) in [
            ("1_2.5_0E+0_2", 1250.0),
            ("1_0e-0_1", 1.0),
            ("1_0.", 10.0),
            ("-0.0", -0.0_f64),
        ] {
            assert!(
                matches!(expression(source), Expression::Literal(Value::Number(n)) if n.to_bits() == expected.to_bits()),
                "{source}"
            );
        }
        let program = parse("let _name: [[i32; 1_000]; 0xFF_FF] = [];").unwrap();
        assert!(matches!(&program.body[0].kind, Statement::Define(param, ..)
            if param.name == "_name" && matches!(&param.ty, Type::Array(inner, 65535)
                if matches!(inner.as_ref(), Type::Array(_, 1000)))));
        assert!(
            matches!(expression("`x=${~0xFF_FF & 1_000}`"), Expression::Template(parts)
            if matches!(&parts[1].kind, Expression::Binary("&", ..)))
        );
    }

    #[test]
    fn invalid_numeric_literals_are_not_repl_continuations() {
        for source in [
            "0b",
            "0O",
            "0x",
            "0b2",
            "0b10_2",
            "0o8",
            "0xFG",
            "0b1e2",
            "0x1.5",
            "0x1_0000_0000",
            "0o40_000_000_000",
            "0b100000000000000000000000000000000",
            "2147483648",
            "-2_147_483_649",
            "0x_1",
            "0b_1",
            "0o_1",
            "0_x1",
            "0x1_",
            "1_",
            "1__0",
            "1_.0",
            "1._0",
            "1.0_",
            "1.0__1",
            "1.0_e2",
            "1_e2",
            "1e_2",
            "1e+_2",
            "1e-_2",
            "1e2_",
            "1e+",
            "let a: [i32; 1.0] = [];",
            "let a: [i32; 1e2] = [];",
            "let a: [i32; -1] = [];",
            "let a: [i32; 0x1_0000_0000] = [];",
            "`bad ${0x_1}`",
        ] {
            let error = parse(source)
                .err()
                .unwrap_or_else(|| panic!("accepted {source}"));
            assert!(!error.incomplete, "{source}: {error:?}");
        }
        for source in ["~", "1 >>>", "a >>>=", "let a: [i32;", "`x=${1_000 |"] {
            assert!(parse(source).err().unwrap().incomplete, "{source}");
        }
    }

    #[test]
    fn bounds_bitwise_expression_nesting() {
        for (source, max) in [("~", 63), ("1 >>> ", 63)] {
            parse(&format!("{}0", source.repeat(max))).unwrap();
            assert_nesting_error(
                &format!("{}0", source.repeat(max + 1)),
                "expression nesting limit exceeded",
            );
        }
        parse(&format!("a >>= {}0", "~".repeat(62))).unwrap();
        assert_nesting_error(
            &format!("a >>= {}0", "~".repeat(63)),
            "expression nesting limit exceeded",
        );
    }

    #[test]
    fn bounds_array_type_nesting() {
        parse(&array_definition(10)).unwrap();
        parse(&format!("let a: i32{} = [];", "[]".repeat(63))).unwrap();
        parse(&format!(
            "let a: [i32{}; 0]{} = [];",
            "[]".repeat(31),
            "[]".repeat(31)
        ))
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
            parse(&source).unwrap();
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
    fn records_and_objects_use_identifier_keys() {
        parse("struct Empty {} struct P {fn: i32,} fn make(): P { return P {fn: 1,}; }").unwrap();
        parse("let struct = {fn: 1, function: 2, return: {},}; struct.fn += struct.function;")
            .unwrap();
        parse("p\n{ print(1); }").unwrap();
        for source in [
            "if (false) { struct P {} }",
            "struct P {x: i32, x: i32}",
            "P {x: 1, x: 2}",
            "({x: 1, x: 2})",
            "({'x': 1})",
        ] {
            assert!(parse(source).is_err(), "accepted {source}");
        }
    }

    #[test]
    fn bounds_named_types_records_and_property_targets() {
        parse(&format!("struct T {{ x: [T{}; 0] }}", "[]".repeat(62))).unwrap();
        assert_nesting_error(
            &format!("struct T {{ x: [T{}; 0] }}", "[]".repeat(63)),
            "type nesting limit exceeded",
        );
        for open in ["{x: ", "T {x: "] {
            let source = |depth| format!("let a = {}0{};", open.repeat(depth), "}".repeat(depth));
            parse(&source(63)).unwrap();
            for depth in [64, 10_000] {
                assert_nesting_error(&source(depth), "expression nesting limit exceeded");
            }
        }
        parse(&format!("a{}.c += 1;", ".b[0]".repeat(31))).unwrap();
        assert_nesting_error(
            &format!("a{}.c += 1;", ".b[0]".repeat(32)),
            "expression nesting limit exceeded",
        );
        let fields = (0..256)
            .map(|i| format!("f{i}: {{x: 0}},"))
            .collect::<String>();
        parse(&format!("let obj = {{{fields}}};")).unwrap();
    }

    #[test]
    fn module_declarations_are_top_level_and_have_unique_names() {
        let program = parse(
            r#"import {a, b,} from "./dep";
               export fn f() {} export function g() {}
               export const t = 1; export let u = 2; export struct P {}"#,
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
            let err = parse(source).err().unwrap();
            assert!(err.message.contains(message), "{source}: {err:?}");
        }
        for source in ["import {a,", "import {a} from './x'", "export struct"] {
            assert!(parse(source).err().unwrap().incomplete, "{source}");
        }
    }

    #[test]
    fn nesting_budget_is_per_path() {
        let element = format!("{}a{}{}", "f(".repeat(10), "[0]".repeat(10), ")".repeat(10));
        let statements = format!("{element};").repeat(100);
        let elements = format!("{element},").repeat(100);
        let source = format!("{statements}[{elements}{element}];");
        parse(&source).unwrap();
    }
}
