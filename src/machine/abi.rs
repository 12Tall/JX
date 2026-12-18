//! Internal JX calls. The target supplies register order, the width of a
//! transfer slot and two independent byte budgets. No host pointer sizes.
use super::ir::Kind;

#[derive(Clone, Copy)]
pub(super) struct Convention {
    pub registers: &'static [u8],
    // Allocatable integer locals that a call may overwrite. Dedicated
    // scratch and result registers are never candidates for local homes.
    pub volatile_locals: &'static [u8],
    pub frame_limit: u32,
    pub float_alignment: u32,
    pub transfer_width: u32,
    pub transfer_limit: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CallLayout {
    pub masks: usize,
    pub parameter_bytes: u32,
    pub transfer_bytes: u32,
}

pub(super) fn mask_bit(index: usize) -> (usize, u32) {
    let bits = u32::BITS as usize;
    (index / bits, 1 << (index % bits))
}

impl Convention {
    // Frame homes grow down from an aligned base. Their end offsets are
    // positive distances from that base, not offsets in the transfer area.
    pub fn frame_end(self, used: u32, kind: Kind) -> Option<u32> {
        let (width, alignment) = if kind.wide() {
            (8, self.float_alignment)
        } else {
            (4, 4)
        };
        let end = used
            .checked_add(width)?
            .checked_next_multiple_of(alignment)?;
        (end <= self.frame_limit).then_some(end)
    }

    // The receiver, if present, is already the first argument. A lowered
    // signature includes explicit mask words and has no optional slots.
    pub fn layout(self, args: &[Kind], required: usize) -> Option<CallLayout> {
        if required > args.len()
            || !self.float_alignment.is_power_of_two()
            || !self.transfer_width.is_power_of_two()
            || self.transfer_width < 4
        {
            return None;
        }
        // One value per carrier. A target needing a split f64 or i64 must supply
        // another convention, never truncate it to fit a narrow carrier.
        if self.transfer_width < 8 && args.iter().any(|k| k.wide()) {
            return None;
        }
        let masks = if required == args.len() {
            0
        } else {
            args.len().div_ceil(u32::BITS as usize)
        };
        let parameter_bytes = args
            .iter()
            .copied()
            .chain(std::iter::repeat_n(Kind::Int, masks))
            .try_fold(0, |used, kind| self.frame_end(used, kind))?;
        let transfer_bytes = self.transfer_bytes(args.len().checked_add(masks)?)?;
        Some(CallLayout {
            masks,
            parameter_bytes,
            transfer_bytes,
        })
    }

    pub fn transfer_bytes(self, count: usize) -> Option<u32> {
        let slots = count.saturating_sub(self.registers.len());
        let bytes = u32::try_from(slots)
            .ok()?
            .checked_mul(self.transfer_width)?;
        (bytes <= self.transfer_limit).then_some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::{
        ir::Function,
        x64::{INTERNAL, JIT_ENTRY},
    };
    use Kind::{Float, Int};

    #[test]
    fn mask_words_consume_homes_and_transfer_space_once() {
        for (len, masks) in [(31, 1), (32, 1), (33, 2), (3971, 125), (3972, 125)] {
            let mut params = vec![Int; len];
            let plan = INTERNAL.layout(&params, 0).unwrap();
            assert_eq!(plan.masks, masks);
            params.resize(len + masks, Int);
            let lowered = INTERNAL.layout(&params, params.len()).unwrap();
            assert_eq!(lowered.masks, 0);
            assert_eq!(plan.parameter_bytes, lowered.parameter_bytes);
            assert_eq!(plan.transfer_bytes, lowered.transfer_bytes);
        }
        assert_eq!(mask_bit(31), (0, 1 << 31));
        assert_eq!(mask_bit(32), (1, 1));
        assert_eq!(INTERNAL.transfer_bytes(6), Some(0));
        assert_eq!(INTERNAL.transfer_bytes(7), Some(8));
        assert_eq!(INTERNAL.transfer_bytes(4097), Some(32_728));
        assert_eq!(JIT_ENTRY.transfer_bytes(5), None);
    }

    #[test]
    fn parameter_bytes_use_target_homes_not_the_jit_suffix() {
        for (kind, count, default_bytes) in [(Int, 16384, 67584), (Float, 8192, 66560)] {
            let mut f = Function {
                params: count,
                slots: vec![kind; count],
                ..Function::default()
            };
            assert_eq!(f.verify_for(INTERNAL).unwrap().parameter_bytes, 65536);
            assert_eq!(
                INTERNAL
                    .layout(&f.slots, count - 1)
                    .unwrap()
                    .parameter_bytes,
                default_bytes
            );
            f.slots.push(Int);
            f.params += 1;
            assert_eq!(f.verify_for(INTERNAL).unwrap().parameter_bytes, 65540);
        }
        let args = [Int, Float, Int];
        let aligned = Convention {
            float_alignment: 8,
            ..INTERNAL
        };
        assert_eq!(INTERNAL.layout(&args, 3).unwrap().parameter_bytes, 16);
        assert_eq!(aligned.layout(&args, 3).unwrap().parameter_bytes, 20);
    }

    #[test]
    fn simulated_32_bit_carriers_check_budgets_independently() {
        let small = Convention {
            registers: &[1, 2],
            volatile_locals: &[],
            frame_limit: 16,
            transfer_width: 4,
            transfer_limit: 8,
            float_alignment: 4,
        };
        let plan = small.layout(&[Int; 3], 1).unwrap();
        assert_eq!(
            plan,
            CallLayout {
                masks: 1,
                parameter_bytes: 16,
                transfer_bytes: 8
            }
        );
        for target in [
            Convention {
                frame_limit: 15,
                ..small
            },
            Convention {
                transfer_limit: 7,
                ..small
            },
        ] {
            assert!(target.layout(&[Int; 3], 1).is_none());
        }
        assert!(small.layout(&[Int, Int, Float], 3).is_none());
        assert!(small.layout(&[Int; 2], 3).is_none());
        assert_eq!(small.transfer_bytes(usize::MAX), None);
        assert_eq!(small.frame_end(u32::MAX - 2, Int), None);
    }
}
