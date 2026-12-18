//! Standalone, parent-thread resource handles. A buffer owns an anonymous
//! mapping. A lease holds a single revocable owner edge shared by all aliases.
//! Buffer payload: phase@12, access@16 (-1 writer, otherwise reader count),
//! length@20, data@24, live ranges@32, reserved writes@36, range list@40.
//! Lease payload: tagged owner@12, writable@16.
use super::{Code, Pos, Slot, graph};
use crate::stdlib::Builtin;

pub(super) const BUFFER: u32 = graph::LAST_ARRAY + 1;
pub(super) const LEASE: u32 = BUFFER + 1;

impl Code {
    pub(super) fn resource_handle(&mut self, v: Slot) {
        self.load(7, v);
        self.emit(&[0xf7, 0xdf]); // edi = -handle
    }
    pub(super) fn header(&mut self, tag: u32) {
        self.emit(&[0xc7, 0x40, 8]);
        self.emit(&tag.to_le_bytes());
        self.emit(&[0x48, 0xc7, 0x40, 12, 0, 0, 0, 0]);
        if tag == BUFFER {
            self.emit(&[0x48, 0xc7, 0x40, 32, 0, 0, 0, 0, 0xc7, 0x40, 40, 0, 0, 0, 0]);
        }
    }
    pub(super) fn open_buffer(&mut self, pos: Pos) {
        for (phase, message) in [
            (1, "buffer is closing"),
            (2, "buffer is closed"),
            (3, "buffer ownership transferred"),
        ] {
            self.emit(&[0x83, 0x7f, 12, phase]);
            self.guard(0x75, pos, message);
        }
    }
    fn new_buffer(&mut self, dst: Slot, size: Slot, pos: Pos) -> Result<(), String> {
        self.load(0, size);
        self.emit(&[0x3d, 0, 0, 16, 0]);
        self.guard(0x76, pos, "buffer size must be in 0..=1048576");
        self.emit(&[0xb9, 32, 0, 0, 0]);
        self.alloc_text();
        self.emit(&[0x85, 0xc0]);
        self.guard(0x75, pos, "buffer allocation failed");
        self.header(BUFFER);
        self.emit(&[0xc7, 0x40, 20, 0, 0, 0, 0, 0x48, 0xc7, 0x40, 24, 0, 0, 0, 0]);
        self.emit(&[0xf7, 0xd8]);
        self.save_owned(dst); // root an empty handle before the fallible mapping
        self.load(6, size);
        self.emit(&[0x85, 0xf6]);
        let empty = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x41, 0x50, 0xc1, 0xe6, 2, 0x31, 0xff, 0xba, 3, 0, 0, 0]);
        self.emit(&[
            0x41, 0xba, 0x22, 0, 0, 0, 0x49, 0xc7, 0xc0, 0xff, 0xff, 0xff, 0xff,
        ]);
        self.emit(&[0x45, 0x31, 0xc9, 0xb8, 9, 0, 0, 0, 0x0f, 0x05, 0x41, 0x58]);
        self.emit(&[0x48, 0x85, 0xc0]);
        self.guard(0x79, pos, "buffer allocation failed");
        self.resource_handle(dst);
        self.emit(&[0xc1, 0xee, 2, 0x89, 0x77, 20, 0x48, 0x89, 0x47, 24]);
        self.here(empty)
    }
    // EDI = buffer. The length is the ownership flag; empty buffers have no mapping.
    pub(super) fn dispose(&mut self) -> Result<(), String> {
        self.emit(&[0x31, 0xf6, 0x87, 0x77, 20, 0x85, 0xf6]);
        let empty = self.offset(&[0x0f, 0x84]);
        self.emit(&[
            0xc1, 0xe6, 2, 0x48, 0x8b, 0x7f, 24, 0xb8, 11, 0, 0, 0, 0x0f, 0x05,
        ]);
        self.here(empty)
    }
    pub(super) fn finish_close(&mut self) -> Result<(), String> {
        self.emit(&[0x83, 0x7f, 12, 1]);
        let not_closing = self.offset(&[0x0f, 0x85]);
        self.emit(&[0x8b, 0x77, 16, 0x0b, 0x77, 32]);
        let busy = self.offset(&[0x0f, 0x85]);
        self.emit(&[0xc6, 0x47, 12, 2]);
        self.dispose()?;
        self.here(busy)?;
        self.here(not_closing)
    }
    fn close_buffer(&mut self, s: Slot, attempt: bool) -> Result<(), String> {
        self.resource_handle(s);
        self.emit(&[0x83, 0x7f, 12, 0]);
        let stale = self.offset(&[0x0f, 0x85]);
        if attempt {
            self.emit(&[0x8b, 0x77, 16, 0x0b, 0x77, 32, 0x75, 4]);
        }
        self.emit(&[0xc6, 0x47, 12, 1]);
        self.here(stale)?;
        self.finish_close()?;
        self.resource_handle(s);
        self.emit(&[0x83, 0x7f, 12, 2, 0x0f, 0x94, 0xc0, 0x0f, 0xb6, 0xc0]);
        Ok(())
    }
    // EDI = lease. EAX receives its former owner, or zero if already spent.
    fn revoke(&mut self) -> Result<(), String> {
        self.emit(&[0x31, 0xc0, 0x87, 0x47, 12, 0x85, 0xc0]);
        let spent = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x50, 0x89, 0xc7, 0xf7, 0xdf]);
        self.emit(&[0xff, 0x4f, 16, 0x79, 7, 0xc7, 0x47, 16, 0, 0, 0, 0]); // max(0,access-1)
        self.finish_close()?;
        self.emit(&[0x58]);
        self.here(spent)
    }
    fn release_lease(&mut self, s: Slot) -> Result<(), String> {
        self.resource_handle(s);
        self.revoke()?;
        self.emit(&[0x85, 0xc0]);
        let spent = self.offset(&[0x0f, 0x84]);
        self.release_text();
        self.emit(&[0xb8, 1, 0, 0, 0]);
        self.here(spent)
    }
    // Called inside graph release: enqueue, don't recursively enter release.
    pub(super) fn drop_resource(&mut self) -> Result<(), String> {
        self.emit(&[0x81, 0x7b, 8]);
        self.emit(&BUFFER.to_le_bytes());
        let buffer = self.offset(&[0x0f, 0x84]);
        // A joined work handle owns the same payload until resultBuffer takes it.
        self.emit(&[0x81, 0x7b, 8]);
        self.emit(&super::worker::WORK.to_le_bytes());
        let other = self.offset(&[0x0f, 0x85]);
        self.here(buffer)?;
        self.emit(&[0x89, 0xdf]);
        self.dispose()?;
        self.here(other)?;
        self.emit(&[0x81, 0x7b, 8]);
        self.emit(&LEASE.to_le_bytes());
        let other = self.offset(&[0x0f, 0x85]);
        self.emit(&[0x89, 0xdf]);
        self.revoke()?;
        self.enqueue(true)?;
        self.here(other)
    }
    fn transfer_buffer(
        &mut self,
        dst: Slot,
        s: Slot,
        attempt: bool,
        pos: Pos,
    ) -> Result<(), String> {
        self.resource_handle(s);
        let mut retry = vec![];
        if attempt {
            self.emit(&[0x8b, 0x47, 12, 0x0b, 0x47, 16, 0x0b, 0x47, 32]);
            retry.push(self.offset(&[0x0f, 0x85]));
        } else {
            self.open_buffer(pos);
            self.emit(&[0x8b, 0x47, 16, 0x0b, 0x47, 32]);
            self.guard(0x74, pos, "cannot transfer a borrowed buffer");
        }
        self.emit(&[0xb9, 32, 0, 0, 0]);
        self.alloc_text();
        self.emit(&[0x85, 0xc0]);
        if attempt {
            retry.push(self.offset(&[0x0f, 0x84]));
        } else {
            self.guard(0x75, pos, "buffer allocation failed");
        }
        // No calls or guards between detachment and revocation.
        self.header(BUFFER);
        self.emit(&[0x31, 0xc9, 0x87, 0x4f, 20, 0x89, 0x48, 20]);
        self.emit(&[0x31, 0xc9, 0x48, 0x87, 0x4f, 24, 0x48, 0x89, 0x48, 24]);
        self.emit(&[0xc6, 0x47, 12, 3, 0xf7, 0xd8]);
        if attempt {
            let ok = self.offset(&[0xe9]);
            for at in retry {
                self.here(at)?;
            }
            self.load(0, s);
            self.retain_text();
            self.here(ok)?;
        }
        self.save_owned(dst);
        Ok(())
    }
    pub(super) fn resource(
        &mut self,
        dst: Slot,
        b: Builtin,
        args: &[Slot],
        pos: Pos,
    ) -> Result<(), String> {
        use Builtin::*;
        self.text.resources = true;
        let s = args[0];
        match b {
            Buffer => return self.new_buffer(dst, s, pos),
            Transfer | TryTransfer => return self.transfer_buffer(dst, s, b == TryTransfer, pos),
            Close | TryClose => self.close_buffer(s, b == TryClose)?,
            Release => self.release_lease(s)?,
            State => {
                self.resource_handle(s);
                for (i, name) in ["open", "closing", "closed", "transferred"]
                    .iter()
                    .enumerate()
                {
                    let text = self.pool.intern(name)?;
                    self.emit(&[0x83, 0x7f, 12, i as u8, 0x75, 5, 0xb8]);
                    self.emit(&text.to_le_bytes());
                }
                self.save_owned(dst);
                return Ok(());
            }
            BorrowRead | BorrowWrite => {
                self.resource_handle(s);
                self.open_buffer(pos);
                self.emit(&[0x83, 0x7f, if b == BorrowRead { 36 } else { 32 }, 0]);
                self.guard(0x74, pos, "buffer borrow conflict");
                self.emit(&[0x83, 0x7f, 16, 0]);
                self.guard(
                    if b == BorrowRead { 0x79 } else { 0x74 },
                    pos,
                    "buffer borrow conflict",
                );
                self.emit(&[0xb9, 8, 0, 0, 0]);
                self.alloc_text();
                self.emit(&[0x85, 0xc0]);
                self.guard(0x75, pos, "buffer allocation failed");
                self.header(LEASE);
                self.emit(&[0xff, 0x07, 0x89, 0xf9, 0xf7, 0xd9, 0x89, 0x48, 12]); // retain owner
                self.emit(&[0x83, 0x47, 16, if b == BorrowRead { 1 } else { 0xff }]);
                self.emit(&[
                    0xc7,
                    0x40,
                    16,
                    u8::from(b == BorrowWrite),
                    0,
                    0,
                    0,
                    0xf7,
                    0xd8,
                ]);
                self.save_owned(dst);
                return Ok(());
            }
            Read | Write => {
                self.resource_handle(s);
                self.emit(&[0x8b, 0x47, 12, 0x85, 0xc0]);
                self.guard(0x75, pos, "buffer lease already released");
                if b == Write {
                    self.emit(&[0x83, 0x7f, 16, 0]);
                    self.guard(0x75, pos, "buffer lease is read-only");
                }
                self.load(1, args[1]);
                self.emit(&[0xf7, 0xd8, 0x3b, 0x48, 20]);
                self.guard(0x72, pos, "buffer index out of bounds");
                self.emit(&[0x48, 0x8b, 0x78, 24]);
                if b == Write {
                    self.load(0, args[2]);
                    self.emit(&[0x89, 0x04, 0x8f]);
                } else {
                    self.emit(&[0x8b, 0x04, 0x8f]);
                }
            }
            _ => return Err("unsupported JX backend builtin".into()),
        }
        self.save(0, dst);
        Ok(())
    }
}
