//! Confirm, one check at a time, that an array index is in bounds.
//!
//! This is the second opinion `proof` needs before a check may go. It shares
//! no rule with it and works the other way round: from the access backwards,
//! rewriting a goal `x + k <= y` through one instruction after another until
//! nothing is left to show. Ranges found by `proof` are hints. They suggest
//! which goal to try, and each one used becomes a goal of its own.
//!
//! A goal at the start of a block must follow from every way into it. While
//! that is being shown, the same goal may be assumed: every path back to it
//! takes at least one step, so this is induction over the run. If an attempt
//! fails, everything it assumed is thrown away with it.
//!
//! Trusted here: the control flow graph, `Op::effects` and the rules below.
use super::{Function, Kind, Op, Slot, cfg};
use crate::stdlib::Builtin;

#[cfg(test)]
mod tests;

const MIN: i64 = i32::MIN as i64;
const MAX: i64 = i32::MAX as i64;
const FUEL: usize = 600;
const DEPTH: usize = 120;

/// The number zero, among slots. An array slot stands for its length.
const ZERO: usize = usize::MAX;

/// Ranges of the two operands of the instruction at `pc`: a guess.
#[derive(Clone, Copy)]
pub(in crate::machine) struct Hint {
    pub pc: usize,
    pub a: (i32, i32),
    pub b: (i32, i32),
}

/// x + k <= y
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Goal {
    x: usize,
    k: i64,
    y: usize,
}

/// What the path taken from here on tells: values of bools, and relations.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct Path {
    flags: [Option<(usize, bool)>; 2],
    facts: [Option<Goal>; 4],
}

impl Path {
    fn fact(&mut self, goal: Goal) {
        if let Some(free) = self.facts.iter_mut().find(|f| f.is_none()) {
            *free = Some(goal);
        }
    }
    // False: the flag has the other value, so this path is never taken.
    fn flag(&mut self, slot: usize, value: bool) -> bool {
        if let Some(&(_, v)) = self.flags.iter().flatten().find(|f| f.0 == slot) {
            return v == value;
        }
        if let Some(free) = self.flags.iter_mut().find(|f| f.is_none()) {
            *free = Some((slot, value));
        }
        true
    }
}

const NIL: usize = usize::MAX;

struct Held {
    block: usize,
    earlier: usize, // the previous one for the same block, or NIL
    goal: Goal,
    path: Path,
}

pub(in crate::machine) struct Checker<'a> {
    f: &'a Function,
    shrinks: &'a [bool],
    cleanup: bool,
    hints: &'a [Hint],
    blocks: Vec<cfg::Block>,
    // Ways into each block: `into[first[b]..first[b + 1]]`, each a block and
    // the value of its final test on this edge.
    first: Vec<usize>,
    into: Vec<(usize, Option<bool>)>,
    handler: Vec<bool>,
    // The slot each instruction writes, and whether it may change a length.
    writes: Vec<usize>,
    lengths: Vec<bool>,
    tests: Vec<bool>, // whether its success may give a goal, see `tells`
    constant: Vec<Option<i32>>,
    origin: Vec<usize>,
    held: Vec<Held>,
    latest: Vec<usize>, // the last of `held` for each block
    // Goals that did not work out for the present check.
    failed: Vec<Held>,
    fuel: usize,
}

impl<'a> Checker<'a> {
    pub(in crate::machine) fn new(f: &'a Function, shrinks: &'a [bool], hints: &'a [Hint]) -> Self {
        let blocks = cfg::partition(f);
        let mut edges = Vec::with_capacity(2 * blocks.len()); // (to, from, test)
        let mut handler = vec![false; blocks.len()];
        let mut starts = vec![usize::MAX; f.ops.len() + 1];
        for (id, b) in blocks.iter().enumerate() {
            starts[b.start] = id;
        }
        let mut edge = |to: usize, from: usize, test| {
            if to < f.ops.len() {
                edges.push((starts[to], from, test));
            }
        };
        for (id, b) in blocks.iter().enumerate() {
            match f.ops[b.end - 1].1 {
                Op::Unless(_, to) => {
                    edge(b.end, id, Some(true));
                    edge(to, id, Some(false));
                }
                Op::Protect(to) => {
                    edge(b.end, id, None);
                    // Entered from any instruction of the region.
                    if to < f.ops.len() {
                        handler[starts[to]] = true;
                    }
                }
                Op::Jump(to) => edge(to, id, None),
                ref op if op.effects().flow.falls_through() => edge(b.end, id, None),
                _ => {}
            }
        }
        let mut first = vec![0; blocks.len() + 1];
        for &(to, ..) in &edges {
            first[to + 1] += 1;
        }
        for b in 0..blocks.len() {
            first[b + 1] += first[b];
        }
        let mut next = first.clone();
        let mut into = vec![(0, None); edges.len()];
        for (to, from, test) in edges {
            into[next[to]] = (from, test);
            next[to] += 1;
        }
        let mut writes = Vec::with_capacity(f.ops.len());
        let mut lengths = Vec::with_capacity(f.ops.len());
        let mut tests = Vec::with_capacity(f.ops.len());
        let mut count = vec![0u32; f.slots.len()];
        count[..f.params].fill(1);
        let mut cleanup = false;
        for (_, op) in &f.ops {
            let d = op.effects().output.map_or(ZERO, |w| w.slot().0);
            if d != ZERO {
                count[d] += 1;
            }
            writes.push(d);
            if let Op::Defer {
                target: Some(id), ..
            } = op
            {
                cleanup |= shrinks.get(*id).copied().unwrap_or(true);
            }
            tests.push(match op {
                Op::Index(..) | Op::Store(..) | Op::CheckStore(..) => true,
                Op::Binary(_, "*", a, b) => a.0 == b.0,
                _ => false,
            });
            lengths.push(matches!(
                op,
                Op::Push(..) | Op::Pop(..) | Op::Call(..) | Op::Leave { .. }
            ));
        }
        // A slot written once by a literal has that value wherever it can be
        // read. Written once by a copy of another such slot, it is that slot:
        // no path leads from a new value of the source to a use of the copy
        // without passing the copy, or the first run could read it unset.
        let mut constant = vec![None; f.slots.len()];
        let mut origin: Vec<usize> = (0..f.slots.len()).collect();
        for (_, op) in &f.ops {
            match op {
                Op::Imm(d, n) if count[d.0] == 1 => constant[d.0] = Some(*n),
                Op::Copy(d, s) if count[d.0] == 1 && count[s.0] == 1 => {
                    constant[d.0] = constant[s.0];
                    origin[d.0] = origin[s.0];
                }
                _ => {}
            }
        }
        Self {
            f,
            shrinks,
            cleanup,
            hints,
            latest: vec![NIL; blocks.len()],
            first,
            blocks,
            into,
            handler,
            writes,
            lengths,
            tests,
            constant,
            origin,
            held: Vec::new(),
            failed: Vec::new(),
            fuel: 0,
        }
    }

    /// Whether the bounds check at `pc` always succeeds.
    pub(in crate::machine) fn confirm(&mut self, pc: usize) -> bool {
        let (Op::Index(_, base, index)
        | Op::Store(base, index, _)
        | Op::CheckStore(base, index, _)) = &self.f.ops[pc].1
        else {
            return false;
        };
        let (base, index) = (base.0, index.0);
        let block = self.blocks.partition_point(|b| b.end <= pc);
        self.fuel = FUEL;
        self.failed.clear();
        let mark = self.held.len();
        let low = Goal {
            x: ZERO,
            k: 0,
            y: index,
        };
        let high = Goal {
            x: index,
            k: 1,
            y: base,
        };
        let ok = self.before(block, pc, high, Path::default(), 0)
            && self.before(block, pc, low, Path::default(), 0);
        if !ok {
            self.forget(mark);
        }
        ok
    }
    fn forget(&mut self, mark: usize) {
        while self.held.len() > mark {
            let last = self.held.pop().unwrap();
            self.latest[last.block] = last.earlier;
        }
    }

    fn dynamic(&self, slot: usize) -> bool {
        slot != ZERO && {
            let k = self.f.slots[slot];
            k.array() && k.fixed_len().is_none()
        }
    }
    // Constants and lengths fixed by the type are numbers, copies are what
    // they were copied from.
    fn plain(&self, mut g: Goal) -> Goal {
        for s in [&mut g.x, &mut g.y] {
            if *s != ZERO {
                *s = self.origin[*s];
            }
        }
        let number = |s: usize| match s {
            ZERO => None,
            s => match self.f.slots[s].fixed_len() {
                Some(n) => Some(n as i64),
                None if self.f.slots[s] == Kind::Int => self.constant[s].map(i64::from),
                None => None,
            },
        };
        if let Some(n) = number(g.x) {
            (g.x, g.k) = (ZERO, g.k + n);
        }
        if let Some(n) = number(g.y) {
            (g.y, g.k) = (ZERO, g.k - n);
        }
        g
    }
    // True whatever the slots hold.
    fn obvious(&self, g: Goal) -> bool {
        if g.x == g.y {
            return g.k <= 0;
        }
        let least = if g.y == ZERO || self.dynamic(g.y) {
            0
        } else {
            MIN
        };
        let most = if g.x == ZERO { 0 } else { MAX };
        most + g.k <= least
    }

    // Show that `goal` holds just before `pc`, given what follows on `path`.
    fn before(&mut self, block: usize, pc: usize, goal: Goal, path: Path, depth: usize) -> bool {
        let start = self.blocks[block].start;
        let (mut pc, mut goal, mut path) = (pc, self.plain(goal), path);
        loop {
            if self.obvious(goal) || self.follows(goal, &path) {
                return true;
            }
            if self.fuel == 0 || depth > DEPTH || goal.x == goal.y {
                return false;
            }
            // Instructions that cannot matter are most of them.
            while pc > start {
                let d = self.writes[pc - 1];
                let named = d != ZERO && (d == goal.x || d == goal.y || path_names(&path, d));
                if named || self.lengths[pc - 1] || self.tests[pc - 1] && self.tells(pc - 1, goal) {
                    break;
                }
                pc -= 1;
            }
            self.fuel -= 1;
            if pc == start {
                return self.enter(block, goal, path, depth + 1);
            }
            pc -= 1;
            if self.tests[pc] && self.tells(pc, goal) {
                return true;
            }
            let op = &self.f.ops[pc].1;
            // A relation just learned may be a step towards the goal.
            let mut fresh = false;
            let d = self.writes[pc];
            if (self.lengths[pc] || d != ZERO && path_names(&path, d))
                && !self.path_before(op, d, &mut path, &mut fresh)
            {
                return true; // this path is never taken
            }
            if self.lengths[pc] {
                match self.resize(op, goal) {
                    Some(g) => goal = g,
                    None => return false,
                }
            }
            if d != ZERO && (d == goal.x || d == goal.y) {
                match self.rewrite(pc, goal) {
                    Rewrite::Goal(g) => goal = self.plain(g),
                    Rewrite::Any(choices) => {
                        return self.any(block, pc, &choices, path, depth + 1);
                    }
                }
            }
            if fresh && self.through(block, pc, goal, path, depth + 1) {
                return true;
            }
        }
    }
    // One list of goals must hold completely.
    fn any(
        &mut self,
        block: usize,
        pc: usize,
        choices: &[Vec<Goal>],
        path: Path,
        depth: usize,
    ) -> bool {
        choices.iter().any(|goals| {
            let mark = self.held.len();
            let ok = goals
                .iter()
                .all(|&g| self.before(block, pc, g, path, depth));
            if !ok {
                self.forget(mark);
            }
            ok
        })
    }
    fn follows(&self, g: Goal, path: &Path) -> bool {
        let mut facts = path.facts.iter().flatten();
        facts.any(|f| f.x == g.x && f.y == g.y && f.k >= g.k)
    }
    // x + a <= m is known: m + (k - a) <= y is enough. Likewise from y.
    fn through(&mut self, block: usize, pc: usize, g: Goal, path: Path, depth: usize) -> bool {
        path.facts.iter().flatten().any(|f| {
            let rest = if f.x == g.x {
                Goal {
                    x: f.y,
                    k: g.k - f.k,
                    y: g.y,
                }
            } else if f.y == g.y {
                Goal {
                    x: g.x,
                    k: g.k - f.k,
                    y: f.x,
                }
            } else {
                return false;
            };
            self.any(block, pc, &[vec![rest]], path, depth)
        })
    }

    // Does the success of this instruction alone give the goal?
    fn tells(&self, pc: usize, g: Goal) -> bool {
        match &self.f.ops[pc].1 {
            Op::Index(_, base, index)
            | Op::Store(base, index, _)
            | Op::CheckStore(base, index, _) => {
                // The access may replace the slots it has just compared.
                let d = self.writes[pc];
                if d != ZERO && (d == g.x || d == g.y) {
                    return false;
                }
                let (index, base) = (index.0, base.0);
                let shown = [
                    Goal {
                        x: index,
                        k: 1,
                        y: base,
                    },
                    Goal {
                        x: ZERO,
                        k: 1,
                        y: base,
                    },
                    Goal {
                        x: ZERO,
                        k: 0,
                        y: index,
                    },
                ];
                shown.iter().any(|&s| {
                    let s = self.plain(s);
                    s.x == g.x && s.y == g.y && s.k >= g.k
                })
            }
            // The largest square that fits is 46340 * 46340.
            Op::Binary(d, "*", a, b) => {
                a.0 == b.0 && d.0 != a.0 && a.1 == Kind::Int && {
                    (g.x == a.0 && g.y == ZERO || g.x == ZERO && g.y == a.0) && g.k <= -46_340
                }
            }
            _ => false,
        }
    }

    // The goal before an instruction that may change lengths.
    fn resize(&self, op: &Op, mut g: Goal) -> Option<Goal> {
        let (shrinks, grows) = match op {
            Op::Pop(..) => (true, false),
            Op::Push(_, base, _) => {
                if g.y != ZERO && g.y == self.origin[base.0] && g.x != g.y {
                    g.k -= 1; // exactly one longer under this name
                }
                (false, true)
            }
            Op::Call(_, id, _) => (self.shrinks.get(*id).copied().unwrap_or(true), true),
            Op::Leave { .. } => (self.cleanup, true),
            _ => return Some(g),
        };
        let stays = !(shrinks && self.dynamic(g.y) || grows && self.dynamic(g.x));
        stays.then_some(g)
    }

    fn rewrite(&self, pc: usize, g: Goal) -> Rewrite {
        use Rewrite::{Any, Goal as One};
        let upper = g.x == self.writes[pc];
        let never = Any(Vec::new());
        // The written slot equals s + c.
        let equals = |s: usize, c: i64| {
            One(if upper {
                Goal {
                    x: s,
                    k: g.k + c,
                    y: g.y,
                }
            } else {
                Goal {
                    x: g.x,
                    k: g.k - c,
                    y: s,
                }
            })
        };
        let at_most = |s: usize, n: i32| Goal {
            x: s,
            k: -i64::from(n),
            y: ZERO,
        };
        let at_least = |s: usize, n: i32| Goal {
            x: ZERO,
            k: n.into(),
            y: s,
        };
        let goal = |r: Rewrite| match r {
            One(g) => g,
            Any(_) => unreachable!("a single goal"),
        };
        let hint = || {
            let at = self.hints.binary_search_by_key(&pc, |h| h.pc).ok()?;
            Some(self.hints[at])
        };
        match &self.f.ops[pc].1 {
            Op::Imm(d, n) if d.1 == Kind::Int => equals(ZERO, (*n).into()),
            Op::Copy(_, s) | Op::View(_, s) => equals(s.0, 0),
            Op::Length(_, s) if s.1.array() => equals(s.0, 0),
            Op::Length(..) | Op::ByteLength(..) if !upper => equals(ZERO, 0),
            Op::Pack(_, items) => equals(ZERO, items.len() as i64),
            // The new length. The goal is stated before the push by now.
            Op::Push(_, base, _) => equals(base.0, 1),
            Op::Builtin(_, b @ (Builtin::Min | Builtin::Max), args)
                if args.len() == 2 && args.iter().all(|s| s.1 == Kind::Int) =>
            {
                let (a, b2) = (goal(equals(args[0].0, 0)), goal(equals(args[1].0, 0)));
                if (*b == Builtin::Min) == upper {
                    Any(vec![vec![a], vec![b2]])
                } else {
                    Any(vec![vec![a, b2]])
                }
            }
            Op::Binary(d, op, a, b) if d.1 == Kind::Int && a.1 == Kind::Int => {
                self.arithmetic(pc, g, op, *a, *b, hint(), &equals, &at_most, &at_least)
            }
            _ => never,
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn arithmetic(
        &self,
        pc: usize,
        g: Goal,
        op: &str,
        a: Slot,
        b: Slot,
        hint: Option<Hint>,
        equals: &dyn Fn(usize, i64) -> Rewrite,
        at_most: &dyn Fn(usize, i32) -> Goal,
        at_least: &dyn Fn(usize, i32) -> Goal,
    ) -> Rewrite {
        use Rewrite::{Any, Goal as One};
        let upper = g.x == self.writes[pc];
        let (ca, cb) = (self.constant[a.0], self.constant[b.0]);
        let (a, b) = (a.0, b.0);
        let to = |s: usize, c: i64| match equals(s, c) {
            One(g) => g,
            Any(_) => unreachable!("a single goal"),
        };
        let mut out: Vec<Vec<Goal>> = Vec::new();
        match op {
            // These fail instead of wrapping, so past them the equation holds.
            "+" => {
                if let Some(c) = cb {
                    return equals(a, c.into());
                }
                if let Some(c) = ca {
                    return equals(b, c.into());
                }
                if let Some(h) = hint {
                    if upper {
                        out.push(vec![to(a, h.b.1.into()), at_most(b, h.b.1)]);
                        out.push(vec![to(b, h.a.1.into()), at_most(a, h.a.1)]);
                    } else {
                        out.push(vec![to(a, h.b.0.into()), at_least(b, h.b.0)]);
                        out.push(vec![to(b, h.a.0.into()), at_least(a, h.a.0)]);
                    }
                }
            }
            "-" | "#range_index" => {
                if let Some(c) = cb {
                    return equals(a, -i64::from(c));
                }
                // a - b against a number is a relation of a and b.
                if upper && g.y == ZERO {
                    out.push(vec![Goal { x: a, k: g.k, y: b }]);
                } else if !upper && g.x == ZERO {
                    out.push(vec![Goal { x: b, k: g.k, y: a }]);
                }
                if let Some(h) = hint {
                    out.push(if upper {
                        vec![to(a, -i64::from(h.b.0)), at_least(b, h.b.0)]
                    } else {
                        vec![to(a, -i64::from(h.b.1)), at_most(b, h.b.1)]
                    });
                }
            }
            "*" => {
                if let Some(h) = hint {
                    let ((al, ah), (bl, bh)) = (h.a, h.b);
                    let all = [(al, bl), (al, bh), (ah, bl), (ah, bh)]
                        .map(|(a, b)| i64::from(a) * i64::from(b));
                    let end = if upper {
                        all.iter().max()
                    } else {
                        all.iter().min()
                    };
                    let mut goals = vec![to(ZERO, *end.unwrap())];
                    goals.extend([at_least(a, al), at_most(a, ah)]);
                    goals.extend([at_least(b, bl), at_most(b, bh)]);
                    out.push(goals);
                }
                if a == b && !upper {
                    out.push(vec![to(ZERO, 0)]);
                }
            }
            "%" => {
                if let Some(c) = cb.filter(|&c| c != 0) {
                    let m = i64::from(c).abs() - 1;
                    if upper {
                        out.push(vec![to(ZERO, m)]);
                    } else {
                        out.push(vec![to(ZERO, 0), at_least(a, 0)]);
                        out.push(vec![to(ZERO, -m)]);
                    }
                } else if !upper {
                    out.push(vec![to(ZERO, 0), at_least(a, 0)]);
                }
                if upper {
                    // Below a positive divisor, and no further from zero.
                    out.push(vec![to(b, -1), at_least(b, 1)]);
                    out.push(vec![to(a, 0), at_least(a, 0)]);
                }
            }
            "&" => {
                for (s, c) in [(a, ca), (b, cb)] {
                    match c {
                        Some(c) if c >= 0 => {
                            out.push(vec![to(ZERO, if upper { c.into() } else { 0 })]);
                        }
                        Some(_) => {}
                        None if upper => out.push(vec![to(s, 0), at_least(s, 0)]),
                        None => out.push(vec![to(ZERO, 0), at_least(s, 0)]),
                    }
                }
            }
            ">>" => {
                let Some(n @ 0..=31) = cb else {
                    return Any(out);
                };
                if n == 1
                    && let Some((p, q)) = self.sum(pc, a)
                {
                    // Rounded down, the midpoint of p <= q lies in p..=q, and
                    // below q if p does.
                    for (p, q) in [(p, q), (q, p)] {
                        let order = |k| Goal { x: p, k, y: q };
                        if upper {
                            out.push(vec![to(q, -1), order(1)]);
                            out.push(vec![to(q, 0), order(0)]);
                        } else {
                            out.push(vec![to(p, 0), order(0)]);
                        }
                    }
                }
                if let Some(h) = hint {
                    out.push(if upper {
                        vec![to(ZERO, (h.a.1 >> n).into()), at_most(a, h.a.1)]
                    } else {
                        vec![to(ZERO, (h.a.0 >> n).into()), at_least(a, h.a.0)]
                    });
                }
            }
            _ => {}
        }
        Any(out)
    }
    // `slot` was computed as p + q right before this instruction.
    fn sum(&self, pc: usize, slot: usize) -> Option<(usize, usize)> {
        let entered = |at: usize| self.blocks.binary_search_by_key(&at, |b| b.start).is_ok();
        for back in (pc.saturating_sub(2)..pc).rev() {
            // A jump that lands after the addition has skipped it.
            if entered(back + 1) {
                return None;
            }
            match &self.f.ops[back].1 {
                Op::Binary(d, "+", p, q) if d.0 == slot && p.1 == Kind::Int => {
                    return (d.0 != p.0 && d.0 != q.0).then_some((p.0, q.0));
                }
                // Only a literal may come between.
                Op::Imm(d, _) if d.0 != slot && self.constant[d.0].is_some() => {}
                _ => return None,
            }
        }
        None
    }

    // Restate what the path tells for the moment before `op`, which writes d.
    // False: it is never taken.
    fn path_before(&self, op: &Op, d: usize, path: &mut Path, fresh: &mut bool) -> bool {
        let resizes = matches!(
            op,
            Op::Push(..) | Op::Pop(..) | Op::Call(..) | Op::Leave { .. }
        );
        for f in &mut path.facts {
            let Some(g) = *f else { continue };
            if resizes && (self.dynamic(g.x) || self.dynamic(g.y)) {
                *f = None;
            } else if d != ZERO && (d == g.x || d == g.y) {
                // Only exact equations turn a later fact into an earlier one.
                let (s, c) = match op {
                    Op::Copy(_, s) => (s.0, 0),
                    Op::Length(_, s) if s.1.array() => (s.0, 0),
                    Op::Imm(_, n) => (ZERO, i64::from(*n)),
                    _ => {
                        *f = None;
                        continue;
                    }
                };
                *fresh = true;
                *f = Some(self.plain(if d == g.x {
                    Goal {
                        x: s,
                        k: g.k + c,
                        y: g.y,
                    }
                } else {
                    Goal {
                        x: g.x,
                        k: g.k - c,
                        y: s,
                    }
                }));
            }
        }
        for at in 0..path.flags.len() {
            let Some((slot, value)) = path.flags[at] else {
                continue;
            };
            if d != slot {
                continue;
            }
            path.flags[at] = None;
            match op {
                Op::Imm(_, n) if (*n != 0) != value => return false,
                Op::Copy(_, s) => {
                    if !path.flag(s.0, value) {
                        return false;
                    }
                }
                Op::Binary(_, op @ ("==" | "!="), a, b) if a.1 == Kind::Bool => {
                    let same = value == (*op == "==");
                    let (s, c) = match (self.constant[a.0], self.constant[b.0]) {
                        (None, Some(c)) => (a.0, c),
                        (Some(c), None) => (b.0, c),
                        _ => continue,
                    };
                    if !path.flag(s, (c != 0) == same) {
                        return false;
                    }
                }
                Op::Binary(_, op, a, b) if a.1 == Kind::Int && b.1 == Kind::Int => {
                    let (a, b) = (a.0, b.0);
                    *fresh = true;
                    let mut le = |x, k, y| path.fact(self.plain(Goal { x, k, y }));
                    match (*op, value) {
                        ("<", true) | (">=", false) => le(a, 1, b),
                        ("<", false) | (">=", true) => le(b, 0, a),
                        (">", true) | ("<=", false) => le(b, 1, a),
                        (">", false) | ("<=", true) => le(a, 0, b),
                        ("==", true) | ("!=", false) => {
                            le(a, 0, b);
                            le(b, 0, a);
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        true
    }

    // Every way into the block must establish the goal.
    fn enter(&mut self, block: usize, goal: Goal, mut path: Path, depth: usize) -> bool {
        if block == 0 || self.handler[block] {
            return false;
        }
        let mut ways = self.into[self.first[block]..self.first[block + 1]].iter();
        let head = ways.any(|&(from, _)| from >= block);
        if head {
            path = Path::default();
        }
        let mut at = self.latest[block];
        while at != NIL {
            let h = &self.held[at];
            if (h.goal.x, h.goal.y) == (goal.x, goal.y)
                && h.goal.k >= goal.k
                && (h.path == Path::default() || h.path == path)
            {
                return true;
            }
            at = h.earlier;
        }
        let hopeless = self.failed.iter().any(|h| {
            h.block == block
                && (h.goal.x, h.goal.y) == (goal.x, goal.y)
                && h.goal.k <= goal.k
                && h.path == path
        });
        if hopeless {
            return false;
        }
        // Assumed from here on. The caller forgets it again on failure.
        let mark = self.held.len();
        let earlier = std::mem::replace(&mut self.latest[block], mark);
        self.held.push(Held {
            block,
            earlier,
            goal,
            path,
        });
        for i in self.first[block]..self.first[block + 1] {
            let (from, test) = self.into[i];
            let mut path = path;
            let end = self.blocks[from].end;
            if let Some(value) = test {
                let Op::Unless(t, _) = &self.f.ops[end - 1].1 else {
                    unreachable!("a tested edge")
                };
                if !path.flag(t.0, value) {
                    continue;
                }
            }
            if !self.before(from, end, goal, path, depth) {
                self.forget(mark);
                self.failed.push(Held {
                    block,
                    earlier: NIL,
                    goal,
                    path,
                });
                return false;
            }
        }
        true
    }
}

enum Rewrite {
    Goal(Goal),
    Any(Vec<Vec<Goal>>),
}

fn path_names(path: &Path, slot: usize) -> bool {
    path.flags.iter().flatten().any(|f| f.0 == slot)
        || path
            .facts
            .iter()
            .flatten()
            .any(|f| f.x == slot || f.y == slot)
}
