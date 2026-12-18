//! Win64 adapters for the shared JX x86-64 instruction selector.
//! Internal calls keep the JX convention. Only imported functions use
//! the Windows register order, shadow space and stack alignment.
use super::{Code, Kind, Op, Program};
use crate::machine::pe::{self, Import};
use crate::module::{ModuleError, ModuleResult};
use crate::stdlib::Builtin;

#[derive(Default)]
pub(super) struct Links {
    image: pe::Code,
    writes: Vec<usize>,
}

// Check all linked bodies before emitting an image. No implicit fallback to
// the Linux allocator, worker runtime or system calls is permitted.
pub(super) fn check(program: &Program<'_>, decimal: bool) -> ModuleResult<()> {
    for (id, f) in program.functions.iter().enumerate() {
        let mut source = id;
        for (pos, op) in &f.ops {
            let reason = match op {
                Op::Source(origin) => {
                    source = origin.unwrap_or(id);
                    continue;
                }
                Op::Print(args)
                | Op::Defer {
                    target: None, args, ..
                } if !decimal && args.iter().any(|s| s.1 == Kind::Float) => {
                    "missing decimal formatter"
                }
                Op::Builtin(_, Builtin::ReadText, _)
                | Op::DeferBuiltin(_, Builtin::ReadText, _, _) => {
                    "runtime service unavailable: file read"
                }
                Op::Group(_) | Op::Kernel(..) | Op::Builtin(..) | Op::DeferBuiltin(..) => {
                    "runtime service unavailable"
                }
                _ if op.allocates() => "heap allocation unavailable",
                Op::Imm(..)
                | Op::Float(..)
                | Op::Narrow(..)
                | Op::Unsigned(..)
                | Op::Widen(..)
                | Op::Negate(..)
                | Op::Text(..)
                | Op::Length(..)
                | Op::Global(..)
                | Op::SetGlobal(..)
                | Op::Copy(..)
                | Op::Binary(..)
                | Op::Require(..)
                | Op::CheckDepth
                | Op::Jump(..)
                | Op::Unless(..)
                | Op::Call(..)
                | Op::Return(..)
                | Op::Print(..)
                | Op::Defer { .. }
                | Op::Leave { .. }
                | Op::Temporary(_)
                | Op::Drop(_)
                | Op::Omitted(_) => continue,
                _ => "unsupported operation",
            };
            return Err(ModuleError::new(
                program.sources[source],
                pos.error(format!("JX backend: x86_64-windows: {reason}")),
            ));
        }
        if f.slots
            .iter()
            .copied()
            .chain(f.result)
            .any(|kind| !matches!(kind, Kind::Int | Kind::Bool | Kind::Float | Kind::Text))
        {
            return Err(ModuleError::new(
                program.sources[id],
                f.ops
                    .first()
                    .map_or(super::Pos { line: 1, col: 1 }, |op| op.0)
                    .error("JX backend: x86_64-windows: unsupported value type"),
            ));
        }
    }
    Ok(())
}

impl Code {
    pub(in crate::machine) fn windows_image(self, data_bytes: usize) -> Result<Vec<u8>, String> {
        let mut image = self
            .windows
            .ok_or("missing Windows link information")?
            .image;
        image.bytes = self.bytes;
        pe::image(image, data_bytes)
    }

    // ELF uses fixed low addresses for cells. PE addresses are full-width
    // after relocation, including the transfer area for wide calls.
    pub(super) fn data_address(&mut self, reg: u8, address: u32) {
        if self.windows.is_none() && reg < 8 {
            self.emit(&[0xb8 + reg]);
            self.emit(&address.to_le_bytes());
            return;
        }
        self.emit(&[0x48 | (reg >> 3), 0xb8 | (reg & 7)]);
        if let Some(links) = &mut self.windows {
            links.image.pointers.push((self.bytes.len(), address));
        }
        self.emit(&u64::from(address).to_le_bytes());
    }

    fn import(&mut self, name: Import) {
        let at = self.offset(&[0xff, 0x15]); // call qword ptr [rip+IAT]
        self.windows
            .as_mut()
            .unwrap()
            .image
            .imports
            .push((at, name));
    }

    pub(super) fn windows_exit(&mut self, status: u8) {
        self.emit(&[0x48, 0x83, 0xe4, 0xf0, 0x48, 0x83, 0xec, 32]); // align, shadow space
        self.emit(&[0xb9, status, 0, 0, 0]); // ecx = status
        self.import(Import::ExitProcess);
        self.emit(&[0x0f, 0x0b]); // no return
    }

    pub(super) fn call_windows_write(&mut self) -> usize {
        let at = self.offset(&[0xe8]);
        self.windows.as_mut().unwrap().writes.push(at);
        self.emit(&[0x85, 0xc0]);
        self.offset(&[0x0f, 0x8e])
    }

    // JX input: EDI = 1 or 2, RSI = bytes, EDX = length. Return EAX > 0
    // only on complete success. Win64 preserves RDI/RSI/RBP, but R8 holds
    // the caller's arena limit and must survive both imported calls.
    pub(super) fn finish_windows_write(&mut self) -> Result<(), String> {
        let Some(links) = &mut self.windows else {
            return Ok(());
        };
        if links.writes.is_empty() {
            return Ok(());
        }
        for at in std::mem::take(&mut links.writes) {
            self.here(at)?;
        }
        self.emit(&[
            0x55, 0x48, 0x89, 0xe5, 0x48, 0x83, 0xe4, 0xf0, 0x48, 0x83, 0xec, 80,
        ]);
        // [0..32] shadow, [32] OVERLAPPED*, [40] written, [48] R8,
        // [56] remaining, [64] stdout or stderr handle.
        self.emit(&[0x4c, 0x89, 0x44, 0x24, 48, 0x89, 0x54, 0x24, 56]);
        self.emit(&[0xb9, 0xf6, 0xff, 0xff, 0xff, 0x29, 0xf9]); // ecx = -10 - edi
        self.import(Import::GetStdHandle);
        self.emit(&[0x48, 0x89, 0x44, 0x24, 64]);
        let retry = self.bytes.len();
        self.emit(&[0x48, 0x8b, 0x4c, 0x24, 64, 0x48, 0x89, 0xf2]); // rcx=handle, rdx=rsi
        self.emit(&[0x44, 0x8b, 0x44, 0x24, 56, 0x4c, 0x8d, 0x4c, 0x24, 40]); // r8d, r9
        self.emit(&[0x48, 0xc7, 0x44, 0x24, 32, 0, 0, 0, 0]);
        self.import(Import::WriteFile);
        self.emit(&[0x85, 0xc0]);
        let failed = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x8b, 0x44, 0x24, 40, 0x85, 0xc0]);
        let stalled = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x48, 0x01, 0xc6, 0x29, 0x44, 0x24, 56]); // consume prefix
        let more = self.offset(&[0x0f, 0x85]);
        self.patch(more, retry)?;
        self.here(failed)?;
        self.here(stalled)?;
        self.emit(&[0x4c, 0x8b, 0x44, 0x24, 48, 0xc9, 0xc3]);
        Ok(())
    }
}

#[cfg(test)]
mod abi_probe;
