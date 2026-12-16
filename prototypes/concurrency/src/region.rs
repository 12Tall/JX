//! Single-worker record publication over Linux `/dev/shm`, using positional file IO.
//!
//! The supervisor chooses the logical length and creates a fresh staging inode for
//! each attempt. The direct child gets a path and length, never a process address.
//! After reaping the child, the supervisor requires both successful exit and a
//! complete record. It unlinks the staging name and publishes only to its own
//! readers by retaining the file handle in place of the prior commit. Staging
//! bytes are encoded as two nonzero nibbles (1..=16) per logical byte, so even an
//! unwritten hole inside a file of the correct size fails validation. There is
//! no worker-supplied ready flag, length, or commit operation.
//!
//! This is crash isolation for a cooperating worker, not a sandbox or a durable
//! store. A same-UID process could bypass the API; the worker must not hand off
//! the staging file or path to descendants or other writers. Waiting is blocking,
//! with no deadline. Supervisor drop removes only owned entries, best effort;
//! if waiting fails even during drop, it leaves the directory alone. Abnormal
//! supervisor death is not covered.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::atomic::{AtomicU64, Ordering};

const PATH_ENV: &str = "JX_REGION_STAGING_PATH";
const LEN_ENV: &str = "JX_REGION_STAGING_LEN";
const STAGING: &str = "staging";
const CHUNK: usize = 2048;
static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

pub struct Supervisor {
    dir: PathBuf,
    child: Option<Child>,
    staging: bool,
    committed: Option<(File, u64)>,
}

impl Supervisor {
    /// Creates a private directory without adopting an existing path.
    pub fn new() -> io::Result<Self> {
        let mut builder = DirBuilder::new();
        builder.mode(0o700);
        loop {
            let seq = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
            let dir = Path::new("/dev/shm").join(format!("jx-region-{}-{seq}", std::process::id()));
            match builder.create(&dir) {
                Ok(()) => {
                    return Ok(Self {
                        dir,
                        child: None,
                        staging: false,
                        committed: None,
                    });
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
    }

    /// Directory for diagnostics; callers must not modify the protocol files.
    pub fn directory(&self) -> &Path {
        &self.dir
    }

    pub fn committed_len(&self) -> Option<u64> {
        self.committed.as_ref().map(|(_, len)| *len)
    }

    pub fn read_committed_at(&self, offset: u64, bytes: &mut [u8]) -> io::Result<()> {
        let (file, len) = self
            .committed
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no committed record"))?;
        check_range(*len, offset, bytes.len())?;
        read_record_at(file, offset, bytes)
    }

    /// Runs and reaps one worker. A non-success status leaves the previous commit
    /// alone; a success with incomplete staging returns `InvalidData` instead.
    /// Do not configure piped stdout or stderr: this method does not drain them.
    pub fn run(&mut self, mut command: Command, len: u64) -> io::Result<ExitStatus> {
        if crate::locks::in_sync() || crate::runtime::on_worker() || crate::handoff::in_cleanup() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "worker supervision requires a blocking context",
            ));
        }
        check_len(len)?;
        if self.child.is_some() {
            return Err(io::Error::other("previous worker was not reaped"));
        }
        self.remove_staging()?;
        let path = self.dir.join(STAGING);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        self.staging = true;
        command.env(PATH_ENV, &path).env(LEN_ENV, len.to_string());

        let result = self.spawn_and_wait(command);
        if self.child.is_some() {
            // wait() failed; don't inspect, unlink, or reuse this stage.
            return result;
        }
        let cleanup = self.remove_staging();
        let status = result?;
        cleanup?;
        if status.success() {
            validate(&file, len)?;
            self.committed = Some((file, len));
        }
        Ok(status)
    }

    fn spawn_and_wait(&mut self, mut command: Command) -> io::Result<ExitStatus> {
        let child = self.child.insert(command.spawn()?);
        let status = child.wait()?;
        self.child = None;
        Ok(status)
    }

    fn remove_staging(&mut self) -> io::Result<()> {
        if self.staging {
            match fs::remove_file(self.dir.join(STAGING)) {
                Ok(()) => (),
                Err(err) if err.kind() == io::ErrorKind::NotFound => (),
                Err(err) => return Err(err),
            }
            self.staging = false;
        }
        Ok(())
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            if child.wait().is_err() {
                return;
            }
        }
        let _ = self.remove_staging();
        // Never recursively delete other entries, even inside our directory.
        let _ = fs::remove_dir(&self.dir);
    }
}

/// A worker's bounded writer for the current attempt; it cannot publish a record.
pub struct Staging {
    file: File,
    len: u64,
}

impl Staging {
    /// Opens the existing staging inode described by `Supervisor::run`.
    pub fn from_env() -> io::Result<Self> {
        let path = std::env::var_os(PATH_ENV).ok_or_else(invalid_ticket)?;
        let len = std::env::var(LEN_ENV)
            .ok()
            .and_then(|value| value.parse().ok())
            .ok_or_else(invalid_ticket)?;
        check_len(len)?;
        let file = OpenOptions::new().write(true).open(path)?;
        Ok(Self { file, len })
    }

    /// Writes at a logical byte offset; out-of-range writes change nothing.
    pub fn write_at(&mut self, mut offset: u64, bytes: &[u8]) -> io::Result<()> {
        check_range(self.len, offset, bytes.len())?;
        let mut wire = [0; 2 * CHUNK];
        for chunk in bytes.chunks(CHUNK) {
            let encoded = &mut wire[..2 * chunk.len()];
            for (&byte, pair) in chunk.iter().zip(encoded.as_chunks_mut::<2>().0) {
                pair[0] = (byte >> 4) + 1;
                pair[1] = (byte & 15) + 1;
            }
            self.file.write_all_at(encoded, 2 * offset)?;
            offset += chunk.len() as u64;
        }
        Ok(())
    }
}

fn check_len(len: u64) -> io::Result<()> {
    // FileExt accepts u64, but Linux's positional IO uses signed file offsets.
    if len > (i64::MAX as u64) / 2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "record too large",
        ));
    }
    Ok(())
}

fn check_range(len: u64, offset: u64, count: usize) -> io::Result<()> {
    if offset.checked_add(count as u64).is_none_or(|end| end > len) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "range outside record",
        ));
    }
    Ok(())
}

fn invalid_ticket() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "missing or invalid staging parameters",
    )
}

fn incomplete() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "incomplete staging record")
}

// Callers have checked the full logical range before any positional IO.
fn read_record_at(file: &File, mut offset: u64, bytes: &mut [u8]) -> io::Result<()> {
    let mut wire = [0; 2 * CHUNK];
    for chunk in bytes.chunks_mut(CHUNK) {
        let encoded = &mut wire[..2 * chunk.len()];
        file.read_exact_at(encoded, 2 * offset)?;
        for (byte, pair) in chunk.iter_mut().zip(encoded.as_chunks::<2>().0) {
            let [hi, lo] = [pair[0], pair[1]];
            if !(1..=16).contains(&hi) || !(1..=16).contains(&lo) {
                return Err(incomplete());
            }
            *byte = ((hi - 1) << 4) | (lo - 1);
        }
        offset += chunk.len() as u64;
    }
    Ok(())
}

fn validate(file: &File, len: u64) -> io::Result<()> {
    if file.metadata()?.len() != 2 * len {
        return Err(incomplete());
    }
    let mut scratch = [0; CHUNK];
    let mut offset = 0;
    while offset < len {
        let count = (len - offset).min(CHUNK as u64) as usize;
        read_record_at(file, offset, &mut scratch[..count])?;
        offset += count as u64;
    }
    Ok(())
}
