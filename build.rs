#[path = "tools/linux_json.rs"]
mod linux_json;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux")
        && std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64")
    {
        linux_services();
    }
    #[cfg(feature = "c-abi-probe")]
    fixture::build();
}

// Build once with the JX compiler. No toolchain is invoked by jx build.
// Avoid pulling in a target CRT, including for musl.
fn linux_services() {
    use std::{env, path::PathBuf, process::Command};
    for file in [
        "src/machine/x64/reader.rs",
        "src/machine/x64/service_numeric.rs",
        "src/machine/x64/service_regex.rs",
        "src/machine/x64/service_tui.rs",
        "src/machine/x64/service_screen.rs",
        "src/stdlib/tui",
        "src/stdlib/elementary.rs",
        "src/stdlib/elementary.S",
        "src/stdlib/elementary_call.rs",
        "src/machine/x64/service_common.rs",
        "src/machine/x64/service_heap.rs",
        "src/machine/x64/service_alloc.rs",
        "src/machine/x64/service_message.rs",
        "compiler/host/numeric.rs",
        "compiler/host/pattern.rs",
        "src/stdlib/regex",
        "src/stdlib/numeric",
        "tools/linux_json.rs",
        "src/machine/x64/reader_common.rs",
        "src/machine/x64/freestanding.rs",
        "src/machine/x64/reader.ld",
        "src/value/json_syntax.rs",
    ] {
        println!("cargo:rerun-if-changed={file}");
    }
    for (name, source) in [
        ("json_reader", "src/machine/x64/reader.rs"),
        ("regex", "src/machine/x64/service_regex.rs"),
        ("tui", "src/machine/x64/service_tui.rs"),
        ("screen", "src/machine/x64/service_screen.rs"),
        ("numeric", "src/machine/x64/service_numeric.rs"),
    ] {
        let mut rustc = Command::new(env::var_os("RUSTC").unwrap());
        rustc.arg("--target").arg(env::var_os("TARGET").unwrap());
        if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("musl") {
            rustc.args(["-Clink-self-contained=no", "-Ctarget-feature=-crt-static"]);
        }
        let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join(format!("{name}.bin"));
        linux_json::compile(rustc, source, &out);
    }
}

#[cfg(feature = "c-abi-probe")]
mod fixture {
    use std::{env, fs, path::Path, process::Command};

    fn run(dir: &Path, tool: &str, args: &[&str]) -> String {
        let result = Command::new(tool)
            .args(args)
            .current_dir(dir)
            .env("LC_ALL", "C")
            .output()
            .unwrap_or_else(|e| panic!("cannot run {tool}: {e}"));
        assert!(
            result.status.success(),
            "{tool}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    }

    pub fn build() {
        let target = env::var("TARGET").unwrap();
        assert!(
            matches!(
                target.as_str(),
                "x86_64-unknown-linux-gnu" | "x86_64-unknown-linux-musl"
            ) && env::var("HOST")
                .unwrap()
                .starts_with("x86_64-unknown-linux-"),
            "c-abi-probe requires a Linux x86-64 host and target"
        );
        println!("cargo:rerun-if-changed=tools/linux_abi/probe.c");
        println!("cargo:rerun-if-changed=tools/linux_abi/probe.h");
        let out = env::var("OUT_DIR").unwrap();
        let dir = Path::new(&out);
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/linux_abi/probe.c");
        run(
            dir,
            "cc",
            &[
                "-std=c11",
                "-m64",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-Os",
                "-ffreestanding",
                "-fno-asynchronous-unwind-tables",
                "-fno-stack-protector",
                "-ffunction-sections",
                "-c",
                source.to_str().unwrap(),
                "-o",
                "probe.o",
            ],
        );
        // Keep the bundled fixture stricter than external objects: each
        // function must occupy its own complete, relocation-free section.
        assert!(
            run(dir, "readelf", &["-r", "probe.o"]).contains("There are no relocations"),
            "C probe requires relocation"
        );
        let symbols = run(dir, "nm", &["-S", "--defined-only", "probe.o"]);
        for name in ["jx_probe_mix", "jx_probe_sum"] {
            let file = format!("{name}.bin");
            run(
                dir,
                "objcopy",
                &[
                    "-O",
                    "binary",
                    "-j",
                    &format!(".text.{name}"),
                    "probe.o",
                    &file,
                ],
            );
            let size = fs::metadata(dir.join(&file)).unwrap().len();
            assert!(
                size > 0
                    && symbols.lines().any(|line| {
                        let fields = line.split_whitespace().collect::<Vec<_>>();
                        let [offset, len, "T", symbol] = fields.as_slice() else {
                            return false;
                        };
                        *symbol == name
                            && u64::from_str_radix(offset, 16) == Ok(0)
                            && u64::from_str_radix(len, 16) == Ok(size)
                    }),
                "missing or non-isolated C function {name}"
            );
        }
        run(dir, "ar", &["rcs", "libjx_abi_probe.a", "probe.o"]);
        println!("cargo:rustc-link-search=native={out}");
        println!("cargo:rustc-link-lib=static=jx_abi_probe");
    }
}
