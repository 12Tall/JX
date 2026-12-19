//! Discover strict-AOT function instances before lowering. A probe may learn
//! a result from one return (e.g. the base case of a recursive function).
//! It is never a type check: normal lowering still verifies every expression,
//! every return and every assignment against the resulting concrete types.
use super::*;
use crate::lexer::Error;
use crate::syntax::returns_on_all_paths;

const MAX_INSTANCES: usize = 64;
const MAX_TOTAL: usize = 4096;

// Only instantiate the selected JSON wrappers. A writer-only ELF never
// needs to embed the reader or its layout tables.
fn lazy_json(machine: bool, module: &Linked) -> bool {
    machine && module.module.path.as_deref() == Some(Path::new("std.json"))
}

struct Solver<'a> {
    defs: &'a mut Definitions,
    has_methods: bool,
    operators: HashSet<String>,
    // A Dynamic input means an omitted default whose layout needs inference,
    // not a wildcard. Keep it distinct from an explicit argument.
    instances: HashMap<usize, Vec<(Vec<Type>, usize)>>,
    overrides: HashMap<usize, (usize, Option<StructId>)>,
    override_checks: HashMap<usize, usize>,
    count: usize,
    progress: bool,
    revised: bool,
    remaining: usize,
}

pub(super) fn resolve(
    defs: &mut Definitions,
    modules: &[Linked],
    decls: &[FunctionDecl],
) -> ModuleResult<()> {
    // Even fully annotated methods need receiver types at their call sites
    // to discover tail edges and global type dependencies.
    let has_methods = defs
        .class_methods
        .values()
        .any(|methods| !methods.is_empty())
        || !defs.interfaces.is_empty();
    // ELF also collects possible dynamic property payloads, including
    // literals inside fully annotated functions with no globals.
    if !defs.machine
        && !has_methods
        && defs.parents.is_empty()
        && !defs
            .functions
            .iter()
            .any(|f| f.template || f.inferred_result)
    {
        return Ok(());
    }
    let operators = defs
        .class_methods
        .values()
        .flat_map(|m| m.keys())
        .filter(|name| name.starts_with("operator ") || name.as_str() == "compareTo")
        .cloned()
        .collect();
    let mut solver = Solver {
        defs,
        has_methods,
        operators,
        instances: HashMap::new(),
        overrides: HashMap::new(),
        override_checks: HashMap::new(),
        count: 0,
        progress: false,
        revised: false,
        remaining: 8_000_000,
    };
    solver.prepare(modules, decls)?;
    let mut pending: Vec<_> = (0..modules.len()).map(Owner::Module).collect();
    let mut next = 0;
    loop {
        solver.progress = false;
        let mut retry = Vec::new();
        let mut first_error = None;
        // Iterate over calls, never recurse on the Rust stack through the call graph.
        while next < solver.defs.functions.len() || !pending.is_empty() {
            let owner = if let Some(owner) = pending.pop() {
                owner
            } else {
                let id = next;
                next += 1;
                if solver.defs.functions[id].template {
                    continue;
                }
                Owner::Function(id)
            };
            let module = match owner {
                Owner::Module(i) => i,
                Owner::Function(id) => solver.defs.functions[id].module,
            };
            let linked = &modules[module];
            let located = |e| ModuleError::new(&linked.module.source, e);
            let mut probe = Probe {
                solver: &mut solver,
                symbols: &linked.symbols,
                owner,
                initialized: HashSet::new(),
                pending: None,
                result: Type::Dynamic,
            };
            match owner {
                Owner::Module(_) => probe.module(linked),
                Owner::Function(id) => probe.function(id, decls),
            }
            .map_err(located)?;
            if let Some(err) = probe.pending {
                retry.push(owner);
                first_error.get_or_insert_with(|| located(err));
            }
        }
        if solver.revised {
            // A previously published exact result widened to a common bound.
            // Even completed callers may have used the old layout. Revisit
            // them within the same budget, not on ordinary first discoveries.
            solver.revised = false;
            pending = (0..modules.len()).map(Owner::Module).collect();
            next = 0;
            continue;
        }
        if retry.is_empty() {
            break;
        }
        if !solver.progress {
            return Err(first_error.unwrap());
        }
        pending = retry;
    }
    for (i, decl) in decls.iter().enumerate() {
        let f = &solver.defs.functions[i];
        // A public borrow formula is closed and validated before linking.
        // It needs no runtime instance when no borrower calls it.
        if f.template
            && !solver.instances.contains_key(&i)
            && !decl.name.ends_with("#borrow")
            && !lazy_json(solver.defs.machine, &modules[f.module])
        {
            return Err(ModuleError::new(
                &modules[f.module].module.source,
                decl.pos.error(format!(
                    "strict AOT cannot infer signature of '{}' without a call; add parameter types",
                    decl.name
                )),
            ));
        }
    }
    solver.check_override_results(modules, decls)?;
    solver.defs.validate_dispatches(modules)?;
    // Rust recomputes inferred globals via its dependency graph. ELF also
    // needs the solver's nominal join for non-captured conditional bindings.
    for g in &mut solver.defs.globals {
        if !solver.defs.machine && !g.annotated {
            g.ty = None;
        }
    }
    Ok(())
}

impl Solver<'_> {
    fn prepare(&mut self, modules: &[Linked], decls: &[FunctionDecl]) -> ModuleResult<()> {
        let defs = &mut *self.defs;
        let open = |ty: &Type| {
            poly::bound_id(ty).is_some_and(|id| defs.classes_with_children.contains(&id))
        };
        for g in &mut defs.globals {
            if !g.mutable && g.ty.as_ref().is_some_and(open) {
                g.class_bound = g.ty.take();
            }
        }
        let mut default_instances = Vec::new();
        for (id, f) in defs.functions.iter_mut().enumerate() {
            if lazy_json(defs.machine, &modules[f.module]) {
                f.template = true;
            }
            if open(&f.result) {
                f.result_bound = Some(std::mem::replace(&mut f.result, Type::Dynamic));
            }
            if !f.template
                && (f.required..f.params.len())
                    .any(|i| !f.rebound.contains(&i) && open(&f.params[i]))
            {
                // Check the omitted defaults even if all actual calls supply
                // those arguments. Fully annotated bodies are checked eagerly.
                f.template = true;
                default_instances.push(id);
            }
        }
        for (id, decl) in decls.iter().enumerate() {
            if let Some(class) = defs.functions[id].method_of
                && let Some(&parent) = defs.parents.get(&class)
                && let Some((_, name)) = decl.name.split_once('.')
                && let Some(base) = defs.find_method(parent, name, decl.pos).map_err(|e| {
                    ModuleError::new(&modules[defs.functions[id].module].module.source, e)
                })?
            {
                let component = (!base.fields.is_empty()).then_some(base.receiver);
                self.overrides.insert(id, (base.decl, component));
            }
        }
        for id in default_instances {
            let decl = &decls[id];
            let inputs = self.omitted(id);
            self.instance(id, decl.name, decl.pos, inputs)
                .map_err(|e| {
                    ModuleError::new(&modules[self.defs.functions[id].module].module.source, e)
                })?;
        }
        for contract in 0..self.defs.contracts.len() {
            let c = &self.defs.contracts[contract];
            let (name, pos, module, sig) = (c.name.clone(), c.pos, c.module, c.sig.clone());
            let located = |e| ModuleError::new(&modules[module].module.source, e);
            let arms = self.dispatch_arms(&name, pos, &sig).map_err(located)?;
            self.defs.dispatches.push(poly::Dispatch {
                hints: sig.params.clone(),
                sig,
                arms,
                module,
                pos,
                name,
            });
        }
        Ok(())
    }

    fn dispatch_arms(
        &mut self,
        name: &str,
        pos: Pos,
        sig: &Signature,
    ) -> Result<Vec<poly::DispatchArm>> {
        let bound = poly::bound_id(&sig.params[0]).expect("virtual receiver bound");
        let layouts: Vec<_> = self.defs.layouts(bound).collect();
        let mut arms = Vec::with_capacity(layouts.len());
        for layout in layouts {
            let method = self.defs.find_method(layout, name, pos)?.ok_or_else(|| {
                pos.error(format!(
                    "strict AOT missing implementation of '{name}' for '{}'",
                    self.defs.structs[layout.0].name
                ))
            })?;
            let f = &self.defs.functions[method.decl];
            if f.unit != sig.unit || f.required != sig.required || f.param_names != sig.param_names
            {
                return Err(pos.error(format!(
                    "strict AOT incompatible polymorphic signature for '{name}'"
                )));
            }
            let mut inputs = self.omitted(method.decl);
            inputs[0] = Type::Struct(method.receiver);
            for (i, actual) in sig.params.iter().enumerate().skip(1) {
                if *actual == Type::Dynamic {
                    continue;
                } // Omitted at this call site.
                let expected = &f.params[i];
                if *expected == Type::Dynamic
                    || f.specializes_input(self.defs, i) && self.defs.accepts(actual, expected)
                {
                    inputs[i] = actual.clone();
                } else if !self.defs.accepts(actual, expected) {
                    return Err(pos.error(format!(
                        "strict AOT incompatible polymorphic parameter '{}' of '{name}'",
                        f.param_names[i]
                    )));
                }
            }
            arms.push(poly::DispatchArm {
                layout,
                target: self.instance(method.decl, name, pos, inputs)?,
                fields: method.fields,
            });
        }
        Ok(arms)
    }

    fn omitted(&self, id: usize) -> Vec<Type> {
        let f = &self.defs.functions[id];
        let mut inputs = f.params.clone();
        for (i, ty) in inputs.iter_mut().enumerate().skip(f.required) {
            if f.specializes_input(self.defs, i) {
                *ty = Type::Dynamic;
            }
        }
        inputs
    }

    fn instance(&mut self, id: usize, name: &str, pos: Pos, inputs: Vec<Type>) -> Result<usize> {
        let defs = &mut *self.defs;
        let f = &defs.functions[id];
        if !f.template && f.params == inputs {
            return Ok(id);
        }
        let list = self.instances.entry(id).or_default();
        if let Some((_, target)) = list.iter().find(|(key, _)| *key == inputs) {
            return Ok(*target);
        }
        if list.len() >= MAX_INSTANCES || self.count >= MAX_TOTAL {
            return Err(pos.error(format!(
                "strict AOT specialization limit exceeded for '{name}'; add type annotations"
            )));
        }
        let mut instance = f.clone();
        instance.template = false;
        // Do not copy an exact result learned for the original receiver or
        // other arguments. Re-prove it with this specialization's inputs.
        if f.inferred_result || f.result_bound.is_some() {
            instance.result = Type::Dynamic;
        }
        for (i, ty) in inputs.iter().enumerate().skip(f.required) {
            if *ty != Type::Dynamic && f.specializes_input(defs, i) {
                instance.supplied.insert(i);
            }
        }
        instance.params = inputs.clone();
        let target = defs.functions.len();
        defs.functions.push(instance);
        list.push((inputs, target));
        self.count += 1;
        self.progress = true;
        Ok(target)
    }

    // An instantiated override supplies evidence for the ancestor's input
    // types, even when no actual call selected that ancestor. When the
    // ancestor forwards, use the exact component layout instead of its class.
    fn check_override_inputs(
        &mut self,
        id: usize,
        f: &Signature,
        decl: &FunctionDecl,
    ) -> Result<()> {
        let Some(&(base, component)) = self.overrides.get(&f.decl) else {
            return Ok(());
        };
        if self.override_checks.contains_key(&id) {
            return Ok(());
        }
        let ancestor = &self.defs.functions[base];
        let mut inputs = self.omitted(base);
        if let Some(component) = component {
            inputs[0] = Type::Struct(component);
        }
        for (i, ty) in f.params.iter().enumerate().skip(1) {
            if i >= f.required && !f.supplied.contains(&i) {
                continue;
            }
            let bound = &ancestor.params[i];
            if *bound != Type::Dynamic && !self.defs.subtype(ty, bound) {
                return Err(decl.pos.error(format!(
                    "strict AOT incompatible parameter type for override '{}'",
                    decl.name
                )));
            }
            if ancestor.specializes_input(self.defs, i) {
                inputs[i] = ty.clone();
            }
        }
        let target = self.instance(base, decl.name, decl.pos, inputs)?;
        self.override_checks.insert(id, target);
        Ok(())
    }

    fn check_override_results(
        &self,
        modules: &[Linked],
        decls: &[FunctionDecl],
    ) -> ModuleResult<()> {
        let defs = &*self.defs;
        if defs.parents.is_empty() {
            return Ok(());
        }
        for (id, decl) in decls.iter().enumerate() {
            let f = &defs.functions[id];
            let Some(&(base, component)) = self.overrides.get(&id) else {
                continue;
            };
            let (class, method) = decl.name.split_once('.').unwrap();
            // The contract bridge upcasts the original result, e.g. an
            // inherited `return this` to the newly implemented interface.
            // Its own body and every dispatch arm are checked separately.
            if modules[f.module]
                .module
                .parents
                .get(class)
                .is_some_and(|p| p.bridges.contains(method))
            {
                continue;
            }
            let ancestor = &defs.functions[base];
            if !f.inferred_result && !ancestor.inferred_result && !f.unit && !ancestor.unit {
                continue; // Both annotations were checked by the shared linker.
            }
            let instances = |id| {
                self.instances
                    .get(&id)
                    .into_iter()
                    .flatten()
                    .map(|(key, target)| (key, *target))
            };
            let canonical = |id: usize| {
                let sig = &defs.functions[id];
                (!sig.template).then_some((&sig.params, id))
            };
            for (key, target) in canonical(id).into_iter().chain(instances(id)) {
                let child = &defs.functions[target];
                let comparable = canonical(base)
                    .into_iter()
                    .chain(instances(base))
                    .filter(|(inputs, _)| inputs[1..] == key[1..]);
                let receiver = component.map(Type::Struct);
                let receiver = receiver.as_ref().unwrap_or(&key[0]);
                let other = comparable
                    .filter(|(inputs, _)| &inputs[0] == receiver)
                    .map(|(_, i)| i)
                    .next()
                    .or_else(|| self.override_checks.get(&target).copied());
                let parent_bound = ancestor.result_bound.as_ref().or_else(|| {
                    (!ancestor.inferred_result && !ancestor.unit).then_some(&ancestor.result)
                });
                let other = other.map(|i| &defs.functions[i]);
                let incompatible = if child.unit || ancestor.unit {
                    child.unit != ancestor.unit
                } else if let Some(bound) = parent_bound.or_else(|| other.map(|f| &f.result)) {
                    !defs.subtype(&child.result, bound)
                } else {
                    false
                };
                if incompatible {
                    return Err(ModuleError::new(
                        &modules[f.module].module.source,
                        decl.pos.error(format!(
                            "strict AOT incompatible return type for override '{method}'"
                        )),
                    ));
                }
            }
        }
        Ok(())
    }
}

struct Probe<'a, 'b> {
    solver: &'a mut Solver<'b>,
    symbols: &'a Symbols<'a>,
    owner: Owner,
    // A known type from a prior inference pass is not a runtime value.
    // Track completed module initializers afresh on every pass.
    initialized: HashSet<usize>,
    pending: Option<Error>,
    result: Type,
}

impl Probe<'_, '_> {
    // Unrelated objects can use the same key, and an assignment may change
    // the type of a property. Keep possible layouts, never a type per key.
    fn dynamic_layout(&mut self, ty: Type, pos: Pos) {
        // The object itself is already known even if a forward call hasn't
        // supplied the layout of its payload. Retry that owner explicitly.
        if ty == Type::Dynamic {
            self.defer(pos, "dynamic property value");
            return;
        }
        let layouts = &mut self.solver.defs.dynamic_layouts;
        if matches!(
            ty,
            Type::Array(..) | Type::DynArray(_) | Type::Struct(_) | Type::String
        ) && !layouts.contains(&ty)
        {
            layouts.push(ty);
        }
    }

    fn defer(&mut self, pos: Pos, what: &str) {
        self.pending.get_or_insert_with(|| {
            pos.error(format!(
                "strict AOT cannot infer {what}; add a type annotation"
            ))
        });
    }

    fn module(&mut self, linked: &Linked) -> Result<()> {
        self.statements(&linked.module.body, &mut SlotScope::default(), true)?;
        // A later pass can learn a global from a callee or a forward global.
        for decl in &linked.globals {
            for (i, name) in decl.stmt.kind.declared_names().enumerate() {
                if self.solver.defs.globals[decl.first + i].ty.is_none() {
                    self.defer(decl.stmt.pos, &format!("the type of '{name}'"));
                }
            }
        }
        Ok(())
    }

    fn function(&mut self, id: usize, decls: &[FunctionDecl]) -> Result<()> {
        let f = self.solver.defs.functions[id].clone();
        let decl = &decls[f.decl];
        self.solver.check_override_inputs(id, &f, decl)?;
        let needs_result = f.inferred_result || f.result_bound.is_some();
        if !f.unit && !returns_on_all_paths(decl.body) {
            if self.solver.defs.machine && f.inferred_result {
                // Falling through is an implicit return of null.
                self.result = variant();
            } else {
                return Err(decl.pos.error(format!(
                    "strict AOT requires a value on every return path of '{}'",
                    decl.name
                )));
            }
        }
        let mut params = SlotScope::with_params(
            decl.params
                .iter()
                .zip(&f.params)
                .map(|(p, ty)| (p.name.as_str(), ty.clone())),
            f.required,
        );
        for (i, p) in decl.params.iter().enumerate() {
            if let Some(pattern) = &p.pattern {
                self.pattern(pattern, &f.params[i], &mut params, false);
            }
            if let Some(default) = &p.default {
                if !f.supplied.contains(&i) {
                    let ty = self.expr(default, &params)?;
                    if f.params[i] == Type::Dynamic {
                        if ty == Type::Dynamic {
                            self.defer(default.pos, &format!("default for '{}'", p.name));
                        } else {
                            let bound = &self.solver.defs.functions[f.decl].params[i];
                            if *bound != Type::Dynamic {
                                self.solver.defs.require_subtype(&ty, bound, default.pos)?;
                            }
                            self.solver.defs.functions[id].params[i] = ty.clone();
                            self.solver.progress = true;
                        }
                        params.define(&p.name, ty, true);
                        continue;
                    }
                }
                params.initialize_param(&p.name);
            }
        }
        self.block(decl.body, &params)?;
        if needs_result {
            if self.result == Type::Dynamic {
                self.defer(decl.pos, &format!("return type of '{}'", decl.name));
            } else if self.result != f.result {
                self.solver.revised |= f.result != Type::Dynamic;
                self.solver.defs.functions[id].result = self.result.clone();
                self.solver.progress = true;
            }
        }
        Ok(())
    }

    fn block<'a>(&mut self, body: &'a [Stmt], vars: &'a SlotScope<'a>) -> Result<()> {
        self.statements(body, &mut SlotScope::new(Some(vars), body), false)
    }

    fn define<'a>(&mut self, name: &'a str, ty: Type, vars: &mut SlotScope<'a>, global: bool) {
        if !global {
            vars.define(name, ty, true);
        } else if let Symbol::Global(id) = self.symbols[name].symbol {
            if self.solver.defs.machine {
                self.initialized.insert(id);
            }
            if ty == Type::Dynamic {
                return;
            }
            let g = &mut self.solver.defs.globals[id];
            if g.ty.is_none()
                || ((!g.annotated || g.class_bound.is_some()) && g.ty.as_ref() != Some(&ty))
            {
                self.solver.revised |= g.ty.is_some();
                g.ty = Some(ty);
                self.solver.progress = true;
            }
        }
    }

    fn pattern<'a>(
        &mut self,
        pattern: &'a Pattern,
        ty: &Type,
        vars: &mut SlotScope<'a>,
        global: bool,
    ) {
        for (i, b) in pattern.bindings.iter().enumerate() {
            let value = match &b.field {
                Some(name) => {
                    let field = self.property(ty, name);
                    // A private or absent field cannot supply a global type.
                    // Keep its actual access diagnostic if no retry resolves it.
                    if global && matches!(ty, Type::Struct(_)) && field == Type::Dynamic {
                        self.pending
                            .get_or_insert_with(|| missing_property(name, b.pos));
                    }
                    field
                }
                None if i == 0
                    && pattern.fallible == Some(crate::syntax::PairValue::ByteLength) =>
                {
                    Type::I32
                }
                None => element(ty),
            };
            self.define(&b.name, value, vars, global);
        }
    }

    fn statements<'a>(
        &mut self,
        body: &'a [Stmt],
        vars: &mut SlotScope<'a>,
        global: bool,
    ) -> Result<()> {
        use Statement::*;
        for stmt in body {
            match &stmt.kind {
                Define(p, mutable, value) => {
                    let annotation = if p.ty == Type::Dynamic {
                        None
                    } else {
                        Some(
                            self.solver
                                .defs
                                .annotation_type(self.solver.defs.scalar_annotation(
                                    self.symbols,
                                    &p.ty,
                                    p.pos,
                                )?),
                        )
                    };
                    let ty = self.expr_hint(value, vars, annotation.as_ref(), false)?;
                    let ty = match annotation {
                        Some(annotation)
                            if *mutable || !self.solver.defs.open_class(&annotation) =>
                        {
                            annotation
                        }
                        _ => ty,
                    };
                    self.define(&p.name, ty, vars, global);
                }
                DefinePattern(pattern, _, value) => {
                    let ty = self.expr(value, vars)?;
                    self.pattern(pattern, &ty, vars, global);
                }
                Return(e)
                    if empty_return(e)
                        && matches!(self.owner, Owner::Function(id) if self.solver.defs.functions[id].unit) =>
                    {}
                Return(e) => {
                    let hint = match self.owner {
                        Owner::Function(id) => {
                            let f = &self.solver.defs.functions[id];
                            f.result_bound
                                .clone()
                                .or_else(|| (!f.inferred_result).then(|| f.result.clone()))
                        }
                        _ => None,
                    };
                    let ty = self.expr_hint(e, vars, hint.as_ref(), false)?;
                    self.result = self.join_values(self.result.clone(), ty, hint.as_ref(), e.pos);
                }
                Defer {
                    call:
                        Expr {
                            kind: Expression::Call(n, args),
                            ..
                        },
                    ..
                } if matches!(n.as_str(), "#print" | "#parallelAll" | "#parallel") => {
                    for e in &args.values {
                        self.expr(e, vars)?;
                    }
                }
                Throw(e) | Evaluate(e) | Defer { call: e, .. } => {
                    self.expr_used(e, vars, true)?;
                }
                Assign(name, e) => {
                    if self.solver.defs.machine
                        && matches!(self.owner, Owner::Function(_))
                        && vars.resolve(name, stmt.pos)?.is_none()
                        && let Some(Symbol::Global(id)) =
                            self.symbols.get(name.as_str()).map(|b| b.symbol)
                    {
                        self.solver.defs.globals[id].captured = true;
                    }
                    self.expr(e, vars)?;
                }
                AssignIndex {
                    target, index, rhs, ..
                } => {
                    self.expr(target, vars)?;
                    self.expr(index, vars)?;
                    self.expr(rhs, vars)?;
                }
                AssignProperty {
                    target,
                    rhs,
                    update,
                    ..
                } => {
                    let base = self.expr(target, vars)?;
                    let ty = self.expr(rhs, vars)?;
                    if self.solver.defs.machine && update.is_none() {
                        match &base {
                            Type::Dynamic => self.defer(target.pos, "property receiver"),
                            Type::Named(n) if n == "#object" || n == "#variant" => {
                                self.dynamic_layout(ty, rhs.pos);
                            }
                            _ => {}
                        }
                    }
                }
                Print(args) => {
                    for e in args {
                        self.expr(e, vars)?;
                    }
                }
                Block(inner) => self.block(inner, vars)?,
                Try(body, handler) => {
                    self.block(body, vars)?;
                    let mut header = SlotScope::new(Some(vars), &[]);
                    header.define("#caught", Type::String, false);
                    self.block(handler, &header)?;
                }
                If(test, yes, no) => {
                    self.expr(test, vars)?;
                    self.block(yes, vars)?;
                    self.block(no, vars)?;
                }
                While(test, inner) | DoWhile(test, inner) => {
                    self.expr(test, vars)?;
                    self.block(inner, vars)?;
                }
                Switch(value, arms) => {
                    self.expr(value, vars)?;
                    for arm in arms {
                        if let Some(test) = &arm.test {
                            self.expr(test, vars)?;
                        }
                        self.block(&arm.body, vars)?;
                    }
                }
                For {
                    init,
                    test,
                    step,
                    body,
                } => {
                    let init = init
                        .as_deref()
                        .map(std::slice::from_ref)
                        .unwrap_or_default();
                    let mut header = SlotScope::new(Some(vars), init);
                    self.statements(init, &mut header, false)?;
                    self.expr(test, &header)?;
                    if let Some(step) = step {
                        self.statements(std::slice::from_ref(step), &mut header, false)?;
                    }
                    self.block(body, &header)?;
                }
                ForIn {
                    source,
                    end,
                    indexed,
                    body,
                } => {
                    let ty = self.expr(source, vars)?;
                    let item = if let Some(end) = end {
                        self.expr(end, vars)?;
                        Type::I32
                    } else {
                        element(&ty)
                    };
                    let mut header = SlotScope::new(Some(vars), &[]);
                    header.define("#item", item, false);
                    if *indexed {
                        header.define("#index", Type::I32, false);
                    }
                    self.block(body, &header)?;
                }
                StructDecl(..) | Function(..) | Break | Continue => {}
            }
        }
        Ok(())
    }

    fn property(&self, ty: &Type, name: &str) -> Type {
        match ty {
            Type::Named(n) if n == "#object" || n == "#variant" => variant(),
            Type::Struct(id) => {
                let def = &self.solver.defs.structs[poly::layout(*id).0];
                def.slot(name)
                    .map_or(Type::Dynamic, |i| def.field_types()[i].clone())
            }
            Type::String | Type::Array(..) | Type::DynArray(_) if name == "length" => Type::I32,
            _ => Type::Dynamic,
        }
    }

    fn expr(&mut self, e: &Expr, vars: &SlotScope) -> Result<Type> {
        self.expr_used(e, vars, false)
    }

    fn expr_used(&mut self, e: &Expr, vars: &SlotScope, discard: bool) -> Result<Type> {
        self.expr_hint(e, vars, None, discard)
    }

    // A value and null share a dynamic result slot. Record the concrete
    // payload for printing and indexing, independent of branch order.
    fn join_values(&mut self, a: Type, b: Type, hint: Option<&Type>, pos: Pos) -> Type {
        if self.solver.defs.machine && (is_variant(&a) || is_variant(&b)) {
            let other = if is_variant(&a) { b } else { a };
            if other != Type::Dynamic {
                self.dynamic_layout(other, pos);
            }
            return variant();
        }
        self.join(a, b, hint)
    }

    fn join(&self, a: Type, b: Type, hint: Option<&Type>) -> Type {
        if a == Type::Dynamic {
            return b;
        }
        if b == Type::Dynamic {
            return a;
        }
        self.solver.defs.join_expected(&a, &b, hint).unwrap_or(a)
    }

    fn expr_hint(
        &mut self,
        e: &Expr,
        vars: &SlotScope,
        hint: Option<&Type>,
        discard: bool,
    ) -> Result<Type> {
        use Expression::*;
        let pos = e.pos;
        self.solver.remaining = self.solver.remaining.checked_sub(1).ok_or_else(|| {
            pos.error("strict AOT inference work limit exceeded; add type annotations")
        })?;
        Ok(match &e.kind {
            Literal(Value::Int(_)) if hint == Some(&Type::I64) => Type::I64,
            Literal(Value::Int(_)) => Type::I32,
            Literal(Value::Long(_)) => Type::I64,
            Literal(Value::Kernel(_)) => Type::Kernel,
            Literal(Value::Bool(_)) => Type::Bool,
            Literal(Value::Text(_)) => Type::String,
            Literal(Value::Null) if self.solver.defs.machine => variant(),
            Literal(Value::Number(_)) => Type::Number,
            Literal(Value::JsonNamespace) => {
                return Err(pos.error("dynamic JSON values require the VM"));
            }
            Literal(Value::Null) => return Err(pos.error("strict AOT does not support null")),
            Literal(_) => return Err(pos.error("unsupported literal")),
            Name(name) => {
                if let Some(v) = vars.resolve(name, pos)? {
                    v.ty
                } else if let Some(Symbol::Global(id)) =
                    self.symbols.get(name.as_str()).map(|b| b.symbol)
                {
                    // Functions and imports have no local initializer here.
                    // Self and forward reads need the same checked cell, even
                    // when the expression might skip the read at runtime.
                    if self.solver.defs.machine && !self.initialized.contains(&id) {
                        self.solver.defs.globals[id].captured = true;
                    }
                    if let Some(ty) = &self.solver.defs.globals[id].ty {
                        ty.clone()
                    } else {
                        if self.has_polymorphism() {
                            self.defer(pos, &format!("the type of '{name}'"));
                        }
                        Type::Dynamic
                    }
                } else {
                    if name == "JSON" && !self.symbols.contains_key("JSON") {
                        return Err(pos.error("dynamic JSON operations require the VM"));
                    }
                    return Err(pos.error(format!("unknown variable '{name}'")));
                }
            }
            Unary(op, arg) => {
                let ty = self.expr_hint(arg, vars, hint, false)?;
                if *op == "!" { Type::Bool } else { ty }
            }
            Binary(op, lhs, rhs) => {
                let a = self.expr(lhs, vars)?;
                let b = self.expr(rhs, vars)?;
                match *op {
                    "==" | "!=" | "<" | ">" | "<=" | ">=" => Type::Bool,
                    _ if is_variant(&a) || is_variant(&b) => variant(),
                    _ if *op == "/" && a != Type::I64 && b != Type::I64 => Type::Number,
                    _ if a == Type::Number || b == Type::Number => Type::Number,
                    _ if a == Type::I64 || b == Type::I64 => Type::I64,
                    "+" => known(a, b),
                    _ => Type::I32,
                }
            }
            Choose(test, yes, no) => {
                self.expr(test, vars)?;
                let a = self.expr_hint(yes, vars, hint, false)?;
                let b = self.expr_hint(no, vars, hint, false)?;
                self.join_values(a, b, hint, pos)
            }
            Template(parts) => {
                for p in parts {
                    self.expr(p, vars)?;
                }
                Type::String
            }
            Record(kind, fields) => {
                for f in fields {
                    let ty = self.expr(&f.value, vars)?;
                    if matches!(kind, RecordKind::Object) && self.solver.defs.machine {
                        self.dynamic_layout(ty, f.value.pos);
                    }
                }
                match kind {
                    RecordKind::Object if self.solver.defs.machine => Type::Named("#object".into()),
                    RecordKind::Object => {
                        return Err(
                            pos.error("strict AOT does not support dynamic object literals")
                        );
                    }
                    RecordKind::Named(name) => {
                        match self.symbols.get(name.as_str()).map(|b| b.symbol) {
                            Some(Symbol::Struct { id, .. })
                                if self.solver.defs.interfaces.contains(&id) =>
                            {
                                return Err(
                                    pos.error(format!("cannot construct interface '{name}'"))
                                );
                            }
                            Some(Symbol::Struct { id, .. }) => Type::Struct(id),
                            _ => return Err(pos.error(format!("unknown struct '{name}'"))),
                        }
                    }
                    RecordKind::Struct(def) => Type::Struct(def.id),
                }
            }
            Array(values) => {
                let elem = match hint {
                    Some(Type::Array(elem, _) | Type::DynArray(elem)) => Some(elem.as_ref()),
                    _ => None,
                };
                let mut ty = Type::Dynamic;
                for value in values {
                    let other = self.expr_hint(value, vars, elem, false)?;
                    ty = self.join(ty, other, elem);
                }
                if let Some(hint) = hint.filter(|_| elem.is_some()) {
                    return Ok(hint.clone());
                }
                if ty == Type::Dynamic {
                    Type::Dynamic
                } else if type_depth(&ty) >= NESTING_LIMIT {
                    return Err(pos.error(format!(
                        "strict AOT type nesting limit exceeded (maximum {NESTING_LIMIT} levels)"
                    )));
                } else {
                    Type::Array(Box::new(ty), values.len())
                }
            }
            Index(base, idx) => {
                self.expr(idx, vars)?;
                element(&self.expr(base, vars)?)
            }
            Property(base, name) => {
                let ty = self.expr(base, vars)?;
                let field = self.property(&ty, name);
                if field == Type::Dynamic && matches!(ty, Type::Struct(_)) {
                    // Report the inaccessible field, not a later failure to
                    // infer the receiver of a chained method call.
                    self.pending
                        .get_or_insert_with(|| missing_property(name, pos));
                }
                field
            }
            Arithmetic(op, args) => {
                let name = crate::syntax::infix_method(op).unwrap();
                let result = self.method_call(name, args, e, vars, false)?;
                if name == "compareTo" {
                    Type::Bool
                } else {
                    result
                }
            }
            MethodCall { method, args } => self.method_call(method, args, e, vars, discard)?,
            Call(name, args) => {
                if let Some(kind) = loan::Kind::from_name(name) {
                    let (operands, _) = kind.operands(args, pos)?;
                    let mut last = Type::Dynamic;
                    for (i, arg) in operands.iter().enumerate() {
                        let hint = kind.is_index(i).then_some(&Type::I32);
                        last = self.expr_hint(arg, vars, hint, false)?;
                    }
                    return Ok(match kind {
                        loan::Kind::Scalar | loan::Kind::Move | loan::Kind::FieldGuard => last,
                        loan::Kind::Index
                        | loan::Kind::Range
                        | loan::Kind::Offset
                        | loan::Kind::Guard { .. } => Type::I32,
                    });
                }
                if let Some(v) = vars.resolve(name, pos)? {
                    if v.initialized {
                        return Err(pos.error(format!("'{name}' is not callable")));
                    }
                    return Ok(Type::Dynamic); // TDZ trap: the arguments cannot execute.
                }
                let values = args
                    .values
                    .iter()
                    .map(|e| self.expr(e, vars))
                    .collect::<Result<Vec<_>>>()?;
                if name == "#String"
                    || (name == "String" && !self.symbols.contains_key(name.as_str()))
                {
                    Type::String
                } else if let Some(target) = Type::numeric_target(name)
                    && !self.symbols.contains_key(name.as_str())
                {
                    numeric_argument(name, args, pos)?;
                    target
                } else if let Some(Symbol::Builtin(f)) =
                    self.symbols.get(name.as_str()).map(|b| b.symbol)
                {
                    f.check(values.len(), !args.named.is_empty(), pos)?;
                    if matches!(
                        f,
                        crate::stdlib::Builtin::Abs | crate::stdlib::Builtin::Clamp
                    ) {
                        if values.contains(&Type::Dynamic) {
                            Type::Dynamic
                        } else if values.iter().any(is_variant) {
                            // The default backend dispatches on property tags.
                            // A statically wide operand fixes the result width.
                            if values.contains(&Type::I64) {
                                Type::I64
                            } else if values.contains(&Type::Number) {
                                Type::Number
                            } else {
                                variant()
                            }
                        } else {
                            f.math_overload(&values, pos)?.signature().1
                        }
                    } else if matches!(f, crate::stdlib::Builtin::Min | crate::stdlib::Builtin::Max)
                        && values.contains(&Type::I64)
                    {
                        Type::I64
                    } else {
                        f.signature().1
                    }
                } else {
                    let id = self
                        .symbols
                        .get(name.as_str())
                        .and_then(|b| b.symbol.function_id())
                        .ok_or_else(|| unknown_call(self.solver.defs, self.symbols, name, pos))?;
                    self.call(id, name, args, e, values)?
                }
            }
        })
    }

    fn method_call(
        &mut self,
        method: &str,
        args: &CallArgs,
        expr: &Expr,
        vars: &SlotScope,
        discard: bool,
    ) -> Result<Type> {
        let pos = expr.pos;
        let [receiver, explicit @ ..] = args.values.as_slice() else {
            unreachable!("method calls carry a receiver")
        };
        if self.solver.defs.machine
            && matches!(method, "has" | "stringify" | "parse")
            && matches!(&receiver.kind, Expression::Name(name) if name == "JSON")
            && !self.symbols.contains_key("JSON")
            && vars.resolve("JSON", receiver.pos)?.is_none()
        {
            if method == "parse" {
                if explicit.len() != 1 || !args.named.is_empty() {
                    return Err(pos.error("JSON.parse expects one string"));
                }
                self.expr(&explicit[0], vars)?;
                self.dynamic_layout(Type::DynArray(Box::new(variant())), pos);
                return Ok(variant());
            }
            if method == "stringify" {
                if explicit.len() != 1 || !args.named.is_empty() {
                    return Err(pos.error("JSON.stringify expects one value"));
                }
                self.expr(&explicit[0], vars)?;
                return Ok(Type::String);
            }
            if explicit.len() != 2 || !args.named.is_empty() {
                return Err(pos.error("JSON.has expects an object and a string key"));
            }
            for arg in explicit {
                self.expr(arg, vars)?;
            }
            return Ok(Type::Bool);
        }
        let ty = self.expr(receiver, vars)?;
        let site = (self.owner, expr as *const Expr);
        if let Expression::Arithmetic(op, _) = &expr.kind
            && !matches!(ty, Type::Struct(_))
        {
            let rhs = self.expr(&explicit[0], vars)?;
            if ty == Type::Dynamic && self.solver.operators.contains(method) {
                self.defer(pos, &format!("left operand of '{op}'"));
                return Ok(Type::Dynamic);
            }
            self.solver.defs.sites.remove(&site);
            self.solver.defs.dispatch_sites.remove(&site);
            if is_variant(&ty) || is_variant(&rhs) {
                return Ok(variant());
            }
            return Ok(
                if *op == "/" && ty != Type::I64 && rhs != Type::I64
                    || ty == Type::Number
                    || rhs == Type::Number
                {
                    Type::Number
                } else if ty == Type::I64 || rhs == Type::I64 {
                    Type::I64
                } else if *op == "+" {
                    known(ty, rhs)
                } else {
                    Type::I32
                },
            );
        }
        if let Some(bound) = poly::bound_id(&ty) {
            self.solver.defs.sites.remove(&site);
            return self.virtual_call(bound, method, args, expr, vars, discard);
        }
        if ty != Type::Dynamic {
            self.solver.defs.dispatch_sites.remove(&site);
        }
        if let Type::Struct(layout) = ty
            && let Some(target) = self.solver.defs.method(layout, method, self.owner, pos)?
        {
            let id = target.decl;
            let method = inherit::display_method(method);
            if self.solver.defs.functions[id].unit && !discard && !self.solver.defs.machine {
                return Err(unit_method_value(method, pos));
            }
            let mut values = Vec::with_capacity(args.values.len());
            values.push(Type::Struct(target.receiver));
            for arg in explicit {
                values.push(self.expr(arg, vars)?);
            }
            return self.call(id, method, args, expr, values);
        }
        if ty == Type::Dynamic && self.solver.has_methods {
            // Unlike a name, a receiver with unknown type cannot pick a
            // definition. Still visit its arguments for their own calls.
            for arg in explicit {
                self.expr(arg, vars)?;
            }
            self.defer(receiver.pos, &format!("receiver type of method '{method}'"));
            return Ok(Type::Dynamic);
        }
        if !args.named.is_empty() {
            return Err(pos.error(format!("method '{method}' does not accept named arguments")));
        }
        for arg in explicit {
            self.expr(arg, vars)?;
        }
        // As for operators, actual operand type checks belong to lowering.
        Ok(match method {
            "slice" => Type::String,
            "pop" => element(&ty),
            _ => Type::I32,
        })
    }

    fn virtual_call(
        &mut self,
        bound: StructId,
        name: &str,
        args: &CallArgs,
        expr: &Expr,
        vars: &SlotScope,
        discard: bool,
    ) -> Result<Type> {
        let site = (self.owner, expr as *const Expr);
        let pos = expr.pos;
        if self.solver.defs.interfaces.contains(&bound) {
            let id = *self
                .solver
                .defs
                .interface_methods
                .get(&(bound, name.into()))
                .ok_or_else(|| pos.error(format!("unknown interface method '{name}'")))?;
            let sig = self.solver.defs.dispatches[id].sig.clone();
            let slots = call_slots(name, args, &sig, pos)?;
            for (slot, arg) in slots.into_iter().zip(&args.values).skip(1) {
                self.expr_hint(arg, vars, Some(&sig.params[slot]), false)?;
            }
            self.solver.defs.dispatch_sites.insert(site, id);
            return Ok(sig.result);
        }
        let base = self
            .solver
            .defs
            .find_method(bound, name, pos)?
            .ok_or_else(|| pos.error(format!("unknown method '{name}'")))?;
        let mut sig = self.solver.defs.functions[base.decl].clone();
        if sig.unit && !discard && !self.solver.defs.machine {
            return Err(unit_method_value(name, pos));
        }
        let slots = call_slots(name, args, &sig, pos)?;
        let hints = sig.params.clone();
        sig.params.fill(Type::Dynamic);
        sig.params[0] = poly::bound(bound);
        let mut ready = true;
        for (slot, arg) in slots.into_iter().zip(&args.values).skip(1) {
            let hint = (hints[slot] != Type::Dynamic).then_some(&hints[slot]);
            let ty = self.expr_hint(arg, vars, hint, false)?;
            sig.params[slot] = hint.cloned().unwrap_or(ty);
            ready &= sig.params[slot] != Type::Dynamic;
        }
        if !ready {
            self.defer(pos, &format!("arguments of polymorphic method '{name}'"));
            return Ok(Type::Dynamic);
        }
        let arms = self.solver.dispatch_arms(name, pos, &sig)?;
        if let Some(bound) = &sig.result_bound {
            sig.result = bound.clone();
        } else if sig.inferred_result {
            sig.result = Type::Dynamic;
            for arm in &arms {
                let result = &self.solver.defs.functions[arm.target].result;
                if *result == Type::Dynamic {
                    self.defer(pos, &format!("return type of polymorphic method '{name}'"));
                } else if sig.result == Type::Dynamic {
                    sig.result = result.clone();
                } else {
                    sig.result = self.solver.defs.join(&sig.result, result).ok_or_else(|| pos.error(format!(
                        "strict AOT incompatible polymorphic return types for '{name}'; add a common return type annotation"
                    )))?;
                }
            }
        }
        let result = if sig.unit && self.solver.defs.machine {
            variant()
        } else {
            sig.result.clone()
        };
        let defs = &mut *self.solver.defs;
        let module = match self.owner {
            Owner::Module(i) => i,
            Owner::Function(id) => defs.functions[id].module,
        };
        let dispatch = poly::Dispatch {
            sig,
            hints,
            arms,
            module,
            pos,
            name: name.into(),
        };
        if let Some(&id) = defs.dispatch_sites.get(&site) {
            defs.dispatches[id] = dispatch;
        } else {
            defs.dispatch_sites.insert(site, defs.dispatches.len());
            defs.dispatches.push(dispatch);
        }
        Ok(result)
    }

    fn has_polymorphism(&self) -> bool {
        !self.solver.defs.parents.is_empty() || !self.solver.defs.interfaces.is_empty()
    }

    fn call_result(&mut self, id: usize, name: &str, pos: Pos) -> Type {
        let f = &self.solver.defs.functions[id];
        if f.unit && self.solver.defs.machine {
            return variant();
        }
        let result = f.result.clone();
        // A forward call may later contribute a different subclass to a
        // conditional. Revisit the caller even if the other arm already gave
        // it a provisional result, including an exact parent layout.
        if !f.unit && result == Type::Dynamic && self.has_polymorphism() {
            self.defer(pos, &format!("return type of '{name}'"));
        }
        result
    }

    fn call(
        &mut self,
        id: usize,
        name: &str,
        args: &CallArgs,
        expr: &Expr,
        values: Vec<Type>,
    ) -> Result<Type> {
        let pos = expr.pos;
        let defs = &*self.solver.defs;
        let f = &defs.functions[id];
        let site = (self.owner, expr as *const Expr);
        let inherited = f.method_of.is_some() && values.first() != f.params.first();
        // A concrete argument to an interface-typed function can bypass its
        // runtime dispatch. Keep the generic implementation for unknown or
        // reassigned values, and never reject a call just to optimize it.
        let direct_interface = |slot: usize| {
            slot < f.required
                && !f.rebound.contains(&slot)
                && poly::bound_id(&f.params[slot]).is_some_and(|id| defs.interfaces.contains(&id))
        };
        let specialize = !inherited
            && !f.template
            && !f.unit
            && f.method_of.is_none()
            && !defs.interfaces.is_empty()
            && (0..f.required).any(direct_interface)
            && self.solver.count < MAX_TOTAL
            && self
                .solver
                .instances
                .get(&id)
                .is_none_or(|list| list.len() < MAX_INSTANCES);
        if !specialize
            && !inherited
            && !f.template
            && !(0..f.params.len()).any(|i| f.specializes_input(defs, i))
        {
            if f.method_of.is_some() {
                self.solver.defs.sites.insert(site, id);
            }
            return Ok(self.call_result(id, name, pos));
        }
        let slots = call_slots(name, args, f, pos)?;
        let mut inputs = self.solver.omitted(id);
        for ((slot, ty), arg) in slots.into_iter().zip(values).zip(&args.values) {
            let bound = &f.params[slot];
            if specialize
                && direct_interface(slot)
                && matches!(ty, Type::Struct(_))
                && poly::bound_id(&ty).is_none()
                && defs.accepts(&ty, bound)
                && !matches!(arg.kind, Expression::Choose(..))
            {
                inputs[slot] = ty;
                continue;
            }
            if !(f.specializes_input(defs, slot) || slot == 0 && inherited) {
                continue;
            }
            if ty == Type::Dynamic {
                // The declaration's own implementation may already have a
                // result, but a different receiver/argument can specialize to
                // another layout. Only a closed annotation is safe to publish.
                let result = if f.inferred_result || f.result_bound.is_some() {
                    Type::Dynamic
                } else {
                    f.result.clone()
                };
                self.defer(
                    pos,
                    &format!(
                        "argument {} of '{name}'",
                        slot + 1 - usize::from(f.method_of.is_some())
                    ),
                );
                return Ok(result);
            }
            if *bound != Type::Dynamic {
                defs.require_subtype(&ty, bound, pos)?;
            }
            inputs[slot] = ty;
        }
        let target = self.solver.instance(id, name, pos, inputs)?;
        self.solver.defs.sites.insert(site, target);
        Ok(self.call_result(target, name, pos))
    }
}

fn known(a: Type, b: Type) -> Type {
    if a == Type::Dynamic { b } else { a }
}

fn variant() -> Type {
    Type::Named("#variant".into())
}

fn is_variant(ty: &Type) -> bool {
    matches!(ty, Type::Named(n) if n == "#variant")
}

fn element(ty: &Type) -> Type {
    match ty {
        t if is_variant(t) => variant(),
        Type::String => Type::String,
        Type::Array(t, _) | Type::DynArray(t) => *t.clone(),
        _ => Type::Dynamic,
    }
}
