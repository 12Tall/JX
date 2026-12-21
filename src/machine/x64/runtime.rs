//! Runtime services and immutable helpers selected for the x86-64 target.
//! A compiler host without the assembler bundle must never link empty stubs.
use super::{Op, Program};
use crate::machine::ir::worker_builtin;
use crate::module::{ModuleError, ModuleResult};
use crate::stdlib::Builtin;

pub(in crate::machine) struct Runtime {
    pub(super) windows: bool,
    pub heap: bool,
    pub file_read: bool,
    pub file_create: bool,
    pub directories: bool,
    pub environment: bool,
    pub child_process: bool,
    pub stdin: bool,
    pub process: bool,
    pub clock: bool,
    pub wall_clock: bool,
    pub system_random: bool,
    pub threads: bool,
    pub synchronization: bool,
    pub write: bool,
    pub elementary: Option<&'static [u8]>,
    pub exception: Option<&'static [u8]>,
    pub decimal: Option<&'static [u8]>,
    pub compare: Option<&'static [u8]>,
    pub json_writer: Option<&'static [u8]>,
    pub read_text: Option<&'static [u8]>,
    pub workers: Option<&'static [u8]>,
}

#[derive(Default)]
pub(in crate::machine) struct Needs {
    pub managed: bool,
    pub workers: bool,
    pub process_state: bool,
    pub screen: bool,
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
            file_read: !windows,
            file_create: !windows,
            directories: !windows,
            environment: !windows,
            child_process: !windows,
            stdin: !windows,
            process: !windows,
            clock: !windows,
            wall_clock: !windows,
            system_random: !windows,
            threads: !windows,
            synchronization: !windows,
            write: true,
            exception: None,
            decimal: None,
            elementary: None,
            compare: None,
            json_writer: None,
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
                let builtin = match op {
                    Op::Source(module) => {
                        source = module.unwrap_or(id);
                        continue;
                    }
                    Op::Builtin(_, b, _) | Op::DeferBuiltin(_, b, _, _) => Some(*b),
                    _ => None,
                };
                use Builtin::*;
                let workers = matches!(op, Op::Group(_)) || builtin.is_some_and(worker_builtin);
                let process = matches!(builtin, Some(Arg | ArgCount | SetExitCode));
                let screen = matches!(builtin, Some(Tui(op)) if op.interactive());
                needs.screen |= screen;
                needs.process_state |= process || matches!(builtin, Some(WriteStderr | GetEnv));
                let file_tools = builtin.is_some_and(|b| b.pair().is_some() && b != ReadText);
                let managed = op.allocates();
                needs.managed |= managed;
                needs.workers |= workers;
                // Worker completion and cancellation require wait/wake in
                // addition to thread creation and the monotonic clock.
                let missing = if (managed || workers) && !self.heap {
                    "allocator"
                } else if builtin == Some(UnixMillis) && !self.wall_clock {
                    "wall clock"
                } else if builtin == Some(SecureI32) && !self.system_random {
                    "system random"
                } else if (workers || screen || builtin == Some(MonotonicNanos)) && !self.clock {
                    "monotonic clock"
                } else if workers && !self.threads {
                    "threads"
                } else if workers && !self.synchronization {
                    "synchronization"
                } else if workers && self.workers.is_none() {
                    "worker runtime"
                } else if builtin == Some(ReadText) && !self.file_read {
                    "file read"
                } else if builtin == Some(ReadText) && self.read_text.is_none() {
                    "readText runtime"
                } else if builtin == Some(WriteTextNew) && !self.file_create {
                    "file create"
                } else if (screen || builtin == Some(ReadStdin)) && !self.stdin {
                    "standard input"
                } else if matches!(builtin, Some(ReadDir | MakeDir | RemoveDir | CurrentDir))
                    && !self.directories
                {
                    "directory"
                } else if (screen || builtin == Some(GetEnv)) && !self.environment {
                    "environment"
                } else if builtin == Some(RunProcess) && !self.child_process {
                    "child process"
                } else if (process || matches!(builtin, Some(ProcessId | RunProcess)))
                    && !self.process
                {
                    "process"
                } else if file_tools && self.read_text.is_none() {
                    "file tools runtime"
                } else if !self.write
                    && (screen
                        || matches!(op, Op::Print(_) | Op::Defer { target: None, .. })
                        || matches!(builtin, Some(WriteStdout | WriteStderr)))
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
    pub(in crate::machine) fn helper(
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
    core::arch::global_asm!(include_str!("exception.S"), options(raw));
    core::arch::global_asm!(include_str!("decimal.S"), options(raw));
    core::arch::global_asm!(
        include_str!("json.S"),
        include_str!("json_scalar.S"),
        ".Ljs_end: .org jx_json_writer + 2048",
        ".popsection",
        jxc = const 0,
        max_bytes = const crate::value::json::MAX_BYTES,
        max_values = const crate::value::json::MAX_VALUES,
        max_depth = const crate::value::json::MAX_DEPTH,
    );
    core::arch::global_asm!(
        include_str!("read_text.S"),
        include_str!("platform.S"),
        jxc = const 0,
        max_args = const crate::stdlib::fs::MAX_ARGS,
        max_arg_bytes = const crate::stdlib::fs::MAX_ARG_BYTES,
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
            static jx_elementary: [u8; 2048];
            static jx_exception: [u8; 256];
            static jx_decimal: [u8; 1024];
            static jx_compare: [u8; 1024];
            static jx_json_writer: [u8; 2048];
            static jx_read_text: [u8; 4096];
            static jx_workers: [u8; 8192];
        }
        // SAFETY: the assembly files define immutable objects padded to these
        // sizes. Only copy bytes, never execute target code in the compiler.
        unsafe {
            // The decimal formatter is freestanding x86-64 integer code.
            runtime.decimal = Some(&jx_decimal);
            if !runtime.windows {
                runtime.exception = Some(&jx_exception);
                runtime.elementary = Some(&jx_elementary);
                runtime.compare = Some(&jx_compare);
                runtime.json_writer = Some(&jx_json_writer);
                runtime.read_text = Some(&jx_read_text);
                runtime.workers = Some(&jx_workers);
            }
        }
    }
}
