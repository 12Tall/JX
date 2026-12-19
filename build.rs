// The optional interoperability fixture is never linked into normal builds.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(feature = "c-abi-probe")]
    fixture::build();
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
        // The direct ELF emitter accepts only complete, self-contained
        // functions. It is not an object linker and cannot resolve relocations.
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
