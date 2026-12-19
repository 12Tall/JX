//! Linux x86-64 fixed signatures only. The ordinary release must keep this
//! module unavailable even when a file with the same name exists.
use super::*;

#[cfg(not(feature = "c-abi-probe"))]
#[test]
fn ordinary_build_excludes_the_c_test_library() {
    let p = Project::new("abi-disabled");
    p.write("std.abiProbe.jx", "export fn mix(a,b,c) => 42");
    p.write("main.jx", include_str!("../../tools/linux_abi/client.jx"));
    for action in ["check", "run"] {
        failure(
            p.jx(&[action, "main.jx"]),
            "unknown standard module 'std.abiProbe'",
        );
    }
    for backend in ["--backend=jx", "--backend=rust"] {
        failure(
            p.jx(&["build", "main.jx", backend, "-o", "app"]),
            "unknown standard module 'std.abiProbe'",
        );
        assert!(!p.0.join("app").exists());
    }
}

#[cfg(feature = "c-abi-probe")]
#[test]
fn identical_c_object_matches_vm_jit_and_both_aots() {
    let p = Project::new("abi-clients");
    let lib = Path::new(env!("OUT_DIR")).join("libjx_abi_probe.a");
    let client = p.0.join("c-client");
    success(
        Command::new("cc")
            .args([
                "-std=c11",
                "-O2",
                "-Wall",
                "-Wextra",
                "-Werror",
                "tools/linux_abi/client.c",
            ])
            .arg(lib)
            .arg("-o")
            .arg(&client)
            .output()
            .unwrap(),
    );
    let reference = success(Command::new(client).output().unwrap());
    // Also check against constants so the two clients cannot agree on a
    // mistaken status convention, truncated payload, or strlen-based length.
    assert_eq!(
        reference,
        "-8589934600\n-2147483649\n2147483647\n0\n0\n295\n1341\n-1\n-2\n-2\n2348810240\n-2\n"
    );
    p.write("main.jx", include_str!("../../tools/linux_abi/client.jx"));
    success(p.jx(&["check", "main.jx"]));
    assert_eq!(success(p.jx(&["run", "main.jx", "--jit"])), reference);
    assert_eq!(success(p.backends()), reference);
}

#[cfg(feature = "c-abi-probe")]
#[test]
fn typed_json_report_keeps_failure_status_out_of_channel_totals() {
    let p = Project::new("abi-report");
    p.write("main.jx", include_str!("../../tools/linux_abi/report.jx"));
    success(p.jx(&["check", "main.jx"]));
    let expected = "{\"channels\":[\"a\",\"b\"],\"sums\":[625,716],\"errors\":[-2]}\n4\n";
    assert_eq!(success(p.jx(&["run", "main.jx"])), expected);
    assert_eq!(success(p.jx(&["run", "main.jx", "--jit"])), expected);
}

#[cfg(feature = "c-abi-probe")]
#[test]
fn calls_preserve_live_locals_and_widen_the_middle_argument() {
    let p = Project::new("abi-live");
    p.write(
        "main.jx",
        r#"
import { mix as combine, byteSum as total } from "std.abiProbe"
fn step(x:i32, base:i64, s:string):i64 {
    const a = x * 3
    const b = x + 2
    const c = x + 7
    const d = x + 15
    const m = combine(x, base, -1)
    const n = total(s, 3)
    return m + n + i64(a + b + c + d)
}
let value:i64 = 0
for i in 0..1024 { value += step(i, 4294967297, "梨") }
print(value, combine(1, 2, 3))
"#,
    );
    let expected = "-8796088757760 12884901891\n";
    assert_eq!(success(p.backends()), expected);
    assert_eq!(success(p.jx(&["run", "main.jx", "--jit"])), expected);
}

#[cfg(feature = "c-abi-probe")]
#[test]
fn only_fixed_symbols_and_valid_signatures_are_accepted() {
    let p = Project::new("abi-reject");
    for (call, error, elf) in [
        (
            "mix(true,1,2)",
            "mix expects an i32, an i64 and an i32",
            "expected i32",
        ),
        (
            "byteSum('x', true)",
            "byteSum expects a string and an i32 byte length",
            "expected i32",
        ),
        (
            "byteSum(1,0)",
            "byteSum expects a string and an i32 byte length",
            "expected string",
        ),
        (
            "byteSum('x')",
            "byteSum expects two arguments",
            "byteSum expects two arguments",
        ),
        (
            "mix(a:1,b:2,c:3)",
            "does not accept named arguments",
            "does not accept named arguments",
        ),
    ] {
        failure(
            p.run(&format!(
                "import {{mix,byteSum}} from 'std.abiProbe'\nprint({call})"
            )),
            error,
        );
        p.rejects_build(error);
        failure(machine::compile(&p), elf);
        assert!(!p.0.join("app").exists());
    }
    failure(
        p.run("import {other} from 'std.abiProbe'"),
        "does not export",
    );
}

#[cfg(feature = "c-abi-probe")]
#[test]
fn foreign_targets_reject_the_host_fixture_before_publication() {
    let p = Project::new("abi-cross");
    p.write(
        "main.jx",
        r#"import {mix} from "std.abiProbe"
fn main(input:i32, initial:i32, zero:i32):i32 {
    return i32(mix(input, initial, zero))
}"#,
    );
    for target in ["x86_64-windows", "aarch64-linux", "aarch64-none-virt"] {
        failure(
            p.jx(&[
                "build",
                "main.jx",
                "--backend=jx",
                &format!("--target={target}"),
                "-o",
                "app",
            ]),
            target,
        );
        assert!(!p.0.join("app").exists());
    }
}

#[cfg(not(feature = "c-abi-probe"))]
#[test]
fn ordinary_build_cannot_enable_external_linking_with_a_path() {
    let p = Project::new("abi-link-disabled");
    p.write("main.jx", "print(42)");
    for arg in ["--link-static=missing.a", "--link-shared=missing.so"] {
        failure(
            p.jx(&["build", "main.jx", arg, "-o", "app"]),
            "requires the c-abi-probe feature",
        );
        assert!(!p.0.join("app").exists());
    }
}

#[cfg(feature = "c-abi-probe")]
#[path = "linking.rs"]
mod linking;
