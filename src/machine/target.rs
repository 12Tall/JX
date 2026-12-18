//! The AOT target owns lowering, address assignment and runtime selection.
//! Each build links a fresh image. The host JIT cache is never consulted.
use super::{ARRAY_RECORD, CLEANUP_LIMIT, MAX_DEPTH, STRIDE, elf::MemoryMap, ir, x64};
use crate::{CliError, module::ModuleGraph};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Default)]
pub enum Target {
    #[default]
    LinuxX86_64,
    WindowsX86_64,
    LinuxAarch64,
    VirtAarch64,
}

impl Target {
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "x86_64-linux" => Ok(Self::LinuxX86_64),
            "x86_64-windows" => Ok(Self::WindowsX86_64),
            "aarch64-linux" => Ok(Self::LinuxAarch64),
            "aarch64-none-virt" => Ok(Self::VirtAarch64),
            _ => Err(format!(
                "unsupported JX target '{name}' (available: x86_64-linux, x86_64-windows, aarch64-linux, aarch64-none-virt)"
            )),
        }
    }

    pub(super) fn image(
        self,
        graph: &ModuleGraph,
        header: Option<&str>,
    ) -> Result<Vec<u8>, CliError> {
        match self {
            Self::VirtAarch64 => super::aarch64::virt_image(graph),
            Self::LinuxAarch64 => super::aarch64::linux_image(graph, header),
            Self::WindowsX86_64 => X64::Windows.image(graph, header),
            Self::LinuxX86_64 => LinuxX64::new().image(graph, header),
        }
    }
}

struct LinuxX64 {
    map: MemoryMap,
    runtime: x64::Runtime,
}

pub(super) struct FrameArea {
    pub enabled: bool,
    pub base: u64,
    pub stride: i32,
    pub arena_bytes: usize,
    pub cells: u64,
}

impl LinuxX64 {
    fn new() -> Self {
        Self {
            map: MemoryMap::LINUX,
            runtime: x64::Runtime::linux(),
        }
    }

    fn image(&self, graph: &ModuleGraph, header: Option<&str>) -> Result<Vec<u8>, CliError> {
        X64::Linux(self).image(graph, header)
    }
}

enum X64<'a> {
    Linux(&'a LinuxX64),
    Windows,
}

impl X64<'_> {
    fn image(&self, graph: &ModuleGraph, header: Option<&str>) -> Result<Vec<u8>, CliError> {
        // Windows addresses are offsets in a relocatable .bss section.
        // The Linux ELF layout uses fixed virtual addresses.
        match self {
            Self::Linux(target) => self.emit(graph, header, target.map.data, &target.runtime),
            Self::Windows => self.emit(graph, header, 0, &x64::Runtime::windows()),
        }
    }

    fn emit(
        &self,
        graph: &ModuleGraph,
        header: Option<&str>,
        base: u64,
        runtime: &x64::Runtime,
    ) -> Result<Vec<u8>, CliError> {
        // Validate actual calls by linked declaration in IR lowering. Loading a
        // standard module does not imply calling every one of its exports.
        let program = ir::program(graph, x64::INTERNAL)?;
        let needs = runtime.check(&program)?;
        let cleanup = program.functions.iter().any(|f| {
            f.ops.iter().any(|(_, op)| {
                matches!(
                    op,
                    ir::Op::Defer {
                        target: Some(_),
                        ..
                    }
                )
            })
        });
        let arena = matches!(self, Self::Windows)
            || cleanup
            || program
                .functions
                .iter()
                .skip(program.initializers)
                .any(|f| f.has_calls() || f.has_fixed_params() || f.batch_count() != 0);
        // A deferred function gets a fresh depth budget even while unwinding
        // the deepest ordinary frame. Unused demand-zero pages cost no file bytes.
        let layouts = program
            .functions
            .iter()
            .map(|f| x64::Frame::standalone(f, arena))
            .collect::<Result<Vec<_>, _>>()?;
        let max_frame = layouts.iter().map(|frame| frame.bytes).max().unwrap_or(0);
        let stride = max_frame.max(STRIDE as usize).next_multiple_of(16);
        let overflow = || "JX backend: target data size overflow".to_string();
        let arena_bytes = (MAX_DEPTH + 1).checked_mul(stride).ok_or_else(overflow)?;
        let frames = arena_bytes
            .checked_mul(if cleanup { CLEANUP_LIMIT + 1 } else { 1 })
            .ok_or_else(overflow)?;
        // Descriptor addresses are tagged 32-bit words. Scratch following the
        // descriptors uses full-width pointers and is checked against the map.
        let cells = base.checked_add(frames as u64).ok_or_else(overflow)?;
        if matches!(self, Self::Linux(_)) && (base < 0x8000_0000 || cells >= 0xf000_0000) {
            return Err("JX backend: arena exceeds 32-bit data space"
                .to_string()
                .into());
        }
        let area = FrameArea {
            enabled: arena,
            base,
            stride: stride as i32,
            arena_bytes,
            cells,
        };
        let code = x64::Code::program(&program, layouts, header, area, runtime, needs)?;
        let arrays = code.arrays;
        let data_bytes = if arena || arrays != 0 {
            arrays
                .checked_mul(ARRAY_RECORD)
                .and_then(|n| frames.checked_add(n))
                .ok_or_else(overflow)?
        } else {
            0
        };
        Ok(match self {
            Self::Linux(target) => target.map.image(&code.bytes, data_bytes)?,
            Self::Windows => code.windows_image(data_bytes)?,
        })
    }
}
