#[path = "../../src/stdlib/regex/runtime.rs"]
mod runtime;
use Op::*;
pub(crate) use runtime::{Op, Program, Sink};
pub const OPS: &[(Op, usize)] = &[
    (Compile, 1),
    (Test, 2),
    (Find, 2),
    (FindAll, 2),
    (Replace, 3),
    (ReplaceAll, 3),
];
