//! Runtime services and immutable helpers selected for the x86-64 target.
//! A compiler host without the assembler bundle must never link empty stubs.
use super::{Op, Program};
use crate::machine::ir::worker_builtin;
use crate::module::{ModuleError, ModuleResult};
use crate::stdlib::Builtin;

pub(in crate::machine) struct Runtime {
    pub(super) windows: bool,
    pub heap: bool,
    pub clock: bool,
    pub threads: bool,
    pub write: bool,
    pub decimal: Option<&'static [u8]>,
    pub compare: Option<&'static [u8]>,
    pub read_text: Option<&'static [u8]>,
    pub workers: Option<&'static [u8]>,
}

#[derive(Default)]
pub(in crate::machine) struct Needs {
    pub managed: bool,
    pub workers: bool,
}

impl Runtime {
    pub fn linux() -> Self {
        Self::platform(false)
    }

    pub fn windows() -> Self {
        Self::platform(true)
    }

    fn platform(windows: bool) -> Self {
        let mut runtime = Self {
            windows,
            heap: !windows,
            clock: !windows,
            threads: !windows,
            write: true,
            decimal: None,
            compare: None,
            read_text: None,
            workers: None,
        };
        bundled::install(&mut runtime);
        runtime
    }

    // Lowering emits all linked bodies, including initializers and deferred
    // callees. Check their operations, not the list of imported modules.
    pub fn check(&self, program: &Program<'_>) -> ModuleResult<Needs> {
        if self.windows {
            super::windows::check(program, self.decimal.is_some())?;
            return Ok(Needs::default());
        }
        let mut needs = Needs::default();
        for (id, function) in program.functions.iter().enumerate() {
            let mut source = id;
            for &(pos, ref op) in &function.ops {
                let workers = match op {
                    Op::Source(module) => {
                        source = module.unwrap_or(id);
                        continue;
                    }
                    Op::Group(_) => true,
                    Op::Builtin(_, b, _) | Op::DeferBuiltin(_, b, _, _) => worker_builtin(*b),
                    _ => false,
                };
                let managed = op.allocates();
                needs.managed |= managed;
                needs.workers |= workers;
                // The worker bundle includes cancellation, deadlines and allocation.
                let missing = if (managed || workers) && !self.heap {
                    "allocator"
                } else if workers && !self.clock {
                    "monotonic clock"
                } else if workers && !self.threads {
                    "threads"
                } else if workers && self.workers.is_none() {
                    "worker runtime"
                } else if self.read_text.is_none()
                    && matches!(
                        op,
                        Op::Builtin(_, Builtin::ReadText, _)
                            | Op::DeferBuiltin(_, Builtin::ReadText, _, _)
                    )
                {
                    "readText runtime"
                } else if !self.write && matches!(op, Op::Print(_) | Op::Defer { target: None, .. })
                {
                    "output"
                } else {
                    continue;
                };
                return Err(ModuleError::new(
                    program.sources[source],
                    pos.error(format!("JX backend: x86_64-linux requires {missing}")),
                ));
            }
        }
        Ok(needs)
    }

    // Decimal conversion and structural comparison can be requested implicitly
    // during code generation. Resolve only helpers with actual call sites.
    pub(super) fn helper(
        bytes: Option<&'static [u8]>,
        name: &str,
    ) -> Result<&'static [u8], String> {
        let bad = || format!("JX backend: missing or invalid x86_64-linux {name} helper");
        let (prefix, payload) = bytes
            .and_then(|b| b.split_first_chunk::<4>())
            .ok_or_else(bad)?;
        let len = u32::from_le_bytes(*prefix) as usize;
        payload
            .get(..len)
            .filter(|code| !code.is_empty())
            .ok_or_else(bad)
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
mod bundled {
    pub(super) fn install(_: &mut super::Runtime) {}
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod bundled {
    use crate::stdlib::compare::LIMIT;
    core::arch::global_asm!(include_str!("decimal.S"), options(raw));
    core::arch::global_asm!(
        include_str!("read_text.S"),
        max_limit = const crate::stdlib::fs::MAX_LIMIT,
        max_path = const crate::stdlib::fs::MAX_PATH_BYTES,
    );
    core::arch::global_asm!(
        include_str!("compare.S"),
        limit = const LIMIT,
        shift = const 64 - (2 * LIMIT).ilog2(),
    );
    core::arch::global_asm!(
        include_str!("worker.S"),
        include_str!("plan.S"),
        include_str!("ranges.S"),
        options(raw)
    );

    pub(super) fn install(runtime: &mut super::Runtime) {
        unsafe extern "C" {
            static jx_decimal: [u8; 1024];
            static jx_compare: [u8; 1024];
            static jx_read_text: [u8; 1024];
            static jx_workers: [u8; 8192];
        }
        // SAFETY: the assembly files define immutable objects padded to these
        // sizes. Only copy bytes, never execute target code in the compiler.
        unsafe {
            // The decimal formatter is freestanding x86-64 integer code.
            runtime.decimal = Some(&jx_decimal);
            if !runtime.windows {
                runtime.compare = Some(&jx_compare);
                runtime.read_text = Some(&jx_read_text);
                runtime.workers = Some(&jx_workers);
            }
        }
    }
}
