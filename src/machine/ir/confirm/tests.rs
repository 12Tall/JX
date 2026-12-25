use super::super::bounds::{self, tests::with_program};
use super::super::proof;
use super::*;

// Asks about every array access in the last function, with these ranges
// claimed for both operands of every calculation.
fn answers(source: &str, claim: (i32, i32)) -> Vec<bool> {
    with_program(source, |p| {
        let f = p.functions.last().unwrap();
        let shrinks = bounds::shrinks(&p.functions);
        let hints: Vec<_> = (0..f.ops.len())
            .map(|pc| Hint {
                pc,
                a: claim,
                b: claim,
            })
            .collect();
        let mut checker = Checker::new(f, &shrinks, &hints);
        let accesses = f.ops.iter().enumerate();
        accesses
            .filter(|(_, (_, op))| bounds::access(op).is_some())
            .map(|(pc, _)| checker.confirm(pc))
            .collect()
    })
}

#[test]
fn a_range_counts_only_once_it_is_shown() {
    let source = |guard: &str| {
        format!(
            "fn f(i: i32, j: i32): i32 {{
    const t: [i32; 100] = [{}]
    {guard}
    return t[i * j] + t[i + j]
}}
print(f(1, 1))",
            vec!["0"; 100].join(", ")
        )
    };
    let shown = source("if i < 0 || i > 9 || j < 0 || j > 9 { return 0 }");
    assert_eq!(answers(&shown, (0, 9)), [true, true]);
    // True but useless, false, and impossible claims.
    assert_eq!(answers(&shown, (i32::MIN, i32::MAX)), [false, false]);
    assert_eq!(answers(&shown, (0, 8)), [false, false]);
    assert_eq!(answers(&shown, (9, 0)), [false, false]);
    // The same claim without the test that made it true.
    assert_eq!(answers(&source(""), (0, 9)), [false, false]);
    for half in [
        "if i < 0 || i > 9 || j < 0 { return 0 }",
        "if j < 0 || j > 9 || i < 0 { return 0 }",
        "if i < 0 || i > 9 || j > 9 { return 0 }",
    ] {
        assert_eq!(answers(&source(half), (0, 9)), [false, false], "{half}");
    }
}

#[test]
fn a_product_of_mixed_signs_uses_every_corner() {
    let source = |guard: &str| {
        let items = vec!["0"; 30].join(", ");
        format!(
            "fn f(i: i32, j: i32): i32 {{
    const t: [i32; 30] = [{items}]
    if {guard} {{ return 0 }}
    return t[i * j]
}}
print(f(1, 1))"
        )
    };
    // From -5 to 25: only the low end is out of range.
    let mixed = source("i < 0 - 5 || i > 1 || j < 0 - 5 || j > 1");
    assert_eq!(answers(&mixed, (-5, 1)), [false]);
    let negative = source("i < 0 - 5 || i > 0 - 1 || j < 0 - 5 || j > 0 - 1");
    assert_eq!(answers(&negative, (-5, -1)), [true]);
}

#[test]
fn a_goal_that_fails_leaves_no_assumption_behind() {
    // Both reads in the loop would hold if `i <= 1` did at its head. It does
    // not, and the first failure must not vouch for the second.
    let source = "fn f(a: [i32; 3], n: i32): i32 {
    let s = 0
    let i = 0
    while s < n {
        s += a[i]
        s += a[i]
        i += 1
    }
    return s
}
print(f([1, 1, 1], 3))";
    assert_eq!(answers(source, (0, 2)), [false, true]);
    with_program(source, |p| {
        let f = p.functions.last().unwrap();
        let shrinks = bounds::shrinks(&p.functions);
        let mut checker = Checker::new(f, &shrinks, &[]);
        let first = f
            .ops
            .iter()
            .position(|(_, op)| bounds::access(op).is_some());
        assert!(!checker.confirm(first.unwrap()));
        assert!(checker.held.is_empty() && checker.latest.iter().all(|&at| at == NIL));
    });
}

#[test]
fn a_square_that_fits_bounds_its_factor_and_no_more() {
    // 46340 >> 10 is 45.
    let source = |n: usize| {
        let items = vec!["0"; n].join(", ");
        format!(
            "fn f(p: i32): i32 {{
    const t: [i32; {n}] = [{items}]
    if p < 0 {{ return 0 }}
    const q = p * p
    return t[p >> 10] + q
}}
print(f(1))"
        )
    };
    assert_eq!(answers(&source(46), (0, 46_340)), [true]);
    assert_eq!(answers(&source(45), (0, 46_340)), [false]);
    assert_eq!(answers(&source(45), (0, 46_000)), [false]);
}

// What instructions do that lowering does not emit in this form today.
#[test]
fn a_slot_replaced_in_place_loses_its_relations() {
    use crate::lexer::Pos;
    let pos = Pos { line: 1, col: 1 };
    let int = |i| Slot(i, Kind::Int);
    let array = Slot(0, Kind::Array);
    let test = Slot(4, Kind::Bool);
    let confirm = |ops: Vec<Op>, at: usize| {
        let f = Function {
            params: 2,
            result: Some(Kind::Int),
            slots: vec![Kind::Array, Kind::Int, Kind::Int, Kind::Int, Kind::Bool],
            ops: ops.into_iter().map(|op| (pos, op)).collect(),
        };
        f.verify().unwrap();
        Checker::new(&f, &[], &[]).confirm(at)
    };
    // The index is read and overwritten by the same access.
    let replaced = vec![
        Op::Index(int(1), array, int(1)),
        Op::Index(int(2), array, int(1)),
        Op::Return(int(2)),
    ];
    assert!(!confirm(replaced, 1));
    let kept = vec![
        Op::Index(int(3), array, int(1)),
        Op::Index(int(2), array, int(1)),
        Op::Return(int(2)),
    ];
    assert!(confirm(kept, 1));
    // `2 < length` was tested for the new value of 1, not for its copy in 2.
    let guarded = |write: Op, index: usize| {
        vec![
            // Shows that 1 is not negative. Its upper bound ends with Pop.
            Op::Index(int(3), array, int(1)),
            Op::Pop(int(3), array),
            Op::Copy(int(2), int(1)),
            write,
            Op::Length(int(3), array),
            Op::Binary(test, "<", int(1), int(3)),
            Op::Unless(test, 8),
            Op::Index(int(3), array, int(index)),
            Op::Return(int(1)),
        ]
    };
    let square = || Op::Binary(int(1), "*", int(1), int(1));
    assert!(confirm(guarded(square(), 1), 7));
    assert!(!confirm(guarded(square(), 2), 7));
}

#[test]
fn a_jump_past_the_addition_is_no_midpoint() {
    use crate::lexer::Pos;
    let pos = Pos { line: 1, col: 1 };
    let int = |i| Slot(i, Kind::Int);
    let array = Slot(0, Kind::Array);
    // 1, 2: ends. 3: their sum, or whatever it was before. 5: the midpoint.
    let build = |target: usize| Function {
        params: 5,
        result: Some(Kind::Int),
        slots: vec![
            Kind::Array,
            Kind::Int,
            Kind::Int,
            Kind::Int,
            Kind::Bool,
            Kind::Int,
            Kind::Int,
            Kind::Int,
            Kind::Bool,
        ],
        ops: [
            Op::Index(int(7), array, int(1)),
            Op::Index(int(7), array, int(2)),
            Op::Binary(Slot(8, Kind::Bool), "<=", int(1), int(2)),
            Op::Unless(Slot(8, Kind::Bool), 10),
            Op::Unless(Slot(4, Kind::Bool), target),
            Op::Binary(int(3), "+", int(1), int(2)),
            Op::Imm(int(6), 1),
            Op::Binary(int(5), ">>", int(3), int(6)),
            Op::Index(int(7), array, int(5)),
            Op::Return(int(7)),
            Op::Return(int(1)),
        ]
        .map(|op| (pos, op))
        .into(),
    };
    for (target, holds) in [(5, true), (6, false), (7, false)] {
        let f = build(target);
        if target != 7 {
            f.verify().unwrap();
        }
        assert_eq!(Checker::new(&f, &[], &[]).confirm(8), holds, "{target}");
    }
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
        let known = bounds::shrinks(&p.functions);
        let count = |shrinks: &[bool]| {
            let mut checker = Checker::new(f, shrinks, &[]);
            (0..f.ops.len()).filter(|&pc| checker.confirm(pc)).count()
        };
        assert_eq!((count(&known), count(&[])), (1, 0));
    });
}

// `prove` returns what both agree on, never a proposal alone.
#[test]
fn a_proposal_needs_consent() {
    let source = "fn f(a: i32[]): i32 {
    let s = 0
    for i in 0..a.length { s += a[i] }
    return s
}
print(f([1]))";
    with_program(source, |p| {
        let f = p.functions.last().unwrap();
        let shrinks = bounds::shrinks(&p.functions);
        let uses = super::super::liveness::analyze(f).uses;
        let proposed = proof::propose(f, &shrinks, &uses).checks;
        assert_eq!(proof::prove(f, &shrinks, &uses), proposed);
        assert_eq!(proposed.len(), 1);
    });
}
