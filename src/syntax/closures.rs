//! Typed function values reuse the ordinary single-method interface ABI.
//! Keep literals out of the public AST: the private constructor at a literal
//! site is filled in after the enclosing lexical scopes have been parsed.
use super::*;
mod capture;

#[derive(Default)]
pub(super) struct Literals {
    sites: HashMap<String, Literal>,
    inside: bool,
}

struct Literal {
    pos: Pos,
    interface: String,
    target: Option<String>,
    args: Vec<Param>,
    result: Type,
    body: Vec<Stmt>,
}

fn variable(name: &str, pos: Pos) -> Expr {
    Expr {
        pos,
        kind: Expression::Name(name.into()),
    }
}

fn param(name: String, ty: Type, pos: Pos) -> Param {
    Param {
        name,
        ty,
        pos,
        default: None,
        default_source: None,
        pattern: None,
    }
}

fn call(name: String, values: Vec<Expr>) -> Expression {
    Expression::Call(
        name,
        Box::new(CallArgs {
            values,
            named: Vec::new(),
        }),
    )
}

impl Parser<'_> {
    pub(super) fn closure(&mut self, pos: Pos) -> Result<Expression> {
        if self.closures.inside || self.method_updates.is_some() || self.generics.binding.is_some()
        {
            return Err(pos.error("closures cannot be nested in closures or class bodies"));
        }
        self.bump();
        let interface = self.name()?;
        self.closures.inside = true;
        let literal = if self.take("from") {
            Literal {
                pos,
                interface,
                target: Some(self.name()?),
                args: vec![],
                result: Type::Dynamic,
                body: vec![],
            }
        } else {
            let args = self.parameters(None)?;
            if let Some(p) = args
                .iter()
                .find(|p| p.pattern.is_some() || p.default.is_some())
            {
                return Err(p
                    .pos
                    .error("closure parameters must be simple required names"));
            }
            let result = self.annotation()?;
            let body = if self.take("=>") {
                let value = self.expr(0)?;
                vec![Stmt {
                    pos: value.pos,
                    kind: Statement::Return(value),
                }]
            } else {
                // A return, break or continue cannot target the enclosing function.
                let outer = self.function_result.replace(result.clone());
                let loops = std::mem::take(&mut self.loops);
                let switches = std::mem::take(&mut self.switches);
                self.stmt_depth += 1;
                let body = self.block(&args);
                self.stmt_depth -= 1;
                self.function_result = outer;
                self.loops = loops;
                self.switches = switches;
                body?
            };
            Literal {
                pos,
                interface,
                target: None,
                args,
                result,
                body,
            }
        };
        self.closures.inside = false;
        if self.loan_syntax.is_some() {
            return Err(pos.error("closures cannot capture scoped borrows"));
        }
        let class = format!("Closure@{}@{pos}", literal.interface);
        self.closures.sites.insert(class.clone(), literal);
        Ok(call(class, vec![]))
    }
}

impl Literals {
    pub(super) fn len(&self) -> usize {
        self.sites.len()
    }

    pub(super) fn lower(&mut self, program: &mut Program) -> Result<()> {
        if self.sites.is_empty() && !program.interfaces.values().any(|s| callback(s).is_some()) {
            return Ok(());
        }
        let mut sites = std::mem::take(&mut self.sites);
        let mut pass = capture::Pass::new(&mut sites, &program.interfaces, &mut program.parents);
        pass.convert(&mut program.body)?;
        if let Some(literal) = sites.values().next() {
            return Err(literal.pos.error("unsupported closure position"));
        }
        Ok(())
    }
}

fn callback(methods: &[InterfaceMethod]) -> Option<&InterfaceMethod> {
    match methods {
        [method] if method.name == "call" => Some(method),
        _ => None,
    }
}

impl Literal {
    fn emit(
        mut self,
        class: String,
        fields: Vec<Param>,
        generated: &mut Vec<Stmt>,
        parents: &mut HashMap<String, Parent>,
    ) {
        let pos = self.pos;
        self.args
            .insert(0, param("#this".into(), Type::Named(class.clone()), pos));
        let method = Stmt {
            pos,
            kind: Statement::Function(format!("#{class}.call"), self.args, self.result, self.body),
        };
        parents.insert(
            class.clone(),
            Parent {
                name: self.interface,
                pos,
                args: None,
                others: vec![],
                overrides: HashMap::new(),
                bridges: HashSet::new(),
                updates: HashSet::new(),
            },
        );
        let (decl, functions) = Parser::class_parts(class, pos, pos, fields, vec![method]);
        generated.push(decl);
        generated.extend(functions);
    }
}
