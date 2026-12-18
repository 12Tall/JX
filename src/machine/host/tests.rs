use super::publish;
use crate::module::tests::Fixture;
use std::{fs, io};

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
mod linux {
    use super::{Fixture, fs, io};
    use crate::machine::host::sync_file;
    use io::{Read, Write};
    use std::os::fd::{AsFd, OwnedFd};
    use std::os::unix::net::UnixStream;

    #[test]
    fn sync_preserves_the_callers_open_file_and_offset() {
        let dir = Fixture::new();
        let path = dir.0.join("image");
        let mut file = fs::File::create(&path).unwrap();
        file.write_all(b"first").unwrap();
        sync_file(file.as_fd()).unwrap();
        file.write_all(b"second").unwrap();
        sync_file(file.as_fd()).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"firstsecond");
    }

    #[test]
    fn sync_returns_the_same_errno_as_std_on_a_live_socket() {
        let (socket, mut peer) = UnixStream::pair().unwrap();
        let mut file = fs::File::from(OwnedFd::from(socket));
        let reference = file.sync_all().unwrap_err();
        assert_eq!(reference.kind(), io::ErrorKind::InvalidInput);
        let error = sync_file(file.as_fd()).unwrap_err();
        assert_eq!(error.raw_os_error(), reference.raw_os_error());
        file.write_all(b"x").unwrap();
        let mut byte = [0];
        peer.read_exact(&mut byte).unwrap();
        assert_eq!(&byte, b"x");
    }
}

#[test]
fn publish_removes_its_temporary_name_without_replacing_an_output() {
    let dir = Fixture::new();
    let output = dir.0.join("app");
    publish(&output, b"original").unwrap();
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    let error = publish(&output, b"replacement").unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&output).unwrap(), b"original");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn publish_leaves_a_preexisting_temporary_name_alone() {
    let dir = Fixture::new();
    let temp = dir.write(&format!(".jx-elf-{}", std::process::id()), "reserved");
    let output = dir.0.join("app");
    let error = publish(&output, b"replacement").unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(temp).unwrap(), b"reserved");
    assert!(!output.try_exists().unwrap());
}
