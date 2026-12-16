use super::*;
use crate::flow::{self, Node};
use std::collections::{BTreeMap, BTreeSet};

// Small experimental IR: bound the state expansion, not just the number
// of instructions. Never discard an effect to force convergence.
const MAX_OPS: usize = 512;
const MAX_STATES: usize = 4096;
const MAX_ITEMS: usize = 8192;
const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Default, Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Effects {
    moved: BTreeMap<usize, Pc>,
    children: BTreeSet<Pc>,
    deferred: BTreeSet<Pc>,
}

impl Program {
    pub fn compile(self) -> Result<Compiled, Diagnostic> {
        let n = self.ops.len();
        if n == 0
            || n > MAX_OPS
            || self.inputs > MAX_OPS
            || self.locals.len() > MAX_OPS
            || self.functions.len() > MAX_OPS
            || self
                .locals
                .iter()
                .try_fold(0usize, |n, x| n.checked_add(*x))
                .is_none_or(|total| total > MAX_BYTES)
        {
            return Err(Diagnostic::Limit);
        }
        let mut budget = MAX_ITEMS;
        for (i, f) in self.functions.iter().enumerate() {
            budget = budget.checked_sub(f.body.len()).ok_or(Diagnostic::Limit)?;
            if f.arity > MAX_OPS
                || f.returns.is_some_and(|a| a >= f.arity)
                || f.body.iter().any(|action| match *action {
                    Action::Read(a) | Action::Write(a, _) => a >= f.arity,
                })
            {
                return Err(Diagnostic::InvalidFunction(i));
            }
        }
        let mut values = Vec::with_capacity(n);
        let mut nodes = Vec::with_capacity(n);
        for (pc, op) in self.ops.iter().enumerate() {
            let mut node = Node {
                defs: vec![],
                uses: vec![],
                next: vec![pc + 1],
            };
            let invalid = Diagnostic::Invalid(pc);
            let loan = |id: usize| match values.get(id) {
                Some(Value::Loan(root)) => Ok(*root),
                _ => Err(invalid.clone()),
            };
            let value = match op {
                Op::Borrow(place, _) => {
                    let range = &place.range;
                    if range.start >= range.end {
                        return Err(invalid);
                    }
                    match place.base {
                        Base::Local(i) if self.locals.get(i).is_none_or(|len| range.end > *len) => {
                            return Err(invalid);
                        }
                        Base::Input(i) if i >= self.inputs => return Err(invalid),
                        Base::Opaque => return Err(Diagnostic::Untracked(pc)),
                        _ => {}
                    }
                    Value::Loan(pc)
                }
                Op::Alias(id) => {
                    node.uses.push(*id);
                    Value::Loan(loan(*id)?)
                }
                Op::Read(id)
                | Op::Write(id, _)
                | Op::DeferRead(id)
                | Op::ErrDeferRead(id)
                | Op::Escape(id, _) => {
                    loan(*id)?;
                    node.uses.push(*id);
                    if matches!(op, Op::Escape(..)) {
                        node.next.clear();
                    }
                    Value::Unit
                }
                Op::Capture(args) => {
                    budget = budget.checked_sub(args.len()).ok_or(Diagnostic::Limit)?;
                    node.uses = args.clone();
                    Value::Closure(args.iter().copied().map(loan).collect::<Result<_, _>>()?)
                }
                Op::Invoke(id) | Op::Spawn(id) => {
                    if !matches!(values.get(*id), Some(Value::Closure(_))) {
                        return Err(invalid);
                    }
                    node.uses.push(*id);
                    if matches!(op, Op::Spawn(_)) {
                        Value::Child
                    } else {
                        Value::Unit
                    }
                }
                Op::Join(id) => {
                    if !matches!(values.get(*id), Some(Value::Child)) {
                        return Err(invalid);
                    }
                    node.uses.push(*id);
                    Value::Unit
                }
                Op::Call { function, args } => {
                    let Some(f) = self.functions.get(*function) else {
                        return Err(invalid);
                    };
                    if args.len() != f.arity {
                        return Err(invalid);
                    }
                    budget = budget
                        .checked_sub(args.len() + f.body.len())
                        .ok_or(Diagnostic::Limit)?;
                    for id in args {
                        loan(*id)?;
                    }
                    node.uses = args.clone();
                    if let Some(a) = f.returns {
                        Value::Loan(loan(args[a])?)
                    } else {
                        Value::Unit
                    }
                }
                Op::Submit {
                    local,
                    accepted,
                    rejected,
                    ..
                } => {
                    if *local >= self.locals.len() {
                        return Err(invalid);
                    }
                    node.next = vec![*accepted, *rejected];
                    Value::Unit
                }
                Op::Jump(to) => {
                    node.next = vec![*to];
                    Value::Unit
                }
                Op::Branch(a, b) => {
                    node.next = vec![*a, *b];
                    Value::Unit
                }
                Op::End | Op::Cancel => {
                    node.next.clear();
                    Value::Unit
                }
                Op::Suspend => Value::Unit,
            };
            if !matches!(value, Value::Unit) {
                node.defs.push(pc);
            }
            nodes.push(node);
            values.push(value);
        }
        let flow = flow::solve(&nodes, n).map_err(Diagnostic::Flow)?;
        // Resolve aliases to the creating loan, not to a variable name. A
        // captured or returned alias therefore extends the original lifetime.
        let mut live = vec![BTreeSet::new(); n];
        for (pc, roots) in live.iter_mut().enumerate() {
            if !flow.reachable(pc) {
                continue;
            }
            for (slot, value) in values.iter().enumerate() {
                debug_assert_eq!(
                    flow.live_out(pc, slot),
                    nodes[pc].next.iter().any(|&next| flow.live_in(next, slot))
                );
                if flow.live_in(pc, slot) {
                    roots.extend(value.roots());
                }
            }
        }
        let mut compiled = Compiled {
            lifetimes: vec![Lifetime::Local; self.locals.len()],
            program: self,
            values,
            steps: vec![],
            decisions: vec![None; n],
        };
        compiled.frame_storage(&nodes, &flow);
        compiled.expand(&nodes, &live)?;
        Ok(compiled)
    }
}

impl Compiled {
    pub(super) fn root(&self, slot: Pc) -> Pc {
        let Value::Loan(root) = self.values[slot] else {
            unreachable!()
        };
        root
    }
    pub(super) fn loan(&self, id: Pc) -> (&Place, Access) {
        let Op::Borrow(place, access) = &self.program.ops[id] else {
            unreachable!()
        };
        (place, *access)
    }
    pub(super) fn child_roots(&self, id: Pc) -> &[Pc] {
        let Op::Spawn(closure) = self.program.ops[id] else {
            unreachable!()
        };
        self.values[closure].roots()
    }
    fn active(
        &self,
        live: &BTreeSet<Pc>,
        effects: &Effects,
        budget: &mut usize,
    ) -> Result<BTreeSet<Pc>, Diagnostic> {
        // The same large closure can be used by multiple outstanding children.
        // Charge every visit, including duplicates, before expanding its roots.
        *budget = budget
            .checked_sub(live.len() + effects.deferred.len() + effects.children.len())
            .ok_or(Diagnostic::Limit)?;
        let mut roots = live.clone();
        roots.extend(&effects.deferred);
        for &id in &effects.children {
            let captures = self.child_roots(id);
            *budget = budget
                .checked_sub(captures.len())
                .ok_or(Diagnostic::Limit)?;
            roots.extend(captures);
        }
        Ok(roots)
    }
    // A local can outlive a suspension even if no particular loan spans it:
    // e.g. write, end loan, yield, then borrow again. Locals are created at
    // entry, so conservatively retain any storage used after a possible yield.
    fn frame_storage(&mut self, nodes: &[Node], flow: &flow::Flow) {
        let mut work = vec![];
        for (pc, op) in self.program.ops.iter().enumerate() {
            if flow.reachable(pc) && matches!(op, Op::Suspend | Op::Join(_)) {
                work.extend(nodes[pc].next.iter().copied());
            }
        }
        let mut seen = vec![false; nodes.len()];
        while let Some(pc) = work.pop() {
            if std::mem::replace(&mut seen[pc], true) {
                continue;
            }
            match &self.program.ops[pc] {
                Op::Borrow(
                    Place {
                        base: Base::Local(i),
                        ..
                    },
                    _,
                )
                | Op::Submit { local: i, .. } => self.lifetimes[*i] = Lifetime::Frame,
                _ => {}
            }
            work.extend(nodes[pc].next.iter().copied());
        }
    }
    fn mark_frame(&mut self, loan: Pc) {
        if let Base::Local(i) = self.loan(loan).0.base {
            self.lifetimes[i] = self.lifetimes[i].max(Lifetime::Frame);
        }
    }
    fn check_write(&self, slot: Pc, at: Pc) -> Result<(), Diagnostic> {
        let loan = self.root(slot);
        if self.loan(loan).1 == Access::Read {
            return Err(Diagnostic::ReadOnly { loan, at });
        }
        Ok(())
    }

    fn expand(&mut self, nodes: &[Node], live: &[BTreeSet<Pc>]) -> Result<(), Diagnostic> {
        // Keep path-dependent effects separate at joins. A failed submit
        // must not inherit a successful edge's move, or vice versa.
        let mut budget = 4 * 1024 * 1024;
        let mut queue = vec![(0, Effects::default())];
        let mut seen = BTreeMap::from([(queue[0].clone(), 0)]);
        while self.steps.len() < queue.len() {
            let (pc, mut effects) = queue[self.steps.len()].clone();
            let mut active = self.active(&live[pc], &effects, &mut budget)?;
            let mut consume = None;
            match &self.program.ops[pc] {
                Op::Borrow(place, mode) => {
                    if let Base::Local(local) = place.base
                        && let Some(&transfer) = effects.moved.get(&local)
                    {
                        return Err(Diagnostic::Moved { transfer, at: pc });
                    }
                    for &loan in &active {
                        if loan == pc {
                            return Err(Diagnostic::Reentered { loan, at: pc });
                        }
                        let (prev, access) = self.loan(loan);
                        if prev.base == place.base
                            && access.conflicts(&prev.range, *mode, &place.range)
                        {
                            return Err(Diagnostic::Overlap { loan, at: pc });
                        }
                    }
                    self.decisions[pc] = Some(if matches!(place.base, Base::Local(_)) {
                        Decision::Direct
                    } else {
                        Decision::Checked
                    });
                    active.insert(pc);
                }
                Op::Write(slot, _) => self.check_write(*slot, pc)?,
                Op::Call { function, args } => {
                    for action in &self.program.functions[*function].body {
                        if let Action::Write(a, _) = *action {
                            self.check_write(args[a], pc)?;
                        }
                    }
                }
                Op::DeferRead(slot) | Op::ErrDeferRead(slot) => {
                    effects.deferred.insert(self.root(*slot));
                }
                Op::Spawn(_) => {
                    if !effects.children.insert(pc) {
                        return Err(Diagnostic::Child(pc));
                    }
                    for loan in self.child_roots(pc).to_vec() {
                        if self.loan(loan).1 != Access::Read {
                            return Err(Diagnostic::Borrowed { loan, at: pc });
                        }
                        self.mark_frame(loan);
                    }
                    self.decisions[pc] = Some(Decision::ScopedRead);
                }
                Op::Join(child) => {
                    if !effects.children.remove(child) {
                        return Err(Diagnostic::Child(pc));
                    }
                }
                Op::Submit { local, how, .. } => {
                    if let Some(&transfer) = effects.moved.get(local) {
                        return Err(Diagnostic::Moved { transfer, at: pc });
                    }
                    let copy = *how == Transfer::Copy;
                    for &loan in &active {
                        let (p, a) = self.loan(loan);
                        if p.base == Base::Local(*local) && (!copy || a == Access::Write) {
                            return Err(Diagnostic::Borrowed { loan, at: pc });
                        }
                    }
                    if !copy {
                        consume = Some(*local);
                    }
                    self.decisions[pc] = Some(if copy { Decision::Copy } else { Decision::Move });
                }
                Op::Escape(slot, kind) => {
                    let Base::Local(i) = self.loan(self.root(*slot)).0.base else {
                        return Err(Diagnostic::UnsafeEscape(pc));
                    };
                    if *kind != Escape::Return {
                        return Err(Diagnostic::UnsafeEscape(pc));
                    }
                    self.lifetimes[i] = Lifetime::Heap;
                    self.decisions[pc] = Some(Decision::Promote);
                }
                _ => {}
            }
            if !effects.children.is_empty() {
                // Trap/cancellation also joins children before deferred reads.
                for &loan in &effects.deferred {
                    self.mark_frame(loan);
                }
            }
            if matches!(self.program.ops[pc], Op::Join(_) | Op::Suspend)
                || (nodes[pc].next.is_empty() && !effects.children.is_empty())
            {
                for &loan in &active {
                    self.mark_frame(loan);
                }
            }
            let mut edges = vec![];
            for (index, &next) in nodes[pc].next.iter().enumerate() {
                let mut after = effects.clone();
                if index == 0
                    && let Some(local) = consume
                {
                    after.moved.insert(local, pc);
                }
                let retained = self.active(&live[next], &after, &mut budget)?;
                let release = active.difference(&retained).copied().collect();
                let key = (next, after);
                let next = if let Some(&id) = seen.get(&key) {
                    id
                } else {
                    if queue.len() == MAX_STATES {
                        return Err(Diagnostic::Limit);
                    }
                    let id = queue.len();
                    seen.insert(key.clone(), id);
                    queue.push(key);
                    id
                };
                edges.push(Edge { next, release });
            }
            self.steps.push(Step { pc, edges });
        }
        Ok(())
    }
}
