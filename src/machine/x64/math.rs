//! Scalar std.math calls. The result is left in RAX, including raw f64 bits.
use super::{Builtin, Code, Pos, Slot};

impl Code {
    pub(super) fn scalar_math(
        &mut self,
        op: Builtin,
        args: &[Slot],
        pos: Pos,
    ) -> Result<(), String> {
        use Builtin::*;
        self.load(0, args[0]);
        match op {
            Abs | AbsI64 => {
                // (x ^ sign) - sign. Only the minimum signed value overflows.
                if op == AbsI64 {
                    self.emit(&[0x48, 0x99, 0x48, 0x31, 0xd0, 0x48, 0x29, 0xd0]);
                    self.check(0x71, pos, "i64 overflow");
                } else {
                    self.emit(&[0x99, 0x31, 0xd0, 0x29, 0xd0]);
                    self.check(0x71, pos, "i32 overflow");
                }
            }
            AbsF64 => self.emit(&[0x48, 0x0f, 0xba, 0xf0, 63]), // btr rax,63
            Clamp | ClampI64 | ClampF64 => {
                self.load(1, args[1]);
                self.load(2, args[2]);
                if op == ClampF64 {
                    self.float_clamp(pos);
                } else {
                    if op == ClampI64 {
                        self.emit(&[0x48]);
                    }
                    self.emit(&[0x39, 0xd1]); // cmp rcx,rdx
                    self.guard(0x7e, pos, "invalid clamp bounds"); // jle
                    self.integer_binary("max", pos, args[0].1)?;
                    // Move the upper bound into the second operand.
                    self.emit(&[0x48, 0x89, 0xd1]);
                    self.integer_binary("min", pos, args[0].1)?;
                }
            }
            IsNaN | IsFinite | IsInfinite | IsNormal | IsSubnormal | IsNegativeZero => {
                self.classify_float(op)
            }
            Floor | Ceil | Trunc | Round => self.round_float(op)?,
            Sqrt => {
                self.emit(&[0x66, 0x48, 0x0f, 0x6e, 0xc0]); // movq xmm0,rax
                self.emit(&[0xf2, 0x0f, 0x51, 0xc0]); // sqrtsd xmm0,xmm0
                self.emit(&[0x66, 0x48, 0x0f, 0x7e, 0xc0]); // movq rax,xmm0
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    fn float_clamp(&mut self, pos: Pos) {
        self.emit(&[0x66, 0x48, 0x0f, 0x6e, 0xc0]); // movq xmm0,rax (value)
        self.emit(&[0x66, 0x48, 0x0f, 0x6e, 0xc9]); // movq xmm1,rcx (low)
        self.emit(&[0x66, 0x48, 0x0f, 0x6e, 0xd2]); // movq xmm2,rdx (high)
        self.emit(&[0x66, 0x0f, 0x2e, 0xd1]); // ucomisd high,low
        self.guard(0x73, pos, "invalid clamp bounds"); // jae excludes unordered
        // Strict ordered comparisons preserve a NaN input and the sign of
        // zero at an equal boundary. At most one comparison can succeed.
        self.emit(&[0x66, 0x0f, 0x2e, 0xc8, 0x48, 0x0f, 0x47, 0xc1]); // low > value
        self.emit(&[0x66, 0x0f, 0x2e, 0xc2, 0x48, 0x0f, 0x47, 0xc2]); // value > high
    }

    fn classify_float(&mut self, op: Builtin) {
        use Builtin::*;
        // Magnitudes are ordered as unsigned integers. Shift out the sign,
        // retaining the original NaN payload without a floating comparison.
        const INF: u64 = f64::INFINITY.to_bits() << 1;
        const NORMAL: u64 = f64::MIN_POSITIVE.to_bits() << 1;
        let cc = if op == IsNegativeZero {
            self.emit(&[0x48, 0xd1, 0xc0, 0x48, 0x83, 0xf8, 1]); // rol rax,1; cmp rax,1
            0x94
        } else {
            self.emit(&[0x48, 0xd1, 0xe0]); // shl rax,1
            // Test [lo,hi) using unsigned subtraction to exclude smaller
            // magnitudes, including zero for the subnormal predicate.
            let (lo, hi, cc) = match op {
                IsNormal => (NORMAL, INF, 0x92),
                IsSubnormal => (2, NORMAL, 0x92),
                IsFinite => (0, INF, 0x92),
                IsInfinite => (0, INF, 0x94),
                IsNaN => (0, INF, 0x97),
                _ => unreachable!(),
            };
            if lo != 0 {
                self.emit(&[0x48, 0xb9]);
                self.emit(&lo.to_le_bytes());
                self.emit(&[0x48, 0x29, 0xc8]); // sub rax,rcx
            }
            self.emit(&[0x48, 0xb9]);
            self.emit(&(hi - lo).to_le_bytes());
            self.emit(&[0x48, 0x39, 0xc8]); // cmp rax,rcx
            cc
        };
        self.emit(&[0x0f, cc, 0xc0, 0x0f, 0xb6, 0xc0]); // setcc al; movzx eax,al
    }

    fn round_float(&mut self, op: Builtin) -> Result<(), String> {
        use Builtin::*;
        // All finite magnitudes >= 2^52 are integral. Bypass non-finites in
        // the same test, before converting to an exact signed integer.
        self.emit(&[0x48, 0x89, 0xc2, 0x48, 0xd1, 0xe2]); // mov rdx,rax; shl rdx,1
        self.emit(&[0x48, 0xb9]);
        const INTEGRAL: u64 = ((1u64 << 52) as f64).to_bits() << 1;
        self.emit(&INTEGRAL.to_le_bytes());
        self.emit(&[0x48, 0x39, 0xca]); // cmp rdx,rcx
        let done = self.offset(&[0x0f, 0x83]); // jae
        self.emit(&[0x66, 0x48, 0x0f, 0x6e, 0xc0]); // movq xmm0,rax
        // The standalone process keeps the initial MXCSR mode (nearest,
        // ties to even). CVTSD2SI uses it directly, CVTTSD2SI truncates.
        let convert = if op == Round { 0x2d } else { 0x2c };
        self.emit(&[0xf2, 0x48, 0x0f, convert, 0xc8]); // rcx <- xmm0
        if matches!(op, Floor | Ceil) {
            self.emit(&[0xf2, 0x48, 0x0f, 0x2a, 0xc9]); // cvtsi2sd xmm1,rcx
            if op == Floor {
                self.emit(&[0x66, 0x0f, 0x2e, 0xc1]); // x < trunc(x)
                self.emit(&[0x48, 0x83, 0xd9, 0]); // sbb rcx,0
            } else {
                self.emit(&[0x66, 0x0f, 0x2e, 0xc8]); // trunc(x) < x
                self.emit(&[0x48, 0x83, 0xd1, 0]); // adc rcx,0
            }
        }
        // Restore the original sign even when conversion produced zero.
        self.emit(&[0x48, 0xc1, 0xe8, 63, 0x48, 0xc1, 0xe0, 63]);
        self.emit(&[0xf2, 0x48, 0x0f, 0x2a, 0xc1]); // cvtsi2sd xmm0,rcx
        self.emit(&[0x66, 0x48, 0x0f, 0x7e, 0xc2]); // movq rdx,xmm0
        self.emit(&[0x48, 0x09, 0xd0]); // or rax,rdx
        self.here(done)
    }
}
