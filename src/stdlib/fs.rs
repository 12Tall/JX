// Shared by the VM and generated Rust. Keep the public error strings in
// sync with the standalone backend, which imports these same constants.
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

pub const MAX_LIMIT: i32 = 16 * 1024 * 1024;
pub const MAX_PATH_BYTES: usize = 4095;
pub const INVALID_LIMIT: &str = "InvalidLimit";
pub const INVALID_PATH: &str = "InvalidPath";
pub const NOT_FOUND: &str = "NotFound";
pub const PERMISSION_DENIED: &str = "PermissionDenied";
pub const IO_ERROR: &str = "IoError";
pub const TOO_LARGE: &str = "TooLarge";
pub const INVALID_UTF8: &str = "InvalidUtf8";
pub const ALREADY_EXISTS: &str = "AlreadyExists";
pub const ARG_OUT_OF_RANGE: &str = "ArgOutOfRange";
pub const WOULD_BLOCK: &str = "WouldBlock";
pub const BROKEN_PIPE: &str = "BrokenPipe";

// The first slot is protected by the checked-binding pass. For writes it
// keeps the original text alive until the caller extracts its byte length.
type Pair = [Rc<str>; 2];
type ResultOf<T> = Result<T, &'static str>;

fn pair(result: ResultOf<impl Into<Rc<str>>>) -> Pair {
    match result {
        Ok(data) => [data.into(), "".into()],
        Err(error) => ["".into(), error.into()],
    }
}

fn validate_path(path: &str) -> ResultOf<()> {
    if path.is_empty() || path.len() > MAX_PATH_BYTES || path.as_bytes().contains(&0) {
        Err(INVALID_PATH)
    } else {
        Ok(())
    }
}

pub fn join_path(base: &str, part: &str) -> Pair {
    pair((|| {
        validate_path(base)?;
        validate_path(part)?;
        if part.starts_with('/') {
            return Err(INVALID_PATH);
        }
        let joined = format!("{}/{part}", base.trim_end_matches('/'));
        validate_path(&joined)?;
        Ok(joined)
    })())
}

fn open_error(error: io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => NOT_FOUND,
        io::ErrorKind::PermissionDenied => PERMISSION_DENIED,
        _ => IO_ERROR,
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
unsafe extern "C" {
    fn syscall(n: std::ffi::c_long, ...) -> std::ffi::c_long;
}

#[cfg(unix)]
fn close_file(file: File) -> Result<(), &'static str> {
    use std::os::fd::IntoRawFd;
    // SAFETY: into_raw_fd transfers sole ownership to this call. File::drop
    // discards errors and musl close() masks EINTR. Inspect the kernel result
    // directly on Linux x86-64. Retrying could close a reused descriptor.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    let status = unsafe { syscall(3, file.into_raw_fd()) };
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    let status = {
        unsafe extern "C" {
            fn close(fd: i32) -> i32;
        }
        unsafe { close(file.into_raw_fd()) }
    };
    if status == 0 { Ok(()) } else { Err(IO_ERROR) }
}

#[cfg(not(unix))]
fn close_file(file: File) -> Result<(), &'static str> {
    drop(file);
    Ok(())
}

fn stream_error(error: io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::WouldBlock => WOULD_BLOCK,
        io::ErrorKind::BrokenPipe => BROKEN_PIPE,
        _ => IO_ERROR,
    }
}

fn retry<T>(mut operation: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    loop {
        match operation() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            other => return other,
        }
    }
}

// Never let the stream prefetch past the one extra byte used to detect
// overflow. A later readStdin call must see the remaining bytes.
fn read_bytes(mut reader: impl Read, limit: i32) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut buf = [0u8; 8192];
    let max = limit as usize + 1;
    while bytes.len() < max {
        let want = buf.len().min(max - bytes.len());
        let n = retry(|| reader.read(&mut buf[..want]))?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&buf[..n]);
    }
    Ok(bytes)
}

fn decode(bytes: Vec<u8>, limit: i32) -> ResultOf<String> {
    if bytes.len() > limit as usize {
        return Err(TOO_LARGE);
    }
    String::from_utf8(bytes).map_err(|_| INVALID_UTF8)
}

fn read_file(path: &str, limit: i32) -> ResultOf<String> {
    if !(0..=MAX_LIMIT).contains(&limit) {
        return Err(INVALID_LIMIT);
    }
    validate_path(path)?;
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
    let bytes = if retry(|| file.metadata()).is_ok_and(|m| m.is_file()) {
        read_bytes(&file, limit).map_err(|_| IO_ERROR)
    } else {
        Err(IO_ERROR)
    };
    close_file(file)?;
    decode(bytes?, limit)
}

pub fn read_text(path: &str, limit: i32) -> Pair {
    pair(read_file(path, limit))
}

struct StandardInput;

impl Read for StandardInput {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        unsafe extern "C" {
            fn read(fd: i32, buf: *mut u8, count: usize) -> isize;
        }
        // SAFETY: buf is writable for the entire requested length. The
        // process owns descriptor 0, so this wrapper must not close it.
        let n = unsafe { read(0, buf.as_mut_ptr(), buf.len()) };
        usize::try_from(n).map_err(|_| io::Error::last_os_error())
    }
}

pub fn read_stdin(limit: i32) -> Pair {
    pair(if (0..=MAX_LIMIT).contains(&limit) {
        read_bytes(StandardInput, limit)
            .map_err(stream_error)
            .and_then(|bytes| decode(bytes, limit))
    } else {
        Err(INVALID_LIMIT)
    })
}

fn check_size(text: &str) -> ResultOf<()> {
    if text.len() > MAX_LIMIT as usize {
        Err(TOO_LARGE)
    } else {
        Ok(())
    }
}

pub fn write_text_new(path: &str, text: &Rc<str>) -> Pair {
    pair((|| {
        validate_path(path)?;
        let (parent, name) = match path.rsplit_once('/') {
            Some(("", name)) => ("/", name),
            Some(pair) => pair,
            None => (".", path),
        };
        if matches!(name, "" | "." | "..") {
            return Err(INVALID_PATH);
        }
        check_size(text)?;
        publish(parent, name, text.as_bytes())?;
        Ok(text.clone())
    })())
}

// The Linux x86-64 syscall is available even when the musl runtime has no
// renameat2 wrapper. Never fall back to a check followed by ordinary rename.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn publish(parent: &str, name: &str, bytes: &[u8]) -> ResultOf<()> {
    use std::ffi::{CString, c_char, c_long};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::OpenOptionsExt;

    unsafe extern "C" {
        fn openat(dir: i32, path: *const c_char, flags: i32, ...) -> i32;
        fn unlinkat(dir: i32, path: *const c_char, flags: i32) -> i32;
    }
    const O_PATH: i32 = 0o10000000;
    const O_DIRECTORY: i32 = 0o200000;
    const O_EXCL_CREATE_WRONLY_CLOEXEC: i32 = 0o2000301;
    const SYS_RENAMEAT2: c_long = 316;
    const RENAME_NOREPLACE: u32 = 1;

    // Resolve the directory once, including through parent symlinks. O_PATH
    // allows creation with search and write permissions but no read permission.
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(O_PATH | O_DIRECTORY)
        .open(parent)
        .map_err(open_error)?;
    let fd = dir.as_raw_fd();
    let result = (|| {
        let dest = CString::new(name).map_err(|_| INVALID_PATH)?;
        for attempt in 0..64 {
            let tmp = format!(".jx-{}-{attempt}", std::process::id());
            if tmp == name {
                continue;
            }
            let tmp = CString::new(tmp).unwrap();
            let opened = retry(|| {
                // SAFETY: dir is live, tmp is a valid C string and O_CREAT
                // receives a mode_t. Only success transfers a new descriptor.
                let raw =
                    unsafe { openat(fd, tmp.as_ptr(), O_EXCL_CREATE_WRONLY_CLOEXEC, 0o600u32) };
                if raw < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    // SAFETY: the new descriptor is exclusively owned here.
                    Ok(unsafe { File::from_raw_fd(raw) })
                }
            });
            let mut file = match opened {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(open_error(e)),
            };
            let written = file.write_all(bytes).map_err(|_| IO_ERROR);
            let rename = || {
                // SAFETY: both names remain valid relative to the pinned
                // directory. Flags and syscall number are Linux x86-64 ABI.
                let status = unsafe {
                    syscall(
                        SYS_RENAMEAT2,
                        fd,
                        tmp.as_ptr(),
                        fd,
                        dest.as_ptr(),
                        RENAME_NOREPLACE,
                    )
                };
                if status == 0 {
                    Ok(())
                } else {
                    Err(io::Error::last_os_error())
                }
            };
            let result = written.and(close_file(file)).and_then(|()| {
                retry(rename).map_err(|e| {
                    if e.kind() == io::ErrorKind::AlreadyExists {
                        ALREADY_EXISTS
                    } else {
                        open_error(e)
                    }
                })
            });
            if result.is_err() {
                // SAFETY: unlink only the name we successfully created.
                // A cleanup failure must not obscure the primary failure.
                while unsafe { unlinkat(fd, tmp.as_ptr(), 0) } != 0 {
                    if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                        break;
                    }
                }
            }
            return result;
        }
        Err(IO_ERROR)
    })();
    result.and(close_file(dir))
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
fn publish(_: &str, _: &str, _: &[u8]) -> ResultOf<()> {
    Err(IO_ERROR)
}

static STDERR_NEEDS_LF: AtomicBool = AtomicBool::new(false);

fn write_stream(fd: i32, text: &Rc<str>) -> ResultOf<Rc<str>> {
    unsafe extern "C" {
        fn write(fd: i32, buf: *const u8, count: usize) -> isize;
    }
    check_size(text)?;
    if fd == 1 {
        // Keep earlier print calls in order. Do not leave a failed user
        // write buffered in Rust's stdout for a later implicit retry.
        io::stdout().flush().map_err(stream_error)?;
    }
    let mut rest = text.as_bytes();
    while !rest.is_empty() {
        let n = retry(|| {
            // SAFETY: rest remains readable for this call. The stream is
            // borrowed, and Rust's Unix startup already ignores SIGPIPE.
            let n = unsafe { write(fd, rest.as_ptr(), rest.len()) };
            usize::try_from(n).map_err(|_| io::Error::last_os_error())
        })
        .map_err(stream_error)?;
        if n == 0 {
            return Err(IO_ERROR);
        }
        if fd == 2 {
            STDERR_NEEDS_LF.store(rest[n - 1] != b'\n', Ordering::Relaxed);
        }
        rest = &rest[n..];
    }
    Ok(text.clone())
}

pub fn write_stdout(text: &Rc<str>) -> Pair {
    pair(write_stream(1, text))
}

pub fn write_stderr(text: &Rc<str>) -> Pair {
    pair(write_stream(2, text))
}

pub fn ensure_diagnostic_line() {
    if STDERR_NEEDS_LF.swap(false, Ordering::Relaxed) {
        let _ = io::stderr().write_all(b"\n");
    }
}

static ARGS: OnceLock<Vec<OsString>> = OnceLock::new();
static EXIT_CODE: AtomicU8 = AtomicU8::new(0);

// The driver initializes this even when no arguments were supplied. Only
// standalone Rust programs use the default process argument tail.
pub fn set_args(args: Vec<OsString>) {
    ARGS.set(args)
        .expect("program arguments already initialized");
}

fn args() -> &'static [OsString] {
    ARGS.get_or_init(|| std::env::args_os().skip(1).collect())
}

pub fn arg_count() -> i32 {
    args().len() as i32
}

pub fn arg(index: i32) -> Pair {
    pair(
        args()
            .get(index as usize)
            .ok_or(ARG_OUT_OF_RANGE)
            .and_then(|arg| arg.to_str().ok_or(INVALID_UTF8)),
    )
}

pub fn set_exit_code(code: i32) -> ResultOf<i32> {
    let code = u8::try_from(code).map_err(|_| "exit code must be in 0..255")?;
    EXIT_CODE.store(code, Ordering::Relaxed);
    Ok(0)
}

pub fn exit_code() -> u8 {
    EXIT_CODE.load(Ordering::Relaxed)
}
