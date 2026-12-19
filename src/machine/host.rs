//! Linux host publication. The target has finished all linking and validation.
use std::io::{self, Write};
use std::path::Path;

#[cfg(test)]
mod tests;

// Keep this host syscall identifiable in release builds for the dependency audit.
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[inline(never)]
fn sync_file(fd: std::os::fd::BorrowedFd<'_>) -> io::Result<()> {
    crate::host::file::sync(fd)
}

pub(super) fn publish(output: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = output.with_file_name(format!(".jx-elf-{}", std::process::id()));
    if output.file_name() == temp.file_name() {
        return Err(io::Error::other("reserved output path"));
    }
    publish_new(&temp, output, bytes)
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
fn publish_new(temp: &Path, output: &Path, bytes: &[u8]) -> io::Result<()> {
    use crate::host::file;
    use std::ffi::CString;
    use std::os::fd::AsFd;
    use std::os::unix::ffi::OsStrExt;

    let temp = CString::new(temp.as_os_str().as_bytes())?;
    let output = CString::new(output.as_os_str().as_bytes())?;
    let mut handle = file::executable(&temp)?;
    let written = handle
        .write_all(bytes)
        .and_then(|()| sync_file(handle.as_fd()));
    let closed = file::close(handle);
    let result = written
        .and(closed)
        .and_then(|()| file::link(&temp, &output));
    result.and(file::remove_temp(&temp))
}

#[cfg(not(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
)))]
fn publish_new(temp: &Path, output: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::fs::{self, OpenOptions};
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o755)
        .open(temp)?;
    let result = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| {
            drop(file);
            fs::hard_link(temp, output)
        });
    let removed = fs::remove_file(temp);
    result.and(removed)
}
