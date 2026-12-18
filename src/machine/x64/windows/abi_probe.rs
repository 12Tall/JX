//! Test-only input to tools/windows_abi.py. It accepts no user source.
use crate::machine::{ir, x64};
use std::fmt::Write;

#[test]
fn win64_i32_leaf() {
    let tree = crate::syntax::parse("fn mix(a:i32,b:i32,c:i32,d:i32):i32 => (a-b)*c+d").unwrap();
    let candidates = ir::candidates(&tree.body, x64::JIT_ENTRY);
    assert_eq!(candidates.len(), 1);
    let (_, leaf) = &candidates[0];
    assert_eq!(leaf.args, [ir::Kind::Int; 4]);
    assert_eq!(leaf.result, ir::Kind::Int);
    assert_eq!(leaf.group.len(), 1);
    assert!(!leaf.group[0].1.has_calls());
    let code = x64::Code::jit(leaf).unwrap();
    assert!(!code.arena && !code.bytes.is_empty());
    assert_eq!(code.errors.len(), 3);
    assert!(
        code.errors
            .iter()
            .all(|(_, reason)| reason == "i32 overflow")
    );
    let mut hex = String::new();
    for byte in code.bytes {
        write!(hex, "{byte:02x}").unwrap();
    }
    println!("JX_WIN64_I32={hex}");
}
