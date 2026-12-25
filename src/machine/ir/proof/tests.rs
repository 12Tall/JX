use super::super::bounds::{self, tests::with_program};
use super::super::liveness;
use super::*;

// Registers 0 and 1 are integers, 2 is a length of at least 3.
fn state() -> State {
    let mut s = State::new(3);
    assert!(s.define(0, 0, 9) && s.define(1, 4, 4) && s.define(2, 3, MAX));
    assert!(s.learn(0, 1, 2));
    s
}

#[test]
fn a_backedge_must_show_every_part_of_the_guess() {
    let mut guess = state();
    assert!(state().weaken(&mut guess) && guess.facts == state().facts);

    // Each change breaks one assumption, and only that one is dropped.
    let mut lower = state();
    lower.fact(0).lo = -1;
    assert!(!lower.weaken(&mut guess));
    assert_eq!(guess.range(0), (MIN, 9));
    assert_eq!(guess.gap(0, 2, 3), Some(1));

    let mut guess = state();
    let mut higher = state();
    higher.fact(0).hi = 10;
    assert!(!higher.weaken(&mut guess));
    assert_eq!(guess.range(0), (0, MAX));

    let mut guess = state();
    let mut apart = state();
    apart.fact(0).above = [NONE; UPPER];
    assert!(!apart.weaken(&mut guess));
    assert_eq!(guess.gap(0, 2, 3), None);
    assert!(apart.weaken(&mut guess));

    let mut guess = state();
    let mut shorter = state();
    shorter.fact(2).lo = 2;
    assert!(!shorter.weaken(&mut guess));
    assert_eq!(guess.range(2).0, 0);
}

#[test]
fn relations_survive_a_register_only_through_valid_steps() {
    // 0 + 2 <= 1 and 1 + 3 <= 2 give 0 + 5 <= 2 once 1 is reused.
    let mut s = State::new(3);
    s.relate(0, 2, 1);
    s.relate(1, 3, 2);
    s.kill(1);
    assert_eq!((s.gap(0, 1, 3), s.gap(0, 2, 3)), (None, Some(5)));
    // Moving a value moves what is below and above it.
    assert!(s.shift(0, 0, 4, 4));
    assert_eq!(s.gap(0, 2, 3), Some(1));
    // A join keeps the weaker of two relations.
    let mut other = s.clone();
    other.fact(0).gap[0] = -1;
    other.fact(0).above[0] = 2;
    other.fact(0).above[1..].fill(NONE);
    s.join(&other);
    assert_eq!(s.gap(0, 2, 3), Some(-1));
}

// Too many live values for the registers: the rest is simply unknown.
#[test]
fn slots_without_a_register_prove_nothing() {
    let names: Vec<_> = (0..REGISTERS + 8).map(|i| format!("x{i}")).collect();
    let params = names.join(": i32, ") + ": i32";
    let uses: String = names.iter().map(|n| format!("s += a[{n}]\n")).collect();
    let args = vec!["0"; names.len()].join(", ");
    let source = format!(
        "fn f(a: i32[], {params}): i32 {{\nlet s = 0\n{uses}{uses}return s\n}}\nprint(f([1], {args}))"
    );
    with_program(&source, |p| {
        let shrinks = bounds::shrinks(&p.functions);
        let f = p.functions.last().unwrap();
        let proved = prove(f, &shrinks, &liveness::analyze(f).uses);
        // The second read of an index is safe after the first.
        assert!(
            proved.len() >= REGISTERS / 2 && proved.len() < names.len(),
            "{}",
            proved.len()
        );
        let first = f.ops.iter().take(proved[0]);
        let reads = first.filter(|(_, op)| matches!(op, Op::Index(..))).count();
        assert_eq!(reads, names.len());
    });
}

#[test]
fn an_unknown_callee_may_shorten_any_array() {
    let source = "fn g(a: i32[]): i32 { return a.length }
fn f(a: i32[], i: i32): i32 {
    const x = a[i]
    g(a)
    return x + a[i]
}
print(f([1], 0))";
    with_program(source, |p| {
        let f = p.functions.last().unwrap();
        let uses = liveness::analyze(f).uses;
        let known = bounds::shrinks(&p.functions);
        assert_eq!(prove(f, &known, &uses).len(), 1);
        assert!(prove(f, &[], &uses).is_empty());
    });
}

#[test]
fn a_new_value_ends_what_was_known_about_the_old_one() {
    let atom = Atom { x: 0, y: 2, k: 1 };
    let flag = Flag {
        slot: 9,
        implies: [[VOID; 4], [atom, VOID, VOID, VOID]],
        ..NO_FLAG
    };
    // Reuse the register, or move its value: `x + 1 <= y` spoke of before.
    for step in [
        |s: &mut State| s.kill(0),
        |s: &mut State| assert!(s.shift(0, 0, 1, 1)),
        |s: &mut State| s.kill(2),
    ] {
        let mut s = State::new(3);
        s.set_flag(flag);
        assert!(s.branch(9, true) && s.taken.contains(&atom));
        s.fact(1).sum = [0, 2];
        s.quoted |= 0b101;
        step(&mut s);
        assert!(s.flags.iter().all(|f| f.implies == [[VOID; 4]; 2]));
        assert!(s.taken == [VOID; 4] && s.facts[1].sum == [NONE; 2]);
    }
    // 1 <= 0 becomes 1 - 1 <= 0 when 0 loses one.
    let mut s = State::new(2);
    s.relate(1, 0, 0);
    assert!(s.shift(0, 0, -1, -1));
    assert_eq!(s.gap(1, 0, 3), Some(-1));
}

#[test]
fn a_join_covers_both_ranges() {
    let (mut a, mut b) = (State::new(1), State::new(1));
    assert!(a.define(0, 2, 5) && b.define(0, -1, 3));
    let mut joined = a.clone();
    joined.join(&b);
    assert_eq!(joined.range(0), (-1, 5));
    b.join(&a);
    assert_eq!(b.range(0), (-1, 5));
}

#[test]
fn slots_of_unknown_value_keep_no_condition_and_parameters_no_neighbour() {
    let source = "fn f(b: bool[], a: i32[], i: i32, j: i32): i32 {
    let s = 0
    for k in 0..a.length { s += a[k] }
    if b[0] { s += a[i] }
    return s + a[j]
}
print(f([true], [1], 0, 0))";
    with_program(source, |p| {
        let f = p.functions.last().unwrap();
        let uses = liveness::analyze(f).uses;
        let shrinks = bounds::shrinks(&p.functions);
        let walk = Walk::new(f, &shrinks, &uses);
        let read = f.ops.iter().find_map(|(_, op)| match op {
            Op::Index(d, ..) if d.1 == Kind::Bool => Some(*d),
            _ => None,
        });
        let read = read.unwrap();
        let mut s = State::new(REGISTERS);
        s.set_flag(Flag {
            slot: read.0,
            value: Some(true),
            ..NO_FLAG
        });
        assert!(walk.any(&mut s, read) && s.flag(read.0).is_none());
        // A parameter is alive from the start, long before its first use.
        for param in 1..f.params {
            let r = walk.register[param];
            let mut others = (0..f.slots.len()).filter(|&o| o != param);
            assert!(r != NONE);
            assert!(others.all(|o| walk.register[o] != r || uses[o].first > uses[param].last));
        }
    });
}
