//! x86-64. Scalar stack homes hold 4 bytes, or 8 for f64 and i64.
//! SysV integer arguments; RAX contains a low 32-bit result or an error index
//! in its high half. Wide values use RDX for the full payload on success. Only
//! caller-saved registers and a saved RBP are used by JIT. An ELF with
//! owned records or dynamic text also reserves R12 for its private free list.
use super::abi::Convention;
use super::ir::{Candidate, Function, Kind, Op, Program, Slot, Write};
use crate::lexer::Pos;
use std::collections::HashMap;
mod array;
mod batches;
mod builtin;
mod cleanup;
mod compare;
mod display;
mod float;
mod graph;
mod inline;
mod json;
mod kernel;
mod layout;
mod library;
mod mailbox;
mod object;
mod read_text;
mod resource;
mod runtime;
pub(super) use runtime::Runtime;
mod text;
mod text_heap;
mod text_ops;
mod windows;
mod worker;
pub(super) use layout::Frame;
use layout::Home;

// Sign, 19 digits, one separator, rounded to the stack alignment.
const INTEGER_BUFFER: u8 = 32;

// The VM entry matches the first four SysV integer registers. R8 and R9
// carry arena bounds. Only internal ELF calls can also use R10/R11 and
// the transfer area. Neither convention describes an external C function.
pub(super) const INTERNAL: Convention = Convention {
    registers: &[7, 6, 2, 1, 10, 11],
    volatile_locals: &[8, 9, 10, 11],
    frame_limit: super::STANDALONE_FRAME_LIMIT,
    float_alignment: 4,
    transfer_width: 8,
    transfer_limit: i32::MAX as u32,
};
pub(super) const JIT_ENTRY: Convention = Convention {
    registers: &[7, 6, 2, 1],
    frame_limit: super::STRIDE as u32,
    transfer_limit: 0,
    ..INTERNAL
};

// Low nibble shared by SETcc and Jcc. Flipping bit zero inverts the test.
fn comparison(op: &str) -> Option<u8> {
    Some(match op {
        "==" => 4,
        "!=" => 5,
        "<" => 12,
        "<=" => 14,
        ">" => 15,
        ">=" => 13,
        _ => return None,
    })
}

#[derive(Default)]
pub(super) struct Code {
    pub bytes: Vec<u8>,
    #[cfg(feature = "c-abi-probe")]
    pub(super) probe_calls: Vec<(usize, super::link::Symbol)>,
    pub errors: Vec<(Pos, std::borrow::Cow<'static, str>)>,
    pub(super) error_functions: Vec<usize>,
    homes: Vec<Home>,
    arena: bool,
    stride: i32,
    arena_bytes: usize,
    arena_span: usize,
    variable_frames: bool,
    frame_bytes: HashMap<usize, i32>,
    calls: Vec<(usize, usize)>,
    prints: Vec<usize>,
    unsigned_prints: Vec<usize>,
    decimal_calls: Vec<usize>,
    elementary_calls: Vec<usize>,
    text_prints: Vec<usize>,
    record_prints: Vec<usize>,
    box_kinds: Vec<Kind>,
    boxed_u64: bool, // some dynamic value holds a u64
    comparisons: Vec<usize>,
    json_writers: Vec<usize>,
    json_readers: Vec<usize>,
    library: library::Services,
    json_layouts: Vec<(usize, Kind, Kind)>,
    json_errors: HashMap<usize, u32>,
    read_text_calls: Vec<usize>,
    process_state: Option<u32>,
    stdout_writes: Vec<usize>,
    pool: text::Pool,
    array_literals: Vec<(usize, Vec<u32>)>,
    text: text_heap::Heap,
    pub(super) arrays: usize,
    pub(super) addressed_arrays: usize,
    windows: Option<windows::Links>,
    arg_buffer: Option<(u32, u32)>,
    string_sink: Option<u32>,
    globals: HashMap<usize, (u32, Kind)>,
    arena_base: u64,
    array_base: u64,
    batches: batches::Batches,
    handlers: Vec<cleanup::Handler>,
    catch_jumps: Vec<(usize, usize)>,
    exceptions: bool,
    error_literals: Vec<(usize, usize)>,
    // Failed checks of the current function: branch to patch, error index.
    // None outside a function body, where nothing would place their code.
    cold: Option<Vec<(usize, usize)>>,
    // Debug builds test the bounds analysis on every program they compile:
    // a check judged redundant is still emitted, under a message no program
    // expects. Per function, the instructions concerned.
    #[cfg(debug_assertions)]
    redundant: HashMap<usize, std::collections::HashSet<usize>>,
    // The bounds check of the current instruction always succeeds.
    proved: bool,
    throws: std::collections::HashSet<usize>,
    secondary: Option<Vec<usize>>,
    grows: Vec<usize>,
    workers: worker::Workers,
    worker_scalar: bool,
}

impl Code {
    fn emit(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }
    fn offset(&mut self, opcode: &[u8]) -> usize {
        self.emit(opcode);
        let at = self.bytes.len();
        self.emit(&[0; 4]);
        at
    }
    fn patch(&mut self, at: usize, target: usize) -> Result<(), String> {
        let end = at.checked_add(4).ok_or("invalid relocation")?;
        if target > self.bytes.len() {
            return Err("invalid branch target".into());
        }
        let delta = i32::try_from(target as i64 - end as i64).map_err(|_| "branch out of range")?;
        self.bytes
            .get_mut(at..end)
            .ok_or("invalid relocation")?
            .copy_from_slice(&delta.to_le_bytes());
        Ok(())
    }
    fn here(&mut self, at: usize) -> Result<(), String> {
        self.patch(at, self.bytes.len())
    }
    fn slot(&mut self, opcode: u8, reg: u8, slot: Slot) {
        match self.homes[slot.0] {
            Home::Register(r) => self.emit(&[0x41, opcode, 0xc0 | (reg << 3) | r]),
            Home::Eax => debug_assert_eq!(reg, 0),
            Home::Double(disp) => {
                self.emit(&[0x48, opcode, 0x85 | (reg << 3)]);
                self.emit(&disp.to_le_bytes());
            }
            Home::Stack(disp) => self.stack_word(opcode, reg, disp),
            Home::Unassigned
            | Home::Literal(_)
            | Home::Inline { .. }
            | Home::Flags(_)
            | Home::Batch => {
                unreachable!("no physical slot")
            }
        }
    }
    fn stack_word(&mut self, opcode: u8, reg: u8, disp: i32) {
        if let Ok(byte) = i8::try_from(disp) {
            self.emit(&[opcode, 0x45 | (reg << 3), byte as u8]);
        } else {
            self.emit(&[opcode, 0x85 | (reg << 3)]);
            self.emit(&disp.to_le_bytes());
        }
    }
    // REX.R selects R8D..R11D in the ModRM reg field. No scratch
    // register is needed, so RAX and the wide return in RDX stay intact.
    fn transfer_locals(&mut self, saves: &[layout::Spill], pc: usize, dst: Slot, opcode: u8) {
        for spill in saves {
            if spill.live_across(pc, dst) {
                self.emit(&[0x44]);
                self.stack_word(opcode, spill.reg, spill.disp);
            }
        }
    }
    fn load(&mut self, reg: u8, slot: Slot) {
        let immediate = match self.homes[slot.0] {
            Home::Literal(n) => n,
            Home::Inline { first, .. } => i32::from(first),
            _ => return self.slot(0x8b, reg, slot),
        };
        self.emit(&[0xb8 + reg]);
        self.emit(&immediate.to_le_bytes());
    }
    fn save(&mut self, reg: u8, slot: Slot) {
        self.slot(0x89, reg, slot);
    }
    // EAX contains either a borrowed load or a transferred result.
    fn save_result(&mut self, op: &Op) {
        match op.effects().output {
            Some(Write::Borrowed(slot)) => self.save_borrowed(slot),
            Some(Write::Value(slot)) => self.save_owned(slot),
            _ => unreachable!("instruction without a value result"),
        }
    }
    fn ret(&mut self) {
        // In an arena RBP points into data, not at the saved host frame.
        self.emit(&[if self.arena { 0x5d } else { 0xc9 }, 0xc3]);
    }
    fn guard(&mut self, success: u8, pos: Pos, message: impl Into<std::borrow::Cow<'static, str>>) {
        if self.secondary.is_some() {
            // The primary error is already on the stack. A failing deferred
            // builtin skips to its epilogue instead of leaving this frame.
            let at = self.offset(&[0x0f, (success ^ 1) + 0x10]);
            if let Some(jumps) = &mut self.secondary {
                jumps.push(at);
            }
            return;
        }
        if self.worker_scalar {
            let status = match message.into().as_ref() {
                "i32 overflow" => 3,
                "remainder by zero" => 4,
                _ => unreachable!("unsupported worker arithmetic fault"),
            };
            self.emit(&[success, 12, 0x48, 0xb8, 0, 0, 0, 0, status, 0, 0, 0]);
            self.ret();
            return;
        }
        self.errors.push((pos, message.into()));
        self.emit(&[success, 10 + self.failure_len()]); // jcc ok
        self.fail(self.errors.len());
    }
    // Leave the frame with error `id`, one-based.
    fn fail(&mut self, id: usize) {
        self.emit(&[0x48, 0xb8]); // movabs rax,error<<32
        // In programs with handlers, the low half of a failure owns
        // the message. Patch pool offsets after linking all callees.
        if self.exceptions {
            self.error_literals.push((self.bytes.len(), id - 1));
        }
        self.emit(&((id as u64) << 32).to_le_bytes());
        self.failure();
    }
    // A guard on a hot path: arithmetic and array bounds. Success falls
    // through; the failure code goes after the function body. An open
    // cleanup scope, a deferred builtin and a worker keep their own exits.
    fn check(&mut self, success: u8, pos: Pos, message: &'static str) {
        if !self.handlers.is_empty() || self.secondary.is_some() || self.worker_scalar {
            return self.guard(success, pos, message);
        }
        let Some(mut cold) = self.cold.take() else {
            return self.guard(success, pos, message);
        };
        self.errors.push((pos, message.into()));
        let at = self.offset(&[0x0f, (success ^ 1) + 0x10]); // jcc failure
        cold.push((at, self.errors.len()));
        self.cold = Some(cold);
    }
    fn place_failures(&mut self, reachable: bool) -> Result<(), String> {
        let cold = self.cold.take().unwrap_or_default();
        let over = (reachable && !cold.is_empty()).then(|| self.offset(&[0xe9]));
        for (at, id) in cold {
            self.here(at)?;
            self.fail(id);
        }
        over.map_or(Ok(()), |at| self.here(at))
    }
    // Signed remainder truncates toward zero. Bias negative inputs before
    // masking, then undo the bias. Only a positive divisor is eligible.
    fn remainder_mask(&mut self, divisor: i32) -> bool {
        if divisor <= 0 || !(divisor as u32).is_power_of_two() {
            return false;
        }
        if divisor == 1 {
            self.emit(&[0x31, 0xc0]);
            return true;
        }
        if divisor == 2 {
            // Negation preserves parity. Give the low bit the dividend's sign.
            self.emit(&[0x99, 0x83, 0xe0, 1, 0x31, 0xd0, 0x29, 0xd0]);
            return true;
        }
        let mask = divisor - 1;
        self.emit(&[0x99]); // cdq
        if let Ok(byte) = i8::try_from(mask) {
            self.emit(&[0x83, 0xe2, byte as u8, 0x01, 0xd0, 0x83, 0xe0, byte as u8]);
        } else {
            self.emit(&[0x81, 0xe2]);
            self.emit(&mask.to_le_bytes());
            self.emit(&[0x01, 0xd0, 0x25]);
            self.emit(&mask.to_le_bytes());
        }
        self.emit(&[0x29, 0xd0]); // sub eax,edx
        true
    }
    // RAX holds an i32, i64 or f64 bits; leave its exact u64 value.
    fn cast_to_unsigned(&mut self, pos: Pos, from: Kind) -> Result<(), String> {
        const EXPECTED: &str = crate::value::U64_EXPECTED;
        match from {
            Kind::Int | Kind::Long => {
                if from == Kind::Int {
                    self.emit(&[0x48, 0x63, 0xc0]); // movsxd rax,eax
                }
                self.emit(&[0x48, 0x85, 0xc0]);
                self.guard(0x79, pos, EXPECTED); // jns
            }
            Kind::Float => {
                // Below 2^63 (or NaN) take the signed path, which rejects
                // fractions, NaN and negatives. Above it, every double is an
                // integer: subtract 2^63, convert, and set the top bit again.
                self.emit(&[0x48, 0xb9]);
                self.emit(&0x43e0_0000_0000_0000_u64.to_le_bytes()); // 2^63
                self.emit(&[0x66, 0x48, 0x0f, 0x6e, 0xc9]); // movq xmm1,rcx
                self.emit(&[0x66, 0x48, 0x0f, 0x6e, 0xc0]); // movq xmm0,rax
                self.emit(&[0x66, 0x0f, 0x2e, 0xc1]); // ucomisd xmm0,xmm1
                let big = self.offset(&[0x0f, 0x83]); // jae
                self.narrow(pos, Kind::Long, EXPECTED);
                self.emit(&[0x48, 0x85, 0xc0]);
                self.guard(0x79, pos, EXPECTED); // jns (keeps -0.0 as 0)
                let done = self.offset(&[0xe9]);
                self.here(big)?;
                self.emit(&[0xf2, 0x0f, 0x5c, 0xc1]); // subsd xmm0,xmm1
                self.emit(&[0x66, 0x48, 0x0f, 0x7e, 0xc0]); // movq rax,xmm0
                self.narrow(pos, Kind::Long, EXPECTED);
                self.emit(&[0x48, 0x0f, 0xba, 0xf8, 63]); // btc rax,63
                self.here(done)?;
            }
            _ => return Err("invalid IR u64 conversion".into()),
        }
        Ok(())
    }
    // RAX holds a u64; leave it as an in-range i32, i64 or rounded f64.
    fn cast_from_unsigned(&mut self, pos: Pos, to: Kind) {
        match to {
            Kind::Int => {
                self.emit(&[0xb9, 0xff, 0xff, 0xff, 0x7f, 0x48, 0x39, 0xc8]); // cmp rax,i32::MAX
                self.guard(0x76, pos, "expected an in-range i32 integer"); // jbe
            }
            Kind::Long => {
                self.emit(&[0x48, 0x85, 0xc0]);
                self.guard(0x79, pos, "expected an in-range i64 integer"); // jns
            }
            _ => {
                // Round to nearest like `as f64`: halve with a sticky low bit
                // above i64::MAX, convert, then double.
                self.emit(&[0x48, 0x85, 0xc0, 0x78, 7]); // test rax,rax; js big
                self.emit(&[0xf2, 0x48, 0x0f, 0x2a, 0xc0, 0xeb, 21]); // cvtsi2sd; jmp done
                self.emit(&[0x48, 0x89, 0xc1, 0x48, 0xd1, 0xe9]); // mov rcx,rax; shr rcx,1
                self.emit(&[0x83, 0xe0, 1, 0x48, 0x09, 0xc1]); // and eax,1; or rcx,rax
                self.emit(&[0xf2, 0x48, 0x0f, 0x2a, 0xc1, 0xf2, 0x0f, 0x58, 0xc0]); // cvtsi2sd; addsd
                self.emit(&[0x66, 0x48, 0x0f, 0x7e, 0xc0]); // done: movq rax,xmm0
            }
        }
    }
    fn arithmetic(&mut self, op: &str, pos: Pos) -> Result<(), String> {
        self.integer_binary(op, pos, Kind::Int)
    }
    // RAX = left, RCX = right, both u64. RDX is scratch for MUL and DIV.
    // The carry flag reports unsigned overflow and underflow.
    fn unsigned_binary(&mut self, op: &str, pos: Pos) -> Result<(), String> {
        match op {
            "+" => {
                self.emit(&[0x48, 0x01, 0xc8]);
                self.check(0x73, pos, "u64 overflow"); // jnc
            }
            "-" => {
                self.emit(&[0x48, 0x29, 0xc8]);
                self.check(0x73, pos, "u64 underflow"); // jnc
            }
            "*" => {
                self.emit(&[0x48, 0xf7, 0xe1]); // mul rcx: RDX:RAX
                self.check(0x71, pos, "u64 overflow"); // jno: RDX is zero
            }
            "&" => self.emit(&[0x48, 0x21, 0xc8]),
            "|" => self.emit(&[0x48, 0x09, 0xc8]),
            "^" => self.emit(&[0x48, 0x31, 0xc8]),
            "<<" | ">>" | ">>>" => {
                self.emit(&[0x48, 0x83, 0xf9, 64]); // cmp rcx,64
                self.check(0x72, pos, "shift count must be in 0..63"); // jb
                // Both right shifts fill with zeros: there is no sign bit.
                let shift = if op == "<<" { 0xe0 } else { 0xe8 };
                self.emit(&[0x48, 0xd3, shift]);
            }
            "%" => {
                self.emit(&[0x48, 0x85, 0xc9]); // test rcx,rcx
                self.check(0x75, pos, "remainder by zero");
                self.emit(&[0x31, 0xd2, 0x48, 0xf7, 0xf1, 0x48, 0x89, 0xd0]); // div rcx; mov rax,rdx
            }
            "min" | "max" => {
                self.emit(&[0x48, 0x39, 0xc8]); // cmp rax,rcx
                // cmova for min, cmovb for max
                self.emit(&[0x48, 0x0f, if op == "min" { 0x47 } else { 0x42 }, 0xc1]);
            }
            _ => {
                let cc = match op {
                    "==" => 4,
                    "!=" => 5,
                    "<" => 2,
                    "<=" => 6,
                    ">" => 7,
                    ">=" => 3,
                    _ => return Err("invalid u64 operation".into()),
                };
                self.emit(&[0x48, 0x39, 0xc8, 0x0f, 0x90 | cc, 0xc0, 0x0f, 0xb6, 0xc0]);
            }
        }
        Ok(())
    }
    fn integer_binary(&mut self, op: &str, pos: Pos, kind: Kind) -> Result<(), String> {
        if kind == Kind::ULong {
            return self.unsigned_binary(op, pos);
        }
        // RAX = left, RCX = right. RDX is scratch for signed division.
        // REX.W applies to the instruction immediately following it.
        let long = kind == Kind::Long;
        if long {
            self.emit(&[0x48]);
        }
        match op {
            "+" | "-" | "*" => {
                match op {
                    "+" => self.emit(&[0x01, 0xc8]),
                    "-" => self.emit(&[0x29, 0xc8]),
                    _ => self.emit(&[0x0f, 0xaf, 0xc1]),
                }
                self.check(
                    0x71,
                    pos,
                    if long { "i64 overflow" } else { "i32 overflow" },
                ); // jno
            }
            "#range_index" => {
                self.emit(&[0x29, 0xc8]);
                self.check(0x71, pos, "iteration index exceeds i32");
            }
            "&" => self.emit(&[0x21, 0xc8]),
            "|" => self.emit(&[0x09, 0xc8]),
            "^" => self.emit(&[0x31, 0xc8]),
            "<<" | ">>" | ">>>" => {
                // Reject negative counts too, before the CPU masks CL.
                self.emit(&[0x83, 0xf9, if long { 64 } else { 32 }]);
                self.check(
                    0x72,
                    pos,
                    if long {
                        "shift count must be in 0..63"
                    } else {
                        "shift count must be in 0..31"
                    },
                ); // jb
                let shift = match op {
                    "<<" => 0xe0,
                    ">>" => 0xf8,
                    _ => 0xe8,
                };
                if long {
                    self.emit(&[0x48]);
                }
                self.emit(&[0xd3, shift]);
            }
            "%" if long => {
                self.emit(&[0x85, 0xc9]); // test rcx,rcx
                self.check(0x75, pos, "remainder by zero");
                // i64::MIN % -1 is zero. Skip IDIV for every -1 divisor.
                self.emit(&[0x31, 0xd2, 0x48, 0x83, 0xf9, 0xff]); // xor edx,edx; cmp rcx,-1
                self.emit(&[0x74, 5, 0x48, 0x99, 0x48, 0xf7, 0xf9]); // je done; cqo; idiv rcx
                self.emit(&[0x48, 0x89, 0xd0]); // mov rax,rdx
            }
            "%" => {
                // Neither hardware division exception may escape the JX frame.
                self.emit(&[0x85, 0xc9]); // test ecx,ecx
                self.check(0x75, pos, "remainder by zero");
                self.emit(&[0x83, 0xf9, 0xff]); // cmp ecx,-1
                let safe = self.offset(&[0x0f, 0x85]);
                self.emit(&[0x3d, 0, 0, 0, 0x80]); // cmp eax,INT_MIN
                self.check(0x75, pos, "i32 overflow");
                self.here(safe)?;
                self.emit(&[0x99, 0xf7, 0xf9, 0x89, 0xd0]); // cdq; idiv ecx; mov eax,edx
            }
            "min" | "max" => {
                self.emit(&[0x39, 0xc8]); // cmp rax,rcx
                if long {
                    self.emit(&[0x48]);
                }
                self.emit(&[0x0f, if op == "min" { 0x4f } else { 0x4c }, 0xc1]);
            }
            _ => {
                let cc = comparison(op).ok_or("invalid scalar comparison")?;
                self.emit(&[0x39, 0xc8, 0x0f, 0x90 | cc, 0xc0, 0x0f, 0xb6, 0xc0]);
            }
        }
        Ok(())
    }
    fn transfer_base(&self, count: usize) -> Result<u32, String> {
        let bytes = INTERNAL
            .transfer_bytes(count)
            .ok_or("argument displacement overflow")?;
        self.arg_buffer
            .filter(|&(_, capacity)| bytes <= capacity)
            .map(|(base, _)| base)
            .ok_or_else(|| "missing or undersized argument transfer area".into())
    }
    fn arg_slot(&mut self, opcode: u8, index: usize) {
        // transfer_base checked the complete span against signed disp32.
        let disp = (index as u32 * INTERNAL.transfer_width) as i32;
        if let Ok(byte) = i8::try_from(disp) {
            self.emit(&[0x48, opcode, 0x47, byte as u8]);
        } else {
            self.emit(&[0x48, opcode, 0x87]);
            self.emit(&disp.to_le_bytes());
        }
    }
    fn load_args(&mut self, args: &[Slot]) -> Result<(), String> {
        if args.len() > INTERNAL.registers.len() {
            let base = self.transfer_base(args.len())?;
            self.data_address(7, base);
            for (i, &arg) in args.iter().skip(INTERNAL.registers.len()).enumerate() {
                self.load(0, arg);
                self.arg_slot(0x89, i); // mov [rdi + i*8], rax
            }
        }
        for (&arg, reg) in args.iter().zip(INTERNAL.registers.iter().copied()) {
            if reg < 8 {
                self.load(reg, arg);
            } else {
                self.load(0, arg);
                self.emit(&[0x49, 0x89, 0xc0 | (reg & 7)]); // mov r10/r11,rax
            }
        }
        Ok(())
    }
    fn check_depth(&mut self, pos: Pos, callee: Option<usize>) {
        if !self.arena {
            return;
        }
        if self.variable_frames {
            self.emit(&[0x41, 0x81, 0x38]); // cmp dword [r8],MAX_DEPTH
            self.emit(&(super::MAX_DEPTH as u32).to_le_bytes());
            self.guard(0x72, pos, "call depth exceeded");
            if let Some(target) = callee {
                let bytes = self.frame_bytes[&target];
                self.emit(&[0x48, 0x8d, 0x85]); // lea rax,[rbp+callee frame]
                self.emit(&bytes.to_le_bytes());
                self.emit(&[0x4c, 0x39, 0xc0]); // cmp rax,r8
                self.guard(0x76, pos, "call depth exceeded");
            }
        } else {
            self.emit(&[0x4c, 0x39, 0xc5]); // cmp rbp,r8
            self.guard(0x72, pos, "call depth exceeded");
        }
    }
    fn check_tail_space(&mut self, pos: Pos, current: usize, target: usize) {
        if !self.variable_frames {
            return;
        }
        let current = current.next_multiple_of(16) as i32;
        let target = self.frame_bytes[&target];
        self.emit(&[0x48, 0x8d, 0x85]); // lea rax,[rbp-current+target]
        self.emit(&(target - current).to_le_bytes());
        self.emit(&[0x4c, 0x39, 0xc0]); // cmp rax,r8
        self.guard(0x76, pos, "call depth exceeded");
    }
    fn enter_call(&mut self) {
        if self.arena && self.variable_frames {
            self.emit(&[0x41, 0xff, 0x00]); // inc dword [r8]
        }
    }
    fn leave_call(&mut self) {
        if self.arena && self.variable_frames {
            self.emit(&[0x41, 0xff, 0x08]); // dec dword [r8]
        }
    }
    // A module cell owns its current value for the lifetime of the program.
    // Byte 8 is a separate initialized flag: zero is a valid value.
    fn global(
        &mut self,
        id: usize,
        kind: Kind,
        name: Option<&str>,
        pos: Pos,
    ) -> Result<(), String> {
        let addr = if let Some(&(addr, ty)) = self.globals.get(&id) {
            if ty != kind {
                return Err("inconsistent IR global type".into());
            }
            addr
        } else {
            let addr = self.reserve_cell()?;
            self.globals.insert(id, (addr, kind));
            addr
        };
        self.data_address(7, addr);
        if let Some(name) = name {
            self.emit(&[0x80, 0x7f, 8, 0]);
            self.guard(
                0x75,
                pos,
                format!("cannot access '{name}' before initialization"),
            );
        }
        Ok(())
    }
    fn function(
        &mut self,
        f: &Function,
        frame: Frame,
        leaves: &HashMap<usize, inline::Leaf>,
    ) -> Result<(), String> {
        if let [(_, Op::Route(arms))] = f.ops.as_slice() {
            // Tail branch without a prologue: the caller already owns the
            // depth check, return address and argument references. The set of
            // tags is closed and verified by the module linker.
            if self.windows.is_some() {
                self.data_address(0, self.array_base as u32);
                self.emit(&[0x8b, 0x04, 0x38]); // eax = layout at [arena+rdi]
            } else {
                self.emit(&[0x89, 0xf8, 0xf7, 0xd8]); // eax = -edi
            }
            for (i, (layout, target)) in arms.iter().enumerate() {
                let at = if i + 1 == arms.len() {
                    self.offset(&[0xe9])
                } else {
                    if self.windows.is_some() {
                        self.emit(&[0x3d]);
                        self.emit(&(layout.0 as u32).to_le_bytes());
                    } else {
                        self.emit(&[0x81, 0x78, 8]);
                        self.emit(&(!(layout.0 as u32)).to_le_bytes());
                    }
                    self.offset(&[0x0f, 0x84])
                };
                self.calls.push((at, *target));
            }
            return Ok(());
        }
        self.homes = frame.homes;
        self.emit(&[0xf3, 0x0f, 0x1e, 0xfa, 0x55]); // endbr64; push rbp
        if self.arena {
            // R8 = exclusive data limit, R9 = incoming frame base. No
            // dynamic stack allocation: host stack cost is 16 bytes/call.
            let bytes = if self.variable_frames {
                frame.bytes.next_multiple_of(16) as i32
            } else {
                self.stride
            };
            self.emit(&[0x49, 0x8d, 0xa9]); // lea rbp,[r9 + frame bytes]
            self.emit(&bytes.to_le_bytes());
        } else {
            self.emit(&[0x48, 0x89, 0xe5, 0x48, 0x81, 0xec]);
            self.emit(&(frame.bytes.next_multiple_of(16) as u32).to_le_bytes());
        }
        for (i, reg) in INTERNAL
            .registers
            .iter()
            .copied()
            .take(f.params)
            .enumerate()
        {
            let slot = Slot(i, f.slots[i]);
            if reg < 8 {
                self.save(reg, slot);
            } else {
                self.emit(&[0x4c, 0x89, 0xc0 | ((reg & 7) << 3)]); // mov rax,r10/r11
                self.save(0, slot);
            }
        }
        if f.params > INTERNAL.registers.len() {
            let base = self.transfer_base(f.params)?;
            self.data_address(7, base);
            for (i, &kind) in f.slots[..f.params]
                .iter()
                .enumerate()
                .skip(INTERNAL.registers.len())
            {
                self.arg_slot(0x8b, i - INTERNAL.registers.len()); // mov rax, [rdi + j*8]
                self.save(0, Slot(i, kind));
            }
        }
        self.begin_text_frame(f.params, frame.roots);
        let definition = self.workers.function;
        let mut labels = Vec::new();
        let mut jumps = Vec::new();
        self.cold = Some(Vec::new());
        for (index, (pos, op)) in f.ops.iter().enumerate() {
            labels.push(self.bytes.len());
            let errors_before = self.errors.len();
            self.proved = frame.proved.binary_search(&index).is_ok();
            #[cfg(debug_assertions)]
            if let Some(known) = self.redundant.get(&definition) {
                self.proved |= known.contains(&index);
            }
            if self.windows.is_some() && self.windows_aggregate(op, *pos)? {
                debug_assert!(self.errors.len() == errors_before || op.effects().may_fail);
                continue;
            }
            match op {
                Op::Imm(dst, n) => {
                    if matches!(self.homes[dst.0], Home::Literal(_)) {
                        continue;
                    }
                    self.emit(&[0xb8]);
                    self.emit(&n.to_le_bytes());
                    self.save_result(op);
                }
                Op::Float(dst, n) => {
                    self.emit(&[0x48, 0xb8]);
                    self.emit(&n.to_le_bytes());
                    self.save(0, *dst);
                }
                Op::Long(dst, n) => {
                    self.emit(&[0x48, 0xb8]);
                    self.emit(&n.to_le_bytes());
                    self.save(0, *dst);
                }
                Op::Cast(dst, src) => {
                    self.load(0, *src);
                    match (src.1, dst.1) {
                        (Kind::Int, Kind::Long) => self.emit(&[0x48, 0x63, 0xc0]), // movsxd rax,eax
                        (Kind::Long, Kind::Int) => {
                            self.emit(&[0x48, 0x63, 0xc8, 0x48, 0x39, 0xc8]); // movsxd rcx,eax; cmp rax,rcx
                            self.guard(0x74, *pos, "expected an in-range i32 integer");
                        }
                        (Kind::Long, Kind::Float) => self.widen(0, Kind::Long),
                        (Kind::Float, Kind::Long) => {
                            self.narrow(*pos, Kind::Long, "expected an in-range i64 integer")
                        }
                        (from, Kind::ULong) => self.cast_to_unsigned(*pos, from)?,
                        (Kind::ULong, to) => self.cast_from_unsigned(*pos, to),
                        _ => return Err("invalid IR i64 conversion".into()),
                    }
                    self.save(0, *dst);
                }
                Op::Narrow(dst, src) => {
                    self.load(0, *src);
                    self.narrow(*pos, dst.1, "expected an in-range i32 integer");
                    self.save(0, *dst);
                }
                Op::Unsigned(dst, src, width) => {
                    self.load(0, *src);
                    // Compare the full integer before storing its carrier. Sign
                    // extension makes a negative i32 fail even at u32::MAX.
                    match src.1 {
                        Kind::Int => self.emit(&[0x48, 0x63, 0xc0]), // movsxd rax,eax
                        // An unsigned compare checks a u64 against the maximum.
                        Kind::Long | Kind::ULong => (),
                        Kind::Float => self.narrow(*pos, Kind::Long, width.error()),
                        _ => return Err("invalid IR unsigned conversion".into()),
                    }
                    self.emit(&[0xb9]); // mov ecx,max (zero extends to rcx)
                    self.emit(&(width.max() as u32).to_le_bytes());
                    self.emit(&[0x48, 0x39, 0xc8]); // cmp rax,rcx
                    self.guard(0x76, *pos, width.error()); // jbe
                    self.save(0, *dst);
                }
                Op::Widen(dst, src) => {
                    self.load(0, *src);
                    self.widen(0, src.1);
                    self.save(0, *dst);
                }
                Op::Negate(dst, src) => {
                    self.load(0, *src);
                    if src.1 == Kind::Long {
                        self.emit(&[0x48, 0xf7, 0xd8]); // neg rax
                        self.check(0x71, *pos, "i64 overflow");
                    } else if src.1 == Kind::ULong {
                        // Only zero has a u64 negation, itself.
                        self.emit(&[0x48, 0x85, 0xc0]);
                        self.check(0x74, *pos, "u64 underflow");
                    } else {
                        self.emit(&[0x48, 0x0f, 0xba, 0xf8, 63]); // btc rax,63 (preserve signed zero)
                    }
                    self.save(0, *dst);
                }
                Op::Text(_, text) => {
                    let offset = self.pool.intern(text)?;
                    self.emit(&[0xb8]);
                    self.emit(&offset.to_le_bytes());
                    self.save_result(op);
                }
                Op::Builtin(dst, b, args) => self.builtin(*dst, *b, args, *pos)?,
                Op::Group(fast) => self.enter_group(*fast, *pos),
                Op::Kernel(dst, k) => self.kernel(*dst, k, *pos)?,
                Op::Omitted(dst) => self.clear_root(*dst),
                Op::Stringify(dst, src) => self.stringify(*dst, *src, *pos)?,
                Op::JsonParse(dst, src, array, binding) => {
                    self.json_parse(*dst, *src, *array, *pos, *binding)?
                }
                Op::JsonGet(dst, base, key) => self.json_get(*dst, *base, *key, *pos)?,
                Op::JsonSet(base, key, value) => {
                    self.object_set(*base, object::Key::Computed(*key), *value, *pos)?
                }
                Op::JsonStringify(dst, src) => self.json_stringify(*dst, *src, *pos)?,
                Op::Slice(dst, src, start, end) => self.slice(*dst, *src, *start, *end, *pos)?,
                Op::Find(dst, src, needle) => self.find_text(*dst, *src, *needle)?,
                Op::ByteLength(dst, src) => {
                    self.load(7, *src);
                    self.text_address();
                    self.emit(&[0x8b, 0x06]); // eax = byte count
                    self.save(0, *dst);
                }
                Op::Length(dst, src) if src.1 == Kind::Text => self.length(*dst, *src),
                Op::Length(dst, src) => self.array_length(*dst, *src),
                Op::Global(dst, id, name) => {
                    self.global(*id, dst.1, Some(name), *pos)?;
                    if dst.1.wide() {
                        self.emit(&[0x48]);
                    }
                    self.emit(&[0x8b, 0x07]);
                    self.save_result(op);
                }
                Op::SetGlobal(id, value, name) => {
                    self.global(*id, value.1, name.as_deref(), *pos)?;
                    self.load(0, *value);
                    if name.is_none() {
                        self.emit(&[0xc6, 0x47, 8, 1]);
                    }
                    if self.text.managed && value.1.managed() {
                        self.retain_text();
                        self.emit(&[0x87, 0x07]);
                        self.release_text();
                    } else {
                        if value.1.wide() {
                            self.emit(&[0x48]);
                        }
                        self.emit(&[0x89, 0x07]);
                    }
                }
                Op::Route(_) => return Err("invalid mixed IR route".into()),
                Op::Object(dst) => self.new_object(*dst, *pos),
                Op::ObjectRest(dst, base, keys) => {
                    self.copy_properties(*dst, *base, Some(keys), *pos)?
                }
                Op::ObjectSpread(dst, base) => self.copy_properties(*dst, *base, None, *pos)?,

                Op::BoxValue(dst, value) => self.box_value(*dst, *value, *pos)?,
                Op::Unbox(dst, value) => self.unbox(*dst, *value, *pos)?,
                Op::Is(dst, value, ty) => self.is_kind(*dst, *value, *ty)?,
                Op::Get(dst, base, key) => self.object_get(*dst, *base, key)?,
                Op::Has(dst, base, key) => self.object_has(*dst, *base, *key)?,
                Op::Set(base, key, value) => {
                    self.object_set(*base, object::Key::Name(key), *value, *pos)?
                }
                Op::Record(dst, values) => {
                    let Kind::Record(id) = dst.1 else {
                        return Err("invalid IR record".into());
                    };
                    self.emit(&[0xb9]);
                    let bytes: u32 = values.iter().map(|v| if v.1.wide() { 8 } else { 4 }).sum();
                    self.emit(&(8 + bytes).to_le_bytes());
                    self.alloc_text();
                    self.emit(&[0x85, 0xc0]);
                    self.guard(0x75, *pos, "record allocation failed");
                    self.emit(&[0xc7, 0x40, 8]);
                    let tag = !(i32::try_from(id.0).map_err(|_| "invalid record layout")? as u32);
                    if tag <= object::LAST_BOX {
                        return Err("invalid record layout".into());
                    }
                    self.emit(&tag.to_le_bytes());
                    self.emit(&[0x48, 0xc7, 0x40, 12, 0, 0, 0, 0]); // graph links
                    self.emit(&[0x89, 0xc2]); // edx = parent
                    let mut children = Vec::new();
                    let mut offset = 20u32;
                    for value in values {
                        self.load(0, *value);
                        if value.1.managed() {
                            self.retain_text();
                            children.push(offset);
                        }
                        if value.1.wide() {
                            self.emit(&[0x48]);
                        }
                        self.emit(&[0x89, 0x82]);
                        self.emit(&offset.to_le_bytes());
                        offset += if value.1.wide() { 8 } else { 4 };
                    }
                    if !children.is_empty() {
                        self.text.children.insert(tag, children);
                    }
                    self.emit(&[0x89, 0xd0, 0xf7, 0xd8]); // tag the low address
                    self.save_result(op);
                }
                Op::Field(dst, base, i) => {
                    self.load(0, *base);
                    self.emit(&[0xf7, 0xd8]);
                    if dst.1.wide() {
                        self.emit(&[0x48]);
                    }
                    self.emit(&[0x8b, 0x80]);
                    self.emit(&(20 + 4 * *i as u32).to_le_bytes());
                    self.save_result(op);
                }
                Op::SetField(base, i, value) => {
                    self.check_edge(
                        *base,
                        *value,
                        *pos,
                        "property assignment would create a cycle",
                    );
                    self.load(2, *base);
                    self.load(0, *value);
                    let managed = self.text.managed && value.1.managed();
                    if managed {
                        self.retain_text();
                    }
                    self.emit(&[0xf7, 0xda]);
                    if value.1.wide() {
                        self.emit(&[0x48]);
                    }
                    self.emit(&[if managed { 0x87 } else { 0x89 }, 0x82]);
                    self.emit(&(20 + 4 * *i as u32).to_le_bytes());
                    if managed {
                        self.release_text();
                    }
                }
                Op::Fixed(dst, values) => self.fixed(*dst, values)?,
                Op::Stage(batch, values) => {
                    self.stage_array(*batch, values);
                    if op.effects().owns_batch() {
                        self.register_action(
                            *pos,
                            true,
                            cleanup::Action::ReleaseBatch(*batch),
                            &[],
                        );
                    }
                }
                Op::Pack(dst, values) => self.array_new(*dst, values, *pos)?,
                Op::Index(_, base, index) => {
                    self.array_index(*base, *index, *pos);
                    self.save_result(op);
                }
                Op::ConstrainArray(base) => self.constrain_array(*base)?,
                Op::Constrained(dst, base) => self.constrained(*dst, *base),
                Op::CheckStore(base, index, value) => {
                    self.check_store(*base, *index, *value, *pos)?
                }
                Op::Store(base, index, value) => self.array_store(*base, *index, *value, *pos)?,
                Op::Push(dst, base, value) => self.array_push(*dst, *base, *value, *pos)?,
                Op::Pop(_, base) => {
                    self.array_pop(*base, *pos);
                    self.save_result(op);
                }
                Op::FixedSpread(dst, src) => {
                    // The fresh descriptor keeps its original allocation tag
                    // so the graph walk still frees its separate data buffer.
                    let n = dst.1.fixed_len().unwrap();
                    let n = u32::try_from(n).map_err(|_| "array length exceeds u32")?;
                    self.load(0, *src);
                    self.emit(&[0xf7, 0xd8, 0x81, 0x78, 32]); // cmp [descriptor + length], n
                    self.emit(&n.to_le_bytes());
                    self.guard(0x74, *pos, format!("expected array of length {n}"));
                    self.load(0, *src);
                    self.save_result(op);
                }
                Op::View(_, arg) | Op::Copy(_, arg) => {
                    self.load(0, *arg);
                    self.save_result(op);
                }
                Op::Binary(dst, op, a, b) if a.1 == Kind::Variant => {
                    self.variant_equal(*dst, *a, *b, *op == "!=", *pos)?;
                }
                Op::Binary(dst, op, a, b) if a.1 == Kind::Text && self.text.managed => {
                    self.text_binary(*dst, op, *a, *b, *pos)?;
                }
                Op::Binary(dst, op, l, r) => {
                    self.load(0, *l);
                    if *op == "%"
                        && l.1 == Kind::Int
                        && let Home::Literal(divisor) = self.homes[r.0]
                        && self.remainder_mask(divisor)
                    {
                        self.save(0, *dst);
                        continue;
                    }
                    self.load(1, *r);
                    if l.1 == Kind::Float {
                        self.float_binary(op)?;
                        self.save(0, *dst);
                    } else if matches!(self.homes[dst.0], Home::Flags(_)) {
                        self.emit(&[0x39, 0xc8]); // cmp eax,ecx
                    } else {
                        self.integer_binary(op, *pos, l.1)?;
                        self.save(0, *dst);
                    }
                }
                Op::Unless(test, to) => {
                    let inverse = if let Home::Flags(cc) = self.homes[test.0] {
                        cc ^ 1
                    } else {
                        self.load(0, *test);
                        self.emit(&[0x85, 0xc0]);
                        4 // equal to zero
                    };
                    jumps.push((self.offset(&[0x0f, 0x80 | inverse]), *to));
                }
                Op::Protect(to) => {
                    self.group_boundary(true);
                    self.register_action(*pos, true, cleanup::Action::Catch(*to), &[])
                }
                Op::Caught(dst) => {
                    self.group_boundary(false);
                    self.save_owned(*dst)
                }
                Op::Throw(src) => {
                    self.load(0, *src);
                    if self.text.managed {
                        self.retain_text();
                    }
                    self.raise(*pos);
                }
                Op::Jump(to) => jumps.push((self.offset(&[0xe9]), *to)),
                Op::Require(test, message) => {
                    self.load(0, *test);
                    self.emit(&[0x85, 0xc0]);
                    self.guard(0x75, *pos, message.to_string());
                }
                Op::Source(module) => {
                    self.error_functions
                        .resize(self.errors.len(), self.workers.function);
                    self.workers.function = module.unwrap_or(definition);
                }
                Op::CheckDepth => self.check_depth(*pos, None),
                Op::Call(_, callee, args) | Op::TailView(_, _, callee, args) => {
                    let dst = match op {
                        Op::Call(dst, ..) => dst,
                        _ => &None,
                    };
                    if let Some(dst) = dst {
                        self.check_depth(*pos, Some(*callee));
                        // Preserve the original depth failure even when the
                        // callee needs neither a new frame nor argument moves.
                        if let Some(leaf) = leaves.get(callee) {
                            self.emit_leaf(leaf, *callee, args)?;
                            self.save_result(op);
                            continue;
                        }
                        self.transfer_locals(&frame.spills, index + 1, *dst, 0x89);
                        self.ordinary_args(args)?;
                    } else {
                        self.check_tail_space(*pos, frame.bytes, *callee);
                        self.retain_args(args);
                        // Keep arguments live while dropping the old frame, then
                        // reload their still-intact slots into incoming registers.
                        self.release_frame();
                        self.load_args(args)?;
                    }
                    let Some(dst) = dst else {
                        if !self.arena {
                            return Err("tail transfer without frame arena".into());
                        }
                        let bytes = if self.variable_frames {
                            frame.bytes.next_multiple_of(16) as i32
                        } else {
                            self.stride
                        };
                        self.emit(&[0x4c, 0x8d, 0x8d]); // lea r9,[rbp - frame bytes]
                        self.emit(&(-bytes).to_le_bytes());
                        self.emit(&[0x5d]); // restore caller RBP, retain return address
                        let at = self.offset(&[0xe9]);
                        self.calls.push((at, *callee));
                        continue;
                    };
                    if self.arena {
                        self.emit(&[0x49, 0x89, 0xe9]); // mov r9,rbp
                    }
                    self.enter_call();
                    let at = self.offset(&[0xe8]);
                    self.calls.push((at, *callee));
                    self.leave_call();
                    self.propagate();
                    self.transfer_locals(&frame.spills, index + 1, *dst, 0x8b);
                    if dst.1.wide() {
                        self.save(2, *dst);
                    } else {
                        self.save_result(op);
                    }
                }
                Op::Return(src) => {
                    if src.1.wide() {
                        self.load(2, *src);
                        self.emit(&[0x31, 0xc0]);
                    } else {
                        self.load(0, *src);
                        if self.text.managed && src.1.managed() {
                            self.retain_text();
                        }
                    }
                    self.frame_exit();
                }
                Op::Defer {
                    on_error,
                    target,
                    args,
                } => self.register(*pos, *on_error, *target, args),
                Op::Drop(s) => self.register_action(*pos, false, cleanup::Action::Drop(*s), &[]),
                Op::Temporary(s) => {
                    self.register_action(*pos, false, cleanup::Action::Temporary(*s), &[])
                }
                Op::DeferBuiltin(dst, b, args, on_error) => {
                    self.register_action(*pos, *on_error, cleanup::Action::Builtin(*dst, *b), args)
                }
                Op::Leave { count, end } => self.leave(*count, *end)?,
                Op::Print(values) => self.print_values(*pos, values, false)?,
            }
            // Emitting a guard without an IR exceptional edge would let
            // later analyses discard values needed during unwinding.
            debug_assert!(self.errors.len() == errors_before || op.effects().may_fail);
        }
        if !self.handlers.is_empty() {
            return Err("unterminated cleanup scope".into());
        }
        let ends = matches!(
            f.ops.last(),
            Some((_, Op::Return(_) | Op::Throw(_) | Op::Jump(_)))
        );
        self.place_failures(!ends)?;
        labels.push(self.bytes.len());
        self.emit(&[0x31, 0xc0]); // successful initializer
        self.finish_frame()?;
        jumps.append(&mut self.catch_jumps);
        for (at, target) in jumps {
            self.patch(at, *labels.get(target).ok_or("invalid IR branch")?)?;
        }
        Ok(())
    }
    fn link<'a>(
        &mut self,
        functions: impl Iterator<Item = (usize, &'a Function)> + Clone,
        frames: Vec<Frame>,
        initializers: usize,
    ) -> Result<(), String> {
        let targets = functions.clone().collect::<HashMap<_, _>>();
        let mut entries = HashMap::new();
        if targets.len() != frames.len() {
            return Err("inconsistent function layouts".into());
        }
        self.frame_bytes = functions
            .clone()
            .zip(&frames)
            .map(|((id, _), frame)| {
                i32::try_from(frame.bytes.next_multiple_of(16))
                    .map(|bytes| (id, bytes))
                    .map_err(|_| "JX backend: frame displacement overflow")
            })
            .collect::<Result<_, _>>()?;
        // Only standalone programs have staged arrays and dense function
        // ids. Build edges while checking every linked call, including
        // dispatch, tail transfers and deferred calls.
        let staged = self.array_base != 0 && functions.clone().any(|(_, f)| f.batch_count() != 0);
        // The JIT entry is first even when its original module id is sparse.
        // All AOT initializers are entered by the image startup code.
        let mut single = HashMap::new();
        for (id, _) in functions.clone().take(initializers.max(1)) {
            single.insert(id, false);
        }
        let mut edges = Vec::new();
        let mut widths = Vec::new();
        for (id, f) in functions.clone() {
            let mut calls = Vec::new();
            f.verify_calls(&targets, |target, op| {
                // Count all edges before deduplication. A second reference
                // or even one tail, deferred or dispatch edge needs an entry.
                single
                    .entry(target)
                    .and_modify(|possible| *possible = false)
                    .or_insert(matches!(op, Op::Call(Some(_), ..)));
                if staged {
                    calls.push(target);
                }
            })?;
            if staged {
                if id != widths.len() {
                    return Err("invalid standalone function order".into());
                }
                calls.sort_unstable();
                calls.dedup();
                edges.push(calls);
                widths.push(f.batch_count() * super::ir::BATCH * 4);
            }
        }
        let leaves = single
            .into_iter()
            .filter(|&(_, unique)| unique)
            .filter_map(|(id, _)| inline::Leaf::plan(targets[&id]).map(|leaf| (id, leaf)))
            .collect::<HashMap<_, _>>();
        let locations = if staged {
            self.batches
                .plan(&widths, &edges, initializers, self.batch_frames())
        } else {
            Vec::new()
        };
        for ((id, f), frame) in functions.zip(frames) {
            if leaves.contains_key(&id) {
                continue;
            }
            if entries.insert(id, self.bytes.len()).is_some() {
                return Err("duplicate IR function".into());
            }
            if staged {
                self.batches.current = locations[id];
            }
            self.workers.function = id;
            self.function(f, frame, &leaves)?;
            self.error_functions.resize(self.errors.len(), id);
        }
        for (at, target) in std::mem::take(&mut self.calls) {
            self.patch(at, *entries.get(&target).ok_or("unknown function")?)?;
        }
        Ok(())
    }
    pub fn jit(candidate: &Candidate) -> Result<Self, String> {
        if candidate
            .group
            .iter()
            .any(|(_, f)| f.ops.iter().any(|(_, op)| op.allocates()))
        {
            return Err("heap allocation requires standalone storage".into());
        }
        let mut code = Self {
            arena: candidate.group[0].1.has_calls(),
            stride: super::STRIDE,
            arena_bytes: super::ARENA_BYTES,
            ..Self::default()
        };
        let frames = candidate
            .group
            .iter()
            .map(|(_, f)| Frame::jit(f, code.arena))
            .collect::<Result<_, _>>()?;
        code.link(
            candidate.group.iter().map(|(id, f)| (*id, f.as_ref())),
            frames,
            0,
        )?;
        if !code.elementary_calls.is_empty()
            || !code.decimal_calls.is_empty()
            || !code.prints.is_empty()
            || !code.unsigned_prints.is_empty()
            || !code.text_prints.is_empty()
            || !code.record_prints.is_empty()
            || code.arrays != 0
            || !code.grows.is_empty()
        {
            return Err("impure JIT group".into());
        }
        code.finish_pool()?;
        Ok(code)
    }
    fn print_int(&mut self, unsigned: bool) -> Result<(), String> {
        // Build decimal digits backwards in a local buffer so calling
        // stdout_write never clobbers the digits.
        let sep = INTEGER_BUFFER - 1;
        self.emit(&[0x48, 0x83, 0xec, INTEGER_BUFFER]);
        self.emit(&[0x40, 0x88, 0x74, 0x24, sep]); // mov [rsp+sep],sil
        self.emit(&[0x48, 0x8d, 0x74, 0x24, sep]); // lea rsi,[rsp+sep]
        self.decimal_digits(unsigned)?;
        self.emit(&[0x48, 0x8d, 0x54, 0x24, INTEGER_BUFFER, 0x48, 0x29, 0xf2]); // rdx=end-rsi
        self.emit(&[0x80, 0x7c, 0x24, sep, 0, 0x75, 3, 0x48, 0xff, 0xca]); // omit NUL separator
        self.call_stdout_write();
        self.emit(&[0x48, 0x83, 0xc4, INTEGER_BUFFER, 0xc3]);
        Ok(())
    }
    pub(super) fn call_stdout_write(&mut self) {
        let at = self.offset(&[0xe8]);
        self.stdout_writes.push(at);
    }
    fn emit_stdout_write(&mut self) -> Result<(), String> {
        for at in std::mem::take(&mut self.stdout_writes) {
            self.here(at)?;
        }
        if let Some(sink) = self.string_sink {
            self.emit(&[0x41, 0xba]); // mov r10d, sink (zero-extends to r10)
            self.emit(&sink.to_le_bytes());
            self.emit(&[0x41, 0x8b, 0x42, 16, 0x85, 0xc0]); // mov eax,[r10+16]; test eax,eax
            let capture = self.offset(&[0x0f, 0x85]);
            self.emit(&[0xbf, 1, 0, 0, 0]); // stdout
            let failed = self.write_all()?;
            self.here(failed)?;
            self.emit(&[0xc3]);

            self.here(capture)?;
            self.emit(&[0x83, 0xf8, 1]); // cmp eax,1
            let copy = self.offset(&[0x0f, 0x85]);

            // Mode 1: measure UTF-8 byte count and Unicode scalar count.
            self.emit(&[0x41, 0x8b, 0x42, 8, 0x48, 0x01, 0xd0]); // eax=[r10+8]; add rax,rdx
            self.emit(&[0x48, 0x3d]); // cmp rax, i32::MAX - 12
            self.emit(&((i32::MAX - 12) as u32).to_le_bytes());
            let overflow = self.offset(&[0x0f, 0x87]);
            self.emit(&[0x41, 0x89, 0x42, 8]); // [r10+8] = eax
            self.emit(&[0x89, 0xd1, 0x41, 0x8b, 0x42, 12, 0x85, 0xc9]); // ecx=edx; eax=[r10+12]
            let counted = self.offset(&[0x0f, 0x84]);
            let next = self.bytes.len();
            self.emit(&[
                0x40, 0x8a, 0x3e, 0x40, 0x80, 0xe7, 0xc0, 0x40, 0x80, 0xff, 0x80,
            ]); // mov dil,[rsi]; and dil,0xc0; cmp dil,0x80
            self.emit(&[0x74, 2, 0xff, 0xc0]); // je +2; inc eax
            self.emit(&[0x48, 0xff, 0xc6, 0xff, 0xc9]); // inc rsi; dec ecx
            let more = self.offset(&[0x0f, 0x85]);
            self.patch(more, next)?;
            self.here(counted)?;
            self.emit(&[0x41, 0x89, 0x42, 12, 0xb8, 1, 0, 0, 0, 0xc3]);

            self.here(overflow)?;
            self.emit(&[0xb8, 0xff, 0xff, 0xff, 0xff, 0xc3]);

            // Mode 2: copy chunk into pre-allocated string payload.
            self.here(copy)?;
            self.emit(&[0x49, 0x8b, 0x3a, 0x48, 0x89, 0xd1, 0xf3, 0xa4]); // rdi=[r10]; rcx=rdx; rep movsb
            self.emit(&[0x49, 0x89, 0x3a, 0xb8, 1, 0, 0, 0, 0xc3]); // [r10]=rdi; mov eax,1; ret
            return Ok(());
        }
        self.emit(&[0xbf, 1, 0, 0, 0]); // stdout
        let failed = self.write_all()?;
        self.here(failed)?;
        self.emit(&[0xc3]);
        Ok(())
    }
    // RDI holds an i64, or a u64 when `unsigned`: all 64 bits are magnitude.
    fn decimal_digits(&mut self, unsigned: bool) -> Result<(), String> {
        if unsigned {
            self.emit(&[0x48, 0x89, 0xf8]); // mov rax,rdi
        } else {
            // Negating i64::MIN gives its exact unsigned magnitude for DIV.
            self.emit(&[
                0x48, 0x89, 0xf8, 0x48, 0x85, 0xff, 0x79, 3, 0x48, 0xf7, 0xd8,
            ]);
        }
        self.emit(&[0xb9, 10, 0, 0, 0]);
        let digit = self.bytes.len();
        self.emit(&[0x31, 0xd2, 0x48, 0xf7, 0xf1, 0x80, 0xc2, 48]); // xor edx,edx; div rcx; add dl,'0'
        self.emit(&[0x48, 0xff, 0xce, 0x88, 0x16, 0x48, 0x85, 0xc0]);
        let again = self.offset(&[0x0f, 0x85]);
        self.patch(again, digit)?;
        if !unsigned {
            self.emit(&[0x48, 0x85, 0xff, 0x79, 6, 0x48, 0xff, 0xce, 0xc6, 0x06, 45]); // negative sign
        }
        Ok(())
    }
    // EAX retains either the positive final write count or Linux -errno.
    // The caller restores its own stack before forwarding the failure.
    fn write_all(&mut self) -> Result<usize, String> {
        if self.windows.is_some() {
            return Ok(self.call_windows_write());
        }
        let retry = self.bytes.len();
        self.emit(&[0xb8, 1, 0, 0, 0, 0x0f, 0x05]); // Linux write
        self.emit(&[0x48, 0x83, 0xf8, 0xfc]); // EINTR
        let interrupted = self.offset(&[0x0f, 0x84]);
        self.patch(interrupted, retry)?;
        self.emit(&[0x48, 0x85, 0xc0]);
        let failed = self.offset(&[0x0f, 0x8e]); // jle
        self.emit(&[0x48, 0x01, 0xc6, 0x48, 0x29, 0xc2]); // consume written prefix
        let more = self.offset(&[0x0f, 0x85]);
        self.patch(more, retry)?;
        Ok(failed)
    }
    fn exit(&mut self, status: u8) {
        if self.windows.is_some() {
            return self.windows_exit(status);
        }
        self.emit(&[0xbf, status, 0, 0, 0, 0xb8, 60, 0, 0, 0, 0x0f, 0x05]);
    }
    pub fn program(
        program: &Program<'_>,
        frames: Vec<Frame>,
        header: Option<&str>,
        area: super::target::FrameArea,
        runtime: &Runtime,
        needs: runtime::Needs,
    ) -> Result<Self, String> {
        let mut c = Self {
            windows: runtime.windows.then(windows::Links::default),
            arena: area.enabled,
            arena_base: area.base,
            arena_bytes: area.arena_bytes,
            arena_span: area.arena_span,
            variable_frames: true,
            array_base: area.cells,
            ..Self::default()
        };
        if runtime.windows && super::aggregate::required(program) {
            // Reserve the beginning of .bss after the call frames, before
            // module cells or the wide argument transfer area are assigned.
            c.arrays = super::aggregate::BYTES as usize / super::ARRAY_RECORD;
            c.addressed_arrays = c.arrays;
            c.data_address(6, c.array_base as u32);
            c.emit(&[0xc7, 0x06, 4, 0, 0, 0]); // first free byte offset
        }
        if needs.screen {
            c.screen_state()?;
        }
        if needs.process_state {
            // Snapshot the kernel's initial stack before any generated calls.
            // The remaining zero-initialized words hold exit status and the
            // flag for a partial line written by writeStderr.
            let state = c.reserve_cell()?;
            c.process_state = Some(state);
            c.data_address(0, state);
            c.emit(&[0x48, 0x89, 0x20]); // [rax] = rsp
        }
        c.boxed_u64 = program
            .functions
            .iter()
            .flat_map(|f| &f.ops)
            .any(|(_, op)| matches!(op, Op::BoxValue(_, value) if value.1 == Kind::ULong));
        c.exceptions = program.functions.iter().any(|f| {
            f.ops
                .iter()
                .any(|(_, op)| matches!(op, Op::Protect(_) | Op::Throw(_)))
        });
        c.text.managed = needs.managed || (needs.workers && c.exceptions);
        if c.text.managed {
            c.emit(&[0x45, 0x31, 0xe4]); // xor r12d,r12d
            for (i, f) in program.functions.iter().enumerate() {
                if f.result.is_some_and(Kind::managed) {
                    c.text.returns.insert(i);
                }
            }
        }
        if needs.workers {
            c.worker_state(&program.sources, header.is_some() && !c.exceptions)?;
        }
        // A single active JX execution context owns the area. Arguments
        // remain in frame homes through evaluation, cleanup and retention.
        // Only the final move uses this area; the callee consumes it before
        // evaluating defaults or making another call. Workers cannot enter
        // this calling convention. Reentrant targets need per-context storage.
        let transfer = frames.iter().map(|f| f.transfer_bytes).max().unwrap_or(0);
        if transfer != 0 {
            let base = c.reserve_cell()?;
            for _ in 1..(transfer as usize).div_ceil(super::ARRAY_RECORD) {
                c.reserve_cell()?;
            }
            c.arg_buffer = Some((base, transfer));
        }
        if program.functions.iter().flat_map(|f| &f.ops).any(
            |(_, op)| matches!(op, Op::Stringify(_, src) if src.1.array() || src.1.record_graph()),
        ) {
            let sink = c.reserve_cell()?;
            c.reserve_cell()?;
            c.string_sink = Some(sink);
        }
        let mut errors = Vec::new();
        for init in 0..program.initializers {
            if area.enabled {
                // Reload both registers: the previous initializer can clobber R9.
                c.data_address(9, area.base as u32);
                c.data_address(8, (area.base + area.arena_bytes as u64) as u32);
            }
            let at = c.offset(&[0xe8]);
            c.calls.push((at, init));
            if c.exceptions {
                c.emit(&[0x41, 0x89, 0xc5]);
            } // preserve message in r13d
            c.emit(&[0x48, 0xc1, 0xe8, 32]); // error ID, zero on success
            errors.push(c.offset(&[0x0f, 0x85]));
        }
        c.restore_screen();
        if let Some(state) = c.process_state {
            c.data_address(0, state);
            c.emit(&[0x8b, 0x78, 8, 0xb8, 60, 0, 0, 0, 0x0f, 0x05]); // exit([rax+8])
        } else {
            c.exit(0);
        }
        #[cfg(debug_assertions)]
        {
            let shrinks = super::ir::bounds::shrinks(&program.functions);
            for (id, f) in program.functions.iter().enumerate() {
                let sites = super::ir::bounds::analyze(f, &shrinks);
                let sites = sites.into_iter().filter(|(_, v)| v.redundant());
                c.redundant.insert(id, sites.map(|(pc, _)| pc).collect());
            }
        }
        c.link(
            program.functions.iter().enumerate(),
            frames,
            program.initializers,
        )?;
        for (at, id) in std::mem::take(&mut c.error_literals) {
            let offset = c.pool.intern(&c.errors[id].1)?;
            c.bytes[at..at + 4].copy_from_slice(&offset.to_le_bytes());
        }
        let writer = if c.throws.is_empty() {
            None
        } else {
            Some(c.exception_writer(
                header.is_some(),
                Runtime::helper(runtime.exception, "exception output")?,
            ))
        };
        c.emit_read_text(runtime)?;
        c.emit_json_layouts(program)?;
        c.emit_library_layouts()?;
        c.emit_heap()?;
        c.emit_workers(runtime)?;
        c.emit_display(program)?;
        if !c.grows.is_empty() {
            c.grow_arrays()?;
        }
        if !c.prints.is_empty() {
            for at in std::mem::take(&mut c.prints) {
                c.here(at)?;
            }
            c.print_int(false)?;
        }
        if !c.unsigned_prints.is_empty() {
            for at in std::mem::take(&mut c.unsigned_prints) {
                c.here(at)?;
            }
            c.print_int(true)?;
        }
        if !c.text_prints.is_empty() {
            for at in std::mem::take(&mut c.text_prints) {
                c.here(at)?;
            }
            c.print_text()?;
        }
        if !c.elementary_calls.is_empty() {
            for at in std::mem::take(&mut c.elementary_calls) {
                c.here(at)?;
            }
            c.emit(Runtime::helper(runtime.elementary, "elementary math")?);
        }
        c.emit_json_writer(program, runtime)?;
        c.emit_decimal(runtime)?;
        if !c.stdout_writes.is_empty() {
            c.emit_stdout_write()?;
        }
        for at in errors {
            c.here(at)?;
        }
        c.restore_screen();
        if !runtime.write && !c.errors.is_empty() {
            return Err("JX backend: x86_64-linux requires diagnostic output".into());
        }
        let location = |id: usize| {
            let source = program.sources[id];
            if header.is_some() {
                crate::diagnostic::source(Some(source))
            } else {
                format!("{source}:")
            }
        };
        let mut prefix = header.unwrap_or_default().to_owned();
        if program.initializers == 1 {
            prefix.push_str(&location(0));
        }
        if header.is_some()
            && !c.errors.is_empty()
            && let Some(state) = c.process_state
        {
            // Keep engine JSON on its own line after user-supplied stderr.
            c.data_address(1, state);
            c.emit(&[0x80, 0x79, 12, 0]); // cmp byte [rcx+12],0
            let clean = c.offset(&[0x0f, 0x84]);
            c.emit(&[0x50, 0xbf, 2, 0, 0, 0, 0xba, 1, 0, 0, 0]);
            let lf = c.offset(&[0x48, 0x8d, 0x35]);
            let failed = c.write_all()?;
            c.here(failed)?;
            c.emit(&[0x58, 0xeb, 1]); // restore error and skip LF
            c.here(lf)?;
            c.emit(b"\n");
            c.here(clean)?;
        }
        if !c.errors.is_empty() && !prefix.is_empty() {
            // Preserve the error index across write(2). The prefix is shared
            // by all guards and does not require the original source at runtime.
            c.emit(&[0x50, 0xbf, 2, 0, 0, 0, 0xba]); // push rax; stderr
            c.emit(&(prefix.len() as u32).to_le_bytes());
            let text = c.offset(&[0x48, 0x8d, 0x35]);
            let failed = c.write_all()?;
            c.here(failed)?;
            c.emit(&[0x58]); // pop rax
            let skip = c.offset(&[0xe9]);
            c.here(text)?;
            c.emit(prefix.as_bytes());
            c.here(skip)?;
        }
        let mut writes = Vec::new();
        for (i, (pos, reason)) in std::mem::take(&mut c.errors).into_iter().enumerate() {
            let mut message = if program.initializers > 1 {
                location(c.error_functions[i])
            } else {
                String::new()
            };
            if header.is_some() {
                message.push_str(&crate::diagnostic::detail(
                    Some((pos.line, pos.col)),
                    &reason,
                ));
            } else {
                message.push_str(&format!("{pos}: {reason}"));
            }
            message.push('\n');
            c.emit(&[0x3d]);
            c.emit(&((i + 1) as u32).to_le_bytes());
            let next = c.offset(&[0x0f, 0x85]);
            if prefix.is_empty() {
                c.emit(&[0xbf, 2, 0, 0, 0]);
            }
            if c.throws.contains(&i) {
                let (before, after) = message
                    .rsplit_once("#exception")
                    .ok_or("missing exception marker")?;
                c.write_exception(before, writer.unwrap())?;
                message = after.to_owned();
            } else if let Some(address) = c.json_errors.get(&i).copied().or_else(|| {
                c.workers
                    .diagnostics
                    .binary_search(&i)
                    .is_ok()
                    .then(|| c.workers.state.unwrap() + 16)
            }) {
                // Only bounded runtime diagnostic text replaces this
                // field; filenames and the JSON envelope remain pre-escaped.
                let (before, after) = message
                    .rsplit_once(reason.as_ref())
                    .ok_or("missing group diagnostic")?;
                c.emit(&[0xba]);
                c.emit(&(before.len() as u32).to_le_bytes());
                let text = c.offset(&[0x48, 0x8d, 0x35]);
                let failed = c.write_all()?;
                c.here(failed)?;
                let skip = c.offset(&[0xe9]);
                c.here(text)?;
                c.emit(before.as_bytes());
                c.here(skip)?;
                c.emit(&[0xbe]);
                c.emit(&address.to_le_bytes());
                c.emit(&[0x8b, 0x56, 0xfc]);
                let failed = c.write_all()?;
                c.here(failed)?;
                message = after.to_owned();
            }
            c.emit(&[0xba]);
            c.emit(&(message.len() as u32).to_le_bytes());
            let text = c.offset(&[0x48, 0x8d, 0x35]);
            writes.push(c.offset(&[0xe9]));
            c.here(text)?;
            c.emit(message.as_bytes());
            c.here(next)?;
        }
        c.exit(1);
        if !writes.is_empty() {
            for at in writes {
                c.here(at)?;
            }
            let failed = c.write_all()?;
            c.here(failed)?;
            c.exit(1);
        }
        c.emit_comparison(program, runtime)?;
        c.finish_pool()?;
        for (at, words) in std::mem::take(&mut c.array_literals) {
            c.here(at)?;
            for word in words {
                c.emit(&word.to_le_bytes());
            }
        }
        c.finish_batches()?;
        c.finish_windows_write()?;
        Ok(c)
    }
}
