//! Check the finished firmware words against the board, independently of the
//! code that emitted them. The generator uses few instruction forms, so any
//! other access to a device or result register is an error, not a guess.
use super::image::{RESULT, UART};
use std::collections::HashSet;

const RESULT_REG: u32 = 22;
const UART_REG: u32 = 23;

// PL011 registers this firmware may touch.
const DR: u32 = 0x00;
const FR: u32 = 0x18;
const CONTROL: [u32; 4] = [0x24, 0x28, 0x2c, 0x30];

const DSB: u32 = 0xd503_3f9f;
const READ_FR: u32 = 0xb940_1ae9; // ldr w9,[x23,#24]
const FULL: u32 = 0x372f_ffe9; // tbnz w9,#5,.-4 (TXFF)
const EMPTY: u32 = 0x3727_ffe9; // tbnz w9,#4,.-4 (RXFE)

/// Relative target, in words, of a direct branch.
fn target(word: u32) -> Option<i64> {
    let signed = |value: u32, bits: u32| i64::from((value << (32 - bits)) as i32 >> (32 - bits));
    if word & 0x7c00_0000 == 0x1400_0000 {
        Some(signed(word & 0x03ff_ffff, 26)) // b, bl
    } else if word & 0xff00_0010 == 0x5400_0000 || word & 0x7e00_0000 == 0x3400_0000 {
        Some(signed(word >> 5 & 0x7ffff, 19)) // b.cond, cbz, cbnz
    } else if word & 0x7e00_0000 == 0x3600_0000 {
        Some(signed(word >> 5 & 0x3fff, 14)) // tbz, tbnz
    } else {
        None
    }
}

fn leaves(word: u32) -> bool {
    target(word).is_some() || word >> 25 == 0x6b // br, blr, ret
}

/// Does this instruction write one of the fixed base registers?
fn writes(word: u32, reg: u32) -> bool {
    if target(word).is_some() || matches!(word >> 24, 0xd4..=0xd7) {
        return false; // branches and system instructions
    }
    if word & 0x0a00_0000 == 0x0800_0000 {
        let (rt, rn, rt2) = (word & 31, word >> 5 & 31, word >> 10 & 31);
        let pair = word & 0x3a00_0000 == 0x2800_0000;
        let load = word >> 22 & if pair { 1 } else { 3 } != 0;
        // Pre- and post-indexed forms also update the base register.
        let update = if pair {
            word & 0x0080_0000 != 0
        } else {
            word & 0x3b20_0400 == 0x3800_0400
        };
        return load && (rt == reg || pair && rt2 == reg) || update && rn == reg;
    }
    word & 31 == reg
}

pub(super) fn check(words: &[u32]) -> Result<(), String> {
    let error = |at: usize, what: &str| {
        Err(format!(
            "virt: firmware check failed at address {:#x}: {what}",
            at * 4
        ))
    };
    // Literal bytes follow `adr x1,.+8` and a branch over them.
    let mut code = vec![true; words.len()];
    let mut at = 0;
    while at < words.len() {
        if words[at] == 0x1000_0041 {
            let over = words.get(at + 1).copied().filter(|w| w >> 26 == 5);
            let Some(end) = over
                .and_then(target)
                .and_then(|n| usize::try_from(n).ok())
                .map(|n| at + 1 + n)
                .filter(|&end| end > at + 1 && end <= words.len())
            else {
                return error(at, "literal without a branch over it");
            };
            code[at + 2..end].fill(false);
            at = end;
        } else {
            at += 1;
        }
    }
    let mut entered = HashSet::new();
    for (at, &word) in words.iter().enumerate().filter(|&(at, _)| code[at]) {
        if let Some(delta) = target(word) {
            match usize::try_from(at as i64 + delta) {
                Ok(to) if to < words.len() && code[to] => {
                    // The two polling loops are matched as a whole below.
                    if !matches!(word, FULL | EMPTY) {
                        entered.insert(to);
                    }
                }
                _ => return error(at, "branch outside the code"),
            }
        }
    }

    let before = |at: usize, n: usize| {
        let from = at.checked_sub(n)?;
        // No other path may enter between the poll and the access.
        (code[from] && (from + 1..=at).all(|i| code[i] && !entered.contains(&i)))
            .then(|| words[from])
    };
    let mut bases = [0u32; 2];
    let mut published = false;
    for (at, &word) in words.iter().enumerate().filter(|&(at, _)| code[at]) {
        for (base, reg) in bases.iter_mut().zip([RESULT_REG, UART_REG]) {
            if !writes(word, reg) {
                continue;
            }
            let half = word >> 5 & 0xffff;
            *base = match word >> 21 {
                0x294 if *base == 0 => half,                             // movz wN,lo
                0x395 if *base & 0xffff_0000 == 0 => *base | half << 16, // movk wN,hi,lsl 16
                _ => return error(at, "a fixed base register is overwritten"),
            };
        }
        if word == DSB {
            published = false;
        } else if published && leaves(word) {
            return error(at, "no barrier after a status update");
        }
        if word & 0x0a00_0000 != 0x0800_0000 || matches!(word >> 24, 0xd4..=0xd7) {
            continue;
        }
        let base = word >> 5 & 31;
        // Unsigned-offset 32-bit load or store. The offset is scaled, so it
        // is aligned by construction.
        let load = match word >> 22 {
            0x2e4 => Some(false),
            0x2e5 => Some(true),
            _ => None,
        };
        let offset = (word >> 10 & 0xfff) * 4;
        if base == RESULT_REG {
            let pair = word & 0xffc0_0000 == 0x2940_0000; // ldp wA,wB,[x22,#n]
            let end = if pair {
                (word >> 15 & 0x7f) * 4 + 8
            } else {
                offset + 4
            };
            if load.is_none() && !pair || end > 64 {
                return error(at, "invalid access to the result area");
            }
            published |= load == Some(false) && offset == 0 && word & 31 != 31;
        }
        if base != UART_REG {
            continue;
        }
        if bases[1] != UART {
            return error(at, "device access before its address is set");
        }
        let Some(load) = load else {
            return error(at, "device access is not a 32-bit register access");
        };
        match (offset, load) {
            (FR, true) => {}
            (DR, false) => {
                if published {
                    return error(at, "no barrier after a status update");
                }
                // ldr FR; tbnz TXFF; one move or byte load; str DR
                let middle = before(at, 1).unwrap_or(0);
                if before(at, 3) != Some(READ_FR)
                    || before(at, 2) != Some(FULL)
                    || leaves(middle)
                    || middle & 0x0a00_0000 == 0x0800_0000 && middle >> 5 & 31 == UART_REG
                {
                    return error(at, "transmit without waiting for space");
                }
            }
            (DR, true) => {
                if before(at, 2) != Some(READ_FR) || before(at, 1) != Some(EMPTY) {
                    return error(at, "receive without waiting for data");
                }
            }
            (n, false) if CONTROL.contains(&n) => {}
            _ => return error(at, "unexpected device register or direction"),
        }
    }
    if bases != [RESULT, UART] {
        return Err("virt: firmware check failed: wrong device or result address".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::Target;
    use crate::module::{ModuleGraph, tests::Fixture};

    // The text segment of a firmware that uses every kind of output.
    fn firmware() -> Vec<u32> {
        let dir = Fixture::new();
        let path = dir.write(
            "main.jx",
            "import { abs } from \"std.math\"
             let seen: i32 = 0
             fn twice(n: i32): i32 { defer print(n, n > 3); return n * 2 }
             fn main(input: i32, initial: i32, zero: i32): i32 {
                 errdefer print(-7)
                 seen = twice(input) + abs(initial)
                 return seen % zero
             }",
        );
        let mut graph = ModuleGraph::from_file(&path).unwrap();
        crate::inheritance::link_graph(&mut graph).unwrap();
        let elf = Target::VirtAarch64
            .image(&graph, None, false)
            .unwrap_or_else(|e| panic!("{e}"));
        let size = u64::from_le_bytes(elf[64 + 32..64 + 40].try_into().unwrap()) as usize;
        let (words, _) = elf[0x800..0x800 + size].as_chunks::<4>();
        words.iter().map(|w| u32::from_le_bytes(*w)).collect()
    }

    fn find(words: &[u32], word: u32) -> usize {
        words.iter().position(|&w| w == word).unwrap()
    }

    #[test]
    fn every_change_to_a_device_access_is_found() {
        let good = firmware();
        check(&good).unwrap();
        let store = 0xb900_02ea; // str w10,[x23]
        let stores = (0..good.len()).filter(|&i| good[i] == store).count();
        assert!(stores >= 4, "{stores}");
        let nop = 0xd503_201f;
        for i in (0..good.len()).filter(|&i| good[i] == store) {
            for (at, word, expected) in [
                (i, 0x3900_02ea, "not a 32-bit"),          // strb
                (i, 0xf900_02ea, "not a 32-bit"),          // 64-bit str
                (i, 0xb800_46ea, "overwritten"),           // post-indexed
                (i, 0xb900_06ea, "unexpected device"),     // offset 4
                (i, 0xb900_1aea, "unexpected device"),     // store to FR
                (i - 2, nop, "waiting for space"),         // no loop
                (i - 2, EMPTY, "waiting for space"),       // wrong flag
                (i - 3, nop, "waiting for space"),         // stale flags
                (i - 1, 0x1400_0001, "waiting for space"), // branch between
            ] {
                let mut bad = good.clone();
                bad[at] = word;
                let error = check(&bad).unwrap_err();
                assert!(error.contains(expected), "{word:#x} at {at}: {error}");
            }
        }
        let read = find(&good, 0xb940_02e0); // ldr w0,[x23]
        let ready = find(&good, DSB);
        let base = find(&good, 0x5280_0017); // movz w23,#0
        for (at, word, expected) in [
            (read - 1, nop, "waiting for data"),
            (read - 1, FULL, "waiting for data"),
            (read, 0xb940_02f7, "overwritten"), // load into x23
            (ready, nop, "no barrier"),
            (base + 1, 0x72a1_2037, "address"), // one bit off
            (base + 1, nop, "address"),
        ] {
            let mut bad = good.clone();
            bad[at] = word;
            let error = check(&bad).unwrap_err();
            assert!(error.contains(expected), "{word:#x} at {at}: {error}");
        }
        // A jump that skips the wait.
        let send = (0..good.len()).find(|&i| good[i] == store).unwrap();
        let mut bad = good.clone();
        bad.push(0x1400_0000 | (send as i64 - good.len() as i64) as u32 & 0x03ff_ffff);
        assert!(check(&bad).unwrap_err().contains("waiting for space"));
    }

    #[test]
    fn literal_bytes_are_data_but_must_be_skipped() {
        let mut words = firmware();
        let start = find(&words, 0x1000_0041);
        // Bytes that look like a store to the UART mean nothing in a literal.
        words[start + 2] = 0x3900_02ea;
        check(&words).unwrap();
        words[start + 1] = 0xd503_201f;
        assert!(check(&words).unwrap_err().contains("literal"));
    }
}
