//! Static storage for array results between Stage and Pack. The initializer
//! and its callees can hold references concurrently, including during cleanup.
use super::Code;
use crate::machine::ARRAY_RECORD;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) enum Location {
    #[default]
    PerFrame,
    Fixed(usize),
}

#[derive(Default)]
pub(super) struct Batches {
    fixed: usize,
    stride: usize,
    pub(super) current: Location,
    references: Vec<(usize, Location)>,
}

impl Batches {
    // Compute a longest weighted path over the component DAG. Acyclic
    // callers cannot be reentered, so each gets a single range after its
    // ancestors. Siblings can overlap. Recursive components use a separate
    // region indexed by physical depth, including nested cleanup arenas.
    pub(super) fn plan(
        &mut self,
        widths: &[usize],
        edges: &[Vec<usize>],
        initializers: usize,
        frames: usize,
    ) -> Vec<Location> {
        let mut start = vec![0; widths.len()];
        let mut locations = vec![Location::PerFrame; widths.len()];
        crate::call_graph::visit_components(edges, |group| {
            let id = group[0];
            let end = if group.len() == 1 && !edges[id].contains(&id) {
                locations[id] = Location::Fixed(start[id]);
                let end = start[id] + widths[id];
                self.fixed = self.fixed.max(end);
                end
            } else {
                // Propagate the highest incoming offset through every
                // member, even if only a different member calls onward.
                let mut end = 0;
                for &i in &group {
                    self.stride = self.stride.max(widths[i]);
                    end = end.max(start[i]);
                }
                end
            };
            for i in group {
                for &target in &edges[i] {
                    start[target] = start[target].max(end);
                }
            }
        });

        // A very wide recursive function may already require the whole
        // original stride. Never add a fixed prefix on top of that budget.
        let (inits, functions) = widths.split_at(initializers);
        let main = inits.iter().copied().max().unwrap_or(0);
        let stride = functions.iter().copied().max().unwrap_or(0);
        if self.bytes(frames) >= main + frames * stride {
            self.fixed = main;
            self.stride = stride;
            locations[..initializers].fill(Location::Fixed(0));
            locations[initializers..].fill(Location::PerFrame);
        }
        locations
    }

    fn bytes(&self, frames: usize) -> usize {
        self.fixed + frames * self.stride
    }
}

impl Code {
    // Frame zero is reserved for module initialization.
    pub(super) fn batch_frames(&self) -> usize {
        let arenas = (self.array_base - self.arena_base) as usize / self.arena_span;
        arenas * (crate::machine::MAX_DEPTH + 1)
    }

    // Place demand-zero scratch after all cells that need 32-bit addresses.
    pub(super) fn reserve_scratch(&mut self, bytes: usize) -> Result<u64, String> {
        let overflow = "JX backend: scratch address overflow";
        let offset = self.arrays.checked_mul(ARRAY_RECORD).ok_or(overflow)?;
        self.arrays = self
            .arrays
            .checked_add(bytes.div_ceil(ARRAY_RECORD))
            .ok_or(overflow)?;
        self.array_base
            .checked_add(offset as u64)
            .ok_or_else(|| overflow.into())
    }

    pub(super) fn finish_batches(&mut self) -> Result<(), String> {
        let base = self.reserve_scratch(self.batches.bytes(self.batch_frames()))?;
        for &(at, location) in &self.batches.references {
            let offset = match location {
                Location::Fixed(offset) => offset,
                Location::PerFrame => self.batches.fixed,
            };
            let address = base
                .checked_add(offset as u64)
                .ok_or("JX backend: batch address overflow")?;
            self.bytes
                .get_mut(at..)
                .and_then(|b| b.get_mut(..8))
                .ok_or("JX backend: invalid batch relocation")?
                .copy_from_slice(&address.to_le_bytes());
        }
        Ok(())
    }

    // R10 points at this invocation's staged words. Recompute after calls
    // and allocation. RDI (array descriptor) and R8 (depth limit) survive.
    pub(super) fn batch_address(&mut self) {
        self.emit(&[0x49, 0xba]); // movabs r10,base
        self.batches
            .references
            .push((self.bytes.len(), self.batches.current));
        self.emit(&[0; 8]);
        if matches!(self.batches.current, Location::Fixed(_)) {
            return;
        }
        debug_assert!(self.arena && self.batches.stride > 0);
        // Select by cleanup arena and explicit ordinary-call depth. Frame
        // widths are variable, so RBP no longer encodes either quantity.
        self.data_address(0, self.arena_base as u32);
        self.emit(&[0x48, 0x05]); // add rax,arena_bytes (first depth cell)
        self.emit(&(self.arena_bytes as u32).to_le_bytes());
        self.emit(&[0x4c, 0x89, 0xc1, 0x48, 0x29, 0xc1]); // rcx=r8-first cell
        self.emit(&[0x48, 0x89, 0xc8, 0x31, 0xd2, 0xb9]); // rax=rcx; xor edx; mov ecx,span
        self.emit(&(self.arena_span as u32).to_le_bytes());
        self.emit(&[0xf7, 0xf1]); // div ecx
        self.emit(&[0x48, 0x69, 0xc0]); // imul rax,rax,MAX_DEPTH+1
        self.emit(&((crate::machine::MAX_DEPTH + 1) as u32).to_le_bytes());
        self.emit(&[0x41, 0x8b, 0x10, 0x48, 0x01, 0xd0]); // edx=[r8]; add rax,rdx
        self.emit(&[0x48, 0x69, 0xc0]); // imul rax,rax,batch_stride
        self.emit(&(self.batches.stride as u32).to_le_bytes());
        self.emit(&[0x49, 0x01, 0xc2]); // add r10,rax
    }
}

#[cfg(test)]
mod tests {
    use super::{Batches, Location::*};

    #[test]
    fn siblings_reuse_the_prefix_and_a_join_follows_the_larger_caller() {
        let mut b = Batches::default();
        let edges = [vec![1, 2], vec![3], vec![3], vec![]];
        let locations = b.plan(&[2, 4, 7, 1], &edges, 1, 1024);
        assert_eq!(locations, [Fixed(0), Fixed(2), Fixed(2), Fixed(9)]);
        assert_eq!(b.bytes(1024), 10);
    }

    #[test]
    fn a_recursive_component_passes_its_highest_incoming_offset_to_all_exits() {
        // Two initializers reach opposite sides of a mutual recursion.
        // The last leaf must not overwrite either initializer.
        let mut b = Batches::default();
        let edges = [vec![2], vec![3], vec![3, 4], vec![2], vec![]];
        let locations = b.plan(&[1, 7, 2, 3, 8], &edges, 2, 1024);
        assert_eq!(
            locations,
            [Fixed(0), Fixed(0), PerFrame, PerFrame, Fixed(7)]
        );
        assert_eq!(b.fixed, 15);
        assert_eq!(b.stride, 3);
        assert_eq!(b.bytes(1024), 15 + 1024 * 3);
    }

    #[test]
    fn widest_recursive_callee_never_grows_the_previous_budget() {
        let mut b = Batches::default();
        let edges = [vec![1], vec![2], vec![2]];
        let locations = b.plan(&[3, 2, 7], &edges, 1, 1024);
        assert_eq!(locations, [Fixed(0), PerFrame, PerFrame]);
        assert_eq!(b.fixed, 3);
        assert_eq!(b.bytes(1024), 3 + 1024 * 7);
    }
}
