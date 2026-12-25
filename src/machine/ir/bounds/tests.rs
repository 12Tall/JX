use super::super::{PackItem, Program, confirm};
use super::*;
use crate::module::{ModuleGraph, tests::Fixture};
use std::cell::RefCell;
use std::rc::Rc;

pub(in crate::machine::ir) fn with_program<T>(
    source: &str,
    run: impl FnOnce(&Program<'_>) -> T,
) -> T {
    let dir = Fixture::new();
    let path = dir.write("main.jx", source);
    let mut graph = ModuleGraph::from_file(&path).unwrap();
    crate::inheritance::link_graph(&mut graph).unwrap();
    let program = super::super::program(&graph, crate::machine::x64::INTERNAL);
    run(&program.unwrap_or_else(|e| panic!("{e}\n{source}")))
}

// Accesses on lines that end in `// kept` or `// proved` must have exactly
// that verdict, all of them. Every other line is free.
fn expect(source: &str) {
    with_program(source, |p| {
        judge(source, "bounds", |line| {
            let sites = super::program(p, false).into_iter();
            sites
                .filter(|s| s.pos.line == line)
                .map(|s| s.verdict.redundant())
                .collect()
        });
        let shrinks = shrinks(&p.functions);
        judge(source, "proof", |line| {
            let mut found = Vec::new();
            for f in &p.functions {
                let proved = proof::propose(f, &shrinks, &liveness::analyze(f).uses).checks;
                for (pc, (pos, op)) in f.ops.iter().enumerate() {
                    if pos.line == line && access(op).is_some() {
                        found.push(proved.contains(&pc));
                    }
                }
            }
            found
        });
        // The checker must refuse on its own, whatever it is asked about and
        // whatever it is told.
        let truth = |h: confirm::Hint| Some(h);
        let nothing = |_| None;
        let zero = |h| {
            Some(confirm::Hint {
                a: (0, 0),
                b: (0, 0),
                ..h
            })
        };
        let narrow = |h: confirm::Hint| {
            let (a, b) = ((h.a.0, h.a.0), (h.b.1, h.b.1));
            Some(confirm::Hint { a, b, ..h })
        };
        let empty = |h| {
            Some(confirm::Hint {
                a: (9, -9),
                b: (9, -9),
                ..h
            })
        };
        let ask = |edit: &dyn Fn(confirm::Hint) -> Option<confirm::Hint>, line: usize| {
            let mut found = Vec::new();
            for f in &p.functions {
                let hints = proof::propose(f, &shrinks, &liveness::analyze(f).uses).hints;
                let hints: Vec<_> = hints.into_iter().filter_map(edit).collect();
                let mut checker = confirm::Checker::new(f, &shrinks, &hints);
                for (pc, (pos, _)) in f.ops.iter().enumerate() {
                    // Ask about all, so that earlier answers are in reach.
                    let ok = checker.confirm(pc);
                    if pos.line == line && access(&f.ops[pc].1).is_some() {
                        found.push(ok);
                    }
                }
            }
            found
        };
        judge(source, "confirm", |line| ask(&truth, line));
        for lie in [
            &nothing as &dyn Fn(confirm::Hint) -> Option<confirm::Hint>,
            &zero,
            &narrow,
            &empty,
        ] {
            for (line, text) in source.lines().enumerate() {
                if text.ends_with("// kept") {
                    let found = ask(lie, line + 1);
                    assert!(
                        !found.contains(&true),
                        "misled on line {}: {text}",
                        line + 1
                    );
                }
            }
        }
    });
}

fn judge(source: &str, name: &str, verdicts: impl Fn(usize) -> Vec<bool>) {
    for (line, text) in source.lines().enumerate() {
        let proved = match text.rsplit_once("// ").map(|(_, mark)| mark) {
            Some("kept") => false,
            Some("proved") => true,
            _ => continue,
        };
        let found = verdicts(line + 1);
        assert!(!found.is_empty(), "no check on line {}: {text}", line + 1);
        assert!(
            found.iter().all(|&v| v == proved),
            "{name}: line {}: {text}: {found:?}",
            line + 1
        );
    }
}

#[test]
fn loops_and_tests_prove_indexes() {
    expect(
        "fn sum(a: i32[]): i32 {
    let s = 0
    for i in 0..a.length { s += a[i] } // proved
    for (let i = a.length - 1; i >= 0; i--) { s += a[i] } // proved
    for x in a { s += x } // proved
    let i = 0
    while i < a.length && a[i] != 7 { i++ } // proved
    if i >= 0 && i < a.length { s += a[i] } // proved
    if i < 0 || i >= a.length { return s }
    return s + a[i] // proved
}
fn fill(n: i32): i32 {
    const a: i32[] = []
    for i in 0..n { a.push(i) }
    let s = 0
    for i in 0..n { s += a[i] } // proved
    return s
}
fn table(i: i32, j: i32): i32 {
    const t: [[i32; 3]; 2] = [[1, 2, 3], [4, 5, 6]]
    return t[i & 1][(j & 65535) % 3] // proved
}
fn twice(a: i32[], i: i32): i32 {
    const x = a[i] // kept
    a.push(x)
    return x + a[i] // proved
}
fn find(a: i32[], q: i32): i32 {
    let lo = 0
    let hi = a.length
    while lo < hi {
        const mid = (lo + hi) >> 1
        if a[mid] < q { lo = mid + 1 } else { hi = mid } // proved
    }
    return lo
}
const v: i32[] = [3, 5]
print(sum(v), fill(4), table(1, 2), twice(v, 1), find(v, 4))",
    );
}

#[test]
fn shrinking_arrays_keep_their_checks() {
    expect(
        "fn alias(a: i32[], b: i32[]): i32 {
    let s = 0
    for i in 0..a.length {
        s += b.pop()
        s += a[i] // kept
    }
    return s
}
fn own(a: i32[]): i32 {
    let s = 0
    for i in 0..a.length {
        s += a[i] // kept
        a.pop()
    }
    return s
}
fn drain(b: i32[]) { b.pop() }
fn deep(b: i32[]) { drain(b) }
fn callee(a: i32[], b: i32[], i: i32): i32 {
    if i < 0 || i >= a.length { return 0 }
    deep(b)
    return a[i] // kept
}
fn take(b: i32[]): i32 { return b.pop() }
fn late(a: i32[], b: i32[], i: i32) {
    if i >= 0 && i < a.length {
        a[i] = take(b) // kept
    }
}
fn cleanup(a: i32[], b: i32[], i: i32): i32 {
    if i < 0 || i >= a.length { return 0 }
    {
        defer drain(b)
        b.push(1)
    }
    return a[i] // kept
}
fn deferred(a: i32[], b: i32[], i: i32): i32 {
    const x = a[i]
    {
        defer drain(b)
        b.push(1)
    }
    return x + a[i] // kept
}
fn known(): i32 {
    const a: i32[] = [1, 2, 3]
    const b = a
    b.pop()
    return a[2] // kept
}
const v: i32[] = [1, 2, 3, 4, 5, 6, 7, 8]
print(alias(v, [1, 2, 3, 4, 5, 6, 7, 8, 9]), callee(v, v, 1), cleanup(v, v, 1), deferred(v, v, 1))
late(v, v, 1)
print(own([1]))",
    );
}

#[test]
fn unrelated_and_out_of_range_indexes_keep_their_checks() {
    expect(
        "fn next(a: i32[], i: i32): i32 {
    if i < 0 || i >= a.length { return 0 }
    return a[i + 1] // kept
}
fn below(a: i32[], i: i32): i32 {
    if i >= a.length { return 0 }
    return a[i] // kept
}
fn inclusive(a: i32[]): i32 {
    let s = 0
    for (let i = 0; i <= a.length; i++) { s += a[i] } // kept
    return s
}
fn midpoint(a: i32[]): i32 {
    let lo = 0
    let hi = a.length
    while lo <= hi {
        const mid = (lo + hi) >> 1
        if a[mid] < 1 { lo = mid + 1 } else { hi = mid - 1 } // kept
    }
    return lo
}
fn other(a: i32[], b: i32[]): i32 {
    let s = 0
    for i in 0..a.length { s += b[i] } // kept
    return s
}
fn moved(a: i32[], i: i32): i32 {
    if i < 0 || i >= a.length { return 0 }
    i = i + 2
    return a[i] // kept
}
fn rebound(a: i32[], b: i32[], i: i32): i32 {
    if i < 0 || i >= a.length { return 0 }
    a = b
    return a[i] // kept
}
fn data(a: i32[], b: i32[]): i32 {
    let s = 0
    for i in 0..a.length {
        const j = a[i]
        s += b[j] // kept
    }
    return s
}
fn either(a: i32[], i: i32): i32 {
    if i >= 0 || i < a.length { return a[i] } // kept
    return 0
}
fn short(n: i32): i32 {
    const a: i32[] = []
    for i in 0..n { if i != 2 { a.push(i) } }
    let s = 0
    for i in 0..n { s += a[i] } // kept
    return s
}
fn negative(i: i32): i32 {
    const t: [i32; 3] = [1, 2, 3]
    return t[i % 3] // kept
}
fn wide(a: i32[], b: i32[]): i32 {
    if b.length > a.length { return 0 }
    const n = a.length
    b.push(1)
    b.push(1)
    let s = 0
    for i in 0..b.length { s += a[i] } // kept
    return s + n
}
fn caught(a: i32[], i: i32): i32 {
    let j = 0
    try {
        j = i
        a[i] = 1
        j = 0
    } catch (error) {
        return a[j] // kept
    }
    return a[j] // proved
}
fn stale(i: i32): i32 {
    const t: i32[] = [1, 2, 3]
    let j = 0
    try {
        j = i
        t[i] = 1
        j = 0
    } catch (error) {
        return t[j] // kept
    }
    return t[j] // proved
}
const v: i32[] = [0, 1, 0]
print(midpoint(v), next(v, 0), below(v, 0), other(v, v), moved(v, 0), rebound(v, v, 0), data(v, v))
print(either(v, 0), short(0), negative(1), wide(v, [1]), caught(v, 0), stale(1), inclusive([]))",
    );
}

#[test]
fn the_budget_keeps_every_check() {
    let source = "fn sum(a: i32[]): i32 {
    let s = 0
    for i in 0..a.length { s += a[i] }
    return s
}
print(sum([1, 2]))";
    with_program(source, |p| {
        let shrinks = shrinks(&p.functions);
        let f = p.functions.last().unwrap();
        assert!(solve(f, &shrinks, 5).is_none());
        let all = solve(f, &shrinks, 10_000).unwrap();
        assert!(all.len() == 1 && all[0].1.redundant());
    });
}

#[derive(Clone)]
enum Word {
    Int(i32),
    Array(Rc<RefCell<Vec<Word>>>),
}

// Runs the scalar and array subset the benchmarks use. Each check judged
// redundant is confirmed whenever it executes.
struct Machine<'a> {
    functions: &'a [Function],
    // By the analysis, by the prover, and with the checker's consent.
    redundant: Vec<BTreeMap<usize, [bool; 3]>>,
    executed: u64,
    proved: [u64; 3],
}

impl Machine<'_> {
    fn call(&mut self, id: usize, args: Vec<Word>) -> Option<Word> {
        let functions = self.functions;
        let f = &functions[id];
        let mut slots = vec![Word::Int(0); f.slots.len()];
        for (slot, arg) in slots.iter_mut().zip(args) {
            *slot = arg;
        }
        let int = |slots: &[Word], s: &Slot| match &slots[s.0] {
            Word::Int(n) => *n,
            Word::Array(_) => panic!("expected an integer"),
        };
        let array = |slots: &[Word], s: &Slot| match &slots[s.0] {
            Word::Array(a) => a.clone(),
            Word::Int(_) => panic!("expected an array"),
        };
        let mut pc = 0;
        while let Some((_, op)) = f.ops.get(pc) {
            if let Some((base, index, _)) = access(op) {
                let i = int(&slots, &index);
                let n = array(&slots, &base).borrow().len();
                assert!(i >= 0 && (i as usize) < n, "benchmark out of bounds");
                self.executed += 1;
                for (count, proved) in self.proved.iter_mut().zip(self.redundant[id][&pc]) {
                    *count += u64::from(proved);
                }
            }
            pc += 1;
            match op {
                Op::Imm(d, n) => slots[d.0] = Word::Int(*n),
                Op::Copy(d, s) => slots[d.0] = slots[s.0].clone(),
                Op::Length(d, s) => {
                    slots[d.0] = Word::Int(array(&slots, s).borrow().len() as i32);
                }
                Op::Pack(d, items) => {
                    let items = items.iter().map(|item| match item {
                        PackItem::Int(n) => Word::Int(*n),
                        PackItem::Slot(s) => slots[s.0].clone(),
                        _ => panic!("unsupported element"),
                    });
                    let items = Rc::new(RefCell::new(items.collect()));
                    slots[d.0] = Word::Array(items);
                }
                Op::Index(d, base, index) => {
                    let value = array(&slots, base).borrow()[int(&slots, index) as usize].clone();
                    slots[d.0] = value;
                }
                Op::Store(base, index, value) => {
                    let value = slots[value.0].clone();
                    array(&slots, base).borrow_mut()[int(&slots, index) as usize] = value;
                }
                Op::Push(d, base, value) => {
                    let a = array(&slots, base);
                    a.borrow_mut().push(slots[value.0].clone());
                    slots[d.0] = Word::Int(a.borrow().len() as i32);
                }
                Op::Pop(d, base) => slots[d.0] = array(&slots, base).borrow_mut().pop().unwrap(),
                Op::Binary(d, op, a, b) => {
                    let (a, b) = (int(&slots, a), int(&slots, b));
                    slots[d.0] = Word::Int(match *op {
                        "+" => a.checked_add(b).unwrap(),
                        "-" | "#range_index" => a.checked_sub(b).unwrap(),
                        "*" => a.checked_mul(b).unwrap(),
                        "%" => a.checked_rem(b).unwrap(),
                        "&" => a & b,
                        "|" => a | b,
                        "^" => a ^ b,
                        "<<" => a << b,
                        ">>" => a >> b,
                        ">>>" => (a as u32 >> b) as i32,
                        "<" => i32::from(a < b),
                        "<=" => i32::from(a <= b),
                        ">" => i32::from(a > b),
                        ">=" => i32::from(a >= b),
                        "==" => i32::from(a == b),
                        "!=" => i32::from(a != b),
                        _ => panic!("unsupported operator {op}"),
                    });
                }
                Op::Jump(to) => pc = *to,
                Op::Unless(test, to) => {
                    if int(&slots, test) == 0 {
                        pc = *to;
                    }
                }
                Op::Call(d, to, args) => {
                    let args = args.iter().map(|s| slots[s.0].clone()).collect();
                    let value = self.call(*to, args);
                    let Some(d) = d else { return value };
                    slots[d.0] = value.unwrap();
                }
                Op::Return(s) => return Some(slots[s.0].clone()),
                Op::Print(_)
                | Op::Source(_)
                | Op::Drop(_)
                | Op::Temporary(_)
                | Op::ConstrainArray(_)
                | Op::Leave { .. }
                | Op::CheckDepth => {}
                _ => panic!("unsupported instruction"),
            }
        }
        None
    }
}

// Static and executed shares of redundant checks, as docs/contracts-plan.md
// reports them. An improvement must update both places.
#[test]
fn benchmark_shares_are_as_documented() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/bench");
    let mut seen = Vec::new();
    for name in [
        "sieve",
        "matmul",
        "heapsort",
        "knapsack",
        "bisect",
        "stencil",
        "scalar_control",
    ] {
        let source = std::fs::read_to_string(root.join(format!("{name}.jx"))).unwrap();
        with_program(&source, |p| {
            let sites = super::program(p, false);
            let redundant = sites.iter().filter(|s| s.verdict.redundant()).count();
            let shrinks = shrinks(&p.functions);
            let mut machine = Machine {
                functions: &p.functions,
                redundant: p
                    .functions
                    .iter()
                    .map(|f| {
                        let uses = liveness::analyze(f).uses;
                        let fast = proof::propose(f, &shrinks, &uses).checks;
                        let sure = proof::prove(f, &shrinks, &uses);
                        let all = analyze(f, &shrinks).into_iter();
                        all.map(|(pc, v)| {
                            (pc, [v.redundant(), fast.contains(&pc), sure.contains(&pc)])
                        })
                        .collect()
                    })
                    .collect(),
                executed: 0,
                proved: [0; 3],
            };
            for id in 0..p.initializers {
                machine.call(id, Vec::new());
            }
            seen.push(format!(
                "{name} {redundant}/{} {}/{} proof {} sure {}",
                sites.len(),
                machine.proved[0],
                machine.executed,
                machine.proved[1],
                machine.proved[2]
            ));
        });
    }
    assert_eq!(
        seen,
        [
            "sieve 4/4 313688/313688 proof 313688 sure 313688",
            "matmul 2/2 221184/221184 proof 221184 sure 221184",
            "heapsort 11/15 235176/529039 proof 235176 sure 235176",
            "knapsack 7/7 303729/303729 proof 303729 sure 303729",
            "bisect 2/2 229371/229371 proof 229371 sure 229371",
            "stencil 3/14 131328/235014 proof 131328 sure 131328",
            "scalar_control 0/0 0/0 proof 0 sure 0",
        ]
    );
}

// One case for each rule that a mistake could bend without any other test
// noticing.
#[test]
fn near_misses_keep_their_checks() {
    expect(
        "import { min, max } from 'std.math'
fn pushed(a: i32[], b: i32[], i: i32): i32 {
    if i < 0 || i > a.length { return 0 }
    b.push(1)
    return a[i] // kept
}
fn last(a: i32[], i: i32): i32 {
    a.push(1)
    if i >= 0 && i < a.length { return a[i + 1] } // kept
    return 0
}
fn equal(a: i32[], i: i32): i32 {
    if a.length < i || i < 0 { return 0 }
    return a[i] // kept
}
fn after(a: i32[], i: i32): i32 {
    let s = 0
    if i >= 0 && i < a.length { s += a[i] } // proved
    s += a[i] // kept
    return s
}
fn before(a: i32[], i: i32): i32 {
    const k = i
    i = 0
    if a.length > 0 { return a[k] } // kept
    return a[i] // kept
}
fn signs(i: i32, j: i32): i32 {
    const t: [i32; 30] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9]
    if i < -5 || i > 1 || j < -5 || j > 1 { return 0 }
    return t[i * j] // kept
}
fn parts(i: i32): i32 {
    const t: [i32; 3] = [1, 2, 3]
    let s = t[(i & 1023) % 3] // proved
    s += t[(i & 1023) % 4] // kept
    s += t[i & 2] // proved
    s += t[i & 3] // kept
    s += t[i & -2] // kept
    return s
}
fn ends(i: i32): i32 {
    const t: [i32; 3] = [1, 2, 3]
    let s = t[max(min(i, 2), 0)] // proved
    s += t[min(i, 2)] // kept
    s += t[max(i, 0)] // kept
    return s
}
const v: i32[] = [1, 2, 3]
print(pushed(v, [1], 1), last(v, 0), equal(v, 0), after(v, 0), before(v, 0))
print(signs(1, 1), parts(1), ends(1))",
    );
}
