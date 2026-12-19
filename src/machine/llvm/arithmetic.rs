use super::{CliError, Emitter, Kind, Slot, ty};

impl Emitter<'_> {
    pub(super) fn checked(&mut self, op: &str, t: &str, a: &str, b: &str, message: &str) -> String {
        let pair = format!("{{ {t}, i1 }}");
        let v = self.value(format!(
            "call {pair} @llvm.{op}.with.overflow.{t}({t} {a}, {t} {b})"
        ));
        let fault = self.value(format!("extractvalue {pair} {v}, 1"));
        let ok = self.value(format!("xor i1 {fault}, true"));
        self.guard(ok, message);
        self.value(format!("extractvalue {pair} {v}, 0"))
    }

    pub(super) fn convert(&mut self, d: Slot, x: Slot) -> Result<(), CliError> {
        let a = self.load(x);
        let from = ty(x.1);
        let to = ty(d.1);
        let conversion = format!("{} {a} to {to}", from);
        let msg = format!("expected an in-range {to} integer");
        let v = match (x.1, d.1) {
            (Kind::Int, Kind::Long) => self.value(format!("sext {conversion}")),
            (Kind::Int | Kind::Long, Kind::Float) => self.value(format!("sitofp {conversion}")),
            (Kind::Long, Kind::Int) => {
                let v = self.value(format!("trunc {conversion}"));
                let back = self.value(format!("sext i32 {v} to i64"));
                let ok = self.value(format!("icmp eq i64 {back}, {a}"));
                self.guard(ok, &msg);
                v
            }
            (Kind::Float, Kind::Int | Kind::Long) => {
                // Keep fptosi out of the NaN / out-of-range path. A second
                // check rejects fractional values, accepting either signed zero.
                let bound = if d.1 == Kind::Int {
                    2147483648.0_f64
                } else {
                    9223372036854775808.0
                };
                let lo = self.value(format!(
                    "fcmp oge double {a}, 0x{:016X}",
                    (-bound).to_bits()
                ));
                let hi = self.value(format!("fcmp olt double {a}, 0x{:016X}", bound.to_bits()));
                let ok = self.value(format!("and i1 {lo}, {hi}"));
                self.guard(ok, &msg);
                let v = self.value(format!("fptosi {conversion}"));
                let back = self.value(format!("sitofp {to} {v} to double"));
                let exact = self.value(format!("fcmp oeq double {back}, {a}"));
                self.guard(exact, &msg);
                v
            }
            _ => return Err(self.error("unsupported conversion")),
        };
        self.store(d, v);
        Ok(())
    }

    pub(super) fn binary(&mut self, d: Slot, op: &str, x: Slot, y: Slot) -> Result<(), CliError> {
        let t = ty(x.1);
        let a = self.load(x);
        let b = self.load(y);
        let overflow = if x.1 == Kind::Long {
            "i64 overflow"
        } else {
            "i32 overflow"
        };
        let mnemonic = if x.1 == Kind::Float {
            match op {
                "+" => "fadd",
                "-" => "fsub",
                "*" => "fmul",
                "/" => "fdiv",
                "%" => "frem",
                "==" => "fcmp oeq",
                "!=" => "fcmp une",
                "<" => "fcmp olt",
                "<=" => "fcmp ole",
                ">" => "fcmp ogt",
                ">=" => "fcmp oge",
                _ => return Err(self.error("unsupported floating operator")),
            }
        } else {
            if x.1 == Kind::Text && !matches!(op, "==" | "!=") {
                return Err(self.error("only literal string equality is supported"));
            }
            match op {
                "+" | "-" | "*" | "#range_index" => {
                    let ins = match op {
                        "+" => "sadd",
                        "*" => "smul",
                        _ => "ssub",
                    };
                    let msg = if op == "#range_index" {
                        "iteration index exceeds i32"
                    } else {
                        overflow
                    };
                    let v = self.checked(ins, t, &a, &b, msg);
                    self.store(d, v);
                    return Ok(());
                }
                "%" => {
                    let ok = self.value(format!("icmp ne {t} {b}, 0"));
                    self.guard(ok, "remainder by zero");
                    let minus_one = self.value(format!("icmp eq {t} {b}, -1"));
                    // JX traps i32::MIN % -1, but defines i64::MIN % -1 as 0.
                    // In either case avoid ever executing LLVM's invalid srem.
                    if x.1 == Kind::Int {
                        let min = self.value(format!("icmp eq i32 {a}, -2147483648"));
                        let fault = self.value(format!("and i1 {min}, {minus_one}"));
                        let ok = self.value(format!("xor i1 {fault}, true"));
                        self.guard(ok, overflow);
                    }
                    let safe = self.value(format!("select i1 {minus_one}, {t} 1, {t} {b}"));
                    let v = self.value(format!("srem {t} {a}, {safe}"));
                    self.store(d, v);
                    return Ok(());
                }
                "<<" | ">>" | ">>>" => {
                    let width = if x.1 == Kind::Long { 64 } else { 32 };
                    let ok = self.value(format!("icmp ult {t} {b}, {width}"));
                    self.guard(ok, &format!("shift count must be in 0..{}", width - 1));
                    match op {
                        "<<" => "shl",
                        ">>" => "ashr",
                        _ => "lshr",
                    }
                }
                "&" => "and",
                "|" => "or",
                "^" => "xor",
                "==" => "icmp eq",
                "!=" => "icmp ne",
                "<" => "icmp slt",
                "<=" => "icmp sle",
                ">" => "icmp sgt",
                ">=" => "icmp sge",
                _ => return Err(self.error("unsupported scalar operator")),
            }
        };
        let v = self.value(format!("{mnemonic} {t} {a}, {b}"));
        self.store(d, v);
        Ok(())
    }
}
