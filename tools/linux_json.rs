//! Shared build flags for freestanding Linux x86-64 services.
pub fn compile(mut rustc: std::process::Command, source: &str, out: &std::path::Path) {
    let status = rustc
        .args([
            "--edition=2024",
            "-Cpanic=abort",
            "-Clto=fat",
            "-Copt-level=s",
            "-Ccodegen-units=1",
            "-Crelocation-model=pic",
            "-Clinker=rust-lld",
            "-Clinker-flavor=ld.lld",
            "-Clink-arg=-Tsrc/machine/x64/reader.ld",
            "-Clink-arg=--oformat=binary",
            "-Clink-arg=--no-dynamic-linker",
            "-Clink-arg=-Bsymbolic",
            source,
            "-o",
        ])
        .arg(out)
        .status()
        .expect("run rustc for Linux runtime service");
    assert!(
        status.success(),
        "cannot build Linux runtime service {source}"
    );
}
