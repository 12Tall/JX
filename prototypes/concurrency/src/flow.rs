//! Control-flow analysis for a scratch instruction graph. Slot sets are bit-packed.

#[derive(Debug)]
pub struct Node {
    pub next: Vec<usize>,
    pub uses: Vec<usize>,
    pub defs: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidSuccessor { pc: usize, successor: usize },
    BadSlot { pc: usize, slot: usize },
    UninitializedRead { pc: usize, slot: usize },
    SizeLimit,
}

#[derive(Debug)]
pub struct Flow {
    reachable: Vec<bool>,
    slots: usize,
    live_in: Bits,
    live_out: Bits,
}

impl Flow {
    /// False for PCs outside the graph (including in an empty graph).
    pub fn reachable(&self, pc: usize) -> bool {
        self.reachable.get(pc).copied().unwrap_or(false)
    }

    /// False for unreachable PCs or out-of-range PCs or slots.
    pub fn live_in(&self, pc: usize, slot: usize) -> bool {
        self.reachable(pc)
            && slot < self.slots
            && self.live_in.has(slot * self.reachable.len() + pc)
    }

    /// False for unreachable PCs or out-of-range PCs or slots.
    pub fn live_out(&self, pc: usize, slot: usize) -> bool {
        self.reachable(pc)
            && slot < self.slots
            && self.live_out.has(slot * self.reachable.len() + pc)
    }
}

#[derive(Debug)]
struct Bits(Vec<u64>);

impl Bits {
    fn new(len: usize) -> Self {
        Self(vec![0; len.div_ceil(64)])
    }

    fn has(&self, bit: usize) -> bool {
        self.0[bit / 64] & (1 << (bit % 64)) != 0
    }

    /// Returns whether this bit changed.
    fn insert(&mut self, bit: usize) -> bool {
        let word = &mut self.0[bit / 64];
        let mask = 1 << (bit % 64);
        let changed = *word & mask == 0;
        *word |= mask;
        changed
    }
}

const MAX_NODES: usize = 256 * 1024;
const MAX_SLOTS: usize = 64 * 1024;
const MAX_ENTRIES: usize = 1024 * 1024;
const MAX_WORK: usize = 64 * 1024 * 1024;

/// Analyze one instruction per node, with no initially assigned slots at entry 0.
/// The empty graph is valid. Reads precede writes; duplicate entries are allowed.
///
/// Size checks take precedence: at most 256 Ki nodes, 64 Ki slots, 1 Mi total
/// list entries (including duplicates), and 64 Mi `slots * (nodes + edges)`.
/// Work is linear in node count, list size, and that product: a node enters
/// each dataflow worklist at most once per slot. Memory is four bit tables of
/// at most 8 MiB each, plus O(nodes + edges) scratch. Structural errors,
/// including in dead code, are selected by PC, then list order (next, uses,
/// defs). Uninitialized reads are selected by lowest reachable PC, then slot.
pub fn solve(nodes: &[Node], slots: usize) -> Result<Flow, Error> {
    let n = nodes.len();
    if n > MAX_NODES || slots > MAX_SLOTS {
        return Err(Error::SizeLimit);
    }
    let mut entries = 0usize;
    let mut edges = 0;
    for node in nodes {
        entries = entries
            .saturating_add(node.next.len())
            .saturating_add(node.uses.len())
            .saturating_add(node.defs.len());
        if entries > MAX_ENTRIES {
            return Err(Error::SizeLimit);
        }
        edges += node.next.len();
    }
    if slots.saturating_mul(n + edges) > MAX_WORK {
        return Err(Error::SizeLimit);
    }
    for (pc, node) in nodes.iter().enumerate() {
        for &successor in &node.next {
            if successor >= n {
                return Err(Error::InvalidSuccessor { pc, successor });
            }
        }
        for &slot in node.uses.iter().chain(&node.defs) {
            if slot >= slots {
                return Err(Error::BadSlot { pc, slot });
            }
        }
    }

    let mut flow = Flow {
        reachable: vec![false; n],
        slots,
        live_in: Bits::new(n * slots),
        live_out: Bits::new(n * slots),
    };
    if n == 0 {
        return Ok(flow);
    }
    let mut work = vec![0];
    flow.reachable[0] = true;
    while let Some(pc) = work.pop() {
        for &succ in &nodes[pc].next {
            if !flow.reachable[succ] {
                flow.reachable[succ] = true;
                work.push(succ);
            }
        }
    }
    if slots == 0 {
        return Ok(flow);
    }

    let mut uses = Bits::new(n * slots);
    let mut defs = Bits::new(n * slots);
    for (pc, node) in nodes.iter().enumerate() {
        if flow.reachable[pc] {
            for &slot in &node.uses {
                uses.insert(slot * n + pc);
            }
            for &slot in &node.defs {
                defs.insert(slot * n + pc);
            }
        }
    }

    // Definite assignment is the complement of may-be-unassigned. For each
    // slot, start unassigned at entry and propagate that fact until a def.
    let mut seen = vec![false; n];
    let mut bad = None;
    for slot in 0..slots {
        let base = slot * n;
        seen.fill(false);
        seen[0] = true;
        work.push(0);
        while let Some(pc) = work.pop() {
            let bit = base + pc;
            if uses.has(bit) && bad.is_none_or(|first| (pc, slot) < first) {
                bad = Some((pc, slot));
            }
            if !defs.has(bit) {
                for &succ in &nodes[pc].next {
                    if !seen[succ] {
                        seen[succ] = true;
                        work.push(succ);
                    }
                }
            }
        }
    }
    if let Some((pc, slot)) = bad {
        return Err(Error::UninitializedRead { pc, slot });
    }

    let mut preds = vec![Vec::new(); n];
    for (pc, node) in nodes.iter().enumerate() {
        if flow.reachable[pc] {
            for &succ in &node.next {
                preds[succ].push(pc);
            }
        }
    }
    // A use seeds live-in, even if the instruction also defines that slot.
    // A successor's live-in makes its predecessors live-out; defs kill it
    // before it reaches live-in. Only newly live-in nodes enter the worklist.
    for slot in 0..slots {
        let base = slot * n;
        for pc in 0..n {
            if uses.has(base + pc) {
                flow.live_in.insert(base + pc);
                work.push(pc);
            }
        }
        while let Some(pc) = work.pop() {
            for &pred in &preds[pc] {
                let bit = base + pred;
                flow.live_out.insert(bit);
                if !defs.has(bit) && flow.live_in.insert(bit) {
                    work.push(pred);
                }
            }
        }
    }
    Ok(flow)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(next: &[usize], uses: &[usize], defs: &[usize]) -> Node {
        Node {
            next: next.to_vec(),
            uses: uses.to_vec(),
            defs: defs.to_vec(),
        }
    }

    #[test]
    fn exhaustive_three_node_cfgs() {
        const N: usize = 3;

        // Enumerate concrete execution prefixes. A shortest reachability or
        // bad-read witness cannot repeat (PC, assigned), so 2*N visits suffice.
        fn prefixes(
            nodes: &[Node],
            pc: usize,
            assigned: bool,
            left: usize,
            reached: &mut [bool; N],
            bad: &mut [bool; N],
        ) {
            reached[pc] = true;
            let instr = &nodes[pc];
            bad[pc] |= !assigned && !instr.uses.is_empty();
            if left > 1 {
                for &succ in &instr.next {
                    prefixes(
                        nodes,
                        succ,
                        assigned || !instr.defs.is_empty(),
                        left - 1,
                        reached,
                        bad,
                    );
                }
            }
        }

        // A shortest path to the next read, before any intervening write,
        // cannot repeat a PC. Search from each query point independently.
        fn next_read(nodes: &[Node], pc: usize, left: usize) -> bool {
            let instr = &nodes[pc];
            !instr.uses.is_empty()
                || (instr.defs.is_empty()
                    && left > 1
                    && instr
                        .next
                        .iter()
                        .any(|&succ| next_read(nodes, succ, left - 1)))
        }

        for edges in 0..1 << (N * N) {
            let mut nodes: Vec<_> = (0..N)
                .map(|pc| Node {
                    next: (0..N)
                        .filter(|&succ| edges & (1 << (pc * N + succ)) != 0)
                        .collect(),
                    uses: Vec::new(),
                    defs: Vec::new(),
                })
                .collect();
            for ops in 0..1 << (2 * N) {
                for (pc, instr) in nodes.iter_mut().enumerate() {
                    instr.uses.clear();
                    instr.defs.clear();
                    if ops & (1 << (2 * pc)) != 0 {
                        instr.uses.push(0);
                    }
                    if ops & (1 << (2 * pc + 1)) != 0 {
                        instr.defs.push(0);
                    }
                }
                let mut reached = [false; N];
                let mut bad = [false; N];
                prefixes(&nodes, 0, false, 2 * N, &mut reached, &mut bad);
                let actual = solve(&nodes, 1);
                if let Some(pc) = bad.iter().position(|&read| read) {
                    assert_eq!(
                        actual.unwrap_err(),
                        Error::UninitializedRead { pc, slot: 0 },
                        "{nodes:?}"
                    );
                    continue;
                }
                let flow = actual.unwrap_or_else(|err| panic!("{err:?}: {nodes:?}"));
                for (pc, instr) in nodes.iter().enumerate() {
                    assert_eq!(flow.reachable(pc), reached[pc], "pc {pc}: {nodes:?}");
                    assert_eq!(
                        flow.live_in(pc, 0),
                        reached[pc] && next_read(&nodes, pc, N),
                        "pc {pc}: {nodes:?}"
                    );
                    assert_eq!(
                        flow.live_out(pc, 0),
                        reached[pc] && instr.next.iter().any(|&succ| next_read(&nodes, succ, N)),
                        "pc {pc}: {nodes:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn branch_specific_slots_and_dead_predecessor() {
        let mut nodes = [
            node(&[1, 2, 1], &[], &[0, 65]),
            node(&[3], &[0, 0], &[65]),
            node(&[3], &[65], &[0]),
            node(&[], &[0, 65], &[]),
            node(&[3], &[64], &[]),
        ];
        let flow = solve(&nodes, 66).unwrap();
        assert!(flow.live_out(0, 0) && flow.live_out(0, 65));
        assert!(!flow.live_in(0, 0) && !flow.live_in(0, 65));
        assert!(flow.live_in(1, 0) && !flow.live_in(1, 65));
        assert!(!flow.live_in(2, 0) && flow.live_in(2, 65));
        assert!(flow.live_out(1, 65) && flow.live_out(2, 0));
        assert!(!flow.live_out(3, 0) && !flow.live_out(3, 65));
        assert!(!flow.reachable(4) && !flow.live_in(4, 64) && !flow.live_out(4, 0));
        assert!(!flow.live_out(0, 64));
        assert!(!flow.live_in(usize::MAX, 0) && !flow.live_out(0, usize::MAX));

        nodes[0].defs.clear();
        nodes[1].uses.clear();
        nodes[2].uses.clear();
        nodes[3].uses.reverse();
        assert_eq!(
            solve(&nodes, 66).unwrap_err(),
            Error::UninitializedRead { pc: 3, slot: 0 }
        );
    }

    #[test]
    fn structural_errors_include_unreachable_code() {
        let mut nodes = [node(&[], &[0], &[]), node(&[2], &[1], &[])];
        assert_eq!(
            solve(&nodes, 1).unwrap_err(),
            Error::InvalidSuccessor {
                pc: 1,
                successor: 2
            }
        );
        nodes[1].next.clear();
        assert_eq!(
            solve(&nodes, 1).unwrap_err(),
            Error::BadSlot { pc: 1, slot: 1 }
        );
        nodes[1].uses.clear();
        nodes[1].defs.push(1);
        assert_eq!(
            solve(&nodes, 1).unwrap_err(),
            Error::BadSlot { pc: 1, slot: 1 }
        );
    }

    #[test]
    fn empty_zero_slots_and_limits() {
        let flow = solve(&[], 2).unwrap();
        assert!(!flow.reachable(0) && !flow.live_in(0, 0));
        let flow = solve(&[node(&[0], &[], &[])], 0).unwrap();
        assert!(flow.reachable(0) && !flow.live_out(0, 0));
        assert_eq!(solve(&[], MAX_SLOTS + 1).unwrap_err(), Error::SizeLimit);
        let mut one = node(&[], &[], &[]);
        one.next.resize(MAX_WORK / MAX_SLOTS, 0);
        assert_eq!(solve(&[one], MAX_SLOTS).unwrap_err(), Error::SizeLimit);
        let mut one = node(&[], &[], &[]);
        one.next.resize(MAX_ENTRIES + 1, 0);
        assert_eq!(solve(&[one], 0).unwrap_err(), Error::SizeLimit);
    }

    #[test]
    fn long_chain_with_backedge() {
        let n = 120_000;
        let mut nodes: Vec<_> = (1..=n).map(|succ| node(&[succ], &[], &[])).collect();
        nodes[0].defs.push(0);
        nodes[n / 2].uses.push(0);
        nodes[n - 1].next[0] = 1;
        let flow = solve(&nodes, 1).unwrap();
        assert!(!flow.live_in(0, 0));
        assert!(flow.live_out(0, 0));
        assert!(flow.reachable(n - 1) && flow.live_out(n - 1, 0));
        nodes[0].defs.clear();
        assert_eq!(
            solve(&nodes, 1).unwrap_err(),
            Error::UninitializedRead { pc: n / 2, slot: 0 }
        );
    }
}
