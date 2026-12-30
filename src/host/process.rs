//! Linux x86-64 child process operations missing from std::process::Child.
use super::syscall;
use std::io;
use std::os::fd::AsRawFd;

pub(crate) fn nonblocking(pipe: &impl AsRawFd) -> io::Result<()> {
    let fd = pipe.as_raw_fd() as usize;
    // SAFETY: fcntl on the parent's live pipe end. Preserve the status
    // flags and leave the descriptor's close-on-exec flag alone.
    unsafe {
        let flags = syscall(72, [fd, 3, 0, 0, 0, 0])?; // F_GETFL
        syscall(72, [fd, 4, flags | 0o4000, 0, 0, 0])?; // F_SETFL O_NONBLOCK
    }
    Ok(())
}

pub(crate) fn signal_group(pid: u32, force: bool) -> io::Result<()> {
    // SAFETY: kill(-pgid, SIGKILL or SIGTERM) takes two integer arguments.
    let group = -(pid as isize) as usize;
    unsafe { syscall(62, [group, if force { 9 } else { 15 }, 0, 0, 0, 0]) }.map(drop)
}

pub(crate) enum Status {
    Running,
    Exited(i32),
    Signaled,
}

pub(crate) fn observe(pid: u32) -> io::Result<Status> {
    // Linux x86-64 siginfo_t, SIGCHLD layout. WNOWAIT pins the PID and
    // hence the process group ID until close signals the group and reaps.
    #[repr(C, align(8))]
    struct Info {
        signo: i32,
        errno: i32,
        code: i32,
        pad: i32,
        pid: i32,
        uid: u32,
        status: i32,
        rest: [u8; 100],
    }
    let mut info = Info {
        signo: 0,
        errno: 0,
        code: 0,
        pad: 0,
        pid: 0,
        uid: 0,
        status: 0,
        rest: [0; 100],
    };
    // SAFETY: waitid(P_PID, pid, &info, WEXITED | WNOHANG | WNOWAIT, NULL)
    // writes at most 128 bytes to an exclusively borrowed siginfo_t.
    unsafe {
        syscall(
            247,
            [
                1,
                pid as usize,
                &raw mut info as usize,
                4 | 1 | 0x01000000,
                0,
                0,
            ],
        )
    }?;
    Ok(if info.pid == 0 {
        Status::Running
    } else if info.code == 1 {
        // CLD_EXITED
        Status::Exited(info.status)
    } else {
        Status::Signaled
    })
}
