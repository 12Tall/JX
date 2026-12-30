use super::{Builtin, Pos, Value, VmResult};
use crate::host::{
    process::{self, Status},
    stream,
};
use crate::stdlib::fs;
use std::cell::RefCell;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::rc::{Rc, Weak};

type ResultOf<T> = Result<T, &'static str>;

#[derive(Debug, Default)]
struct Pipe {
    bytes: Vec<u8>,
    start: usize,
    end: usize,
}

impl Pipe {
    fn read(&mut self, input: &mut impl Read, limit: i32) -> ResultOf<Value> {
        if !(4..=65536).contains(&limit) {
            return Err(fs::INVALID_LIMIT);
        }
        let limit = limit as usize;
        let mut eof = false;
        loop {
            let pending = &self.bytes[self.start..self.end];
            let chunk = &pending[..pending.len().min(limit)];
            let valid = match std::str::from_utf8(chunk) {
                Ok(text) if !text.is_empty() || eof => {
                    self.start += text.len();
                    return Ok(Value::Text(text.into()));
                }
                Ok(_) => 0,
                Err(e) if e.valid_up_to() > 0 => e.valid_up_to(),
                Err(e) if e.error_len().is_some() || eof => {
                    self.start += e.error_len().unwrap_or(chunk.len());
                    return Err(fs::INVALID_UTF8);
                }
                Err(_) => 0, // A split scalar needs up to three more bytes.
            };
            if valid > 0 {
                self.start += valid;
                return Ok(Value::Text(
                    std::str::from_utf8(&chunk[..valid]).unwrap().into(),
                ));
            }

            // Keep only the incomplete scalar across reads, including EAGAIN.
            // Keep the allocation initialized on idle polls. Clearing a
            // full 64 KiB buffer for every WouldBlock would dominate the loop.
            self.bytes.copy_within(self.start..self.end, 0);
            self.end -= self.start;
            self.start = 0;
            if self.bytes.len() < limit {
                self.bytes.resize(limit, 0);
            }
            let n = fs::retry(|| input.read(&mut self.bytes[self.end..limit]))
                .map_err(fs::stream_error)?;
            self.end += n;
            eof = n == 0;
        }
    }
}

#[derive(Debug)]
struct Running {
    child: Child,
    stdout: Pipe,
    stderr: Pipe,
}
impl Running {
    fn status(&self) -> ResultOf<Status> {
        fs::retry(|| process::observe(self.child.id())).map_err(|_| fs::IO_ERROR)
    }
    fn signal(&self, force: bool) -> ResultOf<()> {
        process::signal_group(self.child.id(), force).map_err(|_| fs::IO_ERROR)
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        // Descendants may still hold the pipes after the leader exits.
        // Check ownership before signalling, even on a setup failure.
        if self.status().is_ok() {
            let _ = self.signal(true);
        }
        let _ = self.child.wait();
    }
}

type Slot = RefCell<Option<Running>>;
thread_local! {
    // Weak entries let the last ordinary reference close a process early.
    // Cycles in JX objects are handled at VM shutdown.
    static CHILDREN: RefCell<Vec<Weak<Slot>>> = const { RefCell::new(Vec::new()) };
}
pub(crate) fn close_all() {
    CHILDREN.with_borrow_mut(|children| {
        for slot in children.drain(..).filter_map(|w| w.upgrade()) {
            slot.borrow_mut().take();
        }
    });
}

#[derive(Clone, Debug)]
pub struct Process(Rc<Slot>);
impl PartialEq for Process {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

fn spawn(path: &str, args: &[Rc<str>]) -> ResultOf<Value> {
    fs::prepare_process(path, args)?;
    CHILDREN.with_borrow_mut(|children| {
        children.retain(|w| w.upgrade().is_some_and(|s| s.borrow().is_some()));
        if children.len() >= 64 {
            return Err(fs::TOO_LARGE);
        }
        // Command creates separate CLOEXEC pipes. Only their read ends
        // become nonblocking, so ordinary programs can use blocking writes.
        let child = Command::new(path)
            .args(args.iter().map(AsRef::as_ref))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(fs::open_error)?;
        let running = Running {
            child,
            stdout: Pipe::default(),
            stderr: Pipe::default(),
        };
        process::nonblocking(running.child.stdout.as_ref().unwrap()).map_err(|_| fs::IO_ERROR)?;
        process::nonblocking(running.child.stderr.as_ref().unwrap()).map_err(|_| fs::IO_ERROR)?;
        let slot = Rc::new(RefCell::new(Some(running)));
        children.push(Rc::downgrade(&slot));
        Ok(Value::Process(Process(slot)))
    })
}

pub(super) fn run(op: Builtin, args: &[Value], pos: Pos) -> VmResult<ResultOf<Value>> {
    use Builtin::{
        CloseProcess, Kill, PollStdinByte, ReadErrorOutput, ReadOutput, SpawnProcess, TryWait,
    };
    use Value::{Bool, Int, Text};
    let wrong = || op.wrong_type(pos);
    match (op, args) {
        (SpawnProcess, [Text(path), args]) => {
            let args = args.text_array_prefix(fs::MAX_ARGS + 1).ok_or_else(wrong)?;
            return Ok(spawn(path, &args));
        }
        (PollStdinByte, _) => {
            let ms = super::poll_timeout(args, pos)?;
            return stream::poll_byte(ms)
                .map(|b| Ok(Int(b)))
                .map_err(|e| pos.error(format!("pollStdinByte: {e}")));
        }
        _ => {}
    }
    let [Value::Process(handle), rest @ ..] = args else {
        return Err(wrong());
    };
    let mut slot = handle.0.borrow_mut();
    if op == CloseProcess {
        return Ok(Ok(Bool(slot.take().is_some())));
    }
    let p = slot.as_mut().ok_or_else(|| pos.error("process closed"))?;
    Ok(match (op, rest) {
        (TryWait, []) => p.status().and_then(|status| match status {
            Status::Running => Err(fs::WOULD_BLOCK),
            Status::Exited(code) => Ok(Int(code)),
            Status::Signaled => Err(fs::SIGNALED),
        }),
        (Kill, [Bool(force)]) => p.status().and_then(|status| match status {
            Status::Running => p.signal(*force).map(|()| Bool(true)),
            _ => Ok(Bool(false)),
        }),
        (ReadOutput, [Int(n)]) => p.stdout.read(p.child.stdout.as_mut().unwrap(), *n),
        (ReadErrorOutput, [Int(n)]) => p.stderr.read(p.child.stderr.as_mut().unwrap(), *n),
        _ => return Err(wrong()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shutdown_reaps_a_process_even_when_a_cycle_keeps_the_handle_alive() {
        // JX rejects cyclic container writes. Simulate a retained value
        // below that guard to exercise the shutdown registry independently.
        struct Node {
            child: Process,
            next: RefCell<Option<Rc<Node>>>,
        }
        let Value::Process(child) = spawn("/bin/sleep", &["30".into()]).unwrap() else {
            unreachable!()
        };
        let pid = child.0.borrow().as_ref().unwrap().child.id();
        let node = Rc::new(Node {
            child,
            next: RefCell::new(None),
        });
        node.next.replace(Some(node.clone()));
        let weak = Rc::downgrade(&node);
        drop(node);
        close_all();
        let node = weak.upgrade().unwrap();
        node.next.take();
        assert!(node.child.0.borrow().is_none());
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
    }
}
