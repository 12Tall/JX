use super::super::{Function, Kind, Op, PackItem, Slot, liveness};
use crate::lexer::Pos;
use crate::stdlib::Builtin;

const POS: Pos = Pos { line: 1, col: 1 };

#[test]
fn deferred_builtin_reserves_scratch_without_initializing_it() {
    let a = Slot(0, Kind::Int);
    let b = Slot(1, Kind::Int);
    let scratch = Slot(2, Kind::Int);
    let mut f = Function {
        params: 2,
        slots: vec![Kind::Int; 3],
        ops: vec![(
            POS,
            Op::DeferBuiltin(scratch, Builtin::Min, vec![a, b], false),
        )],
        ..Function::default()
    };
    f.verify().unwrap();
    let analysis = liveness::analyze(&f);
    assert!(!analysis.leaf);
    for arg in [a, b] {
        let usage = &analysis.uses[arg.0];
        assert_eq!((usage.reads, usage.last), (1, usize::MAX));
    }
    let dst = &analysis.uses[scratch.0];
    assert_eq!((dst.reads, dst.writes), (0, 1));
    assert_eq!((dst.first, dst.last), (1, usize::MAX));

    f.ops.push((POS, Op::Print(vec![scratch])));
    assert_eq!(f.verify(), Err("uninitialized IR slot"));
    f.ops[0].1 = Op::Builtin(scratch, Builtin::Min, vec![a, b]);
    f.verify().unwrap();
    let analysis = liveness::analyze(&f);
    assert_eq!(analysis.uses[a.0].last, 1);
    assert_eq!(analysis.uses[scratch.0].last, 2);
}

#[test]
fn deferred_captures_survive_later_reads() {
    let captured = Slot(0, Kind::Int);
    let local = Slot(1, Kind::Int);
    for target in [None, Some(7)] {
        let defer = Op::Defer {
            on_error: true,
            target,
            args: vec![captured],
        };
        let f = Function {
            params: 1,
            slots: vec![Kind::Int; 2],
            ops: vec![(POS, defer), (POS, Op::Copy(local, captured))],
            ..Function::default()
        };
        f.verify().unwrap();
        let analysis = liveness::analyze(&f);
        assert!(!analysis.leaf);
        assert_eq!(analysis.uses[captured.0].reads, 2);
        assert_eq!(analysis.uses[captured.0].last, usize::MAX);
        assert_eq!(analysis.uses[local.0].last, 2);
    }
}

#[test]
fn optional_and_list_operands_require_initialized_slots() {
    let text = Slot(0, Kind::Text);
    let start = Slot(1, Kind::Int);
    let last = Slot(2, Kind::Int);
    for (kind, op) in [
        (
            Kind::Text,
            Op::Slice(Slot(3, Kind::Text), text, start, Some(last)),
        ),
        (
            Kind::Int,
            Op::Call(Some(Slot(3, Kind::Int)), 7, vec![start, last]),
        ),
        (
            Kind::Array,
            Op::Pack(
                Slot(3, Kind::Array),
                vec![PackItem::Int(1), PackItem::Slot(last)],
            ),
        ),
    ] {
        let mut f = Function {
            params: 2,
            slots: vec![text.1, start.1, last.1, kind],
            ops: vec![(POS, op)],
            ..Function::default()
        };
        assert_eq!(f.verify(), Err("uninitialized IR slot"));
        f.params = 3;
        f.verify().unwrap();
        let analysis = liveness::analyze(&f);
        assert_eq!(analysis.uses[last.0].reads, 1);
        assert_eq!(analysis.uses[3].writes, 1);
    }
}

#[test]
fn array_load_borrows_but_pop_transfers_and_store_retains() {
    use super::{Access, Write};
    let text = Slot(0, Kind::Text);
    let index = Slot(1, Kind::Int);
    let array = Slot(
        2,
        super::super::arrays::container(Kind::Text, None, POS).unwrap(),
    );
    let load = Op::Index(text, array, index);
    let pop = Op::Pop(text, array);
    let store = Op::Store(array, index, text);
    assert!(matches!(
        load.effects().output,
        Some(Write::Borrowed(Slot(0, Kind::Text)))
    ));
    assert!(matches!(
        pop.effects().output,
        Some(Write::Value(Slot(0, Kind::Text)))
    ));
    let mut inputs = vec![];
    store
        .effects()
        .inputs(|s, access| inputs.push((s.0, access)));
    assert_eq!(
        inputs,
        [(2, Access::Read), (1, Access::Read), (0, Access::Retain)]
    );
    for op in [load, pop, store] {
        assert!(op.effects().may_fail);
    }
}

#[test]
fn staged_tokens_cannot_be_copied_or_passed_as_ordinary_values() {
    use super::super::{BATCH, arrays};
    let kind = Kind::Batch {
        block: 0,
        layout: arrays::intern(Kind::Text, None, POS).unwrap(),
    };
    let token = Slot(1, kind);
    let stage = Op::Stage(token, vec![Slot(0, Kind::Text); BATCH]);
    assert!(stage.effects().owns_batch());
    let mut f = Function {
        params: 1,
        slots: vec![Kind::Text, kind, kind],
        ops: vec![(POS, stage), (POS, Op::Copy(Slot(2, kind), token))],
        ..Function::default()
    };
    assert_eq!(f.verify(), Err("invalid IR batch use"));
    f.ops[1].1 = Op::Call(None, 7, vec![token]);
    assert_eq!(f.verify(), Err("invalid IR batch use"));
    f.ops[1].1 = Op::Call(Some(Slot(2, kind)), 7, vec![]);
    assert_eq!(f.verify(), Err("invalid IR batch definition"));
}

#[test]
fn effects_distinguish_call_faults_tail_exits_and_deferred_failures() {
    use super::{Access, Flow};
    let x = Slot(0, Kind::Int);
    let y = Slot(1, Kind::Int);
    let call = Op::Call(Some(y), 7, vec![x]);
    let tail = Op::Call(None, 7, vec![x]);
    let defer = Op::Defer {
        target: Some(7),
        args: vec![x],
        on_error: false,
    };
    for (op, access, flow, may_fail) in [
        (call, Access::Argument, Flow::Next, true),
        (tail, Access::Retain, Flow::Exit, false),
        (defer, Access::Capture, Flow::Next, false),
    ] {
        let e = op.effects();
        let mut inputs = vec![];
        e.inputs(|s, mode| inputs.push((s.0, mode)));
        assert_eq!(inputs, [(0, access)]);
        assert_eq!((e.flow, e.may_fail), (flow, may_fail));
    }
    assert!(
        Op::Leave {
            count: 1,
            end: true
        }
        .effects()
        .may_fail
    );
    assert!(Op::Binary(y, "%", x, x).effects().may_fail);
    assert!(!Op::Binary(y, "&", x, x).effects().may_fail);
    assert_eq!(
        Op::Unless(Slot(2, Kind::Bool), 9).effects().flow,
        Flow::Branch(9)
    );
    assert_eq!(Op::Jump(9).effects().flow, Flow::Jump(9));
}
