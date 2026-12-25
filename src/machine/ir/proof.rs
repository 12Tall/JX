//! Prove array bounds checks redundant, fast enough for every build.
//!
//! One forward walk checks everything it relies on. Loop invariants are
//! guesses: `Walk::enter` proposes them from the shape of the loop, assumes
//! them at its head, and every backedge must then establish them again. A
//! guess that fails is dropped and the loop is walked once more, so a wrong
//! guess costs time or precision, never soundness.
//!
//! Nothing found here is final: `confirm` must reach the same answer by its
//! own rules. `bounds` answers the question once more by a slower fixed point;
//! tests hold both to the same programs, and debug builds label every check
//! that either one calls redundant, so that a wrong proof shows when it runs.
//!
//! A register holds an integer slot, or the current length of an array slot,
//! while the slot is live. Lengths only have lower bounds: Push keeps them
//! valid for every alias, and anything that may Pop clears them all.
use super::confirm::{Checker, Hint};
use super::{Function, Kind, Op, Slot, liveness::Usage};
use crate::lexer::Pos;
use crate::stdlib::Builtin;

#[cfg(test)]
mod tests;

const MIN: i64 = i32::MIN as i64;
const MAX: i64 = i32::MAX as i64;
const REGISTERS: usize = 64;
const NONE: u8 = u8::MAX;
// Pseudo registers in an atom: compare with a constant.
const AT_MOST: u8 = 254;
const AT_LEAST: u8 = 253;
const UPPER: usize = 3;
const RETRIES: usize = 3;

/// What is known about one register r. For each used entry of `above`,
/// r + gap <= above. `sum` names two registers that r was added up from.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Fact {
    lo: i32,
    hi: i32,
    gap: [i32; UPPER],
    above: [u8; UPPER],
    sum: [u8; 2],
}

const TOP: Fact = Fact {
    lo: i32::MIN,
    hi: i32::MAX,
    gap: [0; UPPER],
    above: [NONE; UPPER],
    sum: [NONE; 2],
};

/// x + k <= y, or a bound of x by the constant k.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Atom {
    x: u8,
    y: u8,
    k: i32,
}

const VOID: Atom = Atom {
    x: NONE,
    y: NONE,
    k: 0,
};

type Atoms = [Atom; 4];

fn add(list: &mut Atoms, atom: Atom) {
    if !list.contains(&atom)
        && let Some(free) = list.iter_mut().find(|a| a.x == NONE)
    {
        *free = atom;
    }
}

/// A live bool: its value if known, and what each value implies.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Flag {
    slot: usize,
    value: Option<bool>,
    // Holds the same value as this slot, written at the same time.
    same: usize,
    implies: [Atoms; 2],
}

const NO_FLAG: Flag = Flag {
    slot: usize::MAX,
    value: None,
    same: usize::MAX,
    implies: [[VOID; 4]; 2],
};

#[derive(Default)]
struct State {
    facts: Vec<Fact>,
    flags: [Flag; 3],
    // Conditions assumed on the way here, for short-circuit joins.
    taken: Atoms,
    // Registers that some `above` may mention, and some `sum` or atom.
    named: u64,
    quoted: u64,
}

impl Default for Flag {
    fn default() -> Self {
        NO_FLAG
    }
}

impl Default for Atom {
    fn default() -> Self {
        VOID
    }
}

impl Clone for State {
    fn clone(&self) -> Self {
        let mut out = Self::default();
        out.clone_from(self);
        out
    }
    fn clone_from(&mut self, from: &Self) {
        self.facts.clone_from(&from.facts);
        (self.flags, self.taken) = (from.flags, from.taken);
        (self.named, self.quoted) = (from.named, from.quoted);
    }
}

impl State {
    fn new(registers: usize) -> Self {
        Self {
            facts: vec![TOP; registers],
            flags: [NO_FLAG; 3],
            taken: [VOID; 4],
            named: 0,
            quoted: 0,
        }
    }
    fn fact(&mut self, r: u8) -> &mut Fact {
        &mut self.facts[r as usize]
    }
    fn range(&self, r: u8) -> (i64, i64) {
        let f = &self.facts[r as usize];
        (f.lo.into(), f.hi.into())
    }
    fn narrow(&mut self, r: u8, lo: i64, hi: i64) -> bool {
        let f = self.fact(r);
        f.lo = f.lo.max(lo.clamp(MIN, MAX) as i32);
        f.hi = f.hi.min(hi.clamp(MIN, MAX) as i32);
        f.lo <= f.hi && lo <= MAX && hi >= MIN
    }
    /// The best proven gap with x + gap <= y, along at most three steps.
    fn gap(&self, x: u8, y: u8, steps: usize) -> Option<i64> {
        let f = &self.facts[x as usize];
        let mut best = None;
        for i in 0..UPPER {
            let next = f.above[i];
            if next == NONE {
                continue;
            }
            let rest = if next == y {
                Some(0)
            } else if steps > 1 {
                self.gap(next, y, steps - 1)
            } else {
                None
            };
            best = best.max(rest.map(|k| k + i64::from(f.gap[i])));
        }
        best
    }
    fn bound(&self, x: u8, y: u8) -> i64 {
        let implied = self.range(y).0 - self.range(x).1;
        self.gap(x, y, 3).map_or(implied, |k| k.max(implied))
    }
    // Record x + k <= y without consequences.
    fn relate(&mut self, x: u8, k: i64, y: u8) {
        let Ok(k) = i32::try_from(k) else { return };
        if x == y {
            return;
        }
        let f = self.fact(x);
        let at = (0..UPPER)
            .find(|&i| f.above[i] == y)
            .or_else(|| (0..UPPER).find(|&i| f.above[i] == NONE));
        match at {
            Some(i) if f.above[i] == y => f.gap[i] = f.gap[i].max(k),
            Some(i) => (f.above[i], f.gap[i]) = (y, k),
            // Keep the most recent relations.
            None => {
                f.above.rotate_left(1);
                f.gap.rotate_left(1);
                (f.above[UPPER - 1], f.gap[UPPER - 1]) = (y, k);
            }
        }
        self.named |= 1 << y;
    }
    /// Learn x + k <= y. False: impossible, this path is not taken.
    fn learn(&mut self, x: u8, k: i64, y: u8) -> bool {
        if x == y {
            return k <= 0;
        }
        let (xl, yh) = (self.range(x).0, self.range(y).1);
        if !self.narrow(x, MIN, yh - k) || !self.narrow(y, xl + k, MAX) {
            return false;
        }
        self.relate(x, k, y);
        let f = self.facts[y as usize];
        for i in 0..UPPER {
            let (z, more) = (f.above[i], i64::from(f.gap[i]));
            if z != NONE && z != x && !self.narrow(z, xl + k + more, MAX) {
                return false;
            }
        }
        true
    }
    fn assume(&mut self, atom: Atom) -> bool {
        let k = i64::from(atom.k);
        match atom.y {
            NONE => true,
            AT_MOST => self.narrow(atom.x, MIN, k),
            AT_LEAST => self.narrow(atom.x, k, MAX),
            y => self.learn(atom.x, k, y),
        }
    }
    // Register r takes a new value. Relations through it survive.
    fn kill(&mut self, r: u8) {
        let old = std::mem::replace(self.fact(r), TOP);
        if self.quoted & (1 << r) != 0 {
            self.unquote(r);
        }
        if self.named & (1 << r) == 0 {
            return;
        }
        self.named &= !(1 << r);
        for w in 0..self.facts.len() {
            let f = &mut self.facts[w];
            let Some(i) = f.above.iter().position(|&y| y == r) else {
                continue;
            };
            let k = i64::from(f.gap[i]);
            f.above[i] = NONE;
            for j in 0..UPPER {
                if old.above[j] != NONE {
                    self.relate(w as u8, k + i64::from(old.gap[j]), old.above[j]);
                }
            }
        }
    }
    // Sums and conditions that mention r speak of its old value.
    fn unquote(&mut self, r: u8) {
        self.quoted &= !(1 << r);
        for f in &mut self.facts {
            if f.sum.contains(&r) {
                f.sum = [NONE; 2];
            }
        }
        let stale = |a: &Atom| a.x == r || a.y == r;
        for list in self.flags.iter_mut().flat_map(|f| &mut f.implies) {
            list.iter_mut().filter(|a| stale(a)).for_each(|a| *a = VOID);
        }
        let taken = self.taken.iter_mut();
        taken.filter(|a| stale(a)).for_each(|a| *a = VOID);
    }
    fn define(&mut self, r: u8, lo: i64, hi: i64) -> bool {
        self.kill(r);
        self.narrow(r, lo, hi)
    }
    // d = s + k for some k in lo..=hi, without overflow.
    fn shift(&mut self, d: u8, s: u8, lo: i64, hi: i64) -> bool {
        let old = self.facts[s as usize];
        let (l, h) = (i64::from(old.lo) + lo, i64::from(old.hi) + hi);
        if d == s {
            // Everything below the old value moves along with it.
            let named = self.named & (1 << d) != 0;
            for f in self.facts.iter_mut().filter(|_| named) {
                for i in 0..UPPER {
                    if f.above[i] == d {
                        match i32::try_from(i64::from(f.gap[i]) + lo) {
                            Ok(k) => f.gap[i] = k,
                            Err(_) => f.above[i] = NONE,
                        }
                    }
                }
            }
            if self.quoted & (1 << d) != 0 {
                self.unquote(d);
            }
            *self.fact(d) = TOP;
        } else {
            self.kill(d);
        }
        let ok = self.narrow(d, l, h);
        let old = if d == s { old } else { self.facts[s as usize] };
        for i in 0..UPPER {
            if old.above[i] != NONE {
                self.relate(d, i64::from(old.gap[i]) - hi, old.above[i]);
            }
        }
        if d != s {
            self.relate(d, -hi, s);
            if (lo, hi) == (0, 0) {
                // Equal: `n` stays known through a loop over a copy of it.
                self.relate(s, 0, d);
            }
        }
        ok
    }

    fn flag(&self, slot: usize) -> Option<&Flag> {
        self.flags.iter().find(|f| f.slot == slot)
    }
    fn forget_flag(&mut self, slot: usize) {
        for f in &mut self.flags {
            if f.slot == slot {
                *f = NO_FLAG;
            } else if f.same == slot {
                f.same = usize::MAX;
            }
        }
    }
    fn set_flag(&mut self, flag: Flag) {
        self.forget_flag(flag.slot);
        for a in flag.implies.iter().flatten().filter(|a| a.x != NONE) {
            self.quoted |= 1 << a.x;
            if a.y < REGISTERS as u8 {
                self.quoted |= 1 << a.y;
            }
        }
        let free = self.flags.iter().position(|f| f.slot == usize::MAX);
        let at = free.unwrap_or_else(|| {
            self.flags.rotate_left(1);
            self.flags.len() - 1
        });
        self.flags[at] = flag;
    }
    fn branch(&mut self, slot: usize, value: bool) -> bool {
        let Some(&flag) = self.flag(slot) else {
            return true;
        };
        if flag.value == Some(!value) {
            return false;
        }
        for f in &mut self.flags {
            if f.slot == slot || f.same == slot || f.slot == flag.same {
                f.value = Some(value);
            }
        }
        for atom in flag.implies[usize::from(value)] {
            if atom.x != NONE {
                if !self.assume(atom) {
                    return false;
                }
                if self.taken.iter().all(|a| a.x != NONE) {
                    self.taken.rotate_left(1);
                    self.taken[3] = VOID;
                }
                add(&mut self.taken, atom);
            }
        }
        true
    }

    // Keep what holds on both paths. Facts already joined hold on this one
    // too, so the state can be updated in place.
    fn join(&mut self, other: &Self) {
        for r in 0..self.facts.len() {
            let (a, b) = (self.facts[r], other.facts[r]);
            if a == b {
                continue;
            }
            let mut f = Fact {
                lo: a.lo.min(b.lo),
                hi: a.hi.max(b.hi),
                ..TOP
            };
            if a.sum == b.sum {
                f.sum = a.sum;
            }
            let mut gaps = [(NONE, 0); 2 * UPPER];
            let both = a.above.into_iter().chain(b.above);
            for (gap, y) in gaps.iter_mut().zip(both) {
                if y != NONE {
                    let k = self.bound(r as u8, y).min(other.bound(r as u8, y));
                    *gap = (y, k);
                }
            }
            self.facts[r] = f;
            for (y, k) in gaps {
                // What the joined ranges imply need not take up space.
                if y != NONE && k > self.range(y).0 - i64::from(f.hi) {
                    self.relate(r as u8, k, y);
                }
            }
        }
        self.named |= other.named;
        self.quoted |= other.quoted;
        let taken = self.taken;
        for atom in &mut self.taken {
            if !other.taken.contains(atom) {
                *atom = VOID;
            }
        }
        if self.flags == other.flags {
            return;
        }
        let mine = std::mem::replace(&mut self.flags, [NO_FLAG; 3]);
        let find = |flags: &[Flag; 3], slot| flags.iter().find(|f| f.slot == slot).copied();
        for slot in mine.iter().chain(&other.flags).map(|f| f.slot) {
            if slot == usize::MAX || self.flag(slot).is_some() {
                continue;
            }
            let none = Flag { slot, ..NO_FLAG };
            let a = find(&mine, slot).unwrap_or(none);
            let b = find(&other.flags, slot).unwrap_or(none);
            let mut out = none;
            if a.value == b.value {
                out.value = a.value;
            }
            for v in [false, true] {
                // A side on which the slot has the other value cannot
                // contradict what the remaining side implies.
                let side = |f: &Flag, taken: Atoms| {
                    let mut list = f.implies[usize::from(v)];
                    for a in taken.into_iter().filter(|a| a.x != NONE) {
                        add(&mut list, a);
                    }
                    list
                };
                out.implies[usize::from(v)] = match (a.value == Some(!v), b.value == Some(!v)) {
                    (true, false) => side(&b, other.taken),
                    (false, true) => side(&a, taken),
                    (true, true) => [VOID; 4],
                    (false, false) => {
                        let (a, b) = (a.implies[usize::from(v)], b.implies[usize::from(v)]);
                        a.map(|atom| if b.contains(&atom) { atom } else { VOID })
                    }
                };
            }
            if out != none {
                self.set_flag(out);
            }
        }
    }
    // Drop from `guess` whatever this state does not establish.
    fn weaken(&self, guess: &mut Self) -> bool {
        let mut held = true;
        for r in 0..guess.facts.len() {
            let mut g = guess.facts[r];
            if g == TOP {
                continue;
            }
            let f = &self.facts[r];
            if f.lo < g.lo {
                g.lo = if f.lo >= 0 && g.lo > 0 { 0 } else { i32::MIN };
            }
            if f.hi > g.hi {
                g.hi = i32::MAX;
            }
            for i in 0..UPPER {
                if g.above[i] != NONE && self.bound(r as u8, g.above[i]) < g.gap[i].into() {
                    g.above[i] = NONE;
                }
            }
            if g != guess.facts[r] {
                guess.facts[r] = g;
                held = false;
            }
        }
        held
    }
}

#[derive(Clone, Copy)]
enum Note {
    Nothing,
    Write(u8, Motion),
    Push(u8, u8),
    Shrink,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Motion {
    Fixed,
    Up,
    Down,
    Any,
}

// x + b or x - b, where `x++` is lowered as x - -1.
fn direction(before: &[(Pos, Op)], op: &str, b: Slot) -> Motion {
    let literal = before.iter().rev().take(3).find_map(|(_, op)| match op {
        Op::Imm(d, n) if d.0 == b.0 => Some(*n),
        _ => None,
    });
    match (op, literal.is_some_and(|n| n < 0)) {
        ("+", false) | ("-", true) => Motion::Up,
        ("-", false) | ("+", true) => Motion::Down,
        _ => Motion::Any,
    }
}

#[derive(Clone, Copy)]
enum Role {
    Access,
    Value,
    Test,
    Push,
    Other,
    Control,
}

/// The slots of one instruction that its relevance depends on.
#[derive(Clone, Copy)]
struct Brief {
    pc: usize,
    role: Role,
    d: u32,
    a: u32,
    b: u32,
}

struct Loop {
    head: usize,
    end: usize, // the last backedge
}

struct Walk<'a> {
    f: &'a Function,
    shrinks: &'a [bool],
    cleanup: bool, // a registered cleanup may shrink an array
    register: Vec<u8>,
    arrays: u64,            // registers that hold a dynamic length at some time
    last: Vec<(usize, u8)>, // registers by the end of their slot's life
    loops: Vec<Loop>,       // by head
    notes: Vec<(usize, Note)>,
    active: Vec<usize>, // the instructions worth a visit
}

fn dynamic(k: Kind) -> bool {
    k.array() && k.fixed_len().is_none()
}

impl<'a> Walk<'a> {
    fn new(f: &'a Function, shrinks: &'a [bool], uses: &[Usage]) -> Self {
        let mut loops: Vec<Loop> = Vec::new();
        let mut cleanup = false;
        let mut target = vec![false; f.ops.len() + 1];
        // Instructions are large. Read each one once here, and afterwards
        // only those that can matter.
        let mut brief: Vec<Brief> = Vec::with_capacity(f.ops.len());
        for (pc, (_, op)) in f.ops.iter().enumerate() {
            let none = usize::MAX;
            let (role, d, a, b) = match op {
                Op::Index(d, base, index) => (Role::Access, d.0, base.0, index.0),
                Op::Store(base, index, _) | Op::CheckStore(base, index, _) => {
                    (Role::Access, none, base.0, index.0)
                }
                Op::Binary(d, _, a, b) if a.1 == Kind::Int => {
                    let role = if d.1 == Kind::Bool {
                        Role::Test
                    } else {
                        Role::Value
                    };
                    (role, d.0, a.0, b.0)
                }
                Op::Builtin(d, Builtin::Min | Builtin::Max, args) if args.len() == 2 => {
                    (Role::Value, d.0, args[0].0, args[1].0)
                }
                Op::Copy(d, s) | Op::View(d, s) | Op::Length(d, s) => (Role::Value, d.0, s.0, s.0),
                Op::Push(d, base, _) => (Role::Push, d.0, base.0, none),
                Op::Imm(d, _) => (Role::Other, d.0, none, none),
                Op::Jump(to) => {
                    target[*to] = true;
                    if *to <= pc {
                        match loops.iter_mut().find(|l| l.head == *to) {
                            Some(l) => l.end = pc,
                            None => loops.push(Loop { head: *to, end: pc }),
                        }
                    }
                    (Role::Control, none, none, none)
                }
                Op::Unless(_, to) | Op::Protect(to) => {
                    target[*to] = true;
                    (Role::Control, none, none, none)
                }
                Op::Pop(..) | Op::Call(..) | Op::Leave { .. } | Op::Require(..) => {
                    (Role::Control, none, none, none)
                }
                op => {
                    if let Op::Defer {
                        target: Some(id), ..
                    } = op
                    {
                        cleanup |= shrinks.get(*id).copied().unwrap_or(true);
                    }
                    let e = op.effects();
                    if e.flow.falls_through() {
                        match e.output {
                            Some(w) => (Role::Other, w.slot().0, none, none),
                            None => continue,
                        }
                    } else {
                        (Role::Control, none, none, none)
                    }
                }
            };
            brief.push(Brief {
                pc,
                role,
                d: d as u32,
                a: a as u32,
                b: b as u32,
            });
        }
        loops.sort_unstable_by_key(|l| l.head);
        let mut walk = Self {
            f,
            shrinks,
            cleanup,
            register: vec![NONE; f.slots.len()],
            arrays: 0,
            last: Vec::new(),
            loops,
            notes: Vec::new(),
            active: Vec::new(),
        };
        let wanted = walk.wanted(&brief);
        walk.assign(uses, &wanted);
        // A branch target or loop head always stops the walk.
        let mut brief = brief.into_iter().peekable();
        let mut inside = 0; // end of the loops entered so far
        let mut loops = 0;
        for (pc, &stop) in target[..f.ops.len()].iter().enumerate() {
            let own = brief.next_if(|b| b.pc == pc);
            let used = own.is_some_and(|b| {
                let d = b.d as usize;
                matches!(
                    b.role,
                    Role::Control | Role::Access | Role::Test | Role::Push
                ) || f.slots[d] == Kind::Bool
                    || walk.register[d] != NONE
            });
            if !used && !stop {
                continue;
            }
            walk.active.push(pc);
            while walk.loops.get(loops).is_some_and(|l| l.head <= pc) {
                inside = inside.max(walk.loops[loops].end);
                loops += 1;
            }
            if used && pc <= inside {
                let note = walk.note(pc);
                if !matches!(note, Note::Nothing) {
                    walk.notes.push((pc, note));
                }
            }
        }
        walk
    }
    // Only slots that can influence an index or a length get a register.
    fn wanted(&self, brief: &[Brief]) -> Vec<bool> {
        let slots = &self.f.slots;
        let mut wanted = vec![false; slots.len()];
        loop {
            let mut changed = false;
            let mut want = |wanted: &mut [bool], s: u32| {
                let s = s as usize;
                if !wanted[s] && (slots[s] == Kind::Int || slots[s].array()) {
                    wanted[s] = true;
                    changed = true;
                }
            };
            for (at, x) in brief.iter().enumerate().rev() {
                let (a, b) = match x.role {
                    Role::Access => (x.a, x.b),
                    Role::Value if wanted[x.d as usize] => (x.a, x.b),
                    Role::Test if wanted[x.a as usize] || wanted[x.b as usize] => (x.a, x.b),
                    Role::Push if wanted[x.a as usize] => {
                        // The loop test counts the elements appended here.
                        let mut around = self.loops.iter().rev();
                        let Some(l) = around.find(|l| l.head <= x.pc && x.pc <= l.end) else {
                            continue;
                        };
                        let from = brief[..at].partition_point(|b| b.pc < l.head);
                        let body = &brief[from..at];
                        match body.iter().find(|b| matches!(b.role, Role::Test)) {
                            Some(t) => (t.a, t.b),
                            None => continue,
                        }
                    }
                    _ => continue,
                };
                want(&mut wanted, a);
                want(&mut wanted, b);
            }
            if !changed {
                return wanted;
            }
        }
    }
    fn assign(&mut self, uses: &[Usage], wanted: &[bool]) {
        let mut order: Vec<_> = (0..wanted.len())
            .filter(|&s| wanted[s] && uses[s].writes != 0)
            .map(|s| {
                // Parameters are alive from the start: `first` is 0 for them.
                // Without its array, an index cannot be proven.
                (uses[s].first, !self.f.slots[s].array(), uses[s].last, s)
            })
            .collect();
        order.sort_unstable();
        // `end` of the slot that holds each register, or free.
        let mut busy: Vec<usize> = Vec::new();
        for (first, _, last, slot) in order {
            let free = busy.iter().position(|&end| end < first);
            let r = match free {
                Some(r) => r,
                None if busy.len() < REGISTERS => {
                    busy.push(0);
                    busy.len() - 1
                }
                None => continue,
            };
            busy[r] = last;
            self.register[slot] = r as u8;
            if dynamic(self.f.slots[slot]) {
                self.arrays |= 1 << r;
            }
            self.last.push((last, r as u8));
        }
        self.last.sort_unstable();
    }
    fn reg(&self, s: Slot) -> u8 {
        self.register[s.0]
    }

    // An unknown callee may do anything.
    fn may_shrink(&self, id: usize) -> bool {
        self.shrinks.get(id).copied().unwrap_or(true)
    }
    // Every array may be shorter now, whichever slot named it.
    fn shrink(&self, state: &mut State) {
        let arrays = self.arrays;
        for (r, f) in state.facts.iter_mut().enumerate() {
            if arrays & (1 << r) != 0 {
                // An integer that shares the register loses facts too.
                *f = TOP;
            }
            for y in &mut f.above {
                if *y != NONE && arrays & (1 << *y) != 0 {
                    *y = NONE;
                }
            }
        }
        let stale = |a: &Atom| [a.x, a.y].iter().any(|&r| r < 64 && arrays & (1 << r) != 0);
        for list in state.flags.iter_mut().flat_map(|f| &mut f.implies) {
            list.iter_mut().filter(|a| stale(a)).for_each(|a| *a = VOID);
        }
        let taken = state.taken.iter_mut();
        taken.filter(|a| stale(a)).for_each(|a| *a = VOID);
    }

    // What each instruction does to a register, to spare the loops below a
    // second look at every operand.
    fn note(&self, pc: usize) -> Note {
        let ops = &self.f.ops;
        let write = |d: Slot, m: Motion| match self.reg(d) {
            NONE => Note::Nothing,
            r => Note::Write(r, m),
        };
        match &ops[pc].1 {
            Op::Pop(..) => Note::Shrink,
            Op::Call(_, id, _) if self.may_shrink(*id) => Note::Shrink,
            Op::Leave { .. } if self.cleanup => Note::Shrink,
            Op::Push(d, base, _) => Note::Push(self.reg(*base), self.reg(*d)),
            Op::Binary(d, op, a, b) if d.0 == a.0 => write(*d, direction(&ops[..pc], op, *b)),
            Op::Copy(d, s) if self.reg(*d) != NONE => {
                // `x = x + 1` computes into a temporary first.
                let m = match pc.checked_sub(1).map(|at| &ops[at].1) {
                    Some(Op::Binary(t, op, a, b)) if t.0 == s.0 && a.0 == d.0 => {
                        direction(&ops[..pc], op, *b)
                    }
                    _ => Motion::Any,
                };
                write(*d, m)
            }
            op => match op.effects().output {
                Some(w) => write(w.slot(), Motion::Any),
                None => Note::Nothing,
            },
        }
    }
    // How each register moves inside a loop, as far as its shape tells.
    fn motion(&self, l: &Loop) -> ([Motion; REGISTERS], u64, bool) {
        let mut motion = [Motion::Fixed; REGISTERS];
        let mut pushed = 0u64;
        let mut shrinks = false;
        let mut set = |r: u8, m: Motion| {
            if r != NONE {
                let old = &mut motion[r as usize];
                *old = if *old == Motion::Fixed || *old == m {
                    m
                } else {
                    Motion::Any
                };
            }
        };
        let from = self.notes.partition_point(|n| n.0 < l.head);
        for (_, note) in self.notes[from..].iter().take_while(|n| n.0 <= l.end) {
            match *note {
                Note::Nothing => {}
                Note::Write(r, m) => set(r, m),
                Note::Push(base, d) => {
                    if base != NONE {
                        pushed |= 1 << base;
                    }
                    set(d, Motion::Any);
                }
                Note::Shrink => shrinks = true,
            }
        }
        (motion, pushed, shrinks)
    }
    // Propose what holds whenever control reaches the loop head. Nothing
    // here is trusted: see `State::weaken` at the backedges.
    fn enter(&self, l: &Loop, guess: &mut State) {
        let (motion, pushed, shrinks) = self.motion(l);
        let state = (pushed != 0).then(|| guess.clone());
        guess.flags = [NO_FLAG; 3];
        guess.taken = [VOID; 4];
        if shrinks {
            self.shrink(guess);
        }
        for r in 0..guess.facts.len() {
            let fact = &mut guess.facts[r];
            fact.sum = [NONE; 2];
            match motion[r] {
                Motion::Fixed => {}
                // An exact range rarely survives an unknown assignment.
                Motion::Any => {
                    fact.lo = if fact.lo >= 0 { 0 } else { i32::MIN };
                    fact.hi = i32::MAX;
                }
                Motion::Up => {
                    fact.hi = i32::MAX;
                    fact.above = [NONE; UPPER];
                }
                Motion::Down => fact.lo = i32::MIN,
            }
            for y in &mut fact.above {
                if *y != NONE && matches!(motion[*y as usize], Motion::Down | Motion::Any) {
                    // Lengths only appear here if nothing shrinks them.
                    let array = self.arrays & (1 << *y) != 0;
                    if !array || motion[*y as usize] == Motion::Any {
                        *y = NONE;
                    }
                }
            }
        }
        // A cursor often counts the elements that its loop appends.
        if let Some(state) = state {
            for x in (0..guess.facts.len()).filter(|&x| motion[x] == Motion::Up) {
                for y in (0..64u8).filter(|y| pushed & (1 << y) != 0) {
                    guess.relate(x as u8, state.bound(x as u8, y), y);
                }
            }
        }
    }

    fn compare(&self, state: &State, op: &str, a: u8, b: u8) -> [Atoms; 2] {
        let mut out = [[VOID; 4]; 2];
        let mut le = |v: bool, x: u8, k: i32, y: u8| {
            let list = &mut out[usize::from(v)];
            let ((xl, xh), (yl, yh)) = (state.range(x), state.range(y));
            let constant = |x, y, k: i64| Atom {
                x,
                y,
                k: k.clamp(MIN, MAX) as i32,
            };
            if yl == yh {
                add(list, constant(x, AT_MOST, yl - i64::from(k)));
            } else if xl == xh {
                add(list, constant(y, AT_LEAST, xl + i64::from(k)));
            } else {
                add(list, Atom { x, y, k });
            }
            // The right side is often a copy of a length that dies here.
            let f = state.facts[y as usize];
            for i in 0..UPPER {
                if f.above[i] != NONE
                    && f.above[i] != x
                    && let Some(k) = f.gap[i].checked_add(k)
                {
                    let y = f.above[i];
                    add(list, Atom { x, y, k });
                }
            }
        };
        match op {
            "<" => {
                le(true, a, 1, b);
                le(false, b, 0, a);
            }
            ">" => {
                le(true, b, 1, a);
                le(false, a, 0, b);
            }
            "<=" => {
                le(true, a, 0, b);
                le(false, b, 1, a);
            }
            ">=" => {
                le(true, b, 0, a);
                le(false, a, 1, b);
            }
            "==" | "!=" => {
                le(op == "==", a, 0, b);
                le(op == "==", b, 0, a);
            }
            _ => {}
        }
        out
    }
    fn binary(&self, state: &mut State, d: Slot, op: &str, a: Slot, b: Slot) -> bool {
        if d.1 == Kind::Bool {
            let mut flag = Flag {
                slot: d.0,
                ..NO_FLAG
            };
            let (x, y) = (self.reg(a), self.reg(b));
            if a.1 == Kind::Int && x != NONE && y != NONE {
                flag.implies = self.compare(state, op, x, y);
            } else if a.1 == Kind::Bool
                && matches!(op, "==" | "!=")
                && let (Some(l), Some(r)) = (state.flag(a.0), state.flag(b.0))
                && let Some((other, v)) = match (l.value, r.value) {
                    (None, Some(v)) => Some((l, v)),
                    (Some(v), None) => Some((r, v)),
                    _ => None,
                }
            {
                let equal = v == (op == "==");
                flag.implies = other.implies;
                if !equal {
                    flag.implies.swap(0, 1);
                }
            }
            state.set_flag(flag);
            return true;
        }
        let r = self.reg(d);
        if r == NONE {
            return true;
        }
        let (x, y) = (self.reg(a), self.reg(b));
        if d.1 != Kind::Int || a.1 != Kind::Int || x == NONE || y == NONE {
            state.kill(r);
            return true;
        }
        let ((al, ah), (bl, bh)) = (state.range(x), state.range(y));
        let constant = (bl == bh).then_some(bl);
        match op {
            // These fail instead of wrapping.
            "+" => {
                let ok = if al == ah && bl != bh {
                    state.shift(r, y, al, ah)
                } else {
                    state.shift(r, x, bl, bh)
                };
                if r != x && r != y {
                    state.fact(r).sum = [x, y];
                    state.quoted |= 1 << x | 1 << y;
                }
                ok
            }
            "-" | "#range_index" => {
                let least = state.gap(y, x, 3);
                state.shift(r, x, -bh, -bl) && least.is_none_or(|k| state.narrow(r, k, MAX))
            }
            "*" => {
                let all = [al * bl, al * bh, ah * bl, ah * bh];
                let mut lo = *all.iter().min().unwrap();
                let hi = *all.iter().max().unwrap();
                if x == y {
                    lo = lo.max(0);
                    // The square fits, so the factor is at most 46340.
                    if !state.narrow(x, -46_340, 46_340) {
                        return false;
                    }
                }
                state.define(r, lo, hi)
            }
            "%" => {
                let m = bl.abs().max(bh.abs()) - 1;
                let ok = state.define(r, (-m).max(al.min(0)), m.min(ah.max(0)));
                if bl >= 1 && r != y && constant.is_none() {
                    return ok && state.learn(r, 1, y);
                }
                ok
            }
            "&" if al >= 0 || bl >= 0 => {
                let hi = if al < 0 {
                    bh
                } else if bl < 0 {
                    ah
                } else {
                    ah.min(bh)
                };
                state.define(r, 0, hi)
            }
            "|" | "^" if al >= 0 && bl >= 0 => {
                let hi = (ah.max(bh) as u64 + 1).next_power_of_two() as i64 - 1;
                state.define(r, 0, hi)
            }
            ">>" if matches!(constant, Some(0..=31)) => {
                let [p, q] = state.facts[x as usize].sum;
                if bl == 1 && p != NONE && r != p && r != q {
                    // The midpoint of p <= q, rounded down.
                    for (p, q) in [(p, q), (q, p)] {
                        let gap = state.bound(p, q);
                        if gap >= 0 {
                            return state.define(r, al >> 1, ah >> 1)
                                && state.learn(p, 0, r)
                                && state.learn(r, i64::from(gap > 0), q);
                        }
                    }
                }
                state.define(r, al >> bl, ah >> bl)
            }
            ">>" | ">>>" if al >= 0 => match constant {
                Some(0..=31) => state.define(r, al >> bl, ah >> bl),
                _ => state.define(r, 0, ah),
            },
            "<<" if al >= 0 && matches!(constant, Some(0..=31)) && ah << bl <= MAX => {
                state.define(r, al << bl, ah << bl)
            }
            _ => {
                state.kill(r);
                true
            }
        }
    }

    // False: execution never continues past this instruction.
    fn step(&self, state: &mut State, op: &Op, proved: &mut bool) -> bool {
        match op {
            Op::Imm(d, n) => {
                if d.1 == Kind::Bool {
                    state.set_flag(Flag {
                        slot: d.0,
                        value: Some(*n != 0),
                        ..NO_FLAG
                    });
                } else if self.reg(*d) != NONE {
                    return state.define(self.reg(*d), (*n).into(), (*n).into());
                }
            }
            Op::Copy(d, s) if d.1 == Kind::Bool => {
                if d.0 != s.0 {
                    let mut flag = state.flag(s.0).copied().unwrap_or(NO_FLAG);
                    flag.slot = d.0;
                    flag.same = s.0;
                    state.set_flag(flag);
                }
            }
            Op::Copy(d, s) | Op::View(d, s) | Op::Length(d, s) => {
                let (r, from) = (self.reg(*d), self.reg(*s));
                if r == NONE || r == from {
                    return true;
                }
                if from == NONE {
                    state.kill(r);
                    return !matches!(op, Op::Length(..)) || state.narrow(r, 0, MAX);
                }
                if s.1.array() && !matches!(op, Op::Length(..)) {
                    // Another name for the array: its least length holds.
                    let lo = state.range(from).0;
                    return state.define(r, lo, self.longest(*d));
                }
                if s.1.array() {
                    // Not d >= length: the array may still grow.
                    let (lo, hi) = state.range(from);
                    let ok = state.define(r, lo.max(0), hi);
                    state.relate(r, 0, from);
                    return ok;
                }
                return state.shift(r, from, 0, 0);
            }
            Op::Binary(d, op, a, b) => return self.binary(state, *d, op, *a, *b),
            Op::Builtin(d, b @ (Builtin::Min | Builtin::Max), args) if self.reg(*d) != NONE => {
                let r = self.reg(*d);
                if let [a, b2] = args.as_slice()
                    && let (x, y) = (self.reg(*a), self.reg(*b2))
                    && x != NONE
                    && y != NONE
                    && r != x
                    && r != y
                {
                    let ((al, ah), (bl, bh)) = (state.range(x), state.range(y));
                    if *b == Builtin::Min {
                        return state.define(r, al.min(bl), ah.min(bh))
                            && state.learn(r, 0, x)
                            && state.learn(r, 0, y);
                    }
                    return state.define(r, al.max(bl), ah.max(bh));
                }
                state.kill(r);
            }
            Op::Pack(d, items) if self.reg(*d) != NONE => {
                let n = items.len() as i64;
                return state.define(self.reg(*d), n, self.longest(*d));
            }
            Op::Index(_, base, index)
            | Op::Store(base, index, _)
            | Op::CheckStore(base, index, _) => {
                let (a, i) = (self.reg(*base), self.reg(*index));
                *proved = false;
                if a != NONE && i != NONE {
                    let (lo, hi) = state.range(i);
                    let least = state.range(a).0.max(self.shortest(*base));
                    *proved = lo >= 0 && (hi < least || state.bound(i, a) >= 1);
                    // Past this point the check has succeeded.
                    if !state.narrow(i, 0, MAX) || !state.learn(i, 1, a) {
                        return false;
                    }
                }
                if let Op::Index(d, ..) = op {
                    return self.any(state, *d);
                }
            }
            Op::Push(d, base, _) => {
                let a = self.reg(*base);
                if a != NONE {
                    // Certainly one longer under this name. Other names of
                    // the same array keep their weaker bounds.
                    let f = state.fact(a);
                    f.lo = f.lo.saturating_add(1);
                    if state.named & (1 << a) != 0 {
                        for (r, f) in state.facts.iter_mut().enumerate() {
                            // Only integers count towards the new length.
                            for i in 0..UPPER {
                                if f.above[i] == a && self.arrays & (1 << r) == 0 {
                                    f.gap[i] = f.gap[i].saturating_add(1);
                                }
                            }
                        }
                    }
                }
                if self.reg(*d) != NONE {
                    let lo = if a == NONE { 1 } else { state.range(a).0 };
                    return state.define(self.reg(*d), lo, MAX);
                }
            }
            Op::Pop(d, _) => {
                self.shrink(state);
                return self.any(state, *d);
            }
            Op::Call(d, id, _) => {
                if self.may_shrink(*id) {
                    self.shrink(state);
                }
                if let Some(d) = d {
                    return self.any(state, *d);
                }
            }
            Op::Leave { .. } => {
                if self.cleanup {
                    self.shrink(state);
                }
            }
            Op::Require(test, _) => return state.branch(test.0, true),
            _ => {
                if let Some(write) = op.effects().output {
                    return self.any(state, write.slot());
                }
            }
        }
        true
    }
    // The slot takes a value known only by its type.
    fn any(&self, state: &mut State, d: Slot) -> bool {
        if d.1 == Kind::Bool {
            state.forget_flag(d.0);
        }
        self.reg(d) == NONE || state.define(self.reg(d), self.shortest(d), self.longest(d))
    }
    fn shortest(&self, s: Slot) -> i64 {
        match s.1.fixed_len() {
            Some(n) => n as i64,
            None if s.1.array() => 0,
            None => MIN,
        }
    }
    fn longest(&self, s: Slot) -> i64 {
        s.1.fixed_len().map_or(MAX, |n| n as i64)
    }

    fn run(&self) -> Option<Proof> {
        let ops = &self.f.ops;
        let registers = self.last.iter().map(|l| usize::from(l.1) + 1).max();
        let registers = registers.unwrap_or(0);
        let mut start = State::new(registers);
        for s in 0..self.f.params {
            let slot = Slot(s, self.f.slots[s]);
            if self.reg(slot) != NONE {
                start.define(self.reg(slot), self.shortest(slot), self.longest(slot));
            }
        }
        // `state` holds here only while `alive`. The others are reused: a
        // copy per branch is the main cost of the walk.
        let (mut state, mut alive) = (start, true);
        let mut spare: Vec<State> = Vec::new();
        let mut waiting: Vec<(usize, State)> = Vec::new(); // forward targets
        let mut nearest = usize::MAX;
        let mut open: Vec<(usize, State, usize)> = Vec::new(); // loop, guess, retries
        let mut proved: Vec<usize> = Vec::new();
        let mut hints: Vec<Hint> = Vec::new();
        let mut budget = 16 * ops.len() + 1024;
        let mut ended = 0; // slots in `last` whose life is over
        let mut loops = 0; // next loop head
        let mut at = 0;
        while let Some(&pc) = self.active.get(at) {
            at += 1;
            budget = budget.checked_sub(1)?;
            // Slots that ended make room for others. On a dead path, the
            // branches that left it have seen to that.
            while let Some(&(end, r)) = self.last.get(ended)
                && end <= pc
            {
                if alive {
                    state.kill(r);
                }
                ended += 1;
            }
            if pc == nearest {
                while let Some(id) = waiting.iter().position(|(to, _)| *to == pc) {
                    let (_, mut next) = waiting.swap_remove(id);
                    if alive {
                        state.join(&next);
                    } else {
                        std::mem::swap(&mut state, &mut next);
                        alive = true;
                    }
                    spare.push(next);
                }
                nearest = waiting.iter().map(|w| w.0).min().unwrap_or(usize::MAX);
            }
            while self.loops.get(loops).is_some_and(|l| l.head < pc) {
                loops += 1;
            }
            if alive && self.loops.get(loops).is_some_and(|l| l.head == pc) {
                self.enter(&self.loops[loops], &mut state);
                match open.iter_mut().find(|l| l.0 == loops) {
                    Some(l) => {
                        l.1.clone_from(&state);
                        l.2 = 0;
                    }
                    None => open.push((loops, state.clone(), 0)),
                }
                loops += 1;
            }
            let op = &ops[pc].1;
            // Lowering only jumps back unconditionally. Prove nothing otherwise.
            if matches!(op, Op::Unless(_, to) | Op::Protect(to) if *to <= pc) {
                return None;
            }
            if !alive {
                continue;
            }
            let mut leave = None;
            match op {
                Op::Unless(test, to) => {
                    let mut other = spare.pop().unwrap_or_default();
                    other.clone_from(&state);
                    alive = state.branch(test.0, true);
                    // Usually the only use. Copies of the flag keep its facts.
                    state.forget_flag(test.0);
                    let open = other.branch(test.0, false);
                    other.forget_flag(test.0);
                    if open {
                        leave = Some((*to, other));
                    } else {
                        spare.push(other);
                    }
                }
                Op::Jump(to) if *to > pc => {
                    let mut other = spare.pop().unwrap_or_default();
                    std::mem::swap(&mut other, &mut state);
                    alive = false;
                    leave = Some((*to, other));
                }
                Op::Jump(to) => {
                    // Show again what the guess at the head carries around.
                    let known = open.iter().position(|l| self.loops[l.0].head == *to)?;
                    let (id, guess, retries) = &mut open[known];
                    if !state.weaken(guess) {
                        *retries += 1;
                        if *retries > RETRIES {
                            // No facts but those of the types.
                            *guess = State::new(registers);
                        }
                        // Walk the body again from the weaker guess. States
                        // that wait outside only become less precise.
                        state.clone_from(guess);
                        loops = *id + 1;
                        ended = self.last.partition_point(|l| l.0 <= *to);
                        // The first instruction again, without a new guess.
                        at = self.active.partition_point(|&pc| pc < *to);
                        proved.retain(|pc| pc < to);
                        hints.truncate(hints.partition_point(|h| h.pc < *to));
                        nearest = waiting.iter().map(|w| w.0).min().unwrap_or(usize::MAX);
                        continue;
                    }
                    alive = false;
                }
                // A fault anywhere in the region arrives here.
                Op::Protect(to) => leave = Some((*to, State::new(registers))),
                Op::Return(_)
                | Op::Throw(_)
                | Op::Call(None, ..)
                | Op::TailView(..)
                | Op::Route(_) => alive = false,
                _ => {
                    if let Op::Binary(d, _, a, b) = op
                        && d.1 == Kind::Int
                        && self.reg(*d) != NONE
                        && let (x, y) = (self.reg(*a), self.reg(*b))
                        && x != NONE
                        && y != NONE
                    {
                        let range =
                            |r: u8| (state.facts[r as usize].lo, state.facts[r as usize].hi);
                        let (a, b) = (range(x), range(y));
                        hints.push(Hint { pc, a, b });
                    }
                    let mut fits = false;
                    alive = self.step(&mut state, op, &mut fits);
                    if fits {
                        proved.push(pc);
                    }
                }
            }
            // A forward branch skips the ends of the slots it jumps over.
            if let Some((to, mut other)) = leave
                && to < ops.len()
            {
                let mut skipped = 0u64;
                for &(_, r) in self.last[ended..].iter().take_while(|l| l.0 <= to) {
                    skipped |= 1 << r;
                }
                while skipped != 0 {
                    other.kill(skipped.trailing_zeros() as u8);
                    skipped &= skipped - 1;
                }
                nearest = nearest.min(to);
                waiting.push((to, other));
            }
        }
        proved.sort_unstable();
        Some(Proof {
            checks: proved,
            hints,
        })
    }
}

/// Checks that look redundant, with the ranges that led there. Nothing here
/// may be relied on before `confirm` agrees.
#[derive(Default)]
pub(super) struct Proof {
    pub(super) checks: Vec<usize>,
    pub(super) hints: Vec<Hint>, // by instruction
}

pub(super) fn propose(f: &Function, shrinks: &[bool], uses: &[Usage]) -> Proof {
    let checked = |op: &Op| matches!(op, Op::Index(..) | Op::Store(..) | Op::CheckStore(..));
    if !f.ops.iter().any(|(_, op)| checked(op)) {
        return Proof::default();
    }
    Walk::new(f, shrinks, uses).run().unwrap_or_default()
}

/// The instructions of `f` whose array bounds check always succeeds, each
/// one confirmed independently.
pub(in crate::machine) fn prove(f: &Function, shrinks: &[bool], uses: &[Usage]) -> Vec<usize> {
    let Proof { mut checks, hints } = propose(f, shrinks, uses);
    if !checks.is_empty() {
        let mut checker = Checker::new(f, shrinks, &hints);
        checks.retain(|&pc| checker.confirm(pc));
    }
    checks
}

/// Every check that `confirm` accepts, asked about all of them. A stricter
/// test than `prove`, for debug builds: no other pass has a say in it.
#[cfg(debug_assertions)]
pub(in crate::machine) fn confirmed(f: &Function, shrinks: &[bool], uses: &[Usage]) -> Vec<usize> {
    let hints = propose(f, shrinks, uses).hints;
    let mut checker = Checker::new(f, shrinks, &hints);
    (0..f.ops.len()).filter(|&pc| checker.confirm(pc)).collect()
}
