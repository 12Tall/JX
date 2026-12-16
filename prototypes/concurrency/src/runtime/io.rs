//! One real Unix socket read on an independent `Task::issue` thread. The
//! kernel reads into bounded staging, never into managed storage or an address
//! exported from it. Only the callback can copy staged bytes into the pin.

use super::Task;
use crate::buffer::{Access, Error, View};
use crate::locks;
use std::future::Future;
use std::io::{self, ErrorKind, Read};
use std::os::unix::net::UnixStream;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

const STAGING_BYTES: usize = 4096;
const SOCKET_WAIT: Duration = Duration::from_secs(5);

#[derive(Default)]
enum Progress {
    #[default]
    Reading,
    CancelRequested,
    Finished(Option<io::Result<usize>>),
}

#[derive(Default)]
struct State {
    progress: Progress,
    waker: Option<Waker>,
}

impl State {
    fn cancel(&mut self) -> bool {
        if matches!(self.progress, Progress::Reading) {
            self.progress = Progress::CancelRequested;
            true
        } else {
            false
        }
    }
}

/// A single admitted read. Readiness means the copy/discard decision is final,
/// not that the callback has returned or unpinned. Task cleanup and logical
/// join still wait for that acknowledgement from `Task::issue`.
#[must_use = "dropping the request cancels its copy, not the kernel read"]
pub struct ReadRequest<'task> {
    task: &'task Task,
    state: Arc<Mutex<State>>,
}

impl Task {
    /// Take ownership of `stream` and pin the first `len` bytes of `dst` for
    /// exclusive access. At most 4096 bytes are copied (short reads and EOF are
    /// normal); the rest of the destination is untouched. No other user may
    /// read from or change the socket settings through a cloned descriptor
    /// while this runs. The worker sets blocking mode and a receive timeout.
    ///
    /// `None` uses a five-second deadline. An elapsed deadline prevents a new
    /// read attempt; a successful syscall is accepted even if notification
    /// runs later. `TimedOut` is an I/O result, not a group deadline/exit.
    /// The outer error reports admission failure, before a read can start.
    pub fn read_stream(
        &self,
        stream: UnixStream,
        dst: &View,
        len: usize,
        deadline: Option<Instant>,
    ) -> Result<ReadRequest<'_>, Error> {
        let dst = dst.slice(0..len)?;
        let deadline = deadline.unwrap_or_else(|| Instant::now() + SOCKET_WAIT);
        let state = Arc::new(Mutex::new(State::default()));
        let completion = state.clone();
        self.issue(&dst, Access::Write, move |pin| {
            let mut staging = [0; STAGING_BYTES];
            let read = read_once(stream, &mut staging[..len.min(STAGING_BYTES)], deadline);
            let waker = {
                let mut state = completion.lock().unwrap();
                // This lock linearizes cancellation against the *whole* copy.
                // Size is bounded and no user callback runs under the lock.
                let result = if matches!(state.progress, Progress::CancelRequested) {
                    Err(io::Error::new(
                        ErrorKind::Interrupted,
                        "read request cancelled",
                    ))
                } else {
                    read.inspect(|&n| {
                        for (i, &byte) in staging[..n].iter().enumerate() {
                            pin.lease().set(i, byte).expect("admitted writable range");
                        }
                    })
                };
                state.progress = Progress::Finished(Some(result));
                state.waker.take()
            };
            if let Some(waker) = waker {
                waker.wake();
            }
        })?;
        Ok(ReadRequest { task: self, state })
    }
}

fn read_once(mut stream: UnixStream, staging: &mut [u8], deadline: Instant) -> io::Result<usize> {
    stream.set_nonblocking(false)?;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        if staging.is_empty() {
            return Ok(0);
        }
        // Bound every blocking syscall, including for very distant deadlines.
        stream.set_read_timeout(Some(remaining.min(SOCKET_WAIT)))?;
        match stream.read(staging) {
            // Linux SO_RCVTIMEO reports EAGAIN. Recheck the absolute deadline
            // on timeout or signal before attempting another read.
            Err(e) if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => {}
            result => return result,
        }
    }
}

impl ReadRequest<'_> {
    /// Mark an admitted request cancelled; returns true only on the first
    /// winning request. Drop makes the same request and unregisters the waker.
    /// If cancellation takes the lock before completion, even late successful
    /// reads are discarded and the future returns `Interrupted` after I/O
    /// ends. If completion wins, there is no rollback. A group stop by itself
    /// does not enter this race until the task body drops the request.
    /// Neither path interrupts the syscall, returns consumed bytes to the
    /// stream, nor releases the destination pin early.
    pub fn cancel(&self) -> bool {
        self.state.lock().unwrap().cancel()
    }
}

impl Future for ReadRequest<'_> {
    type Output = io::Result<usize>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.task.check();
        assert!(!locks::in_sync());
        // Waker clone/drop/wake may execute user code; do them outside the lock.
        let waker = cx.waker().clone();
        let mut state = self.state.lock().unwrap();
        match &mut state.progress {
            Progress::Finished(result) => Poll::Ready(
                result
                    .take()
                    .unwrap_or_else(|| Err(io::Error::other("polled completed read"))),
            ),
            _ => {
                let old = state.waker.replace(waker);
                drop(state);
                drop(old);
                Poll::Pending
            }
        }
    }
}

impl Drop for ReadRequest<'_> {
    fn drop(&mut self) {
        let waker = {
            let mut state = self.state.lock().unwrap();
            state.cancel();
            state.waker.take()
        };
        // A completion that already took the waker may race with Drop and
        // issue one wake. No later completion can find a dropped registration.
        drop(waker);
    }
}
