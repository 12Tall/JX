//! `loans` is mandatory for explicit scoped borrows before linking. The
//! separate opt-in check on the linked AST never removes runtime checks.
mod calls;
mod cfg;
mod facts;
pub(crate) mod functions;
pub(crate) mod loans;
mod program;
mod routes;
mod summary;
mod transfer;
pub(crate) mod trust;

use crate::lexer::{Pos, Result};
use crate::module::{Module, ModuleError, ModuleGraph, ModuleResult};
use crate::syntax::{Expr, Expression, Param, Statement, Stmt};
use crate::value::{Type, Value};
use cfg::{Graph, Op};
use facts::*;
use program::{Program, Symbol};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write;
use std::path::Path;
use std::rc::Rc;

const USAGE: &str = "usage: jx check FILE.jx [--explain]\n       jx check NEW.proto [--against OLD.proto]\nInspect aliases and container cycles without running module initializers.\nUse --check-safety on run or build to apply the same optional check.";

pub(crate) fn check(args: &[String]) -> std::result::Result<(), crate::CliError> {
    let (path, explain) = match args {
        [help] if help == "--help" || help == "-h" => {
            println!("{USAGE}");
            return Ok(());
        }
        [file] => (file, false),
        [file, opt] if opt == "--explain" => (file, true),
        _ => return Err(USAGE.into()),
    };
    let graph = ModuleGraph::from_file(Path::new(path))?;
    let boundary = explain.then(|| trust_lines(&graph));
    let pass = check_graph(graph, explain)?;
    if let Some(boundary) = boundary {
        println!("Direct reads are per binding and control-flow path, not storage release points.");
        print!("{}", pass.details);
        println!("{}", pass.totals.line("Summaries (observe only)"));
        println!(
            "{}",
            pass.general_totals.line("General summaries (observe only)")
        );
        println!(
            "Trust boundary lists source sites only; jx build --trust-report records what is linked."
        );
        print!("{boundary}");
    }
    let count = pass.modules;
    println!(
        "safety: {count} {}, {} {}, {} reachable {}; no proven container cycle; runtime checks retained",
        if count == 1 { "module" } else { "modules" },
        pass.bodies,
        if pass.bodies == 1 { "body" } else { "bodies" },
        pass.nodes,
        if pass.nodes == 1 { "node" } else { "nodes" }
    );
    Ok(())
}

// Source files only: standard modules are part of the runtime, and their
// boundaries are reported where user code calls them.
fn trust_lines(graph: &ModuleGraph) -> String {
    let mut out = String::new();
    for m in &graph.modules {
        if m.path.as_ref().is_some_and(|p| !p.is_absolute()) {
            continue;
        }
        for (pos, body, text) in &m.trust.sites {
            writeln!(out, "{}:{pos}: {body}: {text}", m.source).unwrap();
        }
        let kinds = &m.trust.kinds;
        if kinds.is_empty() {
            writeln!(out, "{}: trust boundary: pure JX", m.source).unwrap();
        } else {
            let list: Vec<_> = kinds.iter().copied().collect();
            writeln!(out, "{}: trust boundary: {}", m.source, list.join(", ")).unwrap();
        }
    }
    out
}

pub(crate) fn check_graph(graph: ModuleGraph, explain: bool) -> ModuleResult<Analysis> {
    check_graph_reusing(graph, explain, HashMap::new())
}

/// Per-function standalone results of a module: returned parameter, purity
/// and the budget the inspection used. Valid while the module and all its
/// imports are unchanged, which the module cache guarantees.
pub(crate) type Prior = (Option<usize>, bool, usize);

/// Check a graph, reusing standalone results for some modules by index.
pub(crate) fn check_graph_reusing(
    graph: ModuleGraph,
    explain: bool,
    prior: HashMap<usize, Vec<Prior>>,
) -> ModuleResult<Analysis> {
    let mut pass = Analysis::new(explain);
    pass.prior = prior;
    crate::Vm::default().process_graph(
        graph,
        false,
        None::<&mut std::io::Sink>,
        Some(&mut pass),
    )?;
    Ok(pass)
}

pub(crate) struct Analysis {
    modules: usize,
    explain: bool,
    details: String,
    bodies: usize,
    nodes: usize,
    budget: usize,
    allocations: usize,
    selections: Vec<Vec<Id>>,
    stack: Vec<usize>,
    nesting: usize,
    // Observe-only function summaries and their comparison totals.
    log: Option<summary::Log>,
    // Function ids and call positions of nested expansions, outermost first.
    frames: Vec<(usize, Pos)>,
    summaries: HashMap<summary::Key, Rc<std::result::Result<summary::Summary, &'static str>>>,
    pub(crate) totals: summary::Totals,
    // General summaries for any function, computed with the fixpoint solver.
    general: HashMap<summary::Key, Rc<std::result::Result<summary::Summary, &'static str>>>,
    computing: HashSet<usize>,
    // Shared budget for all summary computations; exhaustion means unknown.
    pool: usize,
    pub(crate) general_totals: summary::Totals,
    // Calls that cannot be expanded use general summaries, in the main
    // analysis and in summaries alike, so both stay comparable.
    apply_general: bool,
    // Standalone results reused from an earlier check, and those produced now.
    prior: HashMap<usize, Vec<Prior>>,
    pub(crate) produced: HashMap<usize, Vec<Prior>>,
    // Provisional summaries of recursive groups, and which were consulted.
    provisional: HashMap<summary::Key, Rc<std::result::Result<summary::Summary, &'static str>>>,
    consulted: Vec<usize>,
}
fn boolean(expr: &Expr) -> Option<bool> {
    match &expr.kind {
        Expression::Literal(Value::Bool(v)) => Some(*v),
        Expression::Unary("!", x) => boolean(x).map(|v| !v),
        Expression::ShortCircuit("&&", a, b) => {
            if boolean(a)? {
                boolean(b)
            } else {
                Some(false)
            }
        }
        Expression::ShortCircuit("||", a, b) => {
            if boolean(a)? {
                Some(true)
            } else {
                boolean(b)
            }
        }
        _ => None,
    }
}
fn limit(pos: Pos) -> crate::lexer::Error {
    pos.error("safety analysis limit exceeded; split this module or function")
}
impl Analysis {
    pub(crate) fn new(explain: bool) -> Self {
        Self {
            modules: 0,
            explain,
            details: String::new(),
            bodies: 0,
            nodes: 0,
            budget: 8_000_000,
            allocations: 0,
            selections: vec![],
            stack: vec![],
            nesting: 0,
            log: None,
            frames: vec![],
            summaries: HashMap::new(),
            totals: summary::Totals::default(),
            general: HashMap::new(),
            computing: HashSet::new(),
            pool: 8_000_000,
            general_totals: summary::Totals::default(),
            apply_general: true,
            prior: HashMap::new(),
            produced: HashMap::new(),
            provisional: HashMap::new(),
            consulted: vec![],
        }
    }
    fn charge(&mut self, n: usize, pos: Pos) -> Result<()> {
        self.budget = self.budget.checked_sub(n).ok_or_else(|| limit(pos))?;
        Ok(())
    }
    pub(crate) fn analyze(&mut self, graph: &ModuleGraph) -> ModuleResult<()> {
        let mut program = Program::index(&graph.modules, self)?;
        self.modules = graph.modules.len();
        // Standalone bodies never assume initialization-time globals: they
        // might be called later, after a rebind through a different module.
        let mut order = vec![0usize; graph.modules.len()];
        for id in 0..program.functions.len() {
            let f = &program.functions[id];
            let module = f.module;
            let nth = order[module];
            order[module] += 1;
            // Unchanged module: same results, and the same budget charged, so a
            // reused check fails exactly where a fresh one would.
            if let Some(&(forwards, pure, cost)) = self.prior.get(&module).and_then(|r| r.get(nth))
            {
                let pos = f.body.first().map_or(Pos { line: 1, col: 1 }, |s| s.pos);
                self.charge(cost, pos)
                    .map_err(|e| ModuleError::new(&graph.modules[module].source, e))?;
                program.functions[id].forwards = forwards;
                program.functions[id].pure = pure;
                continue;
            }
            let before = self.budget;
            let map = |e| ModuleError::new(&graph.modules[module].source, e);
            let rebuilt;
            let cfg = if let Some(g) = &f.plan {
                g
            } else {
                rebuilt = cfg::build(f.params, f.body).map_err(|pos| map(limit(pos)))?;
                &rebuilt
            };
            let mut initial = State::default();
            let mut slot = 0;
            for (i, p) in f.params.iter().enumerate() {
                if p.pattern.is_none()
                    && !matches!(
                        p.ty,
                        Type::I32 | Type::I64 | Type::Number | Type::Bool | Type::String
                    )
                {
                    let kind = match p.ty {
                        Type::Array(..) | Type::DynArray(_) => Kind::Array,
                        _ => Kind::Parameter,
                    };
                    initial.vars.insert(
                        slot,
                        Known::Ref(Origin {
                            id: Id::Arg(i),
                            module,
                            pos: p.pos,
                            kind,
                        }),
                    );
                }
                slot += p.bound_names().count();
            }
            self.stack.push(id);
            let mut flow = Body::new(self, &program, cfg, module, Some(f.name));
            flow.scalar_result = f.scalar_result;
            let (_, forward) = flow.inspect(initial).map_err(map)?;
            let pure = !flow.dirty;
            self.stack.pop();
            program.functions[id].forwards = forward;
            program.functions[id].pure = pure;
            self.produced
                .entry(module)
                .or_default()
                .push((forward, pure, before - self.budget));
        }
        let mut world = State::default();
        for (module, m) in graph.modules.iter().enumerate() {
            let map = |e| ModuleError::new(&m.source, e);
            let cfg = cfg::build(&[], &m.body).map_err(|pos| map(limit(pos)))?;
            let mut flow = Body::new(self, &program, &cfg, module, None);
            (world, _) = flow.inspect(world).map_err(map)?;
            world.vars.clear();
            world.cursors.clear();
            world.item = None;
            world.collect();
        }
        Ok(())
    }
}

struct Body<'a, 's> {
    analysis: &'s mut Analysis,
    program: &'s Program<'a>,
    graph: &'s Graph<'a>,
    module: usize,
    name: Option<&'a str>,
    pc: usize,
    record: bool,
    expanded: bool,
    // Computing a summary: log parameter writes instead of forgetting the heap.
    summarize: bool,
    dirty: bool,
    scalar_result: bool,
    diagnose: bool,
    reads: HashSet<usize>,
    test: Option<bool>,
    defaults: Option<&'a [Param]>,
}
impl<'a, 's> Body<'a, 's> {
    fn new(
        analysis: &'s mut Analysis,
        program: &'s Program<'a>,
        graph: &'s Graph<'a>,
        module: usize,
        name: Option<&'a str>,
    ) -> Self {
        Self {
            analysis,
            program,
            graph,
            module,
            name,
            pc: graph.entry,
            record: false,
            expanded: false,
            summarize: false,
            dirty: false,
            scalar_result: false,
            diagnose: true,
            reads: HashSet::new(),
            test: None,
            defaults: None,
        }
    }
    fn note(&mut self, pos: Pos, args: std::fmt::Arguments<'_>) -> Result<()> {
        if self.record && self.analysis.explain && !self.expanded {
            let out = &mut self.analysis.details;
            writeln!(
                out,
                "{}:{pos}: {}: {args}",
                self.program.modules[self.module].source,
                self.name.unwrap_or("<module>").trim_end_matches("#borrow")
            )
            .unwrap();
            if out.len() > 4 * 1024 * 1024 {
                return Err(limit(pos));
            }
        }
        Ok(())
    }
    fn inspect(&mut self, initial: State) -> Result<(State, Option<usize>)> {
        let states = self.solve(initial)?;
        self.analysis.bodies += 1;
        self.record = true;
        self.dirty = false;
        let mut returns = None;
        let mut exit = State::default();
        let graph = self.graph;
        let mut order: Vec<_> = states
            .iter()
            .enumerate()
            .filter_map(|(pc, s)| s.as_ref().map(|s| (pc, s)))
            .collect();
        order.sort_by_key(|&(pc, _)| {
            let p = graph.nodes[pc].pos;
            (p.line, p.col)
        });
        let mut observed = self
            .analysis
            .explain
            .then(|| vec![(vec![], None); states.len()]);
        for &(pc, input) in &order {
            self.pc = pc;
            self.analysis.nodes += 1;
            let node = &graph.nodes[pc];
            let mut state = input.clone();
            self.reads.clear();
            if let Some(&id) = self.analysis.stack.last() {
                let mask = &self.program.functions[id].mandatory;
                self.diagnose = mask.is_empty() || mask[graph.entry] & (1u64 << pc) != 0;
            }
            let result = self.step(&mut state)?;
            if node.next.is_empty()
                || matches!(
                    node.op,
                    Op::Simple(Stmt {
                        kind: Statement::Return(..),
                        ..
                    })
                )
            {
                let ret = result.and_then(Known::reference).and_then(|r| match r.id {
                    Id::Arg(i) => Some(i),
                    _ => None,
                });
                if returns.is_some_and(|old| old != ret) {
                    returns = Some(None);
                } else {
                    returns = Some(ret);
                }
                if self.name.is_none() {
                    exit = state;
                }
            }
            if let Some(observed) = &mut observed {
                observed[pc] = (
                    node.uses
                        .iter()
                        .copied()
                        .filter(|slot| self.reads.contains(slot))
                        .collect(),
                    self.test,
                );
            }
        }
        if let Some(observed) = observed {
            let last = graph.explained_reads(observed).map_err(limit)?;
            for (pc, _) in order {
                let node = &graph.nodes[pc];
                for &slot in &last[pc] {
                    let (binding, at) = graph.slots[slot];
                    if !binding.starts_with('#') {
                        let where_read = if matches!(node.op,Op::Simple(Stmt{kind:Statement::Assign(n,_),..}) if n==binding)
                        {
                            "before reassignment"
                        } else {
                            "in this body"
                        };
                        self.note(
                            node.pos,
                            format_args!(
                                "last direct read of '{binding}' {where_read} (binding at {at})"
                            ),
                        )?;
                    }
                }
            }
        }
        Ok((exit, returns.flatten()))
    }
    fn solve(&mut self, initial: State) -> Result<Vec<Option<State>>> {
        let mut states = vec![None; self.graph.nodes.len()];
        let mut queued = vec![false; states.len()];
        let mut work = VecDeque::from([self.graph.entry]);
        states[self.graph.entry] = Some(initial);
        let mut cells = 0usize;
        while let Some(pc) = work.pop_front() {
            queued[pc] = false;
            self.pc = pc;
            let node = &self.graph.nodes[pc];
            let input = states[pc].as_ref().unwrap();
            self.analysis.charge(input.cost(), node.pos)?;
            let mut out = input.clone();
            self.step(&mut out)?;
            let test = self.test;
            for (i, &next) in node.next.iter().enumerate() {
                if i < 2 && test.is_some_and(|b| b != (i == 0)) {
                    continue;
                }
                if matches!(node.op, Op::Next) && i == 1 {
                    out.cursors.remove(&pc);
                    out.item = None;
                }
                let changed = if let Some(prev) = &mut states[next] {
                    self.analysis.charge(prev.cost(), node.pos)?;
                    prev.meet(&out)
                } else {
                    self.analysis.charge(out.cost(), node.pos)?;
                    let mut next_state = out.clone();
                    next_state.project(self.graph, next);
                    cells += next_state.cost();
                    if cells > 350_000 {
                        return Err(limit(node.pos));
                    }
                    states[next] = Some(next_state);
                    true
                };
                if changed && !queued[next] {
                    queued[next] = true;
                    work.push_back(next);
                }
            }
        }
        Ok(states)
    }
    // Lexically shadowing slots take precedence, including during their TDZ.
    fn global(&self, name: &str) -> Option<usize> {
        if let Some(slot) = self.graph.slot(self.pc, name)
            && (self.name.is_some() || slot >= self.program.spaces[self.module].root_slots)
        {
            return None;
        }
        match self.program.symbol(self.module, name)? {
            Symbol::Global(id) => Some(id),
            _ => None,
        }
    }
    fn read(&self, s: &State, name: &str) -> Option<Known> {
        if let Some(params) = self.defaults {
            // Body locals do not yet exist. Later parameters shadow global
            // names even when the caller supplied their values by label.
            if let Some(slot) = params
                .iter()
                .flat_map(Param::bound_names)
                .position(|(n, _)| n == name)
            {
                return s.vars.get(&slot).copied();
            }
            return match self.program.symbol(self.module, name)? {
                Symbol::Global(id) => s.globals.get(&id).copied(),
                _ => None,
            };
        }
        if name == "#item" {
            return s.item.map(Known::Ref);
        }
        if let Some(id) = self.global(name) {
            s.globals.get(&id).copied()
        } else {
            s.vars.get(&self.graph.slot(self.pc, name)?).copied()
        }
    }
}
