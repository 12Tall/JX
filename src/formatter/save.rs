use std::fs::{self, File, Metadata, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

// Linux O_PATH pins an inode without opening a swapped-in device or FIFO for I/O.
const O_PATH: i32 = 0o10000000; // Linux x86-64

fn pin(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(O_PATH)
        .open(path)
}

fn fd_path(file: &File) -> PathBuf {
    Path::new("/proc/self/fd").join(file.as_raw_fd().to_string())
}

fn same_inode(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

fn unchanged(a: &Metadata, b: &Metadata) -> bool {
    same_inode(a, b)
        && a.mode() == b.mode()
        && a.nlink() == b.nlink()
        && a.len() == b.len()
        && (a.mtime(), a.mtime_nsec()) == (b.mtime(), b.mtime_nsec())
        && (a.ctime(), a.ctime_nsec()) == (b.ctime(), b.ctime_nsec())
}

// A rename replaces the inode. Mode bits alone cannot describe an ACL,
// and enabling the original group bits on a freshly created file can grant
// access to a different set of users. Refuse metadata we cannot preserve.
fn check_attributes(file: &File) -> io::Result<()> {
    unsafe extern "C" {
        fn flistxattr(fd: std::ffi::c_int, list: *mut std::ffi::c_char, size: usize) -> isize;
    }
    // SAFETY: the borrowed descriptor remains open. Linux defines a zero-size
    // request as a length query; it never dereferences the null buffer.
    match unsafe { flistxattr(file.as_raw_fd(), std::ptr::null_mut(), 0) } {
        0 => Ok(()),
        -1 => Err(io::Error::last_os_error()),
        _ => Err(io::Error::other(
            "cannot preserve ACLs or extended attributes",
        )),
    }
}

fn stale() -> io::Error {
    io::Error::other("source changed; refusing to overwrite it")
}

pub(super) fn replace(path: &Path, original: &str, formatted: &str) -> io::Result<()> {
    let before = fs::symlink_metadata(path)?;
    if !before.is_file() || before.nlink() != 1 || before.mode() & 0o7000 != 0 {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "expected a regular file with one link and no special mode bits",
        ));
    }
    if before.permissions().readonly() {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "source is read-only",
        ));
    }
    if before.len() != original.len() as u64 {
        return Err(stale());
    }

    let name = path.file_name().ok_or(ErrorKind::InvalidInput)?;
    let dir = pin(&path.parent().unwrap_or(Path::new("")).join("."))?;
    let sibling = fd_path(&dir);
    let dest = sibling.join(name);
    let handle = pin(&dest)?;
    if !unchanged(&before, &handle.metadata()?) {
        return Err(stale());
    }
    // Require actual write access too: directory write access alone permits rename.
    let source = OpenOptions::new()
        .read(true)
        .write(true)
        .open(fd_path(&handle))?;

    check_attributes(&source)?;
    let mut temp = Temp::create(&sibling, &dest)?;
    check_attributes(&temp.file)?;
    let created = temp.file.metadata()?;
    if (created.uid(), created.gid()) != (before.uid(), before.gid()) {
        return Err(io::Error::other("cannot preserve file owner or group"));
    }
    temp.file.write_all(formatted.as_bytes())?;
    temp.file.flush()?;
    let mode = before.mode() & 0o777;
    temp.file.set_permissions(Permissions::from_mode(mode))?;
    temp.file.sync_all()?;
    let staged = temp.file.metadata()?;
    check_attributes(&temp.file)?;
    if staged.nlink() != 1
        || (staged.uid(), staged.gid()) != (before.uid(), before.gid())
        || staged.len() != formatted.len() as u64
        || staged.mode() & 0o7777 != mode
    {
        return Err(io::Error::other("temporary file changed"));
    }

    let mut bytes = Vec::new();
    source
        .take(original.len() as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes != original.as_bytes() {
        return Err(stale());
    }
    if !unchanged(&staged, &fs::symlink_metadata(&temp.path)?) {
        return Err(io::Error::other("temporary file changed"));
    }
    if !unchanged(&before, &fs::symlink_metadata(path)?)
        || !unchanged(&before, &fs::symlink_metadata(&dest)?)
    {
        return Err(stale());
    }
    // rename is atomic, but Linux has no rename conditioned on the destination inode.
    fs::rename(&temp.path, &dest)?;
    temp.committed = true;
    Ok(())
}

struct Temp {
    path: PathBuf,
    file: File,
    committed: bool,
}

impl Temp {
    fn create(dir: &Path, dest: &Path) -> io::Result<Self> {
        for _ in 0..128 {
            let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let path = dir.join(format!(".jx-fmt-{}-{id}.tmp", std::process::id()));
            if path == dest {
                continue;
            }
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(file) => {
                    return Ok(Self {
                        path,
                        file,
                        committed: false,
                    });
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(
            ErrorKind::AlreadyExists,
            "no free formatter temporary name",
        ))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        if !self.committed
            && let (Ok(open), Ok(named)) = (self.file.metadata(), fs::symlink_metadata(&self.path))
            && same_inode(&open, &named)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{fs::symlink, net::UnixListener};

    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Self {
            loop {
                let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
                let path =
                    std::env::temp_dir().join(format!("jx-save-test-{}-{id}", std::process::id()));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("{e}"),
                }
            }
        }

        fn source(&self, mode: u32) -> PathBuf {
            let path = self.0.join("source.jx");
            fs::write(&path, "old\n").unwrap();
            fs::set_permissions(&path, Permissions::from_mode(mode)).unwrap();
            path
        }

        fn assert_entries(&self, n: usize) {
            assert_eq!(fs::read_dir(&self.0).unwrap().count(), n);
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn replaces_inode_preserving_rwx_and_unrelated_files() {
        let dir = Dir::new();
        let path = dir.source(0o751);
        let other = dir.0.join("unrelated.jx");
        fs::write(&other, "leave me").unwrap();
        let mut old = File::open(&path).unwrap();
        replace(&path, "old\n", "新\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "新\n");
        let meta = fs::metadata(&path).unwrap();
        assert_eq!(meta.mode() & 0o7777, 0o751);
        assert!(!same_inode(&meta, &old.metadata().unwrap()));
        let mut text = String::new();
        old.read_to_string(&mut text).unwrap();
        assert_eq!(text, "old\n");
        assert_eq!(fs::read_to_string(other).unwrap(), "leave me");
        dir.assert_entries(2);
    }

    #[test]
    fn rejects_stale_content_and_cleans_temp() {
        let dir = Dir::new();
        let path = dir.source(0o600);
        for original in ["OLD\n", "old"] {
            assert!(replace(&path, original, "new\n").is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), "old\n");
            dir.assert_entries(1);
        }
    }

    #[test]
    fn rejects_links_and_non_regular_entries() {
        let dir = Dir::new();
        let path = dir.source(0o600);
        let link = dir.0.join("symlink.jx");
        let hard = dir.0.join("hard.jx");
        let socket = dir.0.join("socket");
        let _listener = UnixListener::bind(&socket).unwrap();
        symlink(&path, &link).unwrap();
        for bad in [&link, &socket, &dir.0] {
            assert_eq!(
                replace(bad, "old\n", "new\n").unwrap_err().kind(),
                ErrorKind::InvalidInput
            );
        }
        fs::hard_link(&path, &hard).unwrap();
        assert_eq!(
            replace(&path, "old\n", "new\n").unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(&hard).unwrap(), "old\n");
        dir.assert_entries(4);
    }

    #[test]
    fn rejects_read_only_and_special_modes() {
        let dir = Dir::new();
        for (mode, kind) in [
            (0o444, ErrorKind::PermissionDenied),
            (0o1600, ErrorKind::InvalidInput),
        ] {
            let path = dir.source(mode);
            assert_eq!(replace(&path, "old\n", "new\n").unwrap_err().kind(), kind);
            assert_eq!(fs::read_to_string(&path).unwrap(), "old\n");
            dir.assert_entries(1);
            fs::remove_file(&path).unwrap();
        }
    }

    #[test]
    fn cleanup_does_not_remove_a_substituted_temp_entry() {
        let dir = Dir::new();
        let temp = Temp::create(&dir.0, &dir.0.join("source.jx")).unwrap();
        let name = temp.path.clone();
        fs::rename(&name, dir.0.join("moved")).unwrap();
        fs::write(&name, "unrelated").unwrap();
        drop(temp);
        assert_eq!(fs::read_to_string(name).unwrap(), "unrelated");
        dir.assert_entries(2);
    }
}
