//! Straight-line last-use analysis on a tiny instruction trace, not JX AST.
//! Borrow and Alias instructions define a value named by its instruction index.
use crate::WaitError;
use crate::buffer::{Access, Buffer, Error, Lease, Site};
use std::ops::Range;
use std::time::Duration;

#[derive(Debug, Clone)]
pub enum Op {
    Borrow(usize, Range<usize>, Access), // input number, relative range, mode
    Alias(usize),
    Read(usize), // read or write the first byte of that lease
    Write(usize, u8),
    DeferRead(usize),
    Close(usize), // input number
    WaitClosed(usize),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Fault {
    UnknownValue(usize),
    UnknownInput(usize),
    Overlap { first: usize, second: usize },
    SelfWait { borrow: usize, wait: usize },
    Buffer(Error),
    Wait(WaitError),
}

#[derive(Debug)]
pub struct Plan {
    ops: Vec<Op>,
    // Each lease has exactly one release point, including deferred uses.
    release: Vec<Vec<usize>>,
}

impl Plan {
    pub fn compile(mut ops: Vec<Op>) -> Result<Self, Fault> {
        let end = ops.len();
        let mut roots = vec![None; end];
        let mut last = vec![0; end];
        for (pc, op) in ops.iter_mut().enumerate() {
            let deferred = matches!(op, Op::DeferRead(_));
            let alias = matches!(op, Op::Alias(_));
            match op {
                Op::Borrow(..) => {
                    roots[pc] = Some(pc);
                    last[pc] = pc;
                }
                Op::Alias(v) | Op::Read(v) | Op::Write(v, _) | Op::DeferRead(v) => {
                    let id = roots
                        .get(*v)
                        .copied()
                        .flatten()
                        .ok_or(Fault::UnknownValue(*v))?;
                    *v = id;
                    if alias {
                        roots[pc] = Some(id);
                    }
                    last[id] = last[id].max(if deferred { end } else { pc });
                }
                _ => {}
            }
        }

        let mut release = vec![Vec::new(); end + 1];
        for (pc, op) in ops.iter().enumerate() {
            let Op::Borrow(input, range, access) = op else {
                continue;
            };
            release[last[pc]].push(pc);
            for (next, other) in ops.iter().enumerate().take(last[pc] + 1).skip(pc + 1) {
                match other {
                    Op::Borrow(key, part, mode)
                        if input == key && access.conflicts(range, *mode, part) =>
                    {
                        return Err(Fault::Overlap {
                            first: pc,
                            second: next,
                        });
                    }
                    Op::WaitClosed(key) if input == key => {
                        return Err(Fault::SelfWait {
                            borrow: pc,
                            wait: next,
                        });
                    }
                    _ => {}
                }
            }
        }
        Ok(Self { ops, release })
    }

    /// Different input numbers can still denote the same allocation. The
    /// runtime registry remains authoritative for other tasks and aliases.
    pub fn run(&self, inputs: &[&Buffer], timeout: Duration) -> Result<Vec<u8>, Fault> {
        let input = |i| inputs.get(i).copied().ok_or(Fault::UnknownInput(i));
        let mut live: Vec<Option<Lease>> = (0..self.ops.len()).map(|_| None).collect();
        let mut output = vec![];
        let mut deferred = vec![];
        let result = (|| {
            for (pc, op) in self.ops.iter().enumerate() {
                match *op {
                    Op::Borrow(i, ref range, mode) => {
                        let view = input(i)?
                            .view()
                            .slice(range.clone())
                            .map_err(Fault::Buffer)?;
                        live[pc] = Some(
                            view.borrow_at(mode, Site::Instruction(pc))
                                .map_err(Fault::Buffer)?,
                        );
                    }
                    Op::Alias(_) => {}
                    Op::Read(v) => {
                        output.push(live[v].as_ref().unwrap().get(0).map_err(Fault::Buffer)?)
                    }
                    Op::Write(v, byte) => live[v]
                        .as_ref()
                        .unwrap()
                        .set(0, byte)
                        .map_err(Fault::Buffer)?,
                    Op::DeferRead(v) => deferred.push(v),
                    Op::Close(i) => input(i)?.close(),
                    Op::WaitClosed(i) => {
                        input(i)?.view().wait_closed(timeout).map_err(Fault::Wait)?
                    }
                }
                for &v in &self.release[pc] {
                    live[v] = None;
                }
            }
            Ok(())
        })();
        let mut status = result;
        for v in deferred.into_iter().rev() {
            match live[v].as_ref().unwrap().get(0) {
                Ok(byte) => output.push(byte),
                Err(e) => status = status.and(Err(Fault::Buffer(e))),
            }
        }
        status.map(|()| output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Access::{Read as R, Write as W};
    use Op::*;

    #[test]
    fn alias_last_use_releases_before_next_writer_and_close() {
        let b = Buffer::new(b"ab");
        let plan = Plan::compile(vec![
            Borrow(0, 0..2, R),
            Alias(0),
            Alias(1),
            Read(2),
            Borrow(0, 0..1, W),
            Write(4, 99),
            Read(4),
            Close(0),
            WaitClosed(0),
        ])
        .unwrap();
        assert_eq!(plan.run(&[&b], Duration::ZERO), Ok(b"ac".to_vec()));
    }

    #[test]
    fn closure_use_at_exit_blocks_self_wait_and_writes() {
        let begin = [Borrow(0, 0..2, R), Alias(0), DeferRead(1)];
        let compile = |end: Op| Plan::compile(begin.iter().cloned().chain([end]).collect());
        assert_eq!(
            compile(WaitClosed(0)).unwrap_err(),
            Fault::SelfWait { borrow: 0, wait: 3 }
        );
        assert_eq!(
            compile(Borrow(0, 1..2, W)).unwrap_err(),
            Fault::Overlap {
                first: 0,
                second: 3
            }
        );
        let b = Buffer::new(b"ab");
        let plan = compile(WaitClosed(1)).unwrap();
        assert_eq!(
            plan.run(&[&b, &b], Duration::ZERO),
            Err(Fault::Wait(WaitError::SelfWait))
        );
        assert!(b.try_close());
    }

    #[test]
    fn disjoint_ranges_and_deferred_reads_follow_lifo() {
        let b = Buffer::new(b"ab");
        let plan = Plan::compile(vec![
            Borrow(0, 0..1, W),
            DeferRead(0),
            Borrow(0, 1..2, W),
            DeferRead(2),
            Close(0),
        ])
        .unwrap();
        assert_eq!(plan.run(&[&b], Duration::ZERO), Ok(b"ba".to_vec()));
        assert_eq!(b.view().wait_closed(Duration::ZERO), Ok(()));
    }

    #[test]
    fn different_parameters_may_alias_at_runtime() {
        let plan = Plan::compile(vec![Borrow(0, 0..1, R), Borrow(1, 0..1, W), Read(0)]).unwrap();
        let a = Buffer::new(b"A");
        let b = Buffer::new(b"B");
        assert_eq!(plan.run(&[&a, &b], Duration::ZERO), Ok(vec![65]));
        assert!(matches!(
            plan.run(&[&a, &a], Duration::ZERO),
            Err(Fault::Buffer(Error::Conflict {
                held: Site::Instruction(0),
                requested: Site::Instruction(1)
            }))
        ));
        assert!(a.try_close());
        assert_eq!(
            Plan::compile(vec![Alias(0)]).unwrap_err(),
            Fault::UnknownValue(0)
        );
    }
}
