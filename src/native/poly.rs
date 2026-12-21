//! Closed-world nominal dispatch. A polymorphic value tags a clone of the
//! original typed handle; it never allocates another object or changes its layout.
use super::*;

// Keep the shared Type enum untouched. The high bit is private to native IR:
// untagged StructIds denote exact layouts, tagged IDs denote nominal bounds.
const BOUND: usize = 1 << (usize::BITS - 1);

pub(super) fn bound(id: StructId) -> Type {
    Type::Struct(StructId(id.0 | BOUND))
}

pub(super) fn layout(id: StructId) -> StructId {
    StructId(id.0 & !BOUND)
}

pub(super) fn bound_id(ty: &Type) -> Option<StructId> {
    match ty {
        Type::Struct(id) if id.0 & BOUND != 0 => Some(layout(*id)),
        _ => None,
    }
}

pub(super) fn rebound_params(params: &[Param], body: &[Stmt]) -> HashSet<usize> {
    let candidates: HashMap<_, _> = params
        .iter()
        .enumerate()
        .filter(|(_, p)| matches!(p.ty, Type::Named(_)) && p.name != "#this")
        .map(|(i, p)| (p.name.as_str(), i))
        .collect();
    let mut rebound = HashSet::new();
    if candidates.is_empty() {
        return rebound;
    }
    let mut pending: Vec<_> = body.iter().collect();
    while let Some(stmt) = pending.pop() {
        match &stmt.kind {
            Statement::Assign(name, _) => rebound.extend(candidates.get(name.as_str()).copied()),
            Statement::If(_, yes, no) | Statement::Try(yes, no) => {
                pending.extend(yes);
                pending.extend(no);
            }
            Statement::Block(body)
            | Statement::While(_, body)
            | Statement::DoWhile(_, body)
            | Statement::ForIn { body, .. } => pending.extend(body),
            Statement::For {
                init, step, body, ..
            } => {
                pending.extend(init.as_deref());
                pending.extend(step.as_deref());
                pending.extend(body);
            }
            Statement::Switch(_, arms) => pending.extend(arms.iter().flat_map(|a| &a.body)),
            _ => {}
        }
    }
    rebound
}

pub(super) struct Dispatch {
    pub sig: Signature,
    pub hints: Vec<Type>,
    pub module: usize,
    pub pos: Pos,
    pub name: String,
    pub arms: Vec<DispatchArm>,
}

pub(super) struct DispatchArm {
    pub layout: StructId,
    pub target: usize,
    pub fields: Vec<usize>,
    // Nonempty only when a named lambda call needs a slot permutation.
    pub order: Vec<usize>,
    pub box_result: bool,
}

pub(super) struct Contract {
    pub module: usize,
    pub pos: Pos,
    pub name: String,
    pub sig: Signature,
}

impl Definitions {
    pub(super) fn link_interfaces(
        &mut self,
        module: &Module,
        symbols: &Symbols,
        index: usize,
    ) -> Result<()> {
        // Traverse declaration order, not HashMap order (including diagnostics).
        for stmt in &module.body {
            let Statement::StructDecl(name, _, kind) = &stmt.kind else {
                continue;
            };
            let Symbol::Struct { id, .. } = symbols[name.as_str()].symbol else {
                unreachable!("reserved record declaration");
            };
            if *kind == RecordDecl::Interface {
                self.interfaces.insert(id);
                let methods = module.interfaces.get(name).ok_or_else(|| {
                    stmt.pos.error(format!(
                        "missing strict AOT interface metadata for '{name}'"
                    ))
                })?;
                for m in methods {
                    let mut params = vec![bound(id)];
                    let mut names = vec!["#this".into()];
                    for p in &m.params {
                        params.push(self.scalar_annotation(symbols, &p.ty, p.pos)?);
                        names.push(p.name.clone());
                    }
                    let result = self.scalar_annotation(symbols, &m.result, m.pos)?;
                    let slot = self.contracts.len();
                    self.interface_methods.insert((id, m.name.clone()), slot);
                    self.contracts.push(Contract {
                        module: index,
                        pos: m.pos,
                        name: m.name.clone(),
                        sig: Signature {
                            rest: false,
                            module: index,
                            decl: usize::MAX, // A contract has no callable body.
                            method_of: Some(id),
                            template: false,
                            array_branch: None,
                            supplied: HashSet::new(),
                            rebound: HashSet::new(),
                            inferred_result: false,
                            unit: false,
                            required: params.len(),
                            params,
                            param_names: names,
                            result,
                            result_bound: None,
                            tail_group: None,
                        },
                    });
                }
            }
            if let Some(impls) = module.implements.get(name) {
                for (interface, pos) in impls {
                    let Some(Symbol::Struct { id: interface, .. }) =
                        symbols.get(interface.as_str()).map(|b| b.symbol)
                    else {
                        return Err(pos.error(format!("unknown interface '{interface}'")));
                    };
                    self.implements.entry(id).or_default().insert(interface);
                }
            }
        }
        Ok(())
    }

    pub(super) fn annotation_type(&self, ty: Type) -> Type {
        match ty {
            Type::Struct(id)
                if self.interfaces.contains(&id) || self.classes_with_children.contains(&id) =>
            {
                bound(id)
            }
            Type::Array(elem, n) => Type::Array(Box::new(self.annotation_type(*elem)), n),
            Type::DynArray(elem) => Type::DynArray(Box::new(self.annotation_type(*elem))),
            _ => ty,
        }
    }

    pub(super) fn normalize_annotations(&mut self, constructors: &HashSet<usize>) {
        for i in 0..self.structs.len() {
            let def = &self.structs[i];
            let fields = def
                .field_names()
                .iter()
                .cloned()
                .zip(def.field_types().iter())
                .map(|(name, ty)| {
                    // Private component fields are initialized by an exact
                    // constructor and cannot be reassigned, even on subclasses.
                    let ty = if is_component_field(&name) {
                        ty.clone()
                    } else {
                        self.annotation_type(ty.clone())
                    };
                    (name, ty)
                })
                .collect();
            let mut layout = StructDef::new(def.id, def.name.clone(), fields);
            // Nominal JSON binding must distinguish plain structs from
            // classes, including leaf classes without any methods.
            layout.is_class = self.class_methods.contains_key(&def.id.0);
            layout.is_interface = self.interfaces.contains(&def.id);
            self.structs[i] = layout;
        }
        for i in 0..self.functions.len() {
            let f = &self.functions[i];
            let params = f
                .params
                .iter()
                .enumerate()
                .map(|(i, ty)| {
                    if i == 0 && f.method_of.is_some() {
                        ty.clone()
                    } else {
                        self.annotation_type(ty.clone())
                    }
                })
                .collect();
            let result = if constructors.contains(&i) {
                f.result.clone()
            } else {
                self.annotation_type(f.result.clone())
            };
            self.functions[i].params = params;
            self.functions[i].result = result;
        }
        for i in 0..self.globals.len() {
            self.globals[i].ty = self.globals[i].ty.take().map(|ty| self.annotation_type(ty));
        }
        for i in 0..self.contracts.len() {
            let f = &self.contracts[i].sig;
            let params = f
                .params
                .iter()
                .map(|ty| self.annotation_type(ty.clone()))
                .collect();
            let result = self.annotation_type(f.result.clone());
            self.contracts[i].sig.params = params;
            self.contracts[i].sig.result = result;
        }
    }

    pub(super) fn nominal_subtype(&self, mut id: StructId, expected: StructId) -> bool {
        loop {
            if id == expected
                || self
                    .implements
                    .get(&id)
                    .is_some_and(|xs| xs.contains(&expected))
            {
                return true;
            }
            let Some(&parent) = self.parents.get(&id) else {
                return false;
            };
            id = parent;
        }
    }

    pub(super) fn layouts(&self, expected: StructId) -> impl Iterator<Item = StructId> + '_ {
        (0..self.structs.len()).map(StructId).filter(move |id| {
            self.class_methods.contains_key(&id.0) && self.nominal_subtype(*id, expected)
        })
    }

    // Join only object references, never array aliases: mutable arrays are
    // invariant and changing the element constraint would affect every alias.
    pub(super) fn join(&self, a: &Type, b: &Type) -> Option<Type> {
        if a == b {
            return Some(a.clone());
        }
        if matches!((a, b), (Type::I32, Type::I64) | (Type::I64, Type::I32)) {
            return Some(Type::I64);
        }
        if matches!(
            (a, b),
            (Type::I32, Type::Number) | (Type::Number, Type::I32)
        ) {
            return Some(Type::Number);
        }
        let (&Type::Struct(a), &Type::Struct(b)) = (a, b) else {
            return None;
        };
        if self.nominal_subtype(layout(a), layout(b)) {
            return Some(bound(layout(b)));
        }
        let mut common = layout(a);
        loop {
            if self.nominal_subtype(layout(b), common) {
                return Some(bound(common));
            }
            let Some(&parent) = self.parents.get(&common) else {
                break;
            };
            common = parent;
        }
        // Without a common class, infer an interface only if unambiguous.
        // A contextual annotation can still distinguish multiple contracts.
        let mut interfaces = self.interfaces.iter().copied().filter(|&id| {
            self.nominal_subtype(layout(a), id) && self.nominal_subtype(layout(b), id)
        });
        let only = interfaces.next()?;
        interfaces.next().is_none().then(|| bound(only))
    }

    pub(super) fn join_expected(
        &self,
        a: &Type,
        b: &Type,
        expected: Option<&Type>,
    ) -> Option<Type> {
        let joined = self.join(a, b);
        if let Some(expected) = expected
            && joined.as_ref().is_none_or(|ty| !self.accepts(ty, expected))
            && self.accepts(a, expected)
            && self.accepts(b, expected)
        {
            // E.g. siblings independently implement I, but their common
            // class ancestor does not. Use the interface at this boundary.
            Some(expected.clone())
        } else {
            joined
        }
    }

    pub(super) fn accepts(&self, actual: &Type, expected: &Type) -> bool {
        actual == expected
            || matches!(
                (actual, expected),
                (Type::I32, Type::I64 | Type::Number) | (Type::Number, Type::I32)
            )
            || matches!((actual, bound_id(expected)), (Type::Struct(id), Some(to)) if self.nominal_subtype(layout(*id), to))
    }

    pub(super) fn convert(
        &self,
        actual: &Type,
        expected: &Type,
        text: String,
        pos: Pos,
    ) -> Result<String> {
        if actual == expected {
            return Ok(text);
        }
        if self.accepts(actual, expected) {
            match (actual, expected) {
                (Type::I32, Type::I64) => return Ok(format!("i64::from({text})")),
                (Type::I32, Type::Number) => return Ok(format!("f64::from({text})")),
                (Type::Number, Type::I32) => {
                    return Ok(format!("f64_to_i32({text}, {:?})", pos.to_string()));
                }
                _ => {}
            }
            if bound_id(actual).is_none()
                && let Type::Struct(id) = actual
            {
                return Ok(format!("Poly::S{}({text})", id.0));
            }
            return Ok(text); // Upcasting an already tagged value needs no work.
        }
        let message = match (actual, expected) {
            (Type::I64, Type::I32) => "expected an in-range i32 integer",
            (Type::Number, Type::I64) => "expected an in-range i64 integer",
            (Type::I64, Type::Number) => "i64 and f64 require an explicit conversion",
            _ => {
                require(actual, expected, pos)?;
                return Ok(text);
            }
        };
        Err(pos.error(message))
    }

    pub(super) fn emit_poly(&self, code: &mut String) {
        let variants: Vec<_> = (0..self.structs.len())
            .map(StructId)
            .filter(|id| {
                self.classes_with_children.contains(id)
                    || self.parents.contains_key(id)
                    || self.implements.contains_key(id)
            })
            .collect();
        if variants.is_empty() && self.interfaces.is_empty() {
            return;
        }
        code.push_str("#[derive(Clone)]\nenum Poly {\n");
        for id in &variants {
            writeln!(code, "S{}(S{}),", id.0, id.0).unwrap();
        }
        code.push_str(
            "}\nimpl NativeValue for Poly {\nfn node(&self) -> Option<Node> { match self {\n",
        );
        for id in &variants {
            writeln!(code, "Self::S{}(v) => v.node(),", id.0).unwrap();
        }
        if variants.is_empty() {
            code.push_str("_ => unreachable!(),\n");
        }
        code.push_str("}}\nfn item(&self) -> Item { Item::Node(self.node().unwrap()) }\n}\n\
            impl PartialEq for Poly { fn eq(&self, other: &Self) -> bool { same_node(self, other) } }\n\
            impl fmt::Display for Poly { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { display(self.node().unwrap(), f) } }\n");
        // Inherited slots are part of the original allocations. Emit typed
        // accessors only for fields lowered through a polymorphic parent.
        let mut fields: Vec<_> = self.virtual_fields.borrow().iter().copied().collect();
        fields.sort_unstable();
        for (b, slot) in fields {
            let def = &self.structs[b];
            let name = &def.field_names()[slot];
            let ty = rust_type(&def.field_types()[slot]);
            let arms: Vec<_> = self
                .layouts(def.id)
                .map(|id| (id.0, self.structs[id.0].slot(name).unwrap()))
                .collect();
            writeln!(code, "fn get_b{b}_f{slot}(v: &Poly) -> {ty} {{ match v {{").unwrap();
            for &(id, f) in &arms {
                writeln!(code, "Poly::S{id}(v) => v.get_f{f}(),").unwrap();
            }
            code.push_str("_ => unreachable!(\"invalid native class bound\"),\n}}\n");
            writeln!(
                code,
                "fn set_b{b}_f{slot}(v: &Poly, value: {ty}, pos: &str) {{ match v {{"
            )
            .unwrap();
            for &(id, f) in &arms {
                writeln!(code, "Poly::S{id}(v) => v.set_f{f}(value, pos),").unwrap();
            }
            code.push_str("_ => unreachable!(\"invalid native class bound\"),\n}}\n");
        }
    }

    fn dispatches_to_validate(&self) -> impl Iterator<Item = (usize, &Dispatch)> {
        let used: HashSet<_> = self.dispatch_sites.values().copied().collect();
        self.dispatches
            .iter()
            .enumerate()
            .filter(move |(id, _)| *id < self.contracts.len() || used.contains(id))
    }

    pub(super) fn validate_dispatches(&self, modules: &[Linked]) -> ModuleResult<()> {
        // Every contract is checked, independently of whether any call emits
        // a helper for it. This also checks all conversions used by the arms.
        for (id, dispatch) in self.dispatches_to_validate() {
            let sig = &dispatch.sig;
            let kind = if id < self.contracts.len() {
                "interface"
            } else {
                "parent-class"
            };
            for arm in &dispatch.arms {
                let callee = &self.functions[arm.target];
                let error = |problem: &str| {
                    ModuleError::new(
                        &modules[dispatch.module].module.source,
                        dispatch.pos.error(format!(
                            "strict AOT incompatible {kind} {problem} for '{}.{}'",
                            self.structs[arm.layout.0].name, dispatch.name
                        )),
                    )
                };
                if !sig.unit && !arm.box_result && !self.accepts(&callee.result, &sig.result) {
                    return Err(error("return type"));
                }
                for (i, expected) in callee.params.iter().enumerate().skip(1) {
                    let actual = &sig.params[arm.order.get(i).copied().unwrap_or(i)];
                    if *actual != Type::Dynamic && !self.accepts(actual, expected) {
                        return Err(error("parameter type"));
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn emit_dispatches(
        &self,
        code: &mut String,
        modules: &[Linked],
    ) -> ModuleResult<()> {
        for &(id, group) in self.used_dispatches.borrow().iter() {
            let dispatch = &self.dispatches[id];
            let pos = dispatch.pos;
            let located = |e| ModuleError::new(&modules[dispatch.module].module.source, e);
            let f = &dispatch.sig;
            let step = group.map_or_else(String::new, |g| format!("_step{g}"));
            write!(code, "fn dispatch{id}{step}(env: &Env, receiver: Poly").unwrap();
            for (i, ty) in f.params.iter().enumerate().skip(1) {
                let ty = if *ty == Type::Dynamic {
                    "Option<()>".into()
                } else {
                    f.param_type(i)
                };
                write!(code, ", v{i}: {ty}").unwrap();
            }
            let result = group.map_or_else(
                || {
                    if f.unit {
                        "()".into()
                    } else {
                        rust_type(&f.result)
                    }
                },
                |g| format!("Tail{g}"),
            );
            writeln!(code, ") -> {result} {{ match receiver {{").unwrap();
            for arm in &dispatch.arms {
                let target = arm.target;
                let callee = &self.functions[target];
                let values = (1..f.params.len())
                    .map(|i| {
                        let actual = &f.params[i];
                        let expected = &callee.params[i];
                        if *actual == Type::Dynamic {
                            return Ok("None".into());
                        }
                        if i < f.required || actual == expected {
                            self.convert(actual, expected, format!("v{i}"), pos)
                        } else {
                            let converted = self.convert(actual, expected, "value".into(), pos)?;
                            Ok(format!("v{i}.map(|value| {converted})"))
                        }
                    })
                    .collect::<Result<Vec<_>>>()
                    .map_err(located)?
                    .join(",");
                let receiver = inherit::project_receiver("v".into(), &arm.fields);
                let text = if let Some(g) = group
                    && group == callee.tail_group
                    && f.result == callee.result
                {
                    format!("Tail{g}::F{target}({receiver},{values})")
                } else {
                    let call = format!("m{}_f{target}(env,{receiver},{values})", callee.module);
                    let call = if f.unit {
                        call
                    } else {
                        self.convert(&callee.result, &f.result, call, pos)
                            .map_err(located)?
                    };
                    if let Some(g) = group {
                        format!("Tail{g}::Done({call})")
                    } else {
                        call
                    }
                };
                writeln!(code, "Poly::S{}(v) => {text},", arm.layout.0).unwrap();
            }
            code.push_str("_ => unreachable!(\"invalid native dispatch bound\"),\n}}\n");
        }
        Ok(())
    }
}
