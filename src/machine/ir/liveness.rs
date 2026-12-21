//! Conservative, inclusive live intervals for verified structured IR.
//! No target offsets, register numbers or physical frame limits here.
use super::{
    Function, Op,
    effects::{Access, Write},
};

#[derive(Default)]
pub(in crate::machine) struct Usage {
    pub first: usize,
    pub last: usize,
    pub writes: usize,
    pub reads: usize,
    pub literal: Option<i32>,
}

impl Usage {
    fn touch(&mut self, pc: usize, loops: &[(usize, usize)], capture: bool) {
        if self.writes == 0 && self.reads == 0 {
            self.first = pc;
        }
        // A value entering a loop must survive its backedge even if its
        // last textual read is in the condition. Values first defined in
        // the body may die there. For nested loops use the outermost
        // enclosing header strictly after the first definition.
        let index = loops.partition_point(|&(head, _)| head <= self.first);
        let end = loops.get(index).map_or(pc, |&(_, end)| end);
        // Cleanup may read captures on a normal or exceptional exit.
        self.last = if capture {
            usize::MAX
        } else {
            self.last.max(end)
        };
    }
}

pub(in crate::machine) struct Analysis {
    pub uses: Vec<Usage>,
    pub target: Vec<bool>,
    pub leaf: bool,
}

pub(in crate::machine) fn analyze(f: &Function) -> Analysis {
    let mut uses: Vec<_> = f.slots.iter().map(|_| Usage::default()).collect();
    for u in &mut uses[..f.params] {
        u.writes = 1;
    }
    let mut target = vec![false; f.ops.len() + 1];
    // Owned handles may call the allocator or release an old slot on write.
    let mut leaf = !f.slots.iter().any(|ty| ty.managed());
    // Position zero is the parameter boundary. The lowering pass produces
    // structured loops. Multiple backedges to one header share the last exit.
    let mut ends = vec![0; f.ops.len() + 1];
    for (pc, (_, op)) in f.ops.iter().enumerate() {
        if let Some(to) = op.effects().flow.target() {
            target[to] = true;
            if to <= pc {
                ends[to + 1] = pc + 1;
            }
        }
    }
    // A self tail jump can cross a loop whose backedge comes later.
    // Restore nesting before the forward scan: absorb each enclosed
    // header and extend the earlier range through its farthest backedge.
    // Each header is pushed and popped at most once.
    let mut loops = Vec::new();
    for head in (1..ends.len()).rev() {
        if ends[head] == 0 {
            continue;
        }
        while let Some(&(inner, end)) = loops.last() {
            if inner > ends[head] {
                break;
            }
            ends[head] = ends[head].max(end);
            loops.pop();
        }
        loops.push((head, ends[head]));
    }
    loops.clear();
    for (index, (_, op)) in f.ops.iter().enumerate() {
        let pc = index + 1;
        while loops.last().is_some_and(|&(_, end)| end < pc) {
            loops.pop();
        }
        if ends[pc] != 0 {
            loops.push((pc, ends[pc]));
        }
        let effects = op.effects();
        leaf &= !effects.calls_runtime;
        effects.inputs(|slot, access| {
            let usage = &mut uses[slot.0];
            usage.touch(pc, &loops, access == Access::Capture);
            // Dedicated resource roots are zeroed by the prologue. A
            // zero-trip loop can reach their cleanup before any body write.
            if access == Access::Capture
                && (slot.1.scoped() || matches!(op, Op::Drop(_) | Op::Temporary(_)))
            {
                usage.first = 0;
            }
            usage.reads += 1;
        });
        if let Some(output) = effects.output {
            let usage = &mut uses[output.slot().0];
            usage.touch(pc, &loops, matches!(output, Write::Scratch(_)));
            usage.writes += 1;
            if let Op::Imm(_, n) = op {
                usage.literal = Some(*n);
            }
        }
    }
    Analysis { uses, target, leaf }
}
