//! Build once with rustc. The executable can also carry a JXB1 image in
//! an ELF trailer. Only the unbundled runner accepts link/run commands.
#[path = "../../src/stdlib/compare.rs"]
mod compare;
#[allow(dead_code)]
#[path = "../../src/diagnostic.rs"]
mod diagnostic;
#[allow(dead_code)]
#[path = "../../src/stdlib/file_io.rs"]
mod file_io;
#[allow(dead_code)]
#[path = "../../src/stdlib/fs.rs"]
mod fs;
#[allow(dead_code)]
#[path = "../../src/value/json_syntax.rs"]
mod json_syntax;
mod kernel;
mod library;
mod machine;
mod math;
mod net;
mod numeric;
#[allow(dead_code)]
#[path = "../../src/stdlib/ops.rs"]
mod ops;
mod pattern;
use math::elementary;
#[allow(dead_code)]
#[path = "../../src/stdlib/tui/driver.rs"]
mod driver;
#[path = "../../src/stdlib/tui/render.rs"]
mod render;
#[path = "../../src/formatter/save.rs"]
mod save;
mod scan;
#[allow(dead_code)]
#[path = "../../src/stdlib/scheduling.rs"]
mod scheduling;
mod services;
#[path = "../../src/stdlib/system.rs"]
mod system;
#[path = "../../src/stdlib/system_io.rs"]
mod system_io;
mod value;
#[path = "../../src/stdlib/waits.rs"]
mod waits;

use std::{
    env,
    ffi::CString,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::ExitCode,
};
type Error = String;
type Result<T> = std::result::Result<T, Error>;
const MARKER: &[u8; 8] = b"JXB1END!";
// The input limit covers the entire file, including JXE1 hex framing.
const MAX: u64 = fs::MAX_LIMIT as u64;

fn embedded(file: &mut File) -> std::io::Result<Option<String>> {
    let mut buf = [0u8; 16];
    file.seek(SeekFrom::End(-16))?;
    file.read_exact(&mut buf)?;
    if &buf[8..] != MARKER {
        return Ok(None);
    }
    let n = u64::from_le_bytes(buf[..8].try_into().unwrap());
    if n > MAX {
        return Err(std::io::Error::other("oversized program"));
    }
    file.seek(SeekFrom::End(-16 - (n as i64)))?;
    let mut s = String::new();
    file.take(n).read_to_string(&mut s)?;
    Ok(Some(s))
}

// The JX backend supplies the complete ELF. Check its transport and fixed
// layout here. This does not validate machine code. Link trusted inputs only.
fn native_image(program: &str) -> Result<Vec<u8>> {
    let hex = program
        .strip_prefix("JXE1\n")
        .and_then(|s| s.strip_suffix('\n'))
        .ok_or("invalid native image")?;
    if hex.len() <= 2 * 176
        || !hex.len().is_multiple_of(2)
        || !hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("invalid native hex".into());
    }
    let image = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect::<Vec<_>>();
    let quad = |i| u64::from_le_bytes(image[i..i + 8].try_into().unwrap());
    if &image[..7] != b"\x7fELF\x02\x01\x01"
        || quad(16) != 0x00000001_003e0002
        || quad(24) != 0x400000 + 176
        || quad(32) != 64
        || quad(40) != 0
        || &image[52..58] != [64, 0, 56, 0, 2, 0].as_slice()
        || quad(64) != 0x00000005_00000001
        || quad(72) != 0
        || quad(80) != 0x400000
        || quad(96) != image.len() as u64
        || quad(104) != quad(96)
        || quad(112) != 4096
        || quad(120) != 0x00000006_6474e551
    {
        return Err("invalid native ELF layout".into());
    }
    Ok(image)
}

fn publish(
    path: &Path,
    write: impl FnOnce(&mut File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    let parent = path
        .parent()
        .and_then(Path::to_str)
        .ok_or_else(|| Error::other("invalid output path"))?;
    let dir = file_io::directory(if parent.is_empty() { "." } else { parent })?;
    let dest = CString::new(
        path.file_name()
            .ok_or_else(|| Error::other("missing output name"))?
            .as_encoded_bytes(),
    )?;
    // Never expose a partial ELF, or replace an existing output on failure.
    for attempt in 0..64 {
        let tmp = CString::new(format!(".jxb-{}-{attempt}", std::process::id()))?;
        if tmp == dest {
            continue;
        }
        let mut out = match file_io::create(&dir, &tmp) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let result = (|| {
            write(&mut out)?;
            out.set_permissions(std::fs::Permissions::from_mode(0o700))?;
            out.sync_all()?;
            file_io::close(out)?;
            file_io::rename_new(&dir, &tmp, &dest)
        })();
        if result.is_err() {
            let _ = file_io::unlink(&dir, &tmp);
        }
        return result;
    }
    Err(Error::other("cannot create temporary output"))
}

fn main_inner() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let mut host = File::open("/proc/self/exe")?;
    let usage = "usage: jxb run FILE.jxb [ARG ...] | jxb link FILE.jxb|FILE.jxe NEW";
    let source = if let Some(code) = embedded(&mut host)? {
        code
    } else {
        let command = args.next().ok_or(usage)?;
        let path = args.next().ok_or(usage)?;
        let mut code = String::new();
        File::open(&path)?.take(MAX + 1).read_to_string(&mut code)?;
        if code.len() as u64 > MAX {
            return Err("oversized program".into());
        }
        if command == "link" {
            let dest = args.next().ok_or(usage)?;
            if args.next().is_some() {
                return Err(usage.into());
            }
            if code.starts_with("JXE1\n") {
                let image = native_image(&code)?;
                publish(Path::new(&dest), |out| out.write_all(&image))?;
            } else {
                machine::Program::load(&code)?;
                host.rewind()?;
                publish(Path::new(&dest), |out| {
                    std::io::copy(&mut host, out)?;
                    out.write_all(code.as_bytes())?;
                    out.write_all(&(code.len() as u64).to_le_bytes())?;
                    out.write_all(MARKER)
                })?;
            }
            return Ok(());
        }
        if command != "run" {
            return Err(usage.into());
        }
        code
    };
    fs::set_args(args.collect());
    machine::Program::load(&source)?.run()?;
    Ok(())
}

fn main() -> ExitCode {
    let outcome = main_inner();
    library::close_screen();
    match outcome {
        Ok(()) => ExitCode::from(fs::exit_code()),
        Err(e) => {
            // Like the seed VM, escape control characters so thrown text
            // cannot forge terminal output.
            let message = e.to_string();
            let mut text = String::with_capacity(message.len());
            for ch in message.chars() {
                if ch.is_control() {
                    text.extend(ch.escape_default());
                } else {
                    text.push(ch);
                }
            }
            eprintln!("jxb: {text}");
            ExitCode::FAILURE
        }
    }
}
