//! SSE2 is baseline on x86-64. Use scalar operations, no reassociation or
//! fused rounding. Integer and float arguments occupy the same GP positions.
use super::{Code, Kind, Pos};

// Sign, "0.", up to 323 leading zeroes, 17 digits and one separator.
const DECIMAL_BUFFER: u32 = 352;

impl Code {
    pub(super) fn emit_decimal(&mut self, runtime: &super::Runtime) -> Result<(), String> {
        if !self.decimal_calls.is_empty() {
            for at in std::mem::take(&mut self.decimal_calls) {
                self.here(at)?;
            }
            self.emit(super::Runtime::helper(runtime.decimal, "decimal")?);
        }
        Ok(())
    }

    // RDI holds the full binary64 payload. The caller consumes RSI and RDX
    // and releases the stack buffer before any guard can start unwinding.
    pub(super) fn format_float(&mut self) {
        self.emit(&[0x48, 0x81, 0xec]); // sub rsp, buffer size
        self.emit(&DECIMAL_BUFFER.to_le_bytes());
        self.emit(&[0x48, 0x89, 0xe6]); // mov rsi,rsp
        let at = self.offset(&[0xe8]);
        self.decimal_calls.push(at);
    }

    pub(super) fn finish_float(&mut self) {
        self.emit(&[0x48, 0x81, 0xc4]); // add rsp, buffer size
        self.emit(&DECIMAL_BUFFER.to_le_bytes());
    }

    // Array and record cursors supply a runtime separator in SIL. Preserve
    // it across decimal conversion, which needs RSI for the output buffer.
    pub(super) fn print_float_element(&mut self) {
        self.emit(&[0x56]); // push rsi
        self.format_float();
        self.emit(&[0x8a, 0x8c, 0x24]); // mov cl,[rsp+buffer size]
        self.emit(&DECIMAL_BUFFER.to_le_bytes());
        self.emit(&[0x84, 0xc9, 0x74, 6]); // skip a zero separator for String(...)
        self.emit(&[0x88, 0x0c, 0x16, 0x48, 0xff, 0xc2]); // mov [rsi+rdx],cl; inc rdx
        self.call_stdout_write();
        self.finish_float();
        self.emit(&[0x5e]); // pop rsi, preserving the write status in EAX
    }

    // Convert a signed integer in RAX or RCX to binary64 bits in the same GP
    // register. Explicit conversions and mixed numeric equality share this.
    pub(super) fn widen(&mut self, reg: u8, from: Kind) {
        debug_assert!(reg <= 1);
        self.emit(&[0xf2]);
        if from == Kind::Long {
            self.emit(&[0x48]);
        }
        self.emit(&[0x0f, 0x2a, 0xc0 | reg]); // cvtsi2sd xmm0,r32/r64
        self.emit(&[0x66, 0x48, 0x0f, 0x7e, 0xc0 | reg]); // movq r64,xmm0
    }

    pub(super) fn narrow(&mut self, pos: Pos, to: Kind) {
        // CVTTSD2SI returns INT_MIN for both a valid boundary value and an
        // invalid input. An ordered round trip also rejects fractional values,
        // NaN and infinities without rejecting either sign of zero.
        self.emit(&[0x66, 0x48, 0x0f, 0x6e, 0xc0]); // movq xmm0,rax
        let error = if to == Kind::Long {
            self.emit(&[0xf2, 0x48, 0x0f, 0x2c, 0xc0]); // cvttsd2si rax,xmm0
            self.emit(&[0xf2, 0x48, 0x0f, 0x2a, 0xc8]); // cvtsi2sd xmm1,rax
            "expected an in-range i64 integer"
        } else {
            self.emit(&[0xf2, 0x0f, 0x2c, 0xc0]); // cvttsd2si eax,xmm0
            self.emit(&[0xf2, 0x0f, 0x2a, 0xc8]); // cvtsi2sd xmm1,eax
            "expected an in-range i32 integer"
        };
        self.emit(&[0xf2, 0x0f, 0xc2, 0xc1, 0]); // cmpeqsd xmm0,xmm1
        self.emit(&[0x66, 0x0f, 0x50, 0xc8, 0xf6, 0xc1, 1]); // movmskpd ecx,xmm0; test cl,1
        self.guard(0x75, pos, error);
    }

    // Inputs: RAX and RCX (bits). Output: RAX (bits) or EAX (0/1).
    pub(super) fn float_binary(&mut self, op: &str) -> Result<(), String> {
        if op == "%" {
            // FPREM truncates the quotient. Repeat partial reductions for
            // large exponent gaps. Load both doubles exactly and pop both
            // stack entries before returning, including on unordered inputs.
            self.emit(&[0x51, 0x50]); // push rcx; push rax
            self.emit(&[0xdd, 0x44, 0x24, 8, 0xdd, 0x04, 0x24]); // fld divisor; fld dividend
            let reduce = self.bytes.len();
            self.emit(&[0xd9, 0xf8, 0xdf, 0xe0, 0xf6, 0xc4, 4]); // fprem; fnstsw ax; test ah,C2
            let partial = self.offset(&[0x0f, 0x85]);
            self.patch(partial, reduce)?;
            self.emit(&[0xdd, 0x1c, 0x24, 0xdd, 0xd8, 0x58, 0x59]); // fstp [rsp]; fstp st(0); pop rax; pop rcx
            return Ok(());
        }
        self.emit(&[0x66, 0x48, 0x0f, 0x6e, 0xc0]); // movq xmm0,rax
        self.emit(&[0x66, 0x48, 0x0f, 0x6e, 0xc9]); // movq xmm1,rcx
        let instruction = match op {
            "+" => 0x58,
            "-" => 0x5c,
            "*" => 0x59,
            "/" => 0x5e,
            "==" | "!=" | "<" | ">" | "<=" | ">=" => {
                // UCOMISD sets ZF, PF and CF together for NaN. Compare the
                // smaller relations in reverse so SETA/SETAE exclude NaN.
                let pair = if matches!(op, "<" | "<=") { 0xc8 } else { 0xc1 };
                self.emit(&[0x66, 0x0f, 0x2e, pair]);
                match op {
                    "==" | "!=" => {
                        self.emit(&[0x0f, 0x94, 0xc0, 0x0f, 0x9b, 0xc1, 0x20, 0xc8]); // equal and ordered
                        if op == "!=" {
                            self.emit(&[0x34, 1]);
                        }
                    }
                    "<" | ">" => self.emit(&[0x0f, 0x97, 0xc0]),
                    _ => self.emit(&[0x0f, 0x93, 0xc0]),
                }
                self.emit(&[0x0f, 0xb6, 0xc0]);
                return Ok(());
            }
            _ => return Err("invalid IR float operation".into()),
        };
        self.emit(&[0xf2, 0x0f, instruction, 0xc1]);
        self.emit(&[0x66, 0x48, 0x0f, 0x7e, 0xc0]); // movq rax,xmm0
        Ok(())
    }
}
