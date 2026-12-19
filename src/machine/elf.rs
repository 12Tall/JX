//! Static little-endian Linux ELF64. All addresses refer to target virtual memory.
#[derive(Clone, Copy)]
pub(super) enum Machine {
    X86_64,
    Aarch64,
}

#[derive(Clone, Copy)]
pub(super) struct MemoryMap {
    pub machine: Machine,
    pub text: u64,
    pub data: u64,
    pub end: u64,
}

impl MemoryMap {
    pub const LINUX: Self = Self {
        machine: Machine::X86_64,
        text: 0x400000,
        data: 0x9000_0000,
        end: 1 << 47,
    };

    pub(super) fn code_offset(data_bytes: usize) -> usize {
        64 + (2 + usize::from(data_bytes != 0)) * 56
    }

    pub(super) fn validate(self, size: u64, data_bytes: usize, page: u64) -> Result<(), String> {
        if self.text == 0
            || !self.text.is_multiple_of(page)
            || !self.data.is_multiple_of(page)
            || self
                .text
                .checked_add(size)
                .is_none_or(|end| end > self.data)
            || self
                .data
                .checked_add(data_bytes as u64)
                .is_none_or(|end| end > self.end)
            || self.end > Self::LINUX.end
        {
            return Err("JX backend: invalid or overlapping ELF memory regions".into());
        }
        Ok(())
    }

    pub fn image(self, code: &[u8], data_bytes: usize) -> Result<Vec<u8>, String> {
        let (machine, page) = match self.machine {
            Machine::X86_64 => (62, 4096),
            Machine::Aarch64 => (183, 65536),
        };
        if code.is_empty() || code.len() >= i32::MAX as usize {
            return Err("JX backend: invalid image size".into());
        }
        let headers = 2 + u8::from(data_bytes != 0);
        let start = Self::code_offset(data_bytes);
        let size = (start + code.len()) as u64;
        self.validate(size, data_bytes, page)?;
        let mut image = Vec::with_capacity(size as usize);
        image.extend_from_slice(b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0");
        // ET_EXEC, e_machine, version, entry, program headers, no section table.
        image.extend_from_slice(&[2, 0, machine, 0, 1, 0, 0, 0]);
        for word in [self.text + start as u64, 64, 0] {
            image.extend(word.to_le_bytes());
        }
        image.extend_from_slice(&[0, 0, 0, 0, 64, 0, 56, 0, headers, 0, 0, 0, 0, 0, 0, 0]);
        // One RX PT_LOAD, plus an explicitly non-executable PT_GNU_STACK.
        for word in [
            (5u64 << 32) | 1,
            0,
            self.text,
            self.text,
            size,
            size,
            page,
            (6u64 << 32) | 0x6474e551,
            0,
            0,
            0,
            0,
            0,
            16,
        ] {
            image.extend(word.to_le_bytes());
        }
        if data_bytes != 0 {
            // Separate zero-file-size RW PT_LOAD. Never grant write to code or execute to data.
            for word in [
                (6u64 << 32) | 1,
                0,
                self.data,
                self.data,
                0,
                data_bytes as u64,
                page,
            ] {
                image.extend(word.to_le_bytes());
            }
        }
        debug_assert_eq!(image.len(), start);
        image.extend_from_slice(code);
        Ok(image)
    }
}
