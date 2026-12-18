//! Linux host publication. The target has finished all linking and validation.
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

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
        .and_then(|()| file.sync_all())
        .and_then(|()| {
            drop(file);
            fs::hard_link(&temp, output)
        });
    let removed = fs::remove_file(temp);
    result.and(removed)
}
