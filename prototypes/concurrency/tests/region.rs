#![cfg(target_os = "linux")]
use jx_concurrency_probe::{
    locks::{Cell, sync},
    region::{Staging, Supervisor},
    runtime::{Exit, Group, Policy},
};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{self, Command};

const MODE: &str = "JX_REGION_TEST_MODE";
const SEED: &str = "JX_REGION_TEST_SEED";
const LEN: usize = 10_003;
const CRASH: i32 = 73;

fn payload(seed: u8) -> Vec<u8> {
    (0..LEN).map(|i| (i as u8).wrapping_add(seed)).collect()
}

fn worker(mode: &str, seed: u8) -> Command {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--ignored", "--exact", "worker_entry", "--nocapture"])
        .stdout(process::Stdio::null())
        .env(MODE, mode)
        .env(SEED, seed.to_string());
    cmd
}

#[test]
#[ignore = "subprocess entry point"]
fn worker_entry() {
    let Ok(mode) = std::env::var(MODE) else {
        return;
    };
    let bytes = payload(std::env::var(SEED).unwrap().parse().unwrap());
    let mut staging = Staging::from_env().unwrap();
    match mode.as_str() {
        "publish" | "full-crash" => {
            let midpoint = LEN / 2;
            staging
                .write_at(midpoint as u64, &bytes[midpoint..])
                .unwrap();
            staging.write_at(0, &bytes[..midpoint]).unwrap();
            if mode == "full-crash" {
                process::exit(CRASH);
            }
            staging.write_at(LEN as u64, &[]).unwrap();
            for (offset, data) in [(LEN as u64 - 1, &b"XX"[..]), (u64::MAX, &b"X"[..])] {
                assert_eq!(
                    staging.write_at(offset, data).unwrap_err().kind(),
                    ErrorKind::InvalidInput
                );
            }
        }
        "mid-crash" | "short" => {
            staging.write_at(0, &bytes[..LEN / 2]).unwrap();
            if mode == "mid-crash" {
                // First fragment definitely written; the second is never attempted.
                process::exit(CRASH);
            }
        }
        "hole" => {
            staging.write_at(0, &bytes[..3]).unwrap();
            staging.write_at(4, &bytes[4..]).unwrap();
        }
        "empty" => staging.write_at(0, &[]).unwrap(),
        _ => panic!("unexpected worker mode"),
    }
}

fn assert_commit(region: &Supervisor, seed: u8) {
    assert_eq!(region.committed_len(), Some(LEN as u64));
    let mut bytes = vec![0; LEN];
    region.read_committed_at(0, &mut bytes).unwrap();
    assert_eq!(bytes, payload(seed));
    let mut cross_chunk = [0; 13];
    region.read_committed_at(2043, &mut cross_chunk).unwrap();
    assert_eq!(cross_chunk, bytes[2043..2056]);
}

fn assert_empty(dir: &Path) {
    let stray = fs::read_dir(dir).unwrap().next();
    assert!(stray.is_none(), "unexpected entry in {dir:?}: {stray:?}");
}

#[test]
fn blocking_child_wait_never_runs_in_a_critical_section_or_on_a_worker() {
    let mut s = Supervisor::new().unwrap();
    let mut check = move || {
        assert_eq!(
            s.run(worker("publish", 0), LEN as u64).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
        assert_empty(s.directory());
    };
    sync(&[&Cell::new(0)], |_| check()).unwrap();
    let mut group = Group::new(Policy::All);
    group.spawn(move |_| async move {
        check();
        Ok(())
    });
    assert_eq!(group.run(), [Exit::Completed]);
}

#[test]
fn publication_and_checked_ranges() {
    let mut region = Supervisor::new().unwrap();
    let dir = region.directory().to_owned();
    assert_eq!(dir.parent(), Some(Path::new("/dev/shm")));
    assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o077, 0);
    assert_eq!(
        region.read_committed_at(0, &mut []).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        region
            .run(Command::new(dir.join("nonexistent")), u64::MAX)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        region
            .run(Command::new(dir.join("nonexistent")), LEN as u64)
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    assert_empty(&dir);

    assert!(
        region
            .run(worker("publish", 42), LEN as u64)
            .unwrap()
            .success()
    );
    assert_commit(&region, 42);
    assert_empty(&dir);
    region.read_committed_at(LEN as u64, &mut []).unwrap();
    assert_eq!(
        region
            .read_committed_at(LEN as u64 + 1, &mut [])
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    let mut unchanged = [11, 22];
    for offset in [LEN as u64 - 1, u64::MAX] {
        assert_eq!(
            region
                .read_committed_at(offset, &mut unchanged)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(unchanged, [11, 22]);
    }
    assert!(region.run(worker("empty", 0), 0).unwrap().success());
    assert_eq!(region.committed_len(), Some(0));
    drop(region);
    assert!(!dir.exists());
}

#[test]
fn failed_attempts_preserve_commit_and_leave_no_stale_stage() {
    for seed in 0..3 {
        let mut region = Supervisor::new().unwrap();
        let dir = region.directory().to_owned();
        assert_eq!(
            region
                .run(worker("mid-crash", seed), LEN as u64)
                .unwrap()
                .code(),
            Some(CRASH)
        );
        assert_eq!(region.committed_len(), None);
        assert_empty(&dir);
        assert!(
            region
                .run(worker("publish", seed), LEN as u64)
                .unwrap()
                .success()
        );

        for mode in ["mid-crash", "full-crash", "hole", "short"] {
            let result = region.run(worker(mode, seed + 10), LEN as u64);
            if mode.ends_with("crash") {
                assert_eq!(result.unwrap().code(), Some(CRASH));
            } else {
                assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidData);
            }
            assert_commit(&region, seed);
            assert_empty(&dir);
        }
        assert!(
            region
                .run(worker("publish", seed + 20), LEN as u64)
                .unwrap()
                .success()
        );
        assert_commit(&region, seed + 20);
        drop(region);
        assert!(!dir.exists());
    }
}

#[test]
fn cleanup_does_not_adopt_or_delete_an_unowned_file() {
    let mut region = Supervisor::new().unwrap();
    let neighbor = Supervisor::new().unwrap();
    let dir = region.directory().to_owned();
    assert_ne!(dir, neighbor.directory());
    assert!(region.run(worker("empty", 0), 0).unwrap().success());
    // Inject a collision: create_new must fail without taking ownership of it.
    let unrelated = dir.join("staging");
    fs::write(&unrelated, b"unrelated").unwrap();
    let err = region.run(worker("empty", 0), 0).unwrap_err();
    drop(region);
    let contents = fs::read(&unrelated);
    let entries: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    fs::remove_file(unrelated).unwrap();
    fs::remove_dir(dir).unwrap();
    assert_eq!(err.kind(), ErrorKind::AlreadyExists);
    assert_eq!(contents.unwrap(), b"unrelated");
    assert_eq!(entries, ["staging"]);
    assert_empty(neighbor.directory());
}
