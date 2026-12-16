//! Compare two execution modes of the same validated IR. No JX VM or AOT.
use jx_concurrency_probe::{
    analysis::{
        Action,
        Base::{self, Input, Local},
        Function, Mode,
        Op::*,
        Place, Program,
    },
    buffer::{
        Access::{Read as R, Write as W},
        Buffer,
    },
};
use std::{hint::black_box, time::Instant};

fn build(source: Base, dest: Base, locals: Vec<usize>, inputs: usize) -> Program {
    Program {
        locals,
        inputs,
        functions: vec![Function {
            arity: 1,
            body: vec![Action::Read(0)],
            returns: Some(0),
        }],
        ops: vec![
            Borrow(Place::new(source, 0..1), R),
            Call {
                function: 0,
                args: vec![0],
            },
            Branch(3, 5),
            Read(1),
            Jump(6),
            Jump(6),
            Borrow(Place::new(dest, 0..1), W),
            Write(6, 42),
            Read(6),
            Branch(0, 10),
            End,
        ],
    }
}

fn main() {
    const LOOPS: usize = 20_000;
    let mut choices = Vec::new();
    let mut expected = Vec::new();
    for i in 0..LOOPS {
        let extra = i % 3 == 1;
        choices.extend([extra, i + 1 < LOOPS]);
        expected.push(0);
        if extra {
            expected.push(0);
        }
        expected.push(42);
    }
    println!(
        "case,pair,iterations,checked_ns,optimized_ns,checked_admissions,optimized_admissions"
    );
    for (name, program) in [
        ("private", build(Local(0), Local(1), vec![1, 1], 0)),
        ("mixed", build(Input(0), Local(0), vec![1], 1)),
        ("external", build(Input(0), Input(1), vec![], 2)),
    ] {
        let count = program.inputs;
        let start = Instant::now();
        let compiled = program.compile().unwrap();
        let compile_ns = start.elapsed().as_nanos();
        let mut samples = [Vec::new(), Vec::new()];
        for pair in 0..22 {
            let mut times = [0; 2];
            for index in [pair % 2, 1 - pair % 2] {
                let a = Buffer::new(&[0]);
                let b = Buffer::new(&[0]);
                let args = [&a, &b];
                let mode = [Mode::Checked, Mode::Optimized][index];
                let start = Instant::now();
                let run = compiled
                    .run(mode, &args[..count], black_box(&choices), LOOPS * 12)
                    .unwrap();
                times[index] = start.elapsed().as_nanos();
                assert_eq!(run.output, expected);
                assert_eq!(run.checks, LOOPS * if index == 0 { 2 } else { count });
                if count == 2 {
                    assert_eq!(b.view().borrow(R).unwrap().get(0), Ok(42));
                }
                assert!(a.try_close() && b.try_close());
                if pair >= 2 {
                    samples[index].push(times[index]);
                }
            }
            if pair >= 2 {
                println!(
                    "{name},{},{LOOPS},{},{},{},{}",
                    pair - 1,
                    times[0],
                    times[1],
                    2 * LOOPS,
                    count * LOOPS
                );
            }
        }
        let [a, b] = samples.map(|mut v| {
            v.sort_unstable();
            (v[9] + v[10]) as f64 / 2e6
        });
        eprintln!("{name}: compile={compile_ns}ns checked={a:.4}ms optimized={b:.4}ms");
    }
}
