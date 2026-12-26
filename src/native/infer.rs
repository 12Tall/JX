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
    array_guards: HashMap<usize, usize>,
    lambda_sets: HashMap<LambdaSet, StructId>,
    lambda_views: HashMap<StructId, LambdaView>,
    overrides: HashMap<usize, (usize, Option<StructId>)>,
    override_checks: HashMap<usize, usize>,
    count: usize,
    progress: bool,
    revised: bool,
    remaining: usize,
}

// Independent arrays can acquire different elements even if their initial
// contents match. Only alternatives of a single expression or function
// result (None) share a view when their original layouts agree.
#[derive(PartialEq, Eq, Hash)]
struct LambdaSet {
    owner: Owner,
    destination: Option<LambdaSite>,
    layouts: Vec<StructId>,
}

struct LambdaView {
    representative: StructId,
    boxed: bool,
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
        array_guards: HashMap::new(),
        lambda_sets: HashMap::new(),
        lambda_views: HashMap::new(),
        overrides: HashMap::new(),
        override_checks: HashMap::new(),
        count: 0,
        progress: false,
        revised: false,
        remaining: 8_000_000,
    };
    solver.prepare(modules, decls)?;
    // Declarations, omitted defaults and contract checks are roots even
    // when no user call selects them.
    let roots = solver.defs.functions.len();
    let mut pending: Vec<_> = (0..modules.len()).map(Owner::Module).collect();
    let mut next = 0;
    loop {
        solver.progress = false;
        let mut retry = Vec::new();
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
                versions: HashMap::new(),
                depth: 0,
                controls: Vec::new(),
                conditional: false,
                receiver: None,
                pending: None,
                result: Type::Dynamic,
            };
            match owner {
                Owner::Module(_) => probe.module(linked),
                Owner::Function(id) => probe.function(id, decls),
            }
            .map_err(located)?;
            if let Some(err) = probe.pending {
                retry.push((owner, module, err));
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
        if retry.is_empty() || !solver.progress {
            if solver.defs.machine && solver.defs.functions.len() > roots {
                solver.retire_superseded(roots);
            }
            for (owner, module, err) in retry {
                if !matches!(owner, Owner::Function(i) if solver.defs.functions[i].template) {
                    return Err(ModuleError::new(&modules[module].module.source, err));
                }
            }
            break;
        }
        pending = retry.into_iter().map(|(owner, _, _)| owner).collect();
    }
    let mut unused_cycles = None;
    for (i, decl) in decls.iter().enumerate() {
        let f = &solver.defs.functions[i];
        // A public borrow formula is closed and validated before linking.
        // It needs no runtime instance when no borrower calls it.
        if f.template
            && !solver.instances.contains_key(&i)
            && !decl.name.ends_with("#borrow")
            && !lazy_json(solver.defs.machine, &modules[f.module])
        {
            if solver.defs.machine
                && unused_cycles
                    .get_or_insert_with(|| solver.unused_forward_cycles(modules, decls))
                    .contains(&i)
            {
                continue;
            }
            return Err(ModuleError::new(
                &modules[f.module].module.source,
                decl.pos.error(format!(
                    "strict AOT cannot infer signature of '{}' without a call; add parameter types",
                    decl.name
                )),
            ));
        }
    }
    for (&(id, slot), &(module, pos)) in &solver.defs.capture_fields {
        if solver.defs.structs[id].field_types()[slot] == Type::Dynamic {
            return Err(ModuleError::new(
                &modules[module].module.source,
                pos.error("strict AOT cannot infer captured variable type; add a type annotation"),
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
    fn lambda_layout(&self, ty: &Type) -> Option<StructId> {
        let Type::Struct(id) = ty else { return None };
        (poly::bound_id(ty).is_none()
            && crate::value::closure_interface(&self.defs.structs[id.0].name) == Some("lambda"))
        .then_some(*id)
    }

    // Rest creates a new array. Its future writes must not widen the
    // source array, even when all initial call targets are identical.
    fn pattern_lambda(
        &mut self,
        owner: Owner,
        step: &PatternRead,
        inputs: &[&Type],
    ) -> Option<Type> {
        let site = LambdaSite::Pattern(step);
        self.defs.lambda_views.remove(&(owner, site));
        if !self.defs.machine {
            return None;
        }
        let mut layouts = Vec::new();
        for input in inputs {
            let layout = match poly::bound_id(input) {
                Some(id) => self.lambda_views.get(&id)?.representative,
                None => self.lambda_layout(input)?,
            };
            layouts.push(layout);
        }
        let view = self.lambda_view(LambdaSet {
            owner,
            destination: Some(site),
            layouts,
        });
        let Type::Struct(id) = view else { return None };
        for input in inputs {
            self.lambda_store(&view, input);
        }
        self.defs.lambda_views.insert((owner, site), id);
        Some(view)
    }

    // A skipped or throwing assignment leaves the old callback live.
    // Give this binding version its own view so extending its possible
    // receivers cannot widen the array from which a callback was read.
    fn lambda_binding(
        &mut self,
        owner: Owner,
        origin: *const str,
        old: &Type,
        new: &Type,
    ) -> Option<Type> {
        let layout = |ty: &Type| match poly::bound_id(ty) {
            Some(id) => self.lambda_views.get(&id).map(|v| v.representative),
            None => self.lambda_layout(ty),
        };
        let first = layout(old)?;
        layout(new)?;
        let site = LambdaSite::Binding(origin);
        let view = self.lambda_view(LambdaSet {
            owner,
            destination: Some(site),
            layouts: vec![first],
        });
        self.lambda_store(&view, old);
        self.lambda_store(&view, new);
        Some(view)
    }

    // Give a literal's exact set of lambda classes a private nominal view.
    // This preserves the actual record (including shared cells) and reuses
    // ordinary virtual dispatch without exposing a source-level interface.
    fn lambda_view(&mut self, mut set: LambdaSet) -> Type {
        set.layouts.sort_unstable_by_key(|id| id.0);
        set.layouts.dedup();
        if let Some(&id) = self.lambda_sets.get(&set) {
            return if self.lambda_views[&id].boxed {
                variant()
            } else {
                poly::bound(id)
            };
        }
        let id = StructId(self.defs.structs.len());
        self.defs
            .structs
            .push(StructDef::new(id, "#lambdaArray".into(), vec![]));
        for &layout in &set.layouts {
            self.defs.implements.entry(layout).or_default().insert(id);
        }
        self.lambda_views.insert(
            id,
            LambdaView {
                representative: set.layouts[0],
                boxed: false,
            },
        );
        self.lambda_sets.insert(set, id);
        poly::bound(id)
    }

    // The element view follows aliases. A new lambda extends the possible
    // call targets. A non-lambda store restores ordinary dynamic storage.
    fn lambda_store(&mut self, element: &Type, value: &Type) {
        let Some(bound) = poly::bound_id(element) else {
            return;
        };
        if *value == Type::Dynamic || value == element || !self.lambda_views.contains_key(&bound) {
            return;
        }
        if let Some(id) = self.lambda_layout(value) {
            self.revised |= self.defs.implements.entry(id).or_default().insert(bound);
        } else if let Some(source) = poly::bound_id(value)
            && self.lambda_views.contains_key(&source)
        {
            // The source may itself gain targets on a later pass.
            let layouts: Vec<_> = self.defs.layouts(source).collect();
            self.revised |= self
                .defs
                .implements
                .entry(source)
                .or_default()
                .insert(bound);
            for id in layouts {
                self.revised |= self.defs.implements.entry(id).or_default().insert(bound);
            }
        } else if let Some(view) = self.lambda_views.get_mut(&bound)
            && !view.boxed
        {
            view.boxed = true;
            self.revised = true;
        }
    }

    // The solver has already visited every module, concrete function and
    // requested instance. An incoming call would have instantiated at least
    // one member. Keep the ordinary missing-signature error for all other
    // unused templates, including chains leading into a cycle.
    fn unused_forward_cycles(&self, modules: &[Linked], decls: &[FunctionDecl]) -> HashSet<usize> {
        let mut edges = vec![Vec::new(); decls.len()];
        for (id, decl) in decls.iter().enumerate() {
            let f = &self.defs.functions[id];
            let linked = &modules[f.module];
            if !f.template
                || self.instances.contains_key(&id)
                || !f.inferred_result
                || f.method_of.is_some()
                || linked.module.exports.contains(decl.name)
                || f.rest
                || f.required != decl.params.len()
                || !decl
                    .params
                    .iter()
                    .all(|p| p.pattern.is_none() && p.ty == Type::Dynamic)
            {
                continue;
            }
            let [stmt] = decl.body else { continue };
            let Statement::Return(Expr {
                kind: Expression::Call(name, args),
                ..
            }) = &stmt.kind
            else {
                continue;
            };
            let Some(Symbol::Function(target)) =
                linked.symbols.get(name.as_str()).map(|b| b.symbol)
            else {
                continue;
            };
            if !args.named.is_empty()
                || !args.spreads.is_empty()
                || args.values.len() != decl.params.len()
                || args.values.len() != decls[target].params.len()
            {
                continue;
            }
            let mut params: HashSet<_> = decl.params.iter().map(|p| p.name.as_str()).collect();
            if !params.contains(name.as_str())
                && args.values.iter().all(
                    |arg| matches!(&arg.kind, Expression::Name(n) if params.remove(n.as_str())),
                )
            {
                edges[id].push(target);
            }
        }
        let mut unused = HashSet::new();
        crate::call_graph::visit_components(&edges, |group| {
            if group.len() > 1 || edges[group[0]].contains(&group[0]) {
                unused.extend(group);
            }
        });
        unused
    }

    // A call can first see an integer, then a tagged value once a loop,
    // forward call or module write resolves. Its earlier specialization can
    // have an impossible array pattern. Follow final call sites transitively:
    // an obsolete instance may itself have instantiated other functions.
    fn retire_superseded(&mut self, roots: usize) {
        let defs = &mut self.defs;
        let mut edges = vec![Vec::new(); defs.functions.len()];
        let mut pending: Vec<_> = (0..roots).collect();
        for (&(owner, _), &target) in &defs.sites {
            match owner {
                Owner::Module(_) => pending.push(target),
                Owner::Function(id) => edges[id].push(target),
            }
        }
        for dispatch in &defs.dispatches {
            pending.extend(dispatch.arms.iter().map(|arm| arm.target));
        }
        pending.extend(self.override_checks.values().copied());
        let mut live = vec![false; edges.len()];
        while let Some(id) = pending.pop() {
            if !live[id] {
                live[id] = true;
                pending.extend_from_slice(&edges[id]);
            }
        }
        // Keep IDs stable. Like declaration templates, superseded instances
        // must not be lowered or used to check override result types.
        for instances in self.instances.values_mut() {
            instances.retain(|&(_, id)| {
                if !live[id] {
                    defs.functions[id].template = true;
                }
                live[id]
            });
        }
    }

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
            let f = &defs.functions[id];
            if defs.machine
                && defs.resources
                && f.template
                && f.inferred_result
                && f.method_of.is_none()
                && !f.rest
                && f.required == decl.params.len()
                && decl.params.iter().all(|p| p.pattern.is_none())
                && let Some((guard, _, _)) = decl.array_exits()
                && let Some(slot) = decl
                    .params
                    .iter()
                    .position(|p| p.name == guard && matches!(p.ty, Type::Dynamic | Type::Bool))
            {
                self.array_guards.insert(id, slot);
            }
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
            let arms = self
                .dispatch_arms(&name, pos, &sig, None)
                .map_err(located)?;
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
        mut lambda_orders: Option<HashMap<StructId, Vec<usize>>>,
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
            if f.unit != sig.unit
                || f.required != sig.required
                || f.params.len() != sig.params.len()
                || lambda_orders.is_none() && f.param_names != sig.param_names
            {
                return Err(pos.error(format!(
                    "strict AOT incompatible polymorphic signature for '{name}'"
                )));
            }
            let mut inputs = self.omitted(method.decl);
            inputs[0] = Type::Struct(method.receiver);
            let order = lambda_orders
                .as_mut()
                .and_then(|m| m.remove(&layout))
                .unwrap_or_default();
            for (i, input) in inputs.iter_mut().enumerate().skip(1) {
                let actual = &sig.params[order.get(i).copied().unwrap_or(i)];
                if *actual == Type::Dynamic {
                    continue;
                } // Omitted at this call site.
                let expected = &f.params[i];
                if *expected == Type::Dynamic
                    || f.specializes_input(self.defs, i) && self.defs.accepts(actual, expected)
                {
                    *input = actual.clone();
                } else if !self.defs.accepts(actual, expected)
                    || lambda_orders.is_some() && actual != expected
                {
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
                order,
                box_result: false,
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
        self.instance_for_call(id, name, pos, inputs, false, None)
    }

    fn instance_for_call(
        &mut self,
        id: usize,
        name: &str,
        pos: Pos,
        inputs: Vec<Type>,
        packed: bool,
        array_branch: Option<bool>,
    ) -> Result<usize> {
        let defs = &mut *self.defs;
        let f = &defs.functions[id];
        if !f.template && f.params == inputs {
            return Ok(id);
        }
        let list = self.instances.entry(id).or_default();
        // Packed arguments have a runtime omission mask. Do not reuse a
        // specialization which optimized away a default prologue.
        let supplied: HashSet<_> = (f.required..inputs.len())
            .filter(|&i| !packed && inputs[i] != Type::Dynamic && f.specializes_input(defs, i))
            .collect();
        if let Some((_, target)) = list.iter().find(|(key, target)| {
            *key == inputs
                && defs.functions[*target].supplied == supplied
                && defs.functions[*target].array_branch == array_branch
        }) {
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
        instance.supplied = supplied;
        instance.array_branch = array_branch;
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

// A declaration and each straight-line change of layout have distinct
// AST names. Their addresses are identity keys only, never dereferenced.
struct Version {
    origin: *const str,
    depth: usize,
    ty: Type,
}

struct Probe<'a, 'b> {
    solver: &'a mut Solver<'b>,
    symbols: &'a Symbols<'a>,
    owner: Owner,
    // A known type from a prior inference pass is not a runtime value.
    // Track completed module initializers afresh on every pass.
    initialized: HashSet<usize>,
    versions: HashMap<*const str, Version>,
    depth: usize,
    // The enclosing statement that can skip or repeat a write at each depth.
    controls: Vec<Option<*const Stmt>>,
    conditional: bool,
    receiver: Option<Type>,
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
                .map(|(p, ty)| (p.name.as_str(), self.binding_type(&p.name, ty.clone()))),
            0,
        );
        if decl.params.iter().any(|p| p.pattern.is_some()) {
            params.reserve_pattern_names(decl.params);
        }
        for (i, p) in decl.params.iter().enumerate() {
            if i < f.required {
                params.initialize_param(&p.name);
            }
            if let Some(pattern) = &p.pattern {
                self.pattern(pattern, &f.params[i], &mut params, false, true)?;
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
                        params.define(&p.name, self.binding_type(&p.name, ty), true);
                        continue;
                    }
                }
                params.initialize_param(&p.name);
            }
        }
        // Parameters and the outer function body share one control path.
        for p in decl.params {
            if p.ty == Type::Dynamic
                && p.pattern.is_none()
                && let Some(local) = params.resolve(&p.name, p.pos)?
            {
                self.track(&p.name, local.ty);
            }
        }
        let body = decl.instance_body(f.array_branch);
        if let Some(taken) = f.array_branch {
            // Still resolve names and calls in the other return. It must not
            // contribute to the layout or execute any resource acquisition.
            let other = decl.instance_body(Some(!taken));
            self.statements(other, &mut SlotScope::new(Some(&params), other), false)?;
            self.result = Type::Dynamic;
        }
        self.statements(body, &mut SlotScope::new(Some(&params), body), false)?;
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
        self.depth += 1;
        self.statements(body, &mut SlotScope::new(Some(vars), body), false)?;
        self.depth -= 1;
        Ok(())
    }

    fn track(&mut self, name: &str, ty: Type) {
        if self.solver.defs.machine {
            self.versions.insert(
                name,
                Version {
                    origin: name,
                    depth: self.depth,
                    ty,
                },
            );
        }
    }

    fn current_type(&self, decl: &str, fallback: Type) -> Type {
        self.versions
            .get(&(decl as *const str))
            .map_or(fallback, |v| v.ty.clone())
    }

    fn capture(&mut self, id: usize) {
        let g = &mut self.solver.defs.globals[id];
        // A later function or importer can turn a module local into a
        // shared cell. Revisit writes already analyzed as local versions.
        self.solver.revised |= !g.captured && g.mutable && !g.annotated;
        g.captured = true;
    }

    fn assignment(&mut self, name: &str, ty: Type, vars: &SlotScope, pos: Pos) -> Result<()> {
        let site = (self.owner, name as *const str);
        self.solver.defs.fresh_slots.remove(&site);
        let decl = if let Some((decl, _)) = vars.resolve_binding(name, pos)? {
            decl
        } else if let Some((&decl, binding)) = self.symbols.get_key_value(name)
            && let Symbol::Global(id) = binding.symbol
        {
            if matches!(self.owner, Owner::Function(_)) {
                self.capture(id);
            }
            let g = &self.solver.defs.globals[id];
            if binding.imported || !g.mutable || g.annotated {
                return Ok(());
            }
            if g.captured {
                if let Some(old) = g.ty.clone()
                    && boxable(&old)
                    && boxable(&ty)
                    && old != ty
                {
                    let module = match self.owner {
                        Owner::Module(m) => m,
                        Owner::Function(i) => self.solver.defs.functions[i].module,
                    };
                    self.share_slot(Owner::Module(module), decl, old, ty, pos);
                }
                return Ok(());
            }
            decl
        } else {
            return Ok(());
        };
        let Some(version) = self.versions.get_mut(&(decl as *const str)) else {
            return Ok(());
        };
        if !boxable(&version.ty) || !boxable(&ty) {
            return Ok(());
        }
        if version.depth == self.depth {
            // A later join widens only the last reaching definition. Keep
            // its identity even when this write can reuse the previous slot.
            // Otherwise each pass would widen one earlier write in a chain.
            if version.ty != ty
                || self.solver.defs.boxed_slots.contains(&site)
                || self
                    .solver
                    .defs
                    .lambda_views
                    .contains_key(&(self.owner, LambdaSite::Binding(name)))
            {
                self.solver.defs.fresh_slots.insert(site);
            }
            let ty = self.binding_type(name, ty);
            self.versions.insert(
                decl,
                Version {
                    origin: name,
                    depth: self.depth,
                    ty,
                },
            );
        } else if version.ty != ty {
            // A branch may be skipped, a loop may repeat, or the RHS may
            // throw. All paths must see the same storage at the join.
            // Later calls in this pass already see the widened type.
            let origin = version.origin;
            if let Some(Type::Struct(view)) =
                self.solver
                    .lambda_binding(self.owner, origin, &version.ty, &ty)
            {
                if version.ty != Type::Struct(view) {
                    let defs = &mut self.solver.defs;
                    if let Some(stmt) = self.controls[version.depth] {
                        let joins = defs.lambda_joins.entry((self.owner, stmt)).or_default();
                        joins.push(LambdaJoin {
                            declaration: decl,
                            name: name.into(),
                            view,
                        });
                    } else {
                        // A variable declared by a for initializer needs
                        // shared storage before the first loop test.
                        defs.lambda_views
                            .insert((self.owner, LambdaSite::Binding(origin)), view);
                    }
                    self.solver.revised = true;
                }
                version.ty = Type::Struct(view);
                return Ok(());
            }
            let old = std::mem::replace(&mut version.ty, variant());
            self.share_slot(self.owner, origin, old, ty, pos);
        }
        Ok(())
    }

    fn share_slot(&mut self, owner: Owner, origin: *const str, old: Type, new: Type, pos: Pos) {
        self.dynamic_layout(old, pos);
        self.dynamic_layout(new, pos);
        self.solver.revised |= self.solver.defs.boxed_slots.insert((owner, origin));
    }

    fn binding_type(&self, name: &str, ty: Type) -> Type {
        if self.solver.defs.boxed_slots.contains(&(self.owner, name)) {
            variant()
        } else if let Some(&id) = self
            .solver
            .defs
            .lambda_views
            .get(&(self.owner, LambdaSite::Binding(name)))
        {
            Type::Struct(id)
        } else {
            ty
        }
    }

    fn define<'a>(
        &mut self,
        name: &'a str,
        ty: Type,
        vars: &mut SlotScope<'a>,
        global: bool,
        inferred_mutable: bool,
    ) {
        let ty = self.binding_type(name, ty);
        if inferred_mutable {
            self.track(name, ty.clone());
        }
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
        mutable: bool,
    ) -> Result<()> {
        use crate::syntax::PatternRest;
        let mut leaves = pattern.bindings.iter();
        crate::syntax::PatternRead::select(&pattern.reads, ty.clone(), |parent, step| {
            let mut value = match &step.rest {
                Some(PatternRest::Object(_)) => Type::Named("#object".into()),
                Some(PatternRest::Array) => {
                    let item = element(parent);
                    if let Some(view) = self.solver.pattern_lambda(self.owner, step, &[&item]) {
                        Type::DynArray(Box::new(view))
                    } else {
                        if item != Type::Dynamic {
                            self.dynamic_layout(item, step.pos);
                        }
                        self.dynamic_layout(Type::DynArray(Box::new(variant())), step.pos);
                        variant()
                    }
                }
                None => match &step.field {
                    Some(name) => {
                        let field = self.property(parent, name);
                        if global && matches!(parent, Type::Struct(_)) && field == Type::Dynamic {
                            self.pending
                                .get_or_insert_with(|| missing_property(name, step.pos));
                        }
                        field
                    }
                    None if step.index == 0
                        && pattern.fallible == Some(crate::syntax::PairValue::ByteLength) =>
                    {
                        Type::I32
                    }
                    None => element(parent),
                },
            };
            if let Some(default) = &step.default {
                let saved = std::mem::replace(&mut self.conditional, true);
                let alt = self.inferred_item(default, vars)?;
                self.conditional = saved;
                if let Some(view) = self
                    .solver
                    .pattern_lambda(self.owner, step, &[&value, &alt])
                {
                    value = view;
                } else {
                    for ty in [value, alt] {
                        if ty != Type::Dynamic {
                            self.dynamic_layout(ty, step.pos);
                        }
                    }
                    value = variant();
                }
            }
            if step.nested.is_none() {
                let binding = leaves.next().unwrap();
                self.define(&binding.name, value.clone(), vars, global, mutable);
            }
            if self.solver.defs.machine
                && value != Type::Dynamic
                && let Some((kind, _)) = step.nested
            {
                let valid = match kind {
                    PatternKind::Array => matches!(value, Type::Array(..) | Type::DynArray(_)),
                    PatternKind::Object => {
                        matches!(value, Type::Struct(_))
                            || matches!(&value,Type::Named(n) if n=="#object")
                    }
                };
                if !valid {
                    return Ok(variant());
                }
            }
            Ok(value)
        })?;
        Ok(())
    }

    fn statements<'a>(
        &mut self,
        body: &'a [Stmt],
        vars: &mut SlotScope<'a>,
        global: bool,
    ) -> Result<()> {
        use Statement::*;
        for stmt in body {
            self.controls.truncate(self.depth);
            self.controls.resize(self.depth, None);
            self.controls.push(Some(stmt));
            // Keep earlier reads and aliases at their precise layouts.
            // Revisit the whole branch with a common view on the next pass.
            if let Some(joins) = self.solver.defs.lambda_joins.get(&(self.owner, stmt)) {
                for join in joins {
                    if let Some(version) = self.versions.get_mut(&join.declaration)
                        && !is_variant(&version.ty)
                    {
                        version.ty = Type::Struct(join.view);
                    }
                }
            }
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
                    self.define(&p.name, ty, vars, global, *mutable && p.ty == Type::Dynamic);
                }
                DefinePattern(pattern, mutable, value) => {
                    // Match IR's parallel snapshots: an array of RHS expressions
                    // is not one homogeneous container. Read every old binding
                    // before publishing any new one.
                    if self.solver.defs.machine
                        && matches!(pattern.kind, PatternKind::Array)
                        && let Expression::Array(items) = &value.kind
                        && !pattern.requires_reads()
                        && items.len() == pattern.bindings.len()
                    {
                        let types = items
                            .iter()
                            .map(|item| self.expr(item, vars))
                            .collect::<Result<Vec<_>>>()?;
                        for (binding, ty) in pattern.bindings.iter().zip(types) {
                            self.define(&binding.name, ty, vars, global, *mutable);
                        }
                        continue;
                    }
                    let ty = if self.solver.defs.machine && pattern.options() {
                        self.inferred_item(value, vars)?
                    } else {
                        self.expr(value, vars)?
                    };
                    self.pattern(pattern, &ty, vars, global, *mutable)?;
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
                    let ty = self.expr_at(e, vars, hint.as_ref(), false, None)?;
                    self.result = self.join_exits(self.result.clone(), ty, hint.as_ref(), e.pos);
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
                    let ty = self.expr(e, vars)?;
                    if self.solver.defs.machine {
                        self.assignment(name, ty, vars, stmt.pos)?;
                    }
                }
                AssignIndex {
                    target,
                    index,
                    rhs,
                    update,
                } => {
                    let base = self.expr(target, vars)?;
                    self.expr(index, vars)?;
                    let previous = self.conditional;
                    self.conditional |= update
                        .as_ref()
                        .is_some_and(|u| matches!(u.op, "??" | "&&" | "||"));
                    let item = element(&base);
                    if self.solver.defs.machine && is_variant(&item) {
                        let ty = self.inferred_item(rhs, vars)?;
                        self.dynamic_layout(ty, rhs.pos);
                    } else {
                        let value = self.expr(rhs, vars)?;
                        self.solver.lambda_store(&item, &value);
                    }
                    self.conditional = previous;
                }
                AssignProperty {
                    target,
                    name,
                    rhs,
                    update,
                    ..
                } => {
                    let base = self.expr(target, vars)?;
                    let previous = self.conditional;
                    self.conditional |= matches!(update, Some(("??" | "&&" | "||", _)));
                    let dynamic = self.solver.defs.machine
                        && matches!(update, None | Some(("??" | "&&" | "||", _)));
                    if dynamic
                        && matches!(&base, Type::Named(n) if n == "#object" || n == "#variant")
                    {
                        let ty = self.inferred_item(rhs, vars)?;
                        self.dynamic_layout(ty, rhs.pos);
                    } else {
                        let ty = self.expr(rhs, vars)?;
                        if update.is_none()
                            && let Type::Struct(id) = base
                            && let Some((slot, _)) = self.solver.defs.capture_field(id, name)
                        {
                            let expected = &self.solver.defs.structs[id.0].field_types()[slot];
                            if ty == Type::Dynamic || *expected == Type::Dynamic {
                                self.defer(rhs.pos, "captured variable type");
                            } else if *expected != ty {
                                return Err(rhs.pos.error(
                                    "strict AOT cannot change the type of a captured variable",
                                ));
                            }
                        }
                        if dynamic && base == Type::Dynamic {
                            self.defer(target.pos, "property receiver");
                        }
                    }
                    self.conditional = previous;
                }
                Print(args) => {
                    for e in args {
                        self.expr(e, vars)?;
                    }
                }
                // A lexical block doesn't split control flow. Its outer
                // assignments remain in effect after the block.
                Block(inner) => {
                    self.statements(inner, &mut SlotScope::new(Some(vars), inner), false)?
                }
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
                    self.depth += 1;
                    let mut header = SlotScope::new(Some(vars), init);
                    self.statements(init, &mut header, false)?;
                    self.controls.truncate(self.depth);
                    self.expr(test, &header)?;
                    if let Some(step) = step {
                        self.depth += 1;
                        self.statements(std::slice::from_ref(step), &mut header, false)?;
                        self.depth -= 1;
                    }
                    self.block(body, &header)?;
                    self.depth -= 1;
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

    // A captured parameter or let initializes its cell in the owner.
    // A const initializes a field in the generated closure constructor.
    // Wait for the initializer rather than guessing from a later write.
    fn capture_initializer(&mut self, id: StructId, name: &str, ty: Type) -> Result<()> {
        let Some((slot, pos)) = self.solver.defs.capture_field(id, name) else {
            return Ok(());
        };
        let def = &mut self.solver.defs.structs[id.0];
        let previous = &def.field_types()[slot];
        if ty == Type::Dynamic {
            self.defer(pos, "captured variable type");
        } else if *previous == Type::Dynamic {
            def.resolve_capture(slot, ty);
            self.solver.progress = true;
        } else if *previous != ty {
            return Err(
                pos.error("strict AOT requires a consistent type for each captured variable")
            );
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
            Type::Named(n) if n == "#leaseChoice" && name == "length" => Type::I32,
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

    // A wrapper can forward two different literal specializations. Preserve
    // the selected layout across control flow, never in an ordinary variant
    // or a heterogeneous array literal. Each projection needs a lexical drop.
    fn join_exits(&mut self, a: Type, b: Type, hint: Option<&Type>, pos: Pos) -> Type {
        if self.solver.defs.machine
            && hint.is_none()
            && a != b
            && lease_result(&a)
            && lease_result(&b)
        {
            self.dynamic_layout(a, pos);
            self.dynamic_layout(b, pos);
            Type::Named("#leaseChoice".into())
        } else {
            self.join_values(a, b, hint, pos)
        }
    }

    // At an inferred merge keep the selected value's original tag. Even
    // two numeric widths can differ observably on the next checked operation.
    // Explicit contracts and common nominal views still use their own joins.
    fn join_values(&mut self, a: Type, b: Type, hint: Option<&Type>, pos: Pos) -> Type {
        if self.solver.defs.machine && a != b {
            let inferred = hint.is_none()
                && boxable(&a)
                && boxable(&b)
                && !(matches!((&a, &b), (Type::Struct(_), Type::Struct(_)))
                    && self.solver.defs.join(&a, &b).is_some());
            if inferred || is_variant(&a) || is_variant(&b) {
                for ty in [a, b] {
                    if ty != Type::Dynamic && !is_variant(&ty) {
                        self.dynamic_layout(ty, pos);
                    }
                }
                return variant();
            }
        }
        self.join(a, b, hint)
    }

    fn inferred_item(&mut self, value: &Expr, vars: &SlotScope) -> Result<Type> {
        let ty = self.expr(value, vars)?;
        // An empty child has a known length but no element to inspect.
        // Give it a layout without constraining its nonempty siblings.
        if matches!(&value.kind, Expression::Array(items) if items.is_empty()) {
            self.mark_boxed_expr(value, true);
            return Ok(Type::Array(Box::new(variant()), 0));
        }
        Ok(ty)
    }

    // A later inference pass can resolve a call to a different layout.
    fn mark_boxed_expr(&mut self, expr: &Expr, boxed: bool) {
        let site = (self.owner, expr as *const Expr);
        if boxed {
            self.solver.defs.boxed_exprs.insert(site);
        } else {
            self.solver.defs.boxed_exprs.remove(&site);
        }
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
        self.expr_at(e, vars, hint, discard, Some(e))
    }

    fn expr_at(
        &mut self,
        e: &Expr,
        vars: &SlotScope,
        hint: Option<&Type>,
        discard: bool,
        destination: Option<*const Expr>,
    ) -> Result<Type> {
        use Expression::*;
        let pos = e.pos;
        self.solver.remaining = self.solver.remaining.checked_sub(1).ok_or_else(|| {
            pos.error("strict AOT inference work limit exceeded; add type annotations")
        })?;
        // An untaken arm must neither read the pending local nor resolve
        // a function of the same name. Lowering emits the trap at the read.
        if self.solver.defs.machine
            && (self.conditional || self.depth != 0)
            && let Name(name) | Call(name, _) = &e.kind
            && vars.pending_local(name)
        {
            return Ok(variant());
        }
        Ok(match &e.kind {
            Literal(Value::Int(_)) if hint == Some(&Type::I64) => Type::I64,
            Literal(Value::Int(0..) | Value::Long(0..)) if hint == Some(&Type::U64) => Type::U64,
            Literal(Value::Int(_)) => Type::I32,
            Literal(Value::Long(_)) => Type::I64,
            Literal(Value::ULong(_)) => Type::U64,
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
            Name(name) if name == "#receiver" => self.receiver.clone().expect("optional suffix"),
            Name(name) => {
                if let Some((decl, v)) = vars.resolve_binding(name, pos)? {
                    self.current_type(decl, v.ty)
                } else if let Some((&decl, binding)) = self.symbols.get_key_value(name.as_str())
                    && let Symbol::Global(id) = binding.symbol
                {
                    // Functions and imports have no local initializer here.
                    // Self and forward reads need the same checked cell, even
                    // when the expression might skip the read at runtime.
                    if self.solver.defs.machine && !self.initialized.contains(&id) {
                        self.capture(id);
                    }
                    if let Some(ty) = &self.solver.defs.globals[id].ty {
                        self.current_type(decl, ty.clone())
                    } else {
                        if self.retry_unresolved() {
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
                if let Some((scalar, optional)) = crate::syntax::nullable::cast(op) {
                    if optional { variant() } else { scalar }
                } else if matches!(*op, "!" | "#bool") {
                    Type::Bool
                } else {
                    ty
                }
            }
            Binary(op, lhs, rhs) => {
                let a = self.expr(lhs, vars)?;
                let b = self.expr(rhs, vars)?;
                match *op {
                    "==" | "!=" | "<" | ">" | "<=" | ">=" => Type::Bool,
                    _ if is_variant(&a) || is_variant(&b) => variant(),
                    _ if a == Type::U64 || b == Type::U64 => Type::U64,
                    _ if *op == "/" && a != Type::I64 && b != Type::I64 => Type::Number,
                    _ if a == Type::Number || b == Type::Number => Type::Number,
                    _ if a == Type::I64 || b == Type::I64 => Type::I64,
                    "+" => known(a, b),
                    _ => Type::I32,
                }
            }
            ShortCircuit("&&" | "||", left, right) => {
                self.expr(left, vars)?;
                let previous = std::mem::replace(&mut self.conditional, true);
                self.expr(right, vars)?;
                self.conditional = previous;
                Type::Bool
            }
            ShortCircuit(op, left, right) => {
                if !self.solver.defs.machine {
                    return Err(pos.error("nullish expressions require the default Linux backend"));
                }
                let base = self.inferred_item(left, vars)?;
                if *op == "??" && base != Type::Dynamic && !is_variant(&base) {
                    return Ok(base);
                }
                let previous = std::mem::replace(&mut self.conditional, true);
                let outer = self.receiver.replace(base.clone());
                let selected = self.inferred_item(right, vars)?;
                self.receiver = outer;
                self.conditional = previous;
                self.dynamic_layout(selected, right.pos);
                variant()
            }
            Choose(test, yes, no) => {
                self.expr(test, vars)?;
                let previous = std::mem::replace(&mut self.conditional, true);
                let mut a = self.expr_at(yes, vars, hint, false, destination)?;
                let mut b = self.expr_at(no, vars, hint, false, destination)?;
                self.conditional = previous;
                // A fixed empty arm has no elements to infer or convert.
                // Give it a layout only when its sibling establishes a
                // boxed result. A standalone [] still needs a declaration.
                if self.solver.defs.machine && hint.is_none() {
                    let empty = |e: &Expr| matches!(&e.kind, Array(items) if items.is_empty());
                    let arm = if empty(yes) && boxable(&b) {
                        Some((&**yes, &mut a))
                    } else if empty(no) && boxable(&a) {
                        Some((&**no, &mut b))
                    } else {
                        None
                    };
                    if let Some((arm, ty)) = arm {
                        *ty = Type::Array(Box::new(variant()), 0);
                        self.mark_boxed_expr(arm, true);
                    }
                }
                let merged = self.join_exits(a, b, hint, pos);
                if self.solver.defs.machine {
                    self.mark_boxed_expr(e, is_variant(&merged));
                }
                merged
            }
            Template(parts) => {
                for p in parts {
                    self.expr(p, vars)?;
                }
                Type::String
            }
            Record(kind, fields) => {
                let record = match kind {
                    RecordKind::Named(name) => {
                        match self.symbols.get(name.as_str()).map(|b| b.symbol) {
                            Some(Symbol::Struct { id, .. }) => Some(id),
                            _ => None,
                        }
                    }
                    RecordKind::Struct(def) => Some(def.id),
                    RecordKind::Object => None,
                };
                for f in fields {
                    if matches!(kind, RecordKind::Object) && self.solver.defs.machine {
                        let ty = self.inferred_item(&f.value, vars)?;
                        self.dynamic_layout(ty, f.value.pos);
                    } else {
                        let ty = self.expr(&f.value, vars)?;
                        if let Some(id) = record {
                            self.capture_initializer(id, &f.name, ty)?;
                        }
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
                        let id =
                            record.ok_or_else(|| pos.error(format!("unknown struct '{name}'")))?;
                        if self.solver.defs.interfaces.contains(&id) {
                            return Err(pos.error(format!("cannot construct interface '{name}'")));
                        }
                        Type::Struct(id)
                    }
                    RecordKind::Struct(def) => Type::Struct(def.id),
                }
            }
            Spread(kind, values) => {
                use crate::syntax::SpreadKind;
                if !self.solver.defs.machine {
                    return Err(pos.error("literal spread requires the default Linux backend"));
                }
                for value in values {
                    let ty = self.inferred_item(value, vars)?;
                    self.dynamic_layout(ty, value.pos);
                }
                match kind {
                    SpreadKind::Object(_) => Type::Named("#object".into()),
                    SpreadKind::Array(_) => {
                        if let Some(ty @ (Type::DynArray(_) | Type::Array(..))) = hint {
                            return Ok(ty.clone());
                        }
                        self.dynamic_layout(Type::DynArray(Box::new(variant())), pos);
                        variant()
                    }
                }
            }
            Array(values) => {
                let elem = match hint {
                    Some(Type::Array(elem, _) | Type::DynArray(elem)) => Some(elem.as_ref()),
                    _ => None,
                };
                let inferred = self.solver.defs.machine && elem.is_none();
                let mut ty = Type::Dynamic;
                let mut lambdas = Vec::new();
                let mut items = Vec::new();
                if inferred {
                    for value in values {
                        items.push(self.inferred_item(value, vars)?);
                    }
                    // A non-negative literal next to a u64 is a u64.
                    let site = (self.owner, e as *const Expr);
                    if items.contains(&Type::U64) {
                        for (item, value) in items.iter_mut().zip(values) {
                            if matches!(value.kind, Literal(Value::Int(0..) | Value::Long(0..))) {
                                *item = Type::U64;
                            }
                        }
                        self.solver.defs.u64_arrays.insert(site);
                    } else {
                        self.solver.defs.u64_arrays.remove(&site);
                    }
                }
                let mut items = items.into_iter();
                for value in values {
                    ty = if inferred {
                        let other = items.next().unwrap();
                        if let Some(id) = self.solver.lambda_layout(&other) {
                            lambdas.push(id);
                        }
                        self.join_values(ty, other, None, value.pos)
                    } else {
                        let other = self.expr_hint(value, vars, elem, false)?;
                        self.join(ty, other, elem)
                    };
                }
                if inferred {
                    let site = (self.owner, LambdaSite::Literal(e));
                    self.solver.defs.lambda_views.remove(&site);
                    if is_variant(&ty) && lambdas.len() == values.len() {
                        ty = self.solver.lambda_view(LambdaSet {
                            owner: self.owner,
                            destination: destination.map(LambdaSite::Literal),
                            layouts: lambdas,
                        });
                        if let Type::Struct(id) = ty {
                            self.solver.defs.lambda_views.insert(site, id);
                        }
                    }
                    self.mark_boxed_expr(e, is_variant(&ty));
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
                if let Type::Struct(id) = ty
                    && self.solver.defs.capture_field(id, name).is_some()
                {
                    if field == Type::Dynamic {
                        self.defer(pos, "captured variable type");
                    }
                    self.solver.defs.capture_reads.insert(e);
                } else if field == Type::Dynamic && matches!(ty, Type::Struct(_)) {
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
                        loan::Kind::Scalar
                            if self.solver.defs.machine
                                && matches!(operands[0].kind, Choose(..)) =>
                        {
                            variant()
                        }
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
                let callee = self
                    .symbols
                    .get(name.as_str())
                    .and_then(|b| b.symbol.function_id());
                if !args.spreads.is_empty() && callee.is_none() {
                    return Err(pos.error("argument spread requires a user function"));
                }
                let packed = !args.spreads.is_empty()
                    || callee.is_some_and(|id| {
                        self.solver.defs.functions[id].rest && args.named.is_empty()
                    });
                let values = args
                    .values
                    .iter()
                    .map(|e| {
                        if packed {
                            self.inferred_item(e, vars)
                        } else {
                            self.expr(e, vars)
                        }
                    })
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
                    } else if matches!(f, crate::stdlib::Builtin::Tui(_))
                        && f.signature().1 == Type::Dynamic
                    {
                        variant()
                    } else if matches!(
                        f,
                        crate::stdlib::Builtin::Numeric(_) | crate::stdlib::Builtin::Regex(_)
                    ) {
                        match f.signature().1 {
                            Type::Dynamic => {
                                let element = if matches!(f, crate::stdlib::Builtin::Numeric(_)) {
                                    Type::Number
                                } else {
                                    variant()
                                };
                                self.dynamic_layout(Type::DynArray(Box::new(element)), pos);
                                variant()
                            }
                            Type::Regex => variant(),
                            ty => ty,
                        }
                    } else if matches!(f, crate::stdlib::Builtin::Min | crate::stdlib::Builtin::Max)
                        && values.contains(&Type::U64)
                    {
                        Type::U64
                    } else if matches!(f, crate::stdlib::Builtin::Min | crate::stdlib::Builtin::Max)
                        && values.contains(&Type::I64)
                    {
                        Type::I64
                    } else if matches!(f, crate::stdlib::Builtin::Min | crate::stdlib::Builtin::Max)
                        && self.solver.defs.u64s
                        && values.iter().all(is_variant)
                    {
                        // Two u64 values keep their type. Next to an i32 only
                        // another i32 is accepted.
                        variant()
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
            return Ok(if ty == Type::U64 || rhs == Type::U64 {
                Type::U64
            } else if *op == "/" && ty != Type::I64 && rhs != Type::I64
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
            });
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
        let lambda = self
            .solver
            .lambda_views
            .get(&bound)
            .map(|v| v.representative);
        let base = self
            .solver
            .defs
            .find_method(lambda.unwrap_or(bound), name, pos)?
            .ok_or_else(|| pos.error(format!("unknown method '{name}'")))?;
        let mut sig = self.solver.defs.functions[base.decl].clone();
        if sig.unit && !discard && !self.solver.defs.machine {
            return Err(unit_method_value(name, pos));
        }
        let slots = call_slots(name, args, &sig, pos)?;
        let mut hints = sig.params.clone();
        let mut orders = lambda.map(|_| HashMap::new());
        if let Some(orders) = &mut orders {
            // Match by source argument, including the positional prefix.
            // The route receives values in the representative's order.
            let defs = &self.solver.defs;
            for layout in defs.layouts(bound) {
                let decl = defs.class_methods[&layout.0][name];
                let candidate = &defs.functions[decl];
                let bound_slots = call_slots(name, args, candidate, pos).map_err(|_| {
                    pos.error(format!(
                        "strict AOT incompatible polymorphic signature for '{name}'"
                    ))
                })?;
                let mut order = vec![0; slots.len()];
                for (&src, &dst) in slots.iter().zip(&bound_slots) {
                    order[dst] = src;
                    if hints[src] != candidate.params[dst] {
                        hints[src] = Type::Dynamic;
                    }
                }
                if bound_slots != slots {
                    orders.insert(layout, order);
                }
            }
        }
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
        let mut arms = self.solver.dispatch_arms(name, pos, &sig, orders)?;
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
                } else if lambda.is_some() && sig.result != *result {
                    // Each arm keeps its original layout, including distinct
                    // array lengths and record identities. Lowering checks
                    // captured resources once all field types are known.
                    if !boxable(&sig.result) || !boxable(result) {
                        return Err(
                            pos.error("strict AOT incompatible lambda return types for 'call'")
                        );
                    }
                    sig.result = variant();
                } else {
                    sig.result = self.solver.defs.join(&sig.result, result).ok_or_else(|| pos.error(format!(
                        "strict AOT incompatible polymorphic return types for '{name}'; add a common return type annotation"
                    )))?;
                }
            }
        }
        if lambda.is_some() && is_variant(&sig.result) {
            for arm in &mut arms {
                let ty = &self.solver.defs.functions[arm.target].result;
                arm.box_result = !is_variant(ty) && *ty != Type::Dynamic;
                if arm.box_result {
                    self.dynamic_layout(ty.clone(), pos);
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

    // A forward global or call may change a provisional conditional result
    // into a common nominal view or a tagged value on a subsequent pass.
    fn retry_unresolved(&self) -> bool {
        let defs = &self.solver.defs;
        defs.machine || !defs.parents.is_empty() || !defs.interfaces.is_empty()
    }

    fn call_result(&mut self, id: usize, name: &str, pos: Pos) -> Type {
        let f = &self.solver.defs.functions[id];
        if f.unit && self.solver.defs.machine {
            return variant();
        }
        let result = f.result.clone();
        if !f.unit && result == Type::Dynamic && self.retry_unresolved() {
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
        if !args.spreads.is_empty() || (f.rest && args.named.is_empty()) {
            if !defs.machine {
                return Err(pos.error("variadic calls require the default Linux backend"));
            }
            let mut inputs: Vec<_> = f
                .params
                .iter()
                .map(|ty| {
                    if *ty == Type::Dynamic {
                        variant()
                    } else {
                        ty.clone()
                    }
                })
                .collect();
            // Explicit operands before the first spread have fixed slots.
            // Keep buffer and lease ownership out of the boxed suffix.
            for i in 0..args.fixed_prefix(f.required) {
                if f.params[i] == Type::Dynamic && matches!(values[i], Type::Buffer | Type::Lease) {
                    inputs[i] = values[i].clone();
                }
            }
            for (value, arg) in values.into_iter().zip(&args.values) {
                self.dynamic_layout(value, arg.pos);
            }
            self.dynamic_layout(Type::DynArray(Box::new(variant())), pos);
            let target = self
                .solver
                .instance_for_call(id, name, pos, inputs, true, None)?;
            self.solver.defs.sites.insert(site, target);
            return Ok(self.call_result(target, name, pos));
        }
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
        // Resource handles cannot enter the ordinary boxed union. Keep
        // literal selections separate even for identical argument types.
        // Use bound slots, not source order, for named calls.
        let array_branch = self.solver.array_guards.get(&id).and_then(|guard| {
            if !values.iter().any(|ty| {
                matches!(
                    element_leaf(ty),
                    Type::Lease | Type::Buffer | Type::TaskSlot | Type::Ticket
                )
            }) {
                return None;
            }
            let arg = slots.iter().position(|slot| slot == guard)?;
            match args.values[arg].kind {
                Expression::Literal(Value::Bool(value)) => Some(value),
                _ => None,
            }
        });
        let mut inputs = self.solver.omitted(id);
        let mut empty_arrays = Vec::new();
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
            if defs.machine
                && *bound == Type::Dynamic
                && matches!(&arg.kind, Expression::Array(items) if items.is_empty())
            {
                inputs[slot] = Type::Array(Box::new(variant()), 0);
                empty_arrays.push(arg);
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
        for arg in empty_arrays {
            self.mark_boxed_expr(arg, true);
        }
        let target = self
            .solver
            .instance_for_call(id, name, pos, inputs, false, array_branch)?;
        self.solver.defs.sites.insert(site, target);
        Ok(self.call_result(target, name, pos))
    }
}

fn known(a: Type, b: Type) -> Type {
    if a == Type::Dynamic { b } else { a }
}

fn lease_result(mut ty: &Type) -> bool {
    if matches!(ty, Type::Named(name) if name == "#leaseChoice") {
        return true;
    }
    if !matches!(ty, Type::Array(..)) {
        return false;
    }
    while let Type::Array(element, _) = ty {
        ty = element;
    }
    *ty == Type::Lease
}

// Exclude unresolved types and handles with lexical cleanup obligations.
fn boxable(mut ty: &Type) -> bool {
    while let Type::Array(element, _) | Type::DynArray(element) = ty {
        ty = element;
    }
    matches!(
        ty,
        Type::I32
            | Type::I64
            | Type::U64
            | Type::Number
            | Type::Bool
            | Type::String
            | Type::Struct(_)
    ) || matches!(ty, Type::Named(name) if name == "#object" || name == "#variant")
}

fn variant() -> Type {
    Type::Named("#variant".into())
}

fn is_variant(ty: &Type) -> bool {
    matches!(ty, Type::Named(n) if n == "#variant")
}

fn element(ty: &Type) -> Type {
    match ty {
        Type::Named(n) if n == "#leaseChoice" => ty.clone(),
        t if is_variant(t) => variant(),
        Type::String => Type::String,
        Type::Array(t, _) | Type::DynArray(t) => *t.clone(),
        _ => Type::Dynamic,
    }
}
