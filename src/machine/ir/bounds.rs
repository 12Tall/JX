//! Which array bounds checks can never fail? For reports and tests only: what
//! may be removed is decided by `proof` and `confirm`. Facts are integer ranges plus differences of the
//! form `x + c <= y`, where an array slot stands for its current length.
//!
//! Lengths shrink only through Pop. A call, or a cleanup that can run user
//! code, may reach one, so it forgets every dynamic length. Push only grows:
//! lower bounds survive it, upper bounds on any possibly aliased length do
//! not. A handler can be entered from any point of its region and starts
//! with no facts at all.
use super::{Function, Kind, Op, Slot, cfg, effects::Flow, liveness, proof};
use crate::lexer::Pos;
use crate::stdlib::Builtin;
use map::Map;
use std::collections::{BTreeMap, BTreeSet};

mod map;

#[cfg(test)]
pub(super) mod tests;

const MIN: i64 = i32::MIN as i64;
const MAX: i64 = i32::MAX as i64;
// Beyond these limits facts are dropped, which only keeps more checks.
const RELATIONS: usize = 256;
const CHANGED: usize = 24;
const FACTS: usize = 16;
const VISITS: usize = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::machine) enum Verdict {
    /// The length is part of the type, or a lower bound of it is known.
    Range,
    /// The index is related to this array's length by a test or a check.
    Relation,
    Unreachable,
    /// Not seen here, but proven and confirmed when building.
    Proven,
    /// Reasons to keep the check.
    Negative,
    Length,
    Unknown,
    Budget,
}

impl Verdict {
    pub(in crate::machine) fn redundant(self) -> bool {
        matches!(
            self,
            Self::Range | Self::Relation | Self::Unreachable | Self::Proven
        )
    }
    pub(in crate::machine) fn text(self) -> &'static str {
        match self {
            Self::Range => "index range is below the minimum length",
            Self::Relation => "index is compared with this length",
            Self::Unreachable => "never reached",
            Self::Proven => "proven when building",
            Self::Negative => "index may be negative",
            Self::Length => "index may reach the length",
            Self::Unknown => "index range is unknown",
            Self::Budget => "analysis budget exceeded",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Fact {
    Le(usize, i64, usize), // x + c <= y
    Ne(usize, usize),
    In(usize, i64, i64),
    Is(usize, bool),
}

/// What a bool slot implies when it is true, and when it is false.
#[derive(Clone, Default, PartialEq, Eq)]
struct Test {
    yes: Vec<Fact>,
    no: Vec<Fact>,
}

impl Test {
    fn side(&self, value: bool) -> &Vec<Fact> {
        if value { &self.yes } else { &self.no }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
struct State {
    range: Map<usize, (i64, i64)>,
    relation: Map<(usize, usize), i64>, // (x, y) -> c: x + c <= y
    sums: Map<usize, (usize, usize)>,   // slot = a + b, for midpoints
    flags: Map<usize, bool>,
    tests: Map<usize, Test>,
}

struct Context<'a> {
    f: &'a Function,
    shrinks: &'a [bool],
    // What running this function's registered cleanups may do to lengths.
    cleanup: Option<bool>,
}

fn distinct<T: Ord>(items: impl Iterator<Item = T>) -> Vec<T> {
    let mut out: Vec<T> = items.collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn dynamic(k: Kind) -> bool {
    k.array() && k.fixed_len().is_none()
}

impl Context<'_> {
    fn node(&self, slot: usize) -> bool {
        let k = self.f.slots[slot];
        k == Kind::Int || k.array()
    }
    fn default(&self, slot: usize) -> (i64, i64) {
        let k = self.f.slots[slot];
        match k.fixed_len() {
            Some(n) => (n as i64, n as i64),
            None if k.array() => (0, MAX),
            None => (MIN, MAX),
        }
    }
}

impl State {
    fn get(&self, c: &Context, x: usize) -> (i64, i64) {
        self.range.get(&x).copied().unwrap_or_else(|| c.default(x))
    }
    fn set(&mut self, c: &Context, x: usize, lo: i64, hi: i64) -> bool {
        let top = c.default(x);
        let new = (lo.max(top.0), hi.min(top.1));
        if new == top {
            self.range.remove(&x);
        } else if new.0 <= new.1 {
            self.range.insert(x, new);
        }
        new.0 <= new.1
    }
    fn narrow(&mut self, c: &Context, x: usize, lo: i64, hi: i64) -> bool {
        let old = self.get(c, x);
        self.set(c, x, old.0.max(lo), old.1.min(hi))
    }
    // The largest known k with x + k <= y.
    fn bound(&self, c: &Context, x: usize, y: usize) -> i64 {
        if x == y {
            return 0;
        }
        let implied = self.get(c, y).0 - self.get(c, x).1;
        self.relation
            .get(&(x, y))
            .map_or(implied, |&k| k.max(implied))
    }
    fn relate(&mut self, c: &Context, x: usize, k: i64, y: usize) {
        if x == y || k <= self.bound(c, x, y) {
            return;
        }
        if self.relation.len() < RELATIONS || self.relation.get(&(x, y)).is_some() {
            self.relation.insert((x, y), k);
        }
    }
    fn below(&self, y: usize) -> Vec<(usize, i64)> {
        self.relation
            .iter()
            .filter(|((_, b), _)| *b == y)
            .map(|((a, _), &k)| (*a, k))
            .collect()
    }
    fn above(&self, x: usize) -> Vec<(usize, i64)> {
        self.relation
            .from((x, 0))
            .take_while(|((a, _), _)| *a == x)
            .map(|((_, b), &k)| (*b, k))
            .collect()
    }
    // Learn x + k <= y with its one-step consequences. False: impossible.
    fn learn(&mut self, c: &Context, x: usize, k: i64, y: usize) -> bool {
        if x == y {
            return k <= 0;
        }
        if self.bound(c, y, x) + k > 0 {
            return false;
        }
        let (below, above) = (self.below(x), self.above(y));
        let mut all = vec![(x, k, y)];
        all.extend(below.iter().map(|&(w, a)| (w, a + k, y)));
        all.extend(above.iter().map(|&(z, b)| (x, k + b, z)));
        for &(w, a) in &below {
            all.extend(above.iter().map(|&(z, b)| (w, a + k + b, z)));
        }
        for (x, k, y) in all {
            if x == y {
                if k > 0 {
                    return false;
                }
                continue;
            }
            let (lo, hi) = (self.get(c, x).0, self.get(c, y).1);
            if !self.narrow(c, y, lo + k, MAX) || !self.narrow(c, x, MIN, hi - k) {
                return false;
            }
            self.relate(c, x, k, y);
        }
        true
    }
    fn assume(&mut self, c: &Context, fact: Fact, depth: usize) -> bool {
        match fact {
            Fact::Le(x, k, y) => self.learn(c, x, k, y),
            Fact::In(x, lo, hi) => self.narrow(c, x, lo, hi),
            Fact::Ne(x, y) => {
                for (a, b) in [(x, y), (y, x)] {
                    let ((lo, hi), other) = (self.get(c, a), self.get(c, b));
                    if other.0 == other.1 {
                        let (lo, hi) =
                            (lo + i64::from(lo == other.0), hi - i64::from(hi == other.0));
                        if lo > hi || !self.narrow(c, a, lo, hi) {
                            return false;
                        }
                    }
                    if self.bound(c, a, b) == 0 && !self.learn(c, a, 1, b) {
                        return false;
                    }
                }
                x != y
            }
            Fact::Is(slot, value) => {
                if self.flags.get(&slot).is_some_and(|&v| v != value) {
                    return false;
                }
                self.flags.insert(slot, value);
                let known = self.tests.get(&slot).map(|t| t.side(value).clone());
                depth == 0
                    || known
                        .into_iter()
                        .flatten()
                        .all(|f| self.assume(c, f, depth - 1))
            }
        }
    }
    fn holds(&self, c: &Context, fact: Fact) -> bool {
        match fact {
            Fact::Le(x, k, y) => self.bound(c, x, y) >= k,
            Fact::In(x, lo, hi) => {
                let r = self.get(c, x);
                r.0 >= lo && r.1 <= hi
            }
            Fact::Ne(x, y) => self.bound(c, x, y) >= 1 || self.bound(c, y, x) >= 1,
            Fact::Is(s, v) => self.flags.get(&s) == Some(&v),
        }
    }
    // x is about to be overwritten. Keep what it proves about other values.
    fn forget(&mut self, c: &Context, x: usize) {
        if c.node(x) {
            let (below, above) = (self.below(x), self.above(x));
            let (lo, hi) = self.get(c, x);
            for &(y, k) in &above {
                self.narrow(c, y, lo + k, MAX);
            }
            for &(w, k) in &below {
                self.narrow(c, w, MIN, hi - k);
                self.relation.remove(&(w, x));
            }
            for &(y, _) in &above {
                self.relation.remove(&(x, y));
            }
            for t in self.tests.values_mut() {
                for facts in [&mut t.yes, &mut t.no] {
                    let mut moved = Vec::new();
                    let top = c.default(x);
                    for f in facts.iter() {
                        match *f {
                            Fact::Le(w, a, y) if y == x => {
                                moved.extend(above.iter().map(|&(y, b)| Fact::Le(w, a + b, y)));
                                if hi != top.1 {
                                    moved.push(Fact::In(w, MIN, hi - a));
                                }
                            }
                            Fact::Le(w, b, y) if w == x => {
                                moved.extend(below.iter().map(|&(w, a)| Fact::Le(w, a + b, y)));
                                if lo != top.0 {
                                    moved.push(Fact::In(y, lo + b, MAX));
                                }
                            }
                            _ => {}
                        }
                    }
                    moved.retain(|f| !matches!(f, Fact::Le(a, _, b) if a == b));
                    let room = FACTS.saturating_sub(facts.len());
                    facts.extend(moved.into_iter().take(room));
                }
            }
            for (w, a) in below {
                for &(y, b) in &above {
                    self.relate(c, w, a + b, y);
                }
            }
            self.range.remove(&x);
            self.sums
                .retain(|&s, &mut (a, b)| s != x && a != x && b != x);
        } else {
            // A test of this flag now states what the flag stood for.
            if let Some(old) = self.tests.get(&x).cloned() {
                for t in self.tests.values_mut() {
                    for facts in [&mut t.yes, &mut t.no] {
                        for value in [true, false] {
                            if facts.contains(&Fact::Is(x, value)) {
                                let room = FACTS.saturating_sub(facts.len());
                                facts.extend(old.side(value).iter().copied().take(room));
                            }
                        }
                    }
                }
            }
            self.flags.remove(&x);
            self.tests.remove(&x);
        }
        if !self.tests.is_empty() {
            let keep = |f: &Fact| match *f {
                Fact::Le(a, _, b) | Fact::Ne(a, b) => a != x && b != x,
                Fact::In(a, ..) | Fact::Is(a, _) => a != x,
            };
            self.tests.retain(|_, t| {
                t.yes.retain(keep);
                t.no.retain(keep);
                !t.yes.is_empty() || !t.no.is_empty()
            });
        }
    }
    fn lengths(&self, c: &Context) -> Vec<usize> {
        let related = self.relation.keys().flat_map(|&(x, y)| [x, y]);
        let tested = self
            .tests
            .values()
            .flat_map(|t| t.yes.iter().chain(&t.no))
            .flat_map(|f| match *f {
                Fact::Le(a, _, b) | Fact::Ne(a, b) => [a, b],
                Fact::In(a, ..) | Fact::Is(a, _) => [a, a],
            });
        let all = self.range.keys().copied().chain(related).chain(tested);
        distinct(all.filter(|&s| dynamic(c.f.slots[s])))
    }
    // Any dynamic array may have lost elements.
    fn shrink(&mut self, c: &Context) {
        for a in self.lengths(c) {
            self.forget(c, a);
        }
    }
    // Any dynamic array may have gained elements.
    fn grow(&mut self, c: &Context) {
        for a in self.lengths(c) {
            for (y, _) in self.above(a) {
                self.relation.remove(&(a, y));
            }
            let lo = self.get(c, a).0;
            self.set(c, a, lo, MAX);
        }
        let keep = |f: &Fact| match *f {
            Fact::Le(a, ..) => !dynamic(c.f.slots[a]),
            Fact::In(a, _, hi) => !dynamic(c.f.slots[a]) || hi == MAX,
            Fact::Ne(..) | Fact::Is(..) => true,
        };
        for t in self.tests.values_mut() {
            t.yes.retain(keep);
            t.no.retain(keep);
        }
    }
    fn disturb(&mut self, c: &Context, shrinks: bool) {
        if shrinks {
            self.shrink(c);
        } else {
            self.grow(c);
        }
    }
    // d = s, or the lengths of both.
    fn copy(&mut self, c: &Context, d: Slot, s: Slot) {
        if d.0 == s.0 {
            return;
        }
        if d.1 == Kind::Bool {
            let mut test = self.tests.get(&s.0).cloned().unwrap_or_default();
            let flag = self.flags.get(&s.0).copied();
            self.forget(c, d.0);
            let mentions = |f: &Fact| *f != Fact::Is(d.0, true) && *f != Fact::Is(d.0, false);
            test.yes.retain(mentions);
            test.no.retain(mentions);
            if let Some(v) = flag {
                self.flags.insert(d.0, v);
            }
            self.tests.insert(d.0, test);
            // A branch on the source decides the copy as well.
            let source = self.tests.entry(s.0);
            source.yes.push(Fact::Is(d.0, true));
            source.no.push(Fact::Is(d.0, false));
        } else if c.node(d.0) && c.node(s.0) {
            self.shifted(c, d, &[(s.0, 0, 0)], self.get(c, s.0));
        } else {
            self.forget(c, d.0);
        }
    }
    // d = s + k with k in lo..=hi for every listed source. Facts about the
    // sources move to d, which may itself be one of them.
    fn shifted(
        &mut self,
        c: &Context,
        d: Slot,
        from: &[(usize, i64, i64)],
        range: (i64, i64),
    ) -> bool {
        let mut facts = Vec::new();
        for &(s, lo, hi) in from {
            facts.extend(self.above(s).into_iter().map(|(y, k)| (d.0, k - hi, y)));
            facts.extend(self.below(s).into_iter().map(|(w, k)| (w, k + lo, d.0)));
            if s != d.0 {
                facts.extend([(s, lo, d.0), (d.0, -hi, s)]);
            }
        }
        self.forget(c, d.0);
        if !self.set(c, d.0, range.0, range.1) {
            return false;
        }
        for (x, k, y) in facts {
            // Skips x == y: the other side was the old value of d.
            self.relate(c, x, k, y);
        }
        true
    }

    fn binary(&mut self, c: &Context, d: Slot, op: &str, a: Slot, b: Slot) -> bool {
        if a.1 == Kind::Bool && matches!(op, "==" | "!=") {
            let known = |s: &Self, x: Slot| s.flags.get(&x.0).copied();
            let test = match (known(self, a), known(self, b)) {
                (None, Some(v)) => Some((a.0, v == (op == "=="))),
                (Some(v), None) => Some((b.0, v == (op == "=="))),
                _ => None,
            };
            self.forget(c, d.0);
            if let Some((s, v)) = test.filter(|t| t.0 != d.0) {
                let test = Test {
                    yes: vec![Fact::Is(s, v)],
                    no: vec![Fact::Is(s, !v)],
                };
                self.tests.insert(d.0, test);
            }
            return true;
        }
        if a.1 != Kind::Int || b.1 != Kind::Int {
            self.forget(c, d.0);
            return true;
        }
        let (x, y) = (a.0, b.0);
        let ((al, ah), (bl, bh)) = (self.get(c, x), self.get(c, y));
        if d.1 == Kind::Bool {
            use Fact::{Le, Ne};
            let (yes, no) = match op {
                "<" => (vec![Le(x, 1, y)], vec![Le(y, 0, x)]),
                ">" => (vec![Le(y, 1, x)], vec![Le(x, 0, y)]),
                "<=" => (vec![Le(x, 0, y)], vec![Le(y, 1, x)]),
                ">=" => (vec![Le(y, 0, x)], vec![Le(x, 1, y)]),
                "==" => (vec![Le(x, 0, y), Le(y, 0, x)], vec![Ne(x, y)]),
                "!=" => (vec![Ne(x, y)], vec![Le(x, 0, y), Le(y, 0, x)]),
                _ => Default::default(),
            };
            self.forget(c, d.0);
            self.tests.insert(d.0, Test { yes, no });
            return true;
        }
        if d.1 != Kind::Int {
            self.forget(c, d.0);
            return true;
        }
        let constant = (bl == bh).then_some(bl);
        let mut range = (MIN, MAX);
        // Bounds of the new value against the operands: (x, k, y).
        let mut facts: Vec<(usize, i64, usize)> = Vec::new();
        match op {
            // Each of these fails instead of wrapping, so the mathematical
            // result is the machine result wherever execution continues.
            "+" => {
                let sum = (d.0 != x && d.0 != y).then_some((x, y));
                let ok = self.shifted(c, d, &[(x, bl, bh), (y, al, ah)], (al + bl, ah + bh));
                if let Some(pair) = sum {
                    self.sums.insert(d.0, pair);
                }
                return ok;
            }
            "-" | "#range_index" => {
                let lo = (al - bh).max(self.bound(c, y, x));
                let hi = (ah - bl).min(-self.bound(c, x, y));
                return self.shifted(c, d, &[(x, -bh, -bl)], (lo, hi));
            }
            "*" => {
                let all = [al * bl, al * bh, ah * bl, ah * bh];
                range = (*all.iter().min().unwrap(), *all.iter().max().unwrap());
                if x == y {
                    if al <= 0 && ah >= 0 {
                        range.0 = 0;
                    }
                    // No overflow, so the factor is at most sqrt(i32::MAX).
                    if !self.narrow(c, x, -46_340, 46_340) {
                        return false;
                    }
                } else {
                    for (s, lo) in [(x, bl), (y, al)] {
                        if lo >= 1 && !self.narrow(c, s, MIN / lo, MAX / lo) {
                            return false;
                        }
                    }
                }
            }
            "%" => {
                let m = bl.abs().max(bh.abs()) - 1;
                range = ((-m).max(al.min(0)), m.min(ah.max(0)));
                if bl >= 1 {
                    facts.push((d.0, 1, y));
                }
                if al >= 0 {
                    facts.push((d.0, 0, x));
                }
            }
            "&" => {
                for (s, lo, hi) in [(x, al, ah), (y, bl, bh)] {
                    if lo >= 0 {
                        range = (0, range.1.min(hi));
                        facts.push((d.0, 0, s));
                    }
                }
            }
            "|" | "^" if al >= 0 && bl >= 0 => {
                range.0 = if op == "|" { al.max(bl) } else { 0 };
                range.1 = (ah.max(bh) as u64 + 1).next_power_of_two() as i64 - 1;
            }
            ">>" | ">>>" if al >= 0 || op == ">>" => {
                if let Some(n @ 0..=31) = constant {
                    range = (al >> n, ah >> n);
                } else if al >= 0 {
                    range = (0, ah);
                }
                if al >= 0 {
                    facts.push((d.0, 0, x));
                }
                if let (Some(1), Some(&(p, q))) = (constant, self.sums.get(&x)) {
                    // The midpoint lies between its ends, and stays below a
                    // strictly greater one because the shift rounds down.
                    for (p, q) in [(p, q), (q, p)] {
                        let gap = self.bound(c, p, q);
                        if gap >= 0 {
                            facts.push((p, 0, d.0));
                            facts.push((d.0, i64::from(gap > 0), q));
                        }
                    }
                }
            }
            ">>>" => {
                if let Some(n @ 1..=31) = constant {
                    range = (0, i64::from(u32::MAX >> n));
                }
            }
            "<<" => {
                if let Some(n @ 0..=31) = constant
                    && al >= 0
                    && ah << n <= MAX
                {
                    range = (al << n, ah << n);
                }
            }
            _ => {}
        }
        self.define(c, d, range, facts)
    }
    fn define(
        &mut self,
        c: &Context,
        d: Slot,
        range: (i64, i64),
        facts: Vec<(usize, i64, usize)>,
    ) -> bool {
        // A fact against an operand that d overwrites names a lost value.
        let overwritten = facts.iter().any(|f| f.0 == f.2);
        self.forget(c, d.0);
        let ok = self.set(c, d.0, range.0, range.1);
        ok && (overwritten || facts.into_iter().all(|(x, k, y)| self.learn(c, x, k, y)))
    }
    fn builtin(&mut self, c: &Context, d: Slot, b: Builtin, args: &[Slot]) -> bool {
        let ranges: Vec<_> = args
            .iter()
            .map(|s| (s.1 == Kind::Int).then(|| self.get(c, s.0)))
            .collect();
        let (range, facts) = match (b, args, ranges.as_slice()) {
            (Builtin::Min, [x, y], [Some(a), Some(b)]) => (
                (a.0.min(b.0), a.1.min(b.1)),
                vec![(d.0, 0, x.0), (d.0, 0, y.0)],
            ),
            (Builtin::Max, [x, y], [Some(a), Some(b)]) => (
                (a.0.max(b.0), a.1.max(b.1)),
                vec![(x.0, 0, d.0), (y.0, 0, d.0)],
            ),
            (Builtin::Abs, [_], [Some(a)]) => ((0, a.0.abs().max(a.1.abs())), vec![]),
            _ => {
                self.forget(c, d.0);
                return true;
            }
        };
        self.define(c, d, range, facts)
    }

    fn step(&mut self, c: &Context, op: &Op) -> bool {
        match op {
            Op::Imm(d, n) => {
                self.forget(c, d.0);
                match d.1 {
                    Kind::Int => return self.set(c, d.0, i64::from(*n), i64::from(*n)),
                    Kind::Bool => {
                        self.flags.insert(d.0, *n != 0);
                    }
                    _ => {}
                }
            }
            Op::Copy(d, s) | Op::View(d, s) => self.copy(c, *d, *s),
            Op::Length(d, s) if s.1.array() => {
                let range = self.get(c, s.0);
                return self.shifted(c, *d, &[(s.0, 0, 0)], range);
            }
            Op::Length(d, _) | Op::ByteLength(d, _) => {
                self.forget(c, d.0);
                return self.set(c, d.0, 0, MAX);
            }
            Op::Binary(d, op, a, b) => return self.binary(c, *d, op, *a, *b),
            Op::Builtin(d, b, args) => return self.builtin(c, *d, *b, args),
            Op::Pack(d, items) => {
                self.forget(c, d.0);
                let n = items.len() as i64;
                return self.set(c, d.0, n, n);
            }
            Op::Index(d, base, index) => {
                let ok = self.checked(c, *base, *index);
                self.forget(c, d.0);
                return ok;
            }
            Op::Store(base, index, _) | Op::CheckStore(base, index, _) => {
                return self.checked(c, *base, *index);
            }
            Op::Push(d, base, _) => {
                // Read the old facts of this array, then let every possible
                // alias grow, then record that this one certainly did.
                let mut below = self.below(base.0);
                below.retain(|&(x, _)| !dynamic(c.f.slots[x]));
                let lo = self.get(c, base.0).0;
                self.grow(c);
                for (x, k) in below {
                    self.relation.insert((x, base.0), k + 1);
                }
                self.set(c, base.0, lo + 1, MAX);
                let range = self.get(c, base.0);
                return self.shifted(c, *d, &[(base.0, 0, 0)], range);
            }
            Op::Pop(d, _) => {
                self.shrink(c);
                self.forget(c, d.0);
            }
            Op::Call(d, id, _) => {
                self.disturb(c, c.shrinks[*id]);
                if let Some(d) = d {
                    self.forget(c, d.0);
                }
            }
            Op::Leave { .. } => {
                if let Some(shrinks) = c.cleanup {
                    self.disturb(c, shrinks);
                }
            }
            Op::Require(test, _) => return self.assume(c, Fact::Is(test.0, true), 4),
            _ => {
                if let Some(write) = op.effects().output {
                    self.forget(c, write.slot().0);
                }
            }
        }
        true
    }
    // The check itself passed: 0 <= index < length from here on.
    fn checked(&mut self, c: &Context, base: Slot, index: Slot) -> bool {
        self.narrow(c, index.0, 0, MAX) && self.learn(c, index.0, 1, base.0)
    }
    fn verdict(&self, c: &Context, base: Slot, index: Slot) -> Verdict {
        let (lo, hi) = self.get(c, index.0);
        let mut low = lo >= 0;
        for (x, k) in self.below(index.0) {
            low |= self.get(c, x).0 + k >= 0;
        }
        let min = self.get(c, base.0).0;
        match (low, hi < min, self.bound(c, index.0, base.0) >= 1) {
            (true, true, _) => Verdict::Range,
            (true, false, true) => Verdict::Relation,
            (true, false, false) => Verdict::Length,
            (false, false, false) => Verdict::Unknown,
            (false, ..) => Verdict::Negative,
        }
    }

    fn prune(&mut self, c: &Context, live: impl Fn(usize) -> bool) {
        let known = self
            .range
            .keys()
            .copied()
            .chain(self.relation.keys().flat_map(|&(x, y)| [x, y]))
            .chain(self.flags.keys().copied())
            .chain(self.tests.keys().copied())
            .chain(self.sums.keys().copied());
        for s in distinct(known.filter(|&s| !live(s))) {
            self.forget(c, s);
        }
    }

    // Everything true on both paths. With `widen` a bound that still moves
    // is given up, except at zero, so a loop reaches a fixed point. The test
    // that controls the loop restores the bound inside its body.
    fn join(&self, c: &Context, new: &Self, widen: bool) -> Self {
        let mut out = Self::default();
        for (&x, &(ol, oh)) in self.range.iter() {
            let Some(&(nl, nh)) = new.range.get(&x) else {
                continue;
            };
            let (mut lo, mut hi) = (ol.min(nl), oh.max(nh));
            if widen {
                if lo < ol {
                    lo = if lo >= 0 { 0 } else { MIN };
                }
                if hi > oh {
                    hi = MAX;
                }
            }
            out.set(c, x, lo, hi);
        }
        let mut fresh = Vec::new();
        if !widen {
            // Two values that moved together: a cursor and the array it fills.
            let moved: Vec<_> = distinct(self.range.keys().chain(new.range.keys()).copied())
                .into_iter()
                .filter(|&x| self.get(c, x) != new.get(c, x))
                .take(CHANGED)
                .collect();
            for &x in moved.iter().filter(|&&x| !dynamic(c.f.slots[x])) {
                fresh.extend(moved.iter().filter(|&&y| y != x).map(|&y| (x, y)));
            }
        }
        fresh.extend(self.relation.keys().chain(new.relation.keys()));
        for (x, y) in distinct(fresh.into_iter()) {
            let old = self.bound(c, x, y);
            let k = old.min(new.bound(c, x, y));
            if !widen || k == old {
                out.relate(c, x, k, y);
            }
        }
        for (&s, &pair) in self.sums.iter() {
            if new.sums.get(&s) == Some(&pair) {
                out.sums.insert(s, pair);
            }
        }
        for (&s, &v) in self.flags.iter() {
            if new.flags.get(&s) == Some(&v) {
                out.flags.insert(s, v);
            }
        }
        let tested = self.tests.keys().chain(new.tests.keys());
        let tested = tested.chain(self.flags.keys()).chain(new.flags.keys());
        for s in distinct(tested.copied()) {
            let mut test = Test::default();
            for value in [true, false] {
                let facts = self.implied(c, new, &out, s, value);
                if value {
                    test.yes = facts;
                } else {
                    test.no = facts;
                }
            }
            if !test.yes.is_empty() || !test.no.is_empty() {
                out.tests.insert(s, test);
            }
        }
        out
    }
    // What `slot == value` implies on both paths. A path on which the slot
    // has the other value cannot contradict anything: this is how a
    // short-circuit result keeps the facts of its left operand.
    fn implied(&self, c: &Context, new: &Self, out: &Self, slot: usize, value: bool) -> Vec<Fact> {
        let excluded = |s: &Self| s.flags.get(&slot) == Some(&!value);
        let known = |s: &Self| s.tests.get(&slot).map(|t| t.side(value).clone());
        let mut facts: Vec<Fact> = [self, new]
            .into_iter()
            .filter_map(known)
            .flatten()
            .collect();
        for (side, other) in [(self, new), (new, self)] {
            if excluded(other) && !excluded(side) {
                facts.extend(side.relation.iter().map(|(&(x, y), &k)| Fact::Le(x, k, y)));
                facts.extend(side.range.iter().map(|(&x, r)| Fact::In(x, r.0, r.1)));
            }
        }
        facts.sort_unstable();
        facts.dedup();
        facts.retain(|&f| {
            !out.holds(c, f)
                && [self, new].into_iter().all(|s| {
                    excluded(s)
                        || s.holds(c, f)
                        || s.tests
                            .get(&slot)
                            .is_some_and(|t| t.side(value).contains(&f))
                })
        });
        facts.truncate(FACTS);
        facts
    }
}

/// Whether running a function can remove elements from any array.
pub(in crate::machine) fn shrinks(functions: &[Function]) -> Vec<bool> {
    let mut callers = vec![Vec::new(); functions.len()];
    let mut out = vec![false; functions.len()];
    let mut pending = Vec::new();
    for (id, f) in functions.iter().enumerate() {
        for (_, op) in &f.ops {
            match op {
                Op::Pop(..) if !out[id] => {
                    out[id] = true;
                    pending.push(id);
                }
                Op::Call(_, to, _)
                | Op::TailView(_, _, to, _)
                | Op::Defer {
                    target: Some(to), ..
                } => callers[*to].push(id),
                Op::Route(arms) => arms.iter().for_each(|(_, to)| callers[*to].push(id)),
                _ => {}
            }
        }
    }
    while let Some(id) = pending.pop() {
        for &caller in &callers[id] {
            if !out[caller] {
                out[caller] = true;
                pending.push(caller);
            }
        }
    }
    out
}

pub(in crate::machine) fn access(op: &Op) -> Option<(Slot, Slot, bool)> {
    match op {
        Op::Index(_, base, index) => Some((*base, *index, false)),
        Op::Store(base, index, _) | Op::CheckStore(base, index, _) => Some((*base, *index, true)),
        _ => None,
    }
}

/// One verdict for each instruction with an array bounds check.
pub(in crate::machine) fn analyze(f: &Function, shrinks: &[bool]) -> Vec<(usize, Verdict)> {
    let sites: Vec<_> = f
        .ops
        .iter()
        .enumerate()
        .filter(|(_, (_, op))| access(op).is_some())
        .map(|(pc, _)| pc)
        .collect();
    if sites.is_empty() {
        return Vec::new();
    }
    solve(f, shrinks, 64 * f.ops.len() + 4096)
        .unwrap_or_else(|| sites.into_iter().map(|pc| (pc, Verdict::Budget)).collect())
}

fn solve(f: &Function, shrinks: &[bool], mut budget: usize) -> Option<Vec<(usize, Verdict)>> {
    let mut cleanup = None;
    for (_, op) in &f.ops {
        if let Op::Defer {
            target: Some(id), ..
        } = op
        {
            cleanup = Some(cleanup == Some(true) || shrinks[*id]);
        }
    }
    let c = Context {
        f,
        shrinks,
        cleanup,
    };
    let blocks = cfg::partition(f);
    let mut ids = vec![0; f.ops.len()];
    for (id, b) in blocks.iter().enumerate() {
        ids[b.start] = id;
    }
    // Storage intervals enclose the exact live sets, at a fraction of the
    // cost. Dropping a fact early can only keep a check.
    let uses = liveness::analyze(f).uses;
    let mut last: Vec<_> = (0..f.slots.len())
        .filter(|&s| f.slots[s] == Kind::Bool || c.node(s))
        .map(|s| (uses[s].last, s))
        .collect();
    last.sort_unstable();
    let mut entry: Vec<Option<State>> = Vec::new();
    entry.resize_with(blocks.len(), || None);
    let mut visits = vec![0; blocks.len()];
    let mut pending = BTreeSet::from([0]);
    entry[0] = Some(State::default());
    let mut verdicts: BTreeMap<usize, Verdict> = BTreeMap::new();
    // The first pass finds facts that hold on every path. Only then may a
    // verdict be read, in a second walk over the settled states.
    let mut settled = false;
    loop {
        let Some(id) = pending.pop_first() else {
            if settled {
                break;
            }
            settled = true;
            pending.extend((0..blocks.len()).filter(|&b| {
                let ops = &f.ops[blocks[b].start..blocks[b].end];
                entry[b].is_some() && ops.iter().any(|(_, op)| access(op).is_some())
            }));
            continue;
        };
        let block = &blocks[id];
        budget = budget.checked_sub(block.end - block.start)?;
        let mut state = entry[id].clone().unwrap();
        let mut alive = true;
        let ops = f.ops.iter().enumerate().take(block.end);
        for (pc, (_, op)) in ops.skip(block.start) {
            if settled && let Some((base, index, _)) = access(op) {
                verdicts.insert(pc, state.verdict(&c, base, index));
            }
            if !state.step(&c, op) {
                alive = false;
                break;
            }
            // The last instruction may branch on a value that ends with it.
            if pc + 1 < block.end {
                let from = last.partition_point(|&(at, _)| at <= pc);
                for &(_, s) in last[from..].iter().take_while(|&&(at, _)| at == pc + 1) {
                    state.forget(&c, s);
                }
            }
        }
        if settled || !alive {
            continue;
        }
        let last = &f.ops[block.end - 1].1;
        let flow = last.effects().flow;
        let mut edges = Vec::new();
        if flow.falls_through() && block.end < f.ops.len() {
            let mut next = state.clone();
            let open = match last {
                Op::Unless(test, _) => next.assume(&c, Fact::Is(test.0, true), 4),
                _ => true,
            };
            if open {
                edges.push((block.end, next));
            }
        }
        if let Some(to) = flow.target()
            && to < f.ops.len()
        {
            let open = match last {
                Op::Unless(test, _) => state.assume(&c, Fact::Is(test.0, false), 4),
                // Entered after a fault at any point of the region.
                Op::Protect(_) => {
                    state = State::default();
                    true
                }
                _ => {
                    debug_assert!(matches!(flow, Flow::Jump(_)));
                    true
                }
            };
            if open {
                edges.push((to, state));
            }
        }
        for (to, mut next) in edges {
            next.prune(&c, |s| uses[s].last > to);
            let to = ids[to];
            let joined = match &entry[to] {
                None => next,
                Some(old) => {
                    let head = to <= id;
                    let widen = head && visits[to] >= VISITS;
                    visits[to] += usize::from(head);
                    let joined = old.join(&c, &next, widen);
                    if joined == *old {
                        continue;
                    }
                    joined
                }
            };
            entry[to] = Some(joined);
            pending.insert(to);
        }
    }
    Some(
        f.ops
            .iter()
            .enumerate()
            .filter(|(_, (_, op))| access(op).is_some())
            .map(|(pc, _)| {
                let verdict = verdicts.get(&pc).copied();
                (pc, verdict.unwrap_or(Verdict::Unreachable))
            })
            .collect(),
    )
}

/// The verdicts of one source position, over all copies of its function.
pub(in crate::machine) struct Site<'a> {
    pub source: &'a str,
    pub pos: Pos,
    pub write: bool,
    pub verdict: Verdict,
    pub removed: bool,
}

/// `removes`: whether this build leaves out the checks it can prove.
pub(in crate::machine) fn program<'a>(
    program: &super::Program<'a>,
    removes: bool,
) -> Vec<Site<'a>> {
    let shrinks = shrinks(&program.functions);
    // Functions of one module share its text; a specialization repeats a
    // position. It is redundant only if every copy is.
    let mut out: BTreeMap<_, Site<'a>> = BTreeMap::new();
    for (id, f) in program.functions.iter().enumerate() {
        let mut source = id;
        let mut verdicts = analyze(f, &shrinks).into_iter().peekable();
        let proven = if removes {
            proof::prove(f, &shrinks, &liveness::analyze(f).uses)
        } else {
            Vec::new()
        };
        for (pc, (pos, op)) in f.ops.iter().enumerate() {
            if let Op::Source(module) = op {
                source = module.unwrap_or(id);
            }
            let Some((_, mut verdict)) = verdicts.next_if(|v| v.0 == pc) else {
                continue;
            };
            let gone = proven.binary_search(&pc).is_ok();
            if gone && !verdict.redundant() {
                verdict = Verdict::Proven;
            }
            let write = access(op).unwrap().2;
            let text = program.sources[source];
            let known = out
                .entry((text.as_ptr(), pos.line, pos.col, write))
                .or_insert(Site {
                    source: text,
                    pos: *pos,
                    write,
                    verdict,
                    removed: gone,
                });
            known.removed &= gone;
            if known.verdict.redundant() && verdict != Verdict::Unreachable {
                known.verdict = verdict;
            }
        }
    }
    out.into_values().collect()
}
