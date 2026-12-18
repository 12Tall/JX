//! Linux host publication. The target has finished all linking and validation.
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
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
    use std::os::fd::AsRawFd;

    const SYS_FSYNC: i64 = 74;
    loop {
        let result: i64;
        // SAFETY: the borrow keeps the descriptor open. Linux x86-64 fsync
        // takes no pointers and returns zero or a negated errno. Keep the
        // default memory clobber to order file writes before synchronization.
        unsafe {
            std::arch::asm!(
                "syscall",
                inlateout("rax") SYS_FSYNC => result,
                in("rdi") i64::from(fd.as_raw_fd()),
                lateout("rcx") _, lateout("r11") _,
                options(nostack),
            );
        }
        if result == 0 {
            return Ok(());
        }
        let error = io::Error::from_raw_os_error(-result as i32);
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

fn sync_output(file: &fs::File) -> io::Result<()> {
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    {
        use std::os::fd::AsFd;
        sync_file(file.as_fd())
    }
    #[cfg(not(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    )))]
    {
        file.sync_all()
    }
}

pub(super) fn publish(output: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = output.with_file_name(format!(".jx-elf-{}", std::process::id()));
    if output.file_name() == temp.file_name() {
        return Err(io::Error::other("reserved output path"));
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o755)
        .open(&temp)?;
    let result = file
        .write_all(bytes)
        .and_then(|()| sync_output(&file))
        .and_then(|()| {
            drop(file);
            fs::hard_link(&temp, output)
        });
    let removed = fs::remove_file(temp);
    result.and(removed)
}
