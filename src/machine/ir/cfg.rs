//! Backward may-liveness for verified IR. Normal edges connect basic blocks.
//! Protect branches to the handler to keep outer bindings live across
//! the protected region. Model deferred reads at each possible fault.
use super::{
    Function,
    effects::{Access, Cleanup, Effects, Flow, Write},
    liveness::Usage,
};
use std::collections::HashSet;

#[cfg(test)]
mod tests;

// Most small functions fit in one word. Keep the remaining ids sparse:
// a large function can have many small blocks far apart in slot space.
#[derive(Debug, Default, PartialEq, Eq)]
struct Slots {
    low: u64,
    #[allow(
        clippy::box_collection,
        reason = "keep three unused hash table headers out of each small block"
    )]
    high: Option<Box<HashSet<usize>>>,
}

impl Slots {
    fn insert(&mut self, slot: usize) -> bool {
        if slot >= u64::BITS as usize {
            return self.high.get_or_insert_with(Default::default).insert(slot);
        }
        let bit = 1u64 << slot;
        let fresh = self.low & bit == 0;
        self.low |= bit;
        fresh
    }

    fn contains(&self, slot: usize) -> bool {
        if slot < u64::BITS as usize {
            self.low & (1u64 << slot) != 0
        } else {
            self.high.as_ref().is_some_and(|set| set.contains(&slot))
        }
    }

    fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        let mut bits = self.low;
        std::iter::from_fn(move || {
            if bits == 0 {
                return None;
            }
            let next = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            Some(next)
        })
        .chain(self.high.iter().flat_map(|set| set.iter().copied()))
    }
}

#[derive(Default)]
pub(super) struct Block {
    pub(super) start: usize,
    pub(super) end: usize, // exclusive
    successors: Vec<usize>,
    definitions: Slots,
    live_in: Slots,
    live_out: Slots,
}

impl Block {
    fn read(&mut self, slot: usize) {
        if !self.definitions.contains(slot) {
            self.live_in.insert(slot);
        }
    }
}

pub(super) fn partition(f: &Function) -> Vec<Block> {
    let n = f.ops.len();
    let mut leaders = vec![false; n + 1];
    leaders[0] = true;
    leaders[n] = true;
    for (pc, (_, op)) in f.ops.iter().enumerate() {
        let flow = op.effects().flow;
        if let Some(to) = flow.target() {
            leaders[to] = true;
        }
        if flow != Flow::Next {
            leaders[pc + 1] = true;
        }
    }
    // The sentinel at n closes the final block.
    let mut blocks = Vec::with_capacity(leaders[..n].iter().filter(|&&b| b).count());
    let mut ids = vec![0; n];
    let mut start = 0;
    for (end, &leader) in leaders.iter().enumerate().skip(1) {
        if leader {
            ids[start] = blocks.len();
            blocks.push(Block {
                start,
                end,
                ..Block::default()
            });
            start = end;
        }
    }
    for block in &mut blocks {
        let flow = f.ops[block.end - 1].1.effects().flow;
        if flow.falls_through() && block.end < n {
            block.successors.push(ids[block.end]);
        }
        // A jump to n completes a module initializer.
        if let Some(to) = flow.target()
            && to < n
            && !block.successors.contains(&ids[to])
        {
            block.successors.push(ids[to]);
        }
    }
    blocks
}

struct Handler {
    slots: Vec<usize>,
    on_error: bool,
    can_fail: bool,
    seen_in: Option<usize>,
}

impl Handler {
    fn new(effects: &Effects<'_>, on_error: bool, can_fail: bool) -> Self {
        let mut slots = Vec::new();
        effects.inputs(|s, access| {
            if access == Access::Capture {
                slots.push(s.0);
            }
        });
        // Scratch is a reservation, not a defined result. A staged cleanup
        // reads the token's batch, never the original element temporaries.
        if let Some(Write::Scratch(s) | Write::Batch(s)) = effects.output {
            slots.push(s.0);
        }
        Self {
            slots,
            on_error,
            can_fail,
            seen_in: None,
        }
    }

    fn read(&self, block: &mut Block) {
        for &s in &self.slots {
            block.read(s);
        }
    }
}

// Once a handler and its outer chain have been visited in this block,
// later faults cannot add any more upward-exposed reads from that chain.
// Avoid repeatedly walking thousands of pending batches on a straight path.
fn unwind(stack: &mut [Handler], block: &mut Block) {
    for handler in stack.iter_mut().rev() {
        if handler.seen_in == Some(block.start) {
            break;
        }
        handler.seen_in = Some(block.start);
        handler.read(block);
    }
}

fn summarize(f: &Function, blocks: &mut [Block]) -> Result<(), &'static str> {
    let mut stack = Vec::<Handler>::new();
    for block in blocks {
        for (_, op) in &f.ops[block.start..block.end] {
            let e = op.effects();
            e.inputs(|s, _| block.read(s.0));
            if let Cleanup::Leave { count, end } = e.cleanup {
                let base = stack
                    .len()
                    .checked_sub(count)
                    .ok_or("invalid IR cleanup suffix")?;
                for i in (base..stack.len()).rev() {
                    if stack[i].on_error {
                        continue;
                    }
                    stack[i].read(block);
                    if stack[i].can_fail {
                        // Consume this action before invoking it. A fault
                        // can run every remaining action, even outside the
                        // suffix. Their normal reads are a subset.
                        unwind(&mut stack[..i], block);
                        break;
                    }
                }
                if end {
                    stack.truncate(base);
                }
            } else if e.may_fail {
                unwind(&mut stack, block);
            }
            // Only successful execution defines a result or adds a handler.
            if let Some(write) = e.output {
                block.definitions.insert(write.slot().0);
            }
            if let Cleanup::Register { on_error, can_fail } = e.cleanup {
                stack.push(Handler::new(&e, on_error, can_fail));
            }
        }
    }
    Ok(())
}

fn analyze(f: &Function) -> Result<Vec<Block>, &'static str> {
    let mut blocks = partition(f);
    summarize(f, &mut blocks)?;
    // Propagate each newly discovered (block, slot) pair once. No dense
    // instruction-by-slot table, and no recursion on loop backedges.
    let mut predecessors = vec![Vec::new(); blocks.len()];
    let mut pending = Vec::new();
    for (id, block) in blocks.iter().enumerate() {
        for &next in &block.successors {
            predecessors[next].push(id);
        }
        pending.extend(block.live_in.iter().map(|slot| (id, slot)));
    }
    while let Some((id, slot)) = pending.pop() {
        for &prev in &predecessors[id] {
            let block = &mut blocks[prev];
            if block.live_out.insert(slot)
                && !block.definitions.contains(slot)
                && block.live_in.insert(slot)
            {
                pending.push((prev, slot));
            }
        }
    }
    Ok(blocks)
}

// The current allocator uses a single inclusive interval per value. It
// must enclose the CFG live sets at both block boundaries. Within a block
// direct reads/writes bound the interval, and hidden handler accesses are
// covered by the reservation from registration through frame exit.
pub(in crate::machine) fn verify_intervals(
    f: &Function,
    uses: &[Usage],
) -> Result<(), &'static str> {
    let check = |slot: usize, pc: usize| {
        let u = &uses[slot];
        if u.first > pc || u.last < pc {
            Err("JX backend: live value outside storage interval")
        } else {
            Ok(())
        }
    };
    for block in analyze(f)? {
        for slot in block.live_in.iter() {
            check(slot, block.start + 1)?;
        }
        for slot in block.live_out.iter() {
            check(slot, block.end)?;
        }
        for (index, (_, op)) in f.ops[block.start..block.end].iter().enumerate() {
            let pc = block.start + index;
            let e = op.effects();
            e.try_inputs(|s, access| {
                check(s.0, pc + 1)?;
                if access == Access::Capture {
                    check(s.0, usize::MAX)?;
                }
                Ok(())
            })?;
            if let Some(write) = e.output {
                check(write.slot().0, pc + 1)?;
                if let Write::Scratch(s) = write {
                    check(s.0, usize::MAX)?;
                }
            }
        }
    }
    Ok(())
}
