//! The AOT target owns lowering, address assignment and runtime selection.
//! Each build links a fresh image. The host JIT cache is never consulted.
use super::{ARRAY_RECORD, CLEANUP_LIMIT, MAX_DEPTH, elf::MemoryMap, ir, x64};
use crate::{
    CliError,
    lexer::Pos,
    module::{ModuleError, ModuleGraph},
};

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

    #[cfg(feature = "c-abi-probe")]
    pub(super) fn linked_image(
        self,
        graph: &ModuleGraph,
        header: Option<&str>,
        option: &str,
        keep_checks: bool,
    ) -> Result<Vec<u8>, CliError> {
        if !matches!(self, Self::LinuxX86_64) {
            return Err("external linking requires x86_64-linux".into());
        }
        let mut target = LinuxX64::new();
        target.keep_checks = keep_checks;
        target.link = Some(option.to_owned());
        target.image(graph, header)
    }

    /// The image plus what the reports need: the target name, the builtins
    /// that leave the runtime, any C ABI link record and, on request, a
    /// verdict on each array bounds check.
    pub(super) fn recorded_image(
        self,
        graph: &ModuleGraph,
        header: Option<&str>,
        #[cfg_attr(not(feature = "c-abi-probe"), allow(unused_variables))] link: Option<&str>,
        keep_checks: bool,
        checks: bool,
    ) -> Result<super::Recorded, CliError> {
        let (image, record) = match self {
            Self::LinuxX86_64 => {
                let mut target = LinuxX64::new();
                target.keep_checks = keep_checks;
                #[cfg(feature = "c-abi-probe")]
                {
                    target.link = link.map(str::to_owned);
                }
                let image = target.image(graph, header)?;
                (image, target.record.take())
            }
            _ => (self.image(graph, header, keep_checks)?, None),
        };
        let program = self.lower(graph)?;
        Ok(super::Recorded {
            image,
            platform: self.name(),
            services: super::report::services(&program),
            link: record,
            checks: if checks {
                super::checks::collect(
                    graph,
                    &program,
                    matches!(self, Self::LinuxX86_64) && !keep_checks,
                )
            } else {
                Vec::new()
            },
        })
    }

    // Lower with this target's convention: a loaded standard module does not
    // mean every export is called.
    fn lower(self, graph: &ModuleGraph) -> Result<ir::Program<'_>, CliError> {
        Ok(match self {
            Self::LinuxX86_64 | Self::WindowsX86_64 => ir::program(graph, x64::INTERNAL)?,
            Self::LinuxAarch64 => ir::program(graph, super::aarch64::ABI)?,
            Self::VirtAarch64 => ir::program_with_entry(graph, super::aarch64::ABI, Some("main"))?,
        })
    }

    pub(crate) fn check_no_alloc(self, graph: &ModuleGraph) -> Result<(), CliError> {
        super::no_alloc::check(&self.lower(graph)?, self.name())
    }

    fn name(self) -> &'static str {
        match self {
            Self::LinuxX86_64 => "x86_64-linux",
            Self::WindowsX86_64 => "x86_64-windows",
            Self::LinuxAarch64 => "aarch64-linux",
            Self::VirtAarch64 => "aarch64-none-virt",
        }
    }

    pub(super) fn image(
        self,
        graph: &ModuleGraph,
        header: Option<&str>,
        keep_checks: bool,
    ) -> Result<Vec<u8>, CliError> {
        match self {
            Self::VirtAarch64 => super::aarch64::virt_image(graph),
            Self::LinuxAarch64 => super::aarch64::linux_image(graph, header),
            Self::WindowsX86_64 => X64::Windows.image(graph, header),
            Self::LinuxX86_64 => {
                let mut target = LinuxX64::new();
                target.keep_checks = keep_checks;
                target.image(graph, header)
            }
        }
    }
}

// Reject actual calls before a target's more general array or string limit
// can obscure which platform service is missing. Imports alone are harmless.
pub(super) fn check_platform(program: &ir::Program<'_>, target: &str) -> Result<(), CliError> {
    use crate::stdlib::Builtin::*;
    let bare = target == "aarch64-none-virt";
    for (id, function) in program.functions.iter().enumerate() {
        let mut source = id;
        for (pos, op) in &function.ops {
            let service = match op {
                ir::Op::Source(module) => {
                    source = module.unwrap_or(id);
                    continue;
                }
                ir::Op::Builtin(_, b, _) | ir::Op::DeferBuiltin(_, b, _, _) => match b {
                    MakeDir | RemoveDir | ReadDir | CurrentDir => "directory",
                    GetEnv => "environment",
                    UnixMillis => "wall clock",
                    MonotonicNanos => "monotonic clock",
                    SecureI32 => "system random",
                    ReadText | WriteTextNew if bare => "file system",
                    ReadStdin | WriteStdout | WriteStderr if bare => "standard streams",
                    ProcessId | ArgCount | Arg | SetExitCode if bare => "process",
                    RunProcess => "child process",
                    _ => continue,
                },
                _ => continue,
            };
            return Err(ModuleError::new(
                program.sources[source],
                pos.error(format!(
                    "JX backend: {target}: runtime service unavailable: {service}"
                )),
            )
            .into());
        }
    }
    Ok(())
}

struct LinuxX64 {
    keep_checks: bool,
    #[cfg(feature = "c-abi-probe")]
    link: Option<String>,
    // What the C ABI link step used, for --trust-report.
    record: std::cell::RefCell<Option<super::report::LinkRecord>>,
    map: MemoryMap,
    runtime: x64::Runtime,
}

pub(super) struct FrameArea {
    pub enabled: bool,
    pub base: u64,
    pub arena_bytes: usize,
    pub arena_span: usize,
    pub cells: u64,
}

impl LinuxX64 {
    fn new() -> Self {
        Self {
            keep_checks: false,
            #[cfg(feature = "c-abi-probe")]
            link: None,
            record: Default::default(),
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
        if matches!(self, Self::Windows) {
            check_platform(&program, "x86_64-windows")?;
        }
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
                .any(|f| f.has_calls() || f.has_fixed_params() || f.batch_count() != 0);
        // A deferred function gets a fresh depth budget even while unwinding
        // the deepest ordinary frame. Unused demand-zero pages cost no file bytes.
        // Checks go only where they were measured and tested: Windows keeps
        // all of them.
        let shrinks = match self {
            Self::Linux(target) if !target.keep_checks => {
                Some(ir::bounds::shrinks(&program.functions))
            }
            _ => None,
        };
        let layouts = program
            .functions
            .iter()
            .enumerate()
            .map(|(id, f)| {
                x64::Frame::standalone(f, arena, shrinks.as_deref()).map_err(|message| {
                    let pos = f
                        .ops
                        .first()
                        .map_or(Pos { line: 1, col: 1 }, |(pos, _)| *pos);
                    ModuleError::new(program.sources[id], pos.error(message))
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let (largest_id, largest_pos) = program
            .functions
            .iter()
            .enumerate()
            .zip(&layouts)
            .max_by_key(|(_, frame)| frame.bytes)
            .map(|((id, function), _)| {
                let pos = function
                    .ops
                    .first()
                    .map_or(Pos { line: 1, col: 1 }, |(pos, _)| *pos);
                (id, pos)
            })
            .unwrap_or((0, Pos { line: 1, col: 1 }));
        let max_frame = layouts
            .iter()
            .map(|frame| frame.bytes.next_multiple_of(16))
            .max()
            .unwrap_or(0);
        let overflow = || "JX backend: target data size overflow".to_string();
        let arena_bytes = (MAX_DEPTH + 1)
            .checked_mul(max_frame)
            .ok_or_else(overflow)?;
        // Each arena ends with a private depth cell. Deferred calls move to a
        // fresh arena and therefore receive an independent ordinary-call budget.
        let arena_span = arena_bytes.checked_add(16).ok_or_else(overflow)?;
        let frames = arena_span
            .checked_mul(if cleanup { CLEANUP_LIMIT + 1 } else { 1 })
            .ok_or_else(overflow)?;
        // Descriptor addresses are tagged 32-bit words. Scratch following the
        // descriptors uses full-width pointers and is checked against the map.
        let cells = base.checked_add(frames as u64).ok_or_else(overflow)?;
        let exceeds_data = arena_bytes > i32::MAX as usize
            || cells > u32::MAX as u64
            || matches!(self, Self::Linux(_)) && (base < 0x8000_0000 || cells >= 0xf000_0000);
        if exceeds_data {
            return Err(ModuleError::new(
                program.sources[largest_id],
                largest_pos.error("JX backend: arena exceeds 32-bit data space"),
            )
            .into());
        }
        let area = FrameArea {
            enabled: arena,
            base,
            arena_bytes,
            arena_span,
            cells,
        };
        let mut code = x64::Code::program(&program, layouts, header, area, runtime, needs)?;
        let addressed_bytes = code
            .addressed_arrays
            .checked_mul(ARRAY_RECORD)
            .ok_or_else(overflow)?;
        let addressed_end = cells
            .checked_add(u64::try_from(addressed_bytes).map_err(|_| overflow())?)
            .ok_or_else(overflow)?;
        if addressed_end > u32::MAX as u64
            || matches!(self, Self::Linux(_)) && addressed_end >= 0xf000_0000
        {
            return Err(ModuleError::new(
                program.sources[largest_id],
                largest_pos.error("JX backend: arena exceeds 32-bit data space"),
            )
            .into());
        }
        let arrays = code.arrays;
        let data_bytes = if arena || arrays != 0 {
            arrays
                .checked_mul(ARRAY_RECORD)
                .and_then(|n| frames.checked_add(n))
                .ok_or_else(overflow)?
        } else {
            0
        };
        base.checked_add(u64::try_from(data_bytes).map_err(|_| overflow())?)
            .ok_or_else(overflow)?;
        Ok(match self {
            #[cfg(feature = "c-abi-probe")]
            Self::Linux(target) if !code.probe_calls.is_empty() => {
                let (image, record) = super::link::image(
                    target.map,
                    code,
                    data_bytes,
                    target.link.as_deref(),
                    &program,
                )?;
                *target.record.borrow_mut() = Some(record);
                image
            }
            Self::Linux(target) => {
                code.finish_services(target.map.text + MemoryMap::code_offset(data_bytes) as u64)?;
                target.map.image(&code.bytes, data_bytes)?
            }
            Self::Windows => code.windows_image(data_bytes)?,
        })
    }
}
