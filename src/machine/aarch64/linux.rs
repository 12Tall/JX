//! Static Linux AArch64 entry, scalar formatting and write/exit services.
//! The executable needs neither a dynamic loader nor a target sysroot.
use super::{ABI, Code, EQ, GT, NE, Program};
use crate::machine::{
    elf::{Machine, MemoryMap},
    ir,
};
use crate::{CliError, module::ModuleGraph};

pub(in crate::machine) fn linux_image(
    graph: &ModuleGraph,
    header: Option<&str>,
) -> Result<Vec<u8>, CliError> {
    let program = ir::program(graph, ABI)?;
    crate::machine::target::check_platform(&program, "aarch64-linux")?;
    let mut code = Code::default();
    let data_bytes = if crate::machine::aggregate::required(&program) {
        code.imm(21, MemoryMap::LINUX.data as u32);
        code.imm(0, 4);
        code.emit(0xb90002a0); // str w0,[x21] (first free offset)
        crate::machine::aggregate::BYTES as usize
    } else {
        0
    };
    code.entry(program.initializers);
    code.functions(&program)?;
    code.diagnostics(&program, header)?;
    if !code.integers.is_empty() {
        code.format_int()?;
    }
    if !code.writes.is_empty() {
        code.write_all()?;
    }
    let bytes: Vec<_> = code.words.into_iter().flat_map(u32::to_le_bytes).collect();
    let map = MemoryMap {
        machine: Machine::Aarch64,
        ..MemoryMap::LINUX
    };
    Ok(map.image(&bytes, data_bytes)?)
}

impl Code {
    pub(super) fn process_id(&mut self) {
        self.imm(8, 172); // __NR_getpid
        self.emit(0xd4000001);
    }

    fn exit(&mut self, status: u32) {
        self.imm(0, status);
        self.imm(8, 93); // __NR_exit
        self.emit(0xd4000001); // svc 0
    }

    fn entry(&mut self, initializers: usize) {
        // Zero 512 module cells once. Linux supplies a 16-byte aligned stack.
        self.emit(0xd14007ff); // sub sp,sp,4096
        self.emit(0x910003f3); // mov x19,sp
        self.emit(0x910003e9); // mov x9,sp
        self.imm(10, (super::GLOBAL_CELLS / 2) as u32);
        self.emit(0xa8817d3f); // stp xzr,xzr,[x9],16
        self.emit(0x7100054a); // subs w10,w10,1
        self.emit(0x54ffffc1); // b.ne .-8
        self.imm(20, 0);
        for id in 0..initializers {
            self.call(id, true);
        }
        self.exit(0);
    }

    fn diagnostics(&mut self, program: &Program<'_>, header: Option<&str>) -> Result<(), String> {
        // Several writes at one print site share the same failure path.
        let mut handlers = std::collections::HashMap::new();
        for (at, id, pos, reason) in std::mem::take(&mut self.errors) {
            let key = (id, pos, reason);
            if let Some(&target) = handlers.get(&key) {
                self.patch(at, target)?;
                continue;
            }
            self.here(at)?;
            let reason = &key.2;
            let source = program.sources[id];
            let message = if let Some(header) = header {
                let file = crate::diagnostic::source(Some(source));
                let detail = crate::diagnostic::detail(Some((pos.line, pos.col)), reason);
                format!("{header}{file}{detail}\n")
            } else {
                format!("{source}:{pos}: {reason}\n")
            };
            handlers.insert(key, self.words.len());
            self.literal(2, message.as_bytes())?;
            self.exit(1);
        }
        Ok(())
    }

    // x0 = fd, x1 = bytes, x2 = length. Retry EINTR and partial writes.
    // Return the last syscall result, preserving the first failure.
    fn write_all(&mut self) -> Result<(), String> {
        for at in std::mem::take(&mut self.writes) {
            self.here(at)?;
        }
        self.emit(0xaa0003e3); // mov x3,x0
        self.imm(8, 64); // __NR_write
        let again = self.words.len();
        self.emit(0xaa0303e0); // mov x0,x3
        self.emit(0xd4000001); // svc 0
        self.emit(0xb100101f); // cmn x0,4
        self.skip(NE);
        let retry = self.branch(false);
        self.patch(retry, again)?;
        self.emit(0xf100001f); // cmp x0,0
        self.skip(GT);
        self.emit(0xd65f03c0); // ret
        self.emit(0x8b000021); // add x1,x1,x0
        self.emit(0xeb000042); // subs x2,x2,x0
        self.skip(EQ);
        let more = self.branch(false);
        self.patch(more, again)?;
        self.emit(0xd65f03c0);
        Ok(())
    }
}
