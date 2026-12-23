//! A64 instruction selection. All code and fixup positions are word
//! indices, relative to this image. Only linux.rs emits system calls.
mod aggregate;
mod linux;
mod output;
mod virt;
pub(super) use linux::linux_image;
pub(super) use virt::virt_image;

use super::abi::Convention;
use super::aggregate::{self as storage, Storage};
use super::ir::{Function, Kind, Op, Program, Slot};
use crate::CliError;
use crate::lexer::Pos;
use crate::module::ModuleError;

// Internal calls pass scalar arguments in w0..w7 and return one word in w0.
// x19 points to module cells. w20 counts ordinary calls, excluding initializers.
// Each invocation saves x30, including leaf functions that may call print.
pub(super) const ABI: Convention = Convention {
    registers: &[0, 1, 2, 3, 4, 5, 6, 7],
    volatile_locals: &[], // A64 keeps all locals in memory.
    frame_limit: 2048,
    float_alignment: 8,
    transfer_width: 8,
    transfer_limit: 0,
};

// One 4 KiB area of (value, initialized) word pairs.
const GLOBAL_CELLS: usize = 4096 / 8;

const EQ: u32 = 0;
const NE: u32 = 1;
const LO: u32 = 3;
const VC: u32 = 7;
const GE: u32 = 10;
const LT: u32 = 11;
const GT: u32 = 12;
const LE: u32 = 13;

#[derive(Default)]
struct Code {
    bare: bool,
    modules: Vec<u32>,
    words: Vec<u32>,
    calls: Vec<(usize, usize)>,
    writes: Vec<usize>,
    integers: Vec<usize>,
    errors: Vec<(usize, usize, Pos, String)>,
    source: usize,
}

fn frame_bytes(f: &Function) -> usize {
    (8 + 4 * f.slots.len()).next_multiple_of(16)
}

impl Code {
    fn emit(&mut self, word: u32) {
        self.words.push(word);
    }

    fn imm(&mut self, reg: u32, value: u32) {
        self.emit(0x52800000 | ((value & 0xffff) << 5) | reg); // movz wN,lo
        if value > 0xffff {
            self.emit(0x72a00000 | ((value >> 16) << 5) | reg); // movk wN,hi,lsl 16
        }
    }

    fn branch(&mut self, link: bool) -> usize {
        let at = self.words.len();
        self.emit(if link { 0x94000000 } else { 0x14000000 });
        at
    }

    fn call(&mut self, id: usize, link: bool) {
        let at = self.branch(link);
        self.calls.push((at, id));
    }

    // Conditional branches skip a single B, keeping all long edges imm26.
    fn skip(&mut self, condition: u32) {
        self.emit(0x54000040 | condition); // b.cond .+8
    }

    fn displacement(delta: i64) -> Result<u32, String> {
        if !(-(1 << 25)..1 << 25).contains(&delta) {
            return Err("AArch64: branch out of range".into());
        }
        Ok(delta as u32 & 0x03ff_ffff)
    }

    fn patch(&mut self, at: usize, to: usize) -> Result<(), String> {
        if to > self.words.len() {
            return Err("AArch64: invalid branch target".into());
        }
        let word = self.words.get_mut(at).ok_or("AArch64: missing branch")?;
        if !matches!(*word, 0x14000000 | 0x94000000) {
            return Err("AArch64: invalid branch relocation".into());
        }
        *word |= Self::displacement(to as i64 - at as i64)?;
        Ok(())
    }

    fn here(&mut self, at: usize) -> Result<(), String> {
        self.patch(at, self.words.len())
    }

    fn guard(&mut self, ok: u32, pos: Pos, message: impl Into<String>) {
        self.skip(ok);
        let at = self.branch(false);
        self.errors.push((at, self.source, pos, message.into()));
    }

    fn load(&mut self, reg: u32, slot: Slot) {
        self.emit(0xb94003e0 | ((slot.0 as u32 + 2) << 10) | reg); // ldr wN,[sp,#8+4*i]
    }

    fn save(&mut self, reg: u32, slot: usize) {
        self.emit(0xb90003e0 | ((slot as u32 + 2) << 10) | reg);
    }

    fn math(&mut self, b: crate::stdlib::Builtin, args: &[Slot], pos: Pos) {
        use crate::stdlib::Builtin::*;
        for (reg, &arg) in args.iter().enumerate() {
            self.load(reg as u32, arg);
        }
        match b {
            Min | Max => {
                self.emit(0x6b01001f); // cmp w0,w1
                self.emit(if b == Min { 0x1a81b000 } else { 0x1a81c000 }); // csel lt/gt
            }
            IsEven | IsOdd => {
                self.emit(0x7200001f); // tst w0,1
                self.emit(if b == IsEven { 0x1a9f17e0 } else { 0x1a9f07e0 });
            }
            Abs => {
                self.emit(0x6b0003e1); // negs w1,w0
                self.guard(VC, pos, "i32 overflow");
                self.emit(0x1a80c020); // csel w0,w1,w0,gt
            }
            Clamp => {
                self.emit(0x6b02003f); // cmp w1,w2
                self.guard(LE, pos, "invalid clamp bounds");
                self.emit(0x6b01001f); // cmp w0,w1
                self.emit(0x1a81c000); // csel w0,w0,w1,gt
                self.emit(0x6b02001f); // cmp w0,w2
                self.emit(0x1a82b000); // csel w0,w0,w2,lt
            }
            _ => unreachable!(),
        }
    }

    fn binary(&mut self, op: &str, pos: Pos) -> Result<(), String> {
        match op {
            "+" | "-" | "#range_index" => {
                self.emit(if op == "+" { 0x2b010000 } else { 0x6b010000 }); // adds/subs w0,w0,w1
                self.guard(
                    VC,
                    pos,
                    if op == "#range_index" {
                        "iteration index exceeds i32"
                    } else {
                        "i32 overflow"
                    },
                );
            }
            "*" => {
                self.emit(0x9b217c00); // smull x0,w0,w1
                self.emit(0xeb20c01f); // cmp x0,w0,sxtw
                self.guard(EQ, pos, "i32 overflow");
            }
            "%" => {
                self.emit(0x7100003f); // cmp w1,0
                self.guard(NE, pos, "remainder by zero");
                // INT_MIN % -1 must raise overflow even though SDIV wraps.
                self.emit(0x3100043f); // cmn w1,1
                self.skip(EQ);
                let safe = self.branch(false);
                self.imm(2, i32::MIN as u32);
                self.emit(0x6b02001f); // cmp w0,w2
                self.guard(NE, pos, "i32 overflow");
                self.here(safe)?;
                self.emit(0x1ac10c02); // sdiv w2,w0,w1
                self.emit(0x1b018040); // msub w0,w2,w1,w0
            }
            "&" => self.emit(0x0a010000),
            "|" => self.emit(0x2a010000),
            "^" => self.emit(0x4a010000),
            "<<" | ">>" | ">>>" => {
                self.emit(0x7100803f); // cmp w1,32
                self.guard(LO, pos, "shift count must be in 0..31");
                self.emit(match op {
                    "<<" => 0x1ac12000, // lslv
                    ">>" => 0x1ac12800, // asrv
                    _ => 0x1ac12400,    // lsrv
                });
            }
            _ => {
                let condition = match op {
                    "==" => EQ,
                    "!=" => NE,
                    "<" => LT,
                    "<=" => LE,
                    ">" => GT,
                    ">=" => GE,
                    _ => return Err(format!("unsupported operator '{op}'")),
                };
                self.emit(0x6b01001f); // cmp w0,w1
                self.emit(0x1a9f07e0 | ((condition ^ 1) << 12)); // cset w0,cond
            }
        }
        Ok(())
    }

    fn check_depth(&mut self, pos: Pos) {
        self.emit(0x7100029f | ((super::MAX_DEPTH as u32) << 10)); // cmp w20,limit
        self.guard(LO, pos, "call depth exceeded");
    }

    fn restore(&mut self, frame: u32) {
        self.emit(0xf94003fe); // ldr x30,[sp]
        self.emit(0x910003ff | (frame << 10)); // add sp,sp,frame
    }

    fn global(&mut self, id: usize, name: Option<&str>, pos: Pos) -> Result<u32, String> {
        // Each zeroed cell has a value and a separate initialized flag.
        if id >= GLOBAL_CELLS {
            return Err("module data exceeds 4096 bytes".into());
        }
        let offset = (id as u32) << 11;
        if let Some(name) = name {
            self.emit(0xb9400660 | offset); // ldr w0,[x19,#8*i+4]
            self.emit(0x7100001f);
            self.guard(
                NE,
                pos,
                format!("cannot access '{name}' before initialization"),
            );
        }
        Ok(offset)
    }

    fn function(&mut self, id: usize, f: &Function, pos: &mut Pos) -> Result<(), String> {
        self.source = id;
        let supported = |k: Kind| {
            matches!(k, Kind::Int | Kind::Bool)
                || (!self.bare && (storage::aggregate(k) || k == Kind::Unit))
        };
        if !f.slots.iter().copied().chain(f.result).all(supported) {
            return Err(if self.bare {
                "only i32 and bool values are supported"
            } else {
                "unsupported value type"
            }
            .into());
        }
        if f.params > ABI.registers.len() || f.slots.len() > (ABI.frame_limit as usize - 8) / 4 {
            return Err("scalar frame or argument limit exceeded".into());
        }
        if !self.bare
            && let [(_, Op::Route(arms))] = f.ops.as_slice()
        {
            // Forward the incoming arguments and x30 intact, without a frame.
            self.emit(0xb8604aa9); // ldr w9,[x21,w0,uxtw]
            for (i, (layout, target)) in arms.iter().enumerate() {
                if i + 1 < arms.len() {
                    self.imm(10, layout.0 as u32);
                    self.emit(0x6b0a013f); // cmp w9,w10
                    self.skip(NE);
                }
                self.call(*target, false);
            }
            return Ok(());
        }
        let frame = frame_bytes(f) as u32;
        self.emit(0xd10003ff | (frame << 10)); // sub sp,sp,frame
        self.emit(0xf90003fe); // str x30,[sp]
        for (i, &reg) in ABI.registers[..f.params].iter().enumerate() {
            self.save(reg.into(), i);
        }
        let mut labels = Vec::with_capacity(f.ops.len() + 1);
        let mut jumps = Vec::new();
        let mut cleanup = Vec::new();
        for (location, op) in &f.ops {
            *pos = *location;
            if self.bare {
                self.check_flash()?;
            } else {
                storage::check(op)?;
            }
            labels.push(self.words.len());
            let mut propagate = None;
            match op {
                Op::Source(module) => self.source = module.unwrap_or(id),
                Op::Imm(dst, n) => {
                    self.imm(0, *n as u32);
                    self.save(0, dst.0);
                }
                Op::Copy(dst, src) | Op::View(dst, src) => {
                    self.load(0, *src);
                    self.save(0, dst.0);
                }
                Op::Builtin(dst, b, args) if storage::math(*b) => {
                    self.math(*b, args, *pos);
                    self.save(0, dst.0);
                }
                Op::Builtin(dst, crate::stdlib::Builtin::ProcessId, _) if !self.bare => {
                    self.process_id();
                    self.save(0, dst.0);
                }
                Op::Record(..) | Op::Pack(..) if !self.bare => self.construct(op, *pos)?,
                Op::Field(dst, base, word) => {
                    self.field(*base, *word);
                    self.emit(0xb9400060); // ldr w0,[x3]
                    self.save(0, dst.0);
                }
                Op::SetField(base, word, value) => {
                    self.field(*base, *word);
                    self.load(0, *value);
                    self.emit(0xb9000060); // str w0,[x3]
                }
                Op::Length(dst, base) => {
                    self.address(*base);
                    self.emit(0xb9400060);
                    self.save(0, dst.0);
                }
                Op::Index(dst, base, index) => {
                    self.element(*base, *index, *pos);
                    self.emit(0xb9400060);
                    self.save(0, dst.0);
                }
                Op::Store(base, index, value) => {
                    self.element(*base, *index, *pos);
                    self.load(0, *value);
                    self.emit(0xb9000060);
                }
                Op::Push(dst, base, value) => {
                    self.push_element(*base, *value, *pos)?;
                    self.save(0, dst.0);
                }
                Op::Pop(dst, base) => {
                    self.pop_element(*base, *pos);
                    self.save(0, dst.0);
                }
                Op::Omitted(dst) if !self.bare => self.save(31, dst.0),
                // Linux aggregate offsets remain valid until process exit.
                // Explicit defer operations are still rejected on this target.
                Op::ConstrainArray(_) | Op::Temporary(_) | Op::Drop(_) | Op::Leave { .. }
                    if !self.bare => {}
                Op::Global(dst, index, name) => {
                    let offset = self.global(*index, Some(name), *pos)?;
                    self.emit(0xb9400260 | offset); // ldr w0,[x19,#8*i]
                    self.save(0, dst.0);
                }
                Op::SetGlobal(index, value, name) => {
                    let offset = self.global(*index, name.as_deref(), *pos)?;
                    self.load(0, *value);
                    self.emit(0xb9000260 | offset);
                    self.imm(0, 1);
                    self.emit(0xb9000660 | offset);
                }
                Op::Binary(dst, op, a, b) => {
                    self.load(0, *a);
                    self.load(1, *b);
                    self.binary(op, *pos)?;
                    self.save(0, dst.0);
                }
                Op::Require(test, message) => {
                    self.load(0, *test);
                    self.emit(0x7100001f); // cmp w0,0
                    self.guard(NE, *pos, message.to_string());
                }
                Op::Unless(test, to) => {
                    self.load(0, *test);
                    self.emit(0x7100001f);
                    self.skip(NE);
                    jumps.push((self.branch(false), *to));
                }
                Op::Jump(to) => jumps.push((self.branch(false), *to)),
                Op::CheckDepth => self.check_depth(*pos),
                Op::Call(_, callee, args) | Op::TailView(_, _, callee, args) => {
                    let dst = match op {
                        Op::Call(dst, ..) => *dst,
                        _ => None,
                    };
                    if dst.is_some() {
                        self.check_depth(*pos);
                    }
                    if args.len() > ABI.registers.len() {
                        return Err("argument limit exceeded".into());
                    }
                    for (arg, &reg) in args.iter().zip(ABI.registers) {
                        self.load(reg.into(), *arg);
                    }
                    if let Some(dst) = dst {
                        self.emit(0x11000694); // add w20,w20,1
                        self.call(*callee, true);
                        self.emit(0x51000694); // sub w20,w20,1
                        if self.bare {
                            self.emit(0x710002bf); // cmp w21,0 (first failure)
                            self.skip(EQ);
                            propagate = Some(self.branch(false));
                        }
                        self.save(0, dst.0);
                    } else {
                        self.restore(frame);
                        self.call(*callee, false);
                    }
                }
                Op::Return(value) => {
                    self.load(0, *value);
                    self.restore(frame);
                    self.emit(0xd65f03c0); // ret
                }
                Op::Print(args) => self.print(args, *pos)?,
                Op::Defer {
                    on_error,
                    target: None,
                    args,
                } if self.bare => {
                    // Lowering already snapshots arguments at registration.
                    cleanup.push((*on_error, args.as_slice()));
                }
                Op::Leave { count, end } if self.bare => {
                    let start = cleanup
                        .len()
                        .checked_sub(*count)
                        .ok_or("invalid cleanup suffix")?;
                    for &(error_only, values) in cleanup[start..].iter().rev() {
                        if !error_only {
                            self.print(values, *pos)?;
                        }
                    }
                    if *end {
                        cleanup.truncate(start);
                    }
                }
                Op::Leave { count: 0, .. } => (),
                _ => return Err("unsupported operation in scalar backend".into()),
            }
            if self.bare && (!self.errors.is_empty() || propagate.is_some()) {
                self.unwind(frame, &cleanup, propagate, *pos)?;
            }
        }
        labels.push(self.words.len());
        // Only initializers may reach the end of their instruction stream.
        if f.result.is_none() {
            self.restore(frame);
            self.emit(0xd65f03c0);
        }
        for (at, index) in jumps {
            self.patch(at, *labels.get(index).ok_or("invalid IR jump")?)?;
        }
        Ok(())
    }

    fn functions(&mut self, program: &Program<'_>) -> Result<Vec<usize>, CliError> {
        if self.bare {
            let ids: std::collections::HashMap<_, _> = program.sources[..program.initializers]
                .iter()
                .enumerate()
                .map(|(id, &s)| (s, id as u32 + 1))
                .collect();
            self.modules = program.sources.iter().map(|s| ids[s]).collect();
        }
        let mut entries = Vec::new();
        for (id, f) in program.functions.iter().enumerate() {
            entries.push(self.words.len());
            let target = if self.bare {
                "aarch64-none-virt"
            } else {
                "aarch64-linux"
            };
            let mut pos = f.ops.first().map_or(Pos { line: 1, col: 1 }, |op| op.0);
            self.function(id, f, &mut pos).map_err(|reason| {
                ModuleError::new(
                    program.sources[self.source],
                    pos.error(format!("JX backend: {target}: {reason}")),
                )
            })?;
        }
        for (at, id) in std::mem::take(&mut self.calls) {
            self.patch(at, *entries.get(id).ok_or("AArch64: missing call target")?)?;
        }
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_displacement_is_signed_and_relative_to_the_instruction() {
        assert_eq!(Code::displacement(-(1 << 25)).unwrap(), 0x0200_0000);
        assert_eq!(Code::displacement((1 << 25) - 1).unwrap(), 0x01ff_ffff);
        assert!(Code::displacement(-(1 << 25) - 1).is_err());
        assert!(Code::displacement(1 << 25).is_err());
        let mut code = Code::default();
        let call = code.branch(true);
        let jump = code.branch(false);
        code.patch(call, jump).unwrap();
        code.patch(jump, call).unwrap();
        assert_eq!(code.words, [0x94000001, 0x17ffffff]);
        assert!(code.patch(call, jump).is_err());
        assert!(code.patch(0, 3).is_err());
        assert!(code.patch(2, 0).is_err());
    }

    #[test]
    fn masks_share_the_eight_scalar_argument_registers() {
        assert!(ABI.layout(&[Kind::Int; 8], 8).is_some());
        assert!(ABI.layout(&[Kind::Int; 9], 9).is_none());
        assert!(ABI.layout(&[Kind::Int; 7], 6).is_some());
        assert!(ABI.layout(&[Kind::Int; 8], 7).is_none());
    }
}
