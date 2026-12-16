//! Standalone executable models, not the JX scheduler or a language API.
//! A host thread represents a task only in the blocking probes.
pub mod analysis;
pub mod buffer;
mod flow;
pub mod graph;
pub mod handoff;
pub mod locks;
pub mod plan;
#[cfg(target_os = "linux")]
pub mod region;
pub mod runtime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitError {
    HoldingLocks,
    DuringCleanup,
    OnWorker,
    SelfWait,
    Timeout,
}
