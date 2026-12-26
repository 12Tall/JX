//! Single-core QEMU virt firmware. Reset at flash address zero in EL1,
//! MMU off. No Linux, semihosting, allocator, interrupts or external runtime.
mod audit;
mod image;

use super::{ABI, Code, EQ, Kind, Op, Pos, Program, Slot};
use crate::{CliError, machine::ir, module::ModuleGraph};

// x19 = module cells, w20 = call depth, w21 = first fault,
// x22 = result area, x23 = PL011. All remain live across internal calls.
pub(in crate::machine) fn virt_image(graph: &ModuleGraph) -> Result<Vec<u8>, CliError> {
    let program = ir::program_with_entry(graph, ABI, Some("main"))?;
    crate::machine::target::check_platform(&program, "aarch64-none-virt")?;
    let entry = program
        .entry
        .filter(|&id| {
            let f = &program.functions[id];
            f.params == 3 && f.slots.starts_with(&[Kind::Int; 3]) && f.result == Some(Kind::Int)
        })
        .ok_or("aarch64-none-virt requires fn main(input:i32, initial:i32, zero:i32):i32")?;
    check_services(&program)?;
    let stack = stack_budget(&program, entry)?;
    let mut c = Code {
        bare: true,
        ..Code::default()
    };
    let load = c.reset(program.initializers, entry)?;
    let entries = c.functions(&program)?;
    if !c.integers.is_empty() {
        c.format_int()?;
    }
    c.uart_writer()?;
    // A fixed MOVZ/MOVK pair keeps the layout independent of the load address.
    let address = image::data_load(c.words.len())?;
    c.words[load] = 0x52800009 | ((address & 0xffff) << 5);
    c.words[load + 1] = 0x72a00009 | ((address >> 16) << 5);
    audit::check(&c.words)?;
    Ok(image::build(&c.words, &entries, stack)?)
}

// Validate even operations inside branches and deferred actions. There is
// no allocator or scheduler to fall back to on this board.
fn check_services(program: &Program<'_>) -> Result<(), CliError> {
    for (id, function) in program.functions.iter().enumerate() {
        let mut source = id;
        for (pos, op) in &function.ops {
            let reason = match op {
                Op::Source(module) => {
                    source = module.unwrap_or(id);
                    continue;
                }
                Op::Group(_) | Op::Kernel(..) => "no thread runtime",
                Op::Builtin(_, b, _) | Op::DeferBuiltin(_, b, _, _) if ir::worker_builtin(*b) => {
                    "no worker or clock services"
                }
                Op::Defer {
                    target: Some(_), ..
                }
                | Op::DeferBuiltin(..) => "only scalar print cleanup is supported",
                _ if op.allocates() => "no heap allocator",
                _ => continue,
            };
            return Err(crate::module::ModuleError::new(
                program.sources[source],
                pos.error(format!("JX backend: aarch64-none-virt: {reason}")),
            )
            .into());
        }
    }
    Ok(())
}

// Tail edges replace a frame. A cycle with any ordinary call has no static
// stack bound in this profile and is rejected. Traverse the component DAG
// bottom-up without using the compiler's own stack for deep call graphs.
fn stack_budget(program: &Program<'_>, entry: usize) -> Result<usize, String> {
    let edges: Vec<Vec<_>> = program
        .functions
        .iter()
        .map(|f| {
            f.ops
                .iter()
                .filter_map(|(_, op)| {
                    if let Op::Call(_, id, _) = op {
                        Some(*id)
                    } else {
                        None
                    }
                })
                .collect()
        })
        .collect();
    let mut components = Vec::new();
    crate::call_graph::visit_components(&edges, |group| components.push(group));
    let mut peak = vec![None; edges.len()];
    for group in components.into_iter().rev() {
        let mut total = 0;
        for &id in &group {
            let f = &program.functions[id];
            let mut nested = 0;
            for (_, op) in &f.ops {
                match op {
                    Op::Call(Some(_), target, _) => {
                        nested =
                            nested.max(peak[*target].ok_or(
                                "aarch64-none-virt: unbounded stack for non-tail recursion",
                            )?);
                    }
                    Op::Call(None, target, _) => total = total.max(peak[*target].unwrap_or(0)),
                    Op::Print(args)
                    | Op::Defer {
                        target: None, args, ..
                    } if args.iter().any(|v| v.1 == Kind::Int) => nested = nested.max(32),
                    _ => (),
                }
            }
            total = total.max(
                super::frame_bytes(f)
                    .checked_add(nested)
                    .ok_or("virt: stack size overflow")?,
            );
        }
        for id in group {
            peak[id] = Some(total);
        }
    }
    // Initializers and main execute sequentially. Reset, exception handling
    // and the polled UART use registers only.
    (0..program.initializers)
        .chain([entry])
        .filter_map(|i| peak[i])
        .max()
        .ok_or_else(|| "virt: missing stack budget".into())
}

impl Code {
    // Stop expansion early when many cleanup paths share a large suffix.
    pub(super) fn check_flash(&self) -> Result<(), String> {
        image::check_flash(self.words.len())
    }

    fn store_result(&mut self, reg: u32, index: u32) {
        self.emit(0xb90002c0 | (index << 10) | reg); // str wN,[x22,#index*4]
    }

    fn set_result(&mut self, index: u32, value: u32) {
        self.imm(9, value);
        self.store_result(9, index);
    }

    fn wait_uart(&mut self, bit: u32) {
        self.emit(0xb9401ae9); // ldr w9,[x23,#24] (FR)
        self.emit(0x3707ffe9 | (bit << 19)); // tbnz w9,bit,.-4
    }

    fn uart_byte(&mut self, byte: u8) {
        self.wait_uart(5); // TXFF
        self.imm(10, byte.into());
        self.emit(0xb90002ea); // str w10,[x23] (DR)
    }

    fn park(&mut self) {
        self.emit(0xd5033f9f); // dsb sy
        self.emit(0xd503205f); // wfe
        self.emit(0x17ffffff); // b .-4
    }

    fn reset(&mut self, initializers: usize, entry: usize) -> Result<usize, String> {
        self.emit(0xd5034fdf); // msr daifset,#15
        self.imm(22, image::RESULT);
        self.imm(9, image::VECTORS);
        self.emit(0xd518c009); // msr vbar_el1,x9
        self.emit(0xd5033fdf); // isb
        self.imm(9, image::STACK_TOP);
        self.emit(0x9100013f); // mov sp,x9
        for index in 0..16 {
            self.store_result(31, index);
        }
        let load = self.words.len();
        self.emit(0);
        self.emit(0);
        self.imm(12, image::DATA);
        self.emit(0xa9402d2a); // ldp x10,x11,[x9] (flash)
        self.emit(0xa9002d8a); // stp x10,x11,[x12] (RAM)
        self.imm(12, image::BSS);
        self.imm(13, image::BSS_BYTES / 16);
        self.emit(0xa8817d9f); // stp xzr,xzr,[x12],16
        self.emit(0x710005ad); // subs w13,w13,1
        self.emit(0x54ffffc1); // b.ne .-8
        const _: () = assert!(image::BSS_BYTES as usize == 16 + 8 * super::GLOBAL_CELLS);
        self.imm(19, image::BSS + 16);
        self.imm(20, 0);
        self.imm(21, 0);
        self.imm(23, image::UART);
        // Disable, set divisor and 8-bit format, enable TX/RX. All PL011
        // accesses use aligned volatile 32-bit instructions with the MMU off.
        for (offset, value) in [
            (0x30, 0),
            (0x24, 13),
            (0x28, 1),
            (0x2c, 0x60),
            (0x30, 0x301),
        ] {
            self.imm(9, value);
            self.emit(0xb90002e9 | (offset << 8));
        }
        self.set_result(0, 1);
        self.emit(0xd5033f9f); // commit ready before serial notification
        self.uart_byte(b'>');
        self.wait_uart(4); // RXFE
        self.emit(0xb94002e0); // ldr w0,[x23]
        self.emit(0x53001c00); // uxtb w0,w0
        self.store_result(0, 8);
        self.imm(9, image::DATA);
        self.emit(0xb9400121); // ldr w1,[x9]
        self.emit(0xb9401122); // ldr w2,[x9,16]
        self.store_result(1, 6);
        self.store_result(2, 7);
        // Keep the vector address fixed even for many module initializers.
        let start = self.branch(false);
        let exception = self.words.len();
        self.set_result(0, 4);
        self.park();
        self.words.resize(image::VECTORS as usize / 4, 0);
        for _ in 0..16 {
            let at = self.branch(false);
            self.patch(at, exception)?;
            self.words.resize(at + 32, 0);
        }
        self.here(start)?;
        let mut failures = Vec::new();
        for id in 0..initializers {
            self.call(id, true);
            self.emit(0x710002bf); // cmp w21,0
            self.skip(EQ);
            failures.push(self.branch(false));
        }
        self.emit(0xb94022c0); // ldr w0,[x22,32]
        self.emit(0x29400ac1 | (6 << 15)); // ldp w1,w2,[x22,24]
        self.call(entry, true);
        self.emit(0x710002bf);
        self.skip(EQ);
        failures.push(self.branch(false));
        self.store_result(0, 1);
        self.finish_boot(2, b'.');
        for at in failures {
            self.here(at)?;
        }
        self.finish_boot(3, b'!');
        Ok(load)
    }

    fn finish_boot(&mut self, status: u32, marker: u8) {
        // Leave dirty RAM behind. A warm reset must restore both regions
        // before another input can be accepted, just as on cold boot.
        self.imm(9, image::DATA);
        self.imm(10, u32::MAX);
        self.emit(0xb900012a);
        self.emit(0xb900112a);
        self.set_result(0, status);
        self.emit(0xd5033f9f);
        self.uart_byte(marker);
        self.uart_byte(b'\n');
        self.park();
    }

    // Preserve the first fault in w21 and the result block. A failed call
    // already supplied those fields. Cleanup uses the frame's snapshot slots.
    pub(super) fn unwind(
        &mut self,
        frame: u32,
        cleanup: &[(bool, &[Slot])],
        propagate: Option<usize>,
        pos: Pos,
    ) -> Result<(), String> {
        let success = self.branch(false);
        let mut paths = Vec::new();
        for (at, source, site, reason) in std::mem::take(&mut self.errors) {
            self.here(at)?;
            // Encode the numeric part of the same JX code as hosted
            // diagnostics. Reserve 1 for an unclassified failure, 0 for success.
            let code = crate::diagnostic::classify(&reason)
                .0
                .strip_prefix("JX")
                .and_then(|n| n.parse().ok())
                .filter(|&n| n != 0)
                .unwrap_or(1);
            self.imm(21, code);
            self.store_result(21, 2);
            self.set_result(3, site.line as u32);
            self.set_result(4, site.col as u32);
            self.set_result(5, self.modules[source]);
            paths.push(self.branch(false));
        }
        for at in paths.into_iter().chain(propagate) {
            self.here(at)?;
        }
        for &(_, values) in cleanup.iter().rev() {
            self.print(values, pos)?;
        }
        self.restore(frame);
        self.emit(0xd65f03c0); // ret
        self.here(success)
    }

    fn uart_writer(&mut self) -> Result<(), String> {
        for at in std::mem::take(&mut self.writes) {
            self.here(at)?;
        }
        // x1 points at nonempty bytes, w2 is the remaining count.
        self.wait_uart(5);
        self.emit(0x3840142a); // ldrb w10,[x1],1
        self.emit(0xb90002ea); // str w10,[x23]
        self.emit(0x71000442); // subs w2,w2,1
        self.emit(0x54ffff61); // b.ne .-20
        self.emit(0xd65f03c0);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::tests::Fixture;

    fn budget(source: &str) -> usize {
        let dir = Fixture::new();
        let path = dir.write("main.jx", source);
        let mut graph = ModuleGraph::from_file(&path).unwrap();
        crate::inheritance::link_graph(&mut graph).unwrap();
        let program = ir::program_with_entry(&graph, ABI, Some("main")).unwrap();
        stack_budget(&program, program.entry.unwrap()).unwrap()
    }

    #[test]
    fn tail_cycles_share_stack_and_error_print_uses_formatter_space() {
        let tail = "fn main(a:i32,b:i32,c:i32):i32=>f(a)
                    fn f(x:i32):i32=>x==0 ? 0 : g(x-1)
                    fn g(x:i32):i32=>x==0 ? 1 : f(x-1)";
        assert_eq!(budget(tail), 32);
        let cleanup = "fn main(a:i32,b:i32,c:i32):i32=>f(a)
                       fn f(x:i32):i32 {errdefer print(x); return 40%x}";
        assert_eq!(budget(cleanup), 64);
    }

    #[test]
    fn acyclic_calls_still_have_to_fit_the_board_stack() {
        use std::fmt::Write;
        let dir = Fixture::new();
        let mut source = String::from("fn main(a:i32,b:i32,c:i32):i32=>f0(a)\n");
        for i in 0..72 {
            write!(source, "fn f{i}(x:i32):i32 {{").unwrap();
            for j in 0..240 {
                write!(source, "const v{j}:i32={j};").unwrap();
            }
            writeln!(source, "return 1+f{}(x)}}", i + 1).unwrap();
        }
        source.push_str("fn f72(x:i32):i32=>x");
        let path = dir.write("main.jx", &source);
        let mut graph = ModuleGraph::from_file(&path).unwrap();
        crate::inheritance::link_graph(&mut graph).unwrap();
        let error = virt_image(&graph).unwrap_err().to_string();
        assert!(
            error.contains("stack requires") && error.contains("65536"),
            "{error}"
        );
    }
}
