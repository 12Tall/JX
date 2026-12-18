// Shared by the VM and generated Rust. Keep the public error strings in
// sync with the standalone backend, which imports these same constants.
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::rc::Rc;

pub const MAX_LIMIT: i32 = 16 * 1024 * 1024;
pub const MAX_PATH_BYTES: usize = 4095;
pub const INVALID_LIMIT: &str = "InvalidLimit";
pub const INVALID_PATH: &str = "InvalidPath";
pub const NOT_FOUND: &str = "NotFound";
pub const PERMISSION_DENIED: &str = "PermissionDenied";
pub const IO_ERROR: &str = "IoError";
pub const TOO_LARGE: &str = "TooLarge";
pub const INVALID_UTF8: &str = "InvalidUtf8";

fn open_error(error: io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => NOT_FOUND,
        io::ErrorKind::PermissionDenied => PERMISSION_DENIED,
        _ => IO_ERROR,
    }
}

#[cfg(unix)]
fn close_file(file: File) -> Result<(), &'static str> {
    use std::os::fd::IntoRawFd;
    unsafe extern "C" {
        fn close(fd: i32) -> i32;
    }
    // SAFETY: into_raw_fd transfers sole ownership to this call. File::drop
    // discards close errors. Retrying could close a reused descriptor.
    if unsafe { close(file.into_raw_fd()) } == 0 {
        Ok(())
    } else {
        Err(IO_ERROR)
    }
}

#[cfg(not(unix))]
fn close_file(file: File) -> Result<(), &'static str> {
    drop(file);
    Ok(())
}

fn read(path: &str, limit: i32) -> Result<String, &'static str> {
    if !(0..=MAX_LIMIT).contains(&limit) {
        return Err(INVALID_LIMIT);
    }
    if path.is_empty() || path.len() > MAX_PATH_BYTES || path.as_bytes().contains(&0) {
        return Err(INVALID_PATH);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A FIFO without a writer must not block before the metadata check.
        const O_NONBLOCK: i32 = 0o4000;
        options.custom_flags(O_NONBLOCK);
    }
    let file = options.open(path).map_err(open_error)?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(IO_ERROR);
    }
    // Read one extra byte to distinguish an exact fit, including limit = 0.
    // The opened file may change size, so metadata length is not decisive.
    let mut bytes = Vec::new();
    let count = (&file).take(limit as u64 + 1).read_to_end(&mut bytes);
    close_file(file)?;
    if count.map_err(|_| IO_ERROR)? > limit as usize {
        return Err(TOO_LARGE);
    }
    String::from_utf8(bytes).map_err(|_| INVALID_UTF8)
}

pub fn read_text(path: &str, limit: i32) -> [Rc<str>; 2] {
    match read(path, limit) {
        Ok(text) => [text.into(), "".into()],
        Err(error) => ["".into(), error.into()],
    }
}
