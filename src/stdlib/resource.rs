// Shared by the interpreter and generated Rust. Neither object holds a JX
// value: the only edges are Lease -> Buffer -> owned i32 storage.
use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

#[cfg(test)]
#[path = "resource_tests.rs"]
mod tests;

const MAX_ELEMENTS: i32 = 1_048_576;

#[derive(Clone, Debug)]
pub struct Buffer(Rc<RefCell<State>>);

#[derive(Clone, Debug)]
pub struct Lease(Rc<Permit>);

#[derive(Debug)]
struct State {
    // Closed and transferred handles retain only their identity, never the
    // allocation or a link to the next generation. Empty open buffers are valid.
    data: Vec<i32>,
    phase: Phase,
    access: Access,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Open,
    Closing,
    Closed,
    Transferred,
}

pub(super) enum Rejection {
    Borrowed,
    Closing,
    Closed,
    Transferred,
}

impl Rejection {
    pub(super) fn status(&self) -> &'static str {
        match self {
            Self::Borrowed => "borrowed",
            Self::Closing => "closing",
            Self::Closed => "closed",
            Self::Transferred => "transferred",
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::Borrowed => "cannot transfer a borrowed buffer",
            Self::Closing => "buffer is closing",
            Self::Closed => "buffer is closed",
            Self::Transferred => "buffer ownership transferred",
        }
    }
}

#[derive(Debug)]
enum Access {
    Idle,
    Readers(usize),
    Writer,
}

#[derive(Debug)]
struct Permit {
    // All aliases share one revocation point. A spent permit must not keep
    // an otherwise unreachable, still open buffer alive.
    owner: RefCell<Option<Buffer>>,
    writable: bool,
}

impl State {
    fn require_open(&self) -> Result<(), Rejection> {
        match self.phase {
            Phase::Open => Ok(()),
            Phase::Closing => Err(Rejection::Closing),
            Phase::Closed => Err(Rejection::Closed),
            Phase::Transferred => Err(Rejection::Transferred),
        }
    }

    fn transferable(&self) -> Result<(), Rejection> {
        self.require_open()?;
        if !matches!(self.access, Access::Idle) {
            return Err(Rejection::Borrowed);
        }
        Ok(())
    }

    fn detach(&mut self) -> Vec<i32> {
        self.phase = Phase::Transferred;
        std::mem::take(&mut self.data)
    }

    fn finish(&mut self) -> bool {
        if self.phase == Phase::Closing && matches!(self.access, Access::Idle) {
            self.data = Vec::new();
            self.phase = Phase::Closed;
        }
        self.phase == Phase::Closed
    }
}

impl Buffer {
    pub fn new(size: i32) -> Result<Self, &'static str> {
        if !(0..=MAX_ELEMENTS).contains(&size) {
            return Err("buffer size must be in 0..=1048576");
        }
        let mut data = Vec::new();
        data.try_reserve_exact(size as usize)
            .map_err(|_| "buffer allocation failed")?;
        data.resize(size as usize, 0);
        Ok(Self::open(data))
    }

    pub(super) fn open(data: Vec<i32>) -> Self {
        Self(Rc::new(RefCell::new(State {
            data,
            phase: Phase::Open,
            access: Access::Idle,
        })))
    }

    // The task slot is already reserved when this is called. The caller
    // receives only the storage; the old Rc never leaves this thread.
    pub(super) fn detach(&self) -> Result<Vec<i32>, Rejection> {
        let mut state = self.0.borrow_mut();
        state.transferable()?;
        Ok(state.detach())
    }

    pub fn transfer(&self) -> Result<Self, &'static str> {
        let mut state = self.0.borrow_mut();
        state.transferable().map_err(Rejection::message)?;
        // Prepare the successor before committing. No allocation, fallible
        // operation or JX callback between detaching storage and revocation.
        let next = Self::open(Vec::new());
        next.0.borrow_mut().data = state.detach();
        Ok(next)
    }

    pub fn try_transfer(&self) -> Self {
        // Identity carries the outcome without a check-then-transfer gap.
        self.transfer().unwrap_or_else(|_| self.clone())
    }

    pub fn acquire(&self, writable: bool) -> Result<Lease, &'static str> {
        let mut state = self.0.borrow_mut();
        state.require_open().map_err(Rejection::message)?;
        state.access = match (&state.access, writable) {
            (Access::Idle, true) => Access::Writer,
            (Access::Idle, false) => Access::Readers(1),
            (Access::Readers(n), false) => Access::Readers(n + 1),
            _ => return Err("buffer borrow conflict"),
        };
        Ok(Lease(Rc::new(Permit {
            owner: RefCell::new(Some(self.clone())),
            writable,
        })))
    }

    // Stale cleanups are harmless, even when captured before a transfer.
    fn request_close(&self, allow_busy: bool) -> bool {
        let mut state = self.0.borrow_mut();
        if state.phase == Phase::Open && (allow_busy || matches!(state.access, Access::Idle)) {
            state.phase = Phase::Closing;
        }
        state.finish()
    }

    pub fn close(&self) -> bool {
        self.request_close(true)
    }

    pub fn try_close(&self) -> bool {
        self.request_close(false)
    }

    pub fn state(&self) -> &'static str {
        match self.0.borrow().phase {
            Phase::Open => "open",
            Phase::Closing => "closing",
            Phase::Closed => "closed",
            Phase::Transferred => "transferred",
        }
    }
}

impl Permit {
    fn revoke(&self) -> bool {
        let Some(buffer) = self.owner.borrow_mut().take() else {
            return false;
        };
        let mut state = buffer.0.borrow_mut();
        state.access = match state.access {
            Access::Readers(n) if n > 1 => Access::Readers(n - 1),
            Access::Readers(1) | Access::Writer => Access::Idle,
            _ => unreachable!("each active permit owns one admission"),
        };
        state.finish();
        true
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.revoke();
    }
}

impl Lease {
    pub fn release(&self) -> bool {
        self.0.revoke()
    }

    pub fn read(&self, index: i32) -> Result<i32, &'static str> {
        let owner = self.0.owner.borrow();
        let buffer = owner.as_ref().ok_or("buffer lease already released")?;
        let state = buffer.0.borrow();
        state
            .data
            .get(index as usize)
            .copied()
            .ok_or("buffer index out of bounds")
    }

    pub fn write(&self, index: i32, value: i32) -> Result<i32, &'static str> {
        let owner = self.0.owner.borrow();
        let buffer = owner.as_ref().ok_or("buffer lease already released")?;
        if !self.0.writable {
            return Err("buffer lease is read-only");
        }
        let mut state = buffer.0.borrow_mut();
        let slot = state
            .data
            .get_mut(index as usize)
            .ok_or("buffer index out of bounds")?;
        *slot = value;
        Ok(value)
    }
}

impl PartialEq for Buffer {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}
impl PartialEq for Lease {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}
impl fmt::Display for Buffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<buffer>")
    }
}
impl fmt::Display for Lease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<lease>")
    }
}
