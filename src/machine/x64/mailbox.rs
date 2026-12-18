//! Single-delivery std.task endpoints live on the owning thread. Only the
//! detached data mapping can leave it. Endpoint: disconnected@12, owned ticket
//! handle@16, length@20, data@24. Ticket: status pool offset@12, weak raw
//! endpoint@16. Every terminal transition clears that weak link before the
//! endpoint can be reused. A stale receipt never claims another delivery.
use super::{Code, Pos, Slot, resource};
use crate::stdlib::Builtin;

pub(super) const ENDPOINT: u32 = resource::LEASE + 1;
pub(super) const TICKET: u32 = ENDPOINT + 1;

impl Code {
    pub(super) fn mailbox_record(&mut self, tag: u32, pos: Pos) {
        self.emit(&[0xb9, if tag == resource::BUFFER { 32 } else { 20 }, 0, 0, 0]);
        self.alloc_text();
        self.emit(&[0x85, 0xc0]);
        self.guard(0x75, pos, "task allocation failed");
        self.header(tag);
        self.emit(&[0xc7, 0x40, 20, 0, 0, 0, 0, 0x48, 0xc7, 0x40, 24, 0, 0, 0, 0]);
    }
    fn submit(&mut self, dst: Slot, q: Slot, source: Slot, pos: Pos) -> Result<(), String> {
        self.mailbox_record(TICKET, pos); // EAX = receipt, EDI = slot, ESI = source
        self.resource_handle(q);
        self.load(6, source);
        self.emit(&[0xf7, 0xde]);
        let mut rejected = Vec::new();
        // Check endpoint before sender. ECX carries the terminal outcome,
        // including rejections that leave the sender completely unchanged.
        for (name, base, offset, expected, branch) in [
            ("disconnected", 0x7f, 12, 0, 0x85),
            ("full", 0x7f, 16, 0, 0x85),
            ("closing", 0x7e, 12, 1, 0x84),
            ("closed", 0x7e, 12, 2, 0x84),
            ("transferred", 0x7e, 12, 3, 0x84),
            ("borrowed", 0x7e, 16, 0, 0x85),
            ("borrowed", 0x7e, 32, 0, 0x85),
        ] {
            let status = self.pool.intern(name)?;
            self.emit(&[0xb9]);
            self.emit(&status.to_le_bytes());
            self.emit(&[0x83, base, offset, expected]);
            rejected.push(self.offset(&[0x0f, branch]));
        }
        // No allocation, user code or failure between detach and publication.
        self.emit(&[0x31, 0xc9, 0x87, 0x4e, 20, 0x89, 0x4f, 20]);
        self.emit(&[0x31, 0xc9, 0x48, 0x87, 0x4e, 24, 0x48, 0x89, 0x4f, 24]);
        self.emit(&[0xc6, 0x46, 12, 3, 0xff, 0x00, 0x89, 0x78, 16]);
        self.emit(&[0x89, 0xc1, 0xf7, 0xd9, 0x89, 0x4f, 16]);
        let queued = self.pool.intern("queued")?;
        self.emit(&[0xb9]);
        self.emit(&queued.to_le_bytes());
        for at in rejected {
            self.here(at)?;
        }
        self.emit(&[0x89, 0x48, 12, 0xf7, 0xd8]);
        self.save_owned(dst);
        Ok(())
    }
    // EDI = endpoint. Remove the queued ticket, publish the outcome and drop
    // the endpoint's strong reference. Release visitors use their own worklist.
    pub(super) fn finish_ticket(&mut self, status: &str, visitor: bool) -> Result<(), String> {
        self.emit(&[0x31, 0xc0, 0x87, 0x47, 16, 0x85, 0xc0]);
        let empty = self.offset(&[0x0f, 0x84]);
        if matches!(status, "discarded" | "cancelled") {
            self.emit(&[0x50]);
            self.dispose()?;
            self.emit(&[0x58]);
        }
        let outcome = self.pool.intern(status)?;
        self.emit(&[0xf7, 0xd8, 0xc7, 0x40, 12]);
        self.emit(&outcome.to_le_bytes());
        self.emit(&[0xc7, 0x40, 16, 0, 0, 0, 0, 0xf7, 0xd8]);
        if visitor {
            self.enqueue(true)?;
        } else {
            self.release_text();
        }
        self.here(empty)
    }
    pub(super) fn require_delivery(&mut self, q: Slot, pos: Pos) {
        self.resource_handle(q);
        self.emit(&[0x83, 0x7f, 12, 0]);
        self.guard(0x74, pos, "task slot is disconnected");
        self.emit(&[0x83, 0x7f, 16, 0]);
        self.guard(0x75, pos, "task slot is empty");
    }
    pub(super) fn mailbox(
        &mut self,
        dst: Slot,
        b: Builtin,
        args: &[Slot],
        pos: Pos,
    ) -> Result<(), String> {
        self.text.mailboxes = true;
        match b {
            Builtin::Slot => {
                self.mailbox_record(ENDPOINT, pos);
                self.emit(&[0xf7, 0xd8]);
                self.save_owned(dst);
                return Ok(());
            }
            Builtin::Submit => return self.submit(dst, args[0], args[1], pos),
            Builtin::Receive => {
                self.require_delivery(args[0], pos);
                self.mailbox_record(resource::BUFFER, pos);
                self.emit(&[0x31, 0xc9, 0x87, 0x4f, 20, 0x89, 0x48, 20]);
                self.emit(&[0x31, 0xc9, 0x48, 0x87, 0x4f, 24, 0x48, 0x89, 0x48, 24]);
                self.emit(&[0x50]);
                self.finish_ticket("received", false)?;
                self.emit(&[0x58, 0xf7, 0xd8]);
                self.save_owned(dst);
                return Ok(());
            }
            Builtin::Status => {
                self.resource_handle(args[0]);
                self.emit(&[0x8b, 0x47, 12]);
                self.save_owned(dst);
                return Ok(());
            }
            Builtin::Pending => {
                self.resource_handle(args[0]);
                self.emit(&[0x31, 0xc0, 0x83, 0x7f, 16, 0, 0x0f, 0x95, 0xc0]);
            }
            Builtin::Cancel | Builtin::Shutdown => {
                self.resource_handle(args[0]);
                self.emit(&[0x31, 0xc0]);
                if b == Builtin::Cancel {
                    self.emit(&[0x8b, 0x7f, 16, 0x85, 0xff]);
                } else {
                    self.emit(&[0x83, 0x7f, 12, 0]);
                }
                let done = self.offset(&[0x0f, if b == Builtin::Cancel { 0x84 } else { 0x85 }]);
                if b == Builtin::Cancel {
                    self.finish_ticket("cancelled", false)?;
                } else {
                    self.emit(&[0xc6, 0x47, 12, 1]);
                    self.finish_ticket("discarded", false)?;
                }
                self.emit(&[0xb8, 1, 0, 0, 0]);
                self.here(done)?;
            }
            _ => return Err("invalid JX backend task operation".into()),
        }
        self.save(0, dst);
        Ok(())
    }
}
