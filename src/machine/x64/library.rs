//! Calls into the freestanding standard-library services. Arguments are
//! borrowed for one SysV call. Only a fully built result transfers ownership.
use super::{Code, Kind, Pos, Slot, compare::descriptor, graph, object};
use crate::stdlib::Builtin;

const NUMERIC: usize = 0;
const REGEX: usize = 1;
const TUI: usize = 2;
const SCREEN: usize = 3;
const MODULES: usize = 4;

#[derive(Default)]
pub(super) struct Services {
    calls: [Vec<usize>; MODULES],
    tables: [Vec<usize>; MODULES],
    pub(super) arrays: [Option<Kind>; MODULES],
    pattern: Option<u32>,
    screen: Option<u32>,
}

impl Services {
    pub(super) fn used(&self) -> bool {
        self.calls.iter().any(|calls| !calls.is_empty())
    }
}

impl Code {
    pub(super) fn screen_state(&mut self) -> Result<(), String> {
        // The initial stack holds envp. The next zero word owns the open
        // terminal, independently of any function frame or module lifetime.
        let state = self.reserve_cell()?;
        self.library.screen = Some(state);
        self.data_address(0, state);
        self.emit(&[0x48, 0x89, 0x20]);
        Ok(())
    }

    pub(super) fn restore_screen(&mut self) {
        if let Some(state) = self.library.screen {
            // Preserve the error index while dropping any open terminal.
            self.emit(&[0x50, 0x31, 0xf6]);
            self.data_address(7, state);
            self.aligned_service(SCREEN);
            self.emit(&[0x58]);
        }
    }

    fn aligned_service(&mut self, module: usize) {
        // Save the exact JX stack before aligning the SysV call site.
        self.emit(&[
            0x48, 0x89, 0xe0, 0x48, 0x83, 0xe4, 0xf0, 0x48, 0x83, 0xec, 16, 0x48, 0x89, 0x04, 0x24,
        ]);
        let at = self.offset(&[0xe8]);
        self.library.calls[module].push(at);
        self.emit(&[0x48, 0x8b, 0x24, 0x24]);
    }

    pub(super) fn library_call(
        &mut self,
        dst: Slot,
        b: Builtin,
        args: &[Slot],
        pos: Pos,
    ) -> Result<(), String> {
        if self.windows.is_some() || !self.text.managed {
            return Err("standard library service requires the Linux x86-64 heap".into());
        }
        let (module, code) = match b {
            Builtin::Numeric(op) => (NUMERIC, op as u32),
            Builtin::Regex(op) => (REGEX, op as u32),
            Builtin::Tui(op) if op.interactive() => {
                (SCREEN, op as u32 - crate::stdlib::tui::Op::Info as u32)
            }
            Builtin::Tui(op) => (TUI, op as u32),
            _ => unreachable!(),
        };
        if matches!(module, NUMERIC | REGEX) && self.library.arrays[module].is_none() {
            self.library.arrays[module] = Some(
                super::super::ir::service_array(module == NUMERIC, pos).map_err(|e| e.message)?,
            );
        }
        let error = u32::try_from(self.reserve_scratch(256)?)
            .map_err(|_| "service diagnostic address overflow")?;
        // Push (descriptor, bits) pairs right to left. Evaluation has already
        // taken place in source order, including any side effects.
        for &arg in args.iter().rev() {
            self.load(0, arg);
            self.emit(&[0x50, 0x68]);
            self.emit(&descriptor(arg.1)?.to_le_bytes());
        }
        self.emit(&[0x48, 0x89, 0xe6, 0xbf]); // rsi = args, edi = operation
        self.emit(&code.to_le_bytes());
        let meta = self.offset(&[0x48, 0x8d, 0x15]);
        self.library.tables[module].push(meta);
        self.emit(&[0xb9]);
        self.emit(&error.to_le_bytes());
        // Save frame bounds and pass the private free list by address.
        self.emit(&[0x41, 0x50, 0x41, 0x51, 0x41, 0x54, 0x49, 0x89, 0xe0]);
        let pool = self.offset(&[0x4c, 0x8d, 0x0d]);
        self.pool.references.push(pool);
        self.aligned_service(module);
        self.emit(&[
            0x41,
            0x5c,
            0x41,
            0x59,
            0x41,
            0x58,
            0x48,
            0x83,
            0xc4,
            (16 * args.len()) as u8,
            0x85,
            0xd2,
        ]);
        self.json_guard(0x74, pos, "standard library call failed", error)?;
        self.save_owned(dst);
        Ok(())
    }

    // Programs live inline in their own immutable box. Invoke drop only when
    // the graph walk removes the final owner, preserving the walk registers.
    pub(super) fn drop_pattern(&mut self) -> Result<(), String> {
        if let Some(tag) = self.library.pattern {
            self.emit(&[0x81, 0x7b, 8]);
            self.emit(&tag.to_le_bytes());
            let skip = self.offset(&[0x0f, 0x85]);
            // Release must preserve the wide return value in RDX.
            self.emit(&[0x52, 0x41, 0x50, 0x41, 0x51, 0x89, 0xdf, 0x31, 0xf6]); // edi = box, rsi = null
            self.aligned_service(REGEX);
            self.emit(&[0x41, 0x59, 0x41, 0x58, 0x5a]);
            self.here(skip)?;
        }
        Ok(())
    }

    pub(super) fn emit_library_layouts(&mut self) -> Result<(), String> {
        if self.library.tables.iter().all(Vec::is_empty) {
            return Ok(());
        }
        self.text.children.insert(object::OBJECT, vec![20]);
        self.text
            .children
            .insert(object::PROPERTY, vec![20, 24, 28]);
        // Match the JSON heap layout in words 1..10. Word 7 selects the
        // result array tag for this module. Word 11 identifies a compiled
        // pattern. Word 12 and the remaining descriptors decode input boxes.
        let mut header = vec![0];
        for k in [
            Kind::Bool,
            Kind::Int,
            Kind::Long,
            Kind::Float,
            Kind::Text,
            Kind::Object,
        ] {
            header.push(self.box_tag(k)?);
        }
        header.extend([
            0,
            object::OBJECT,
            object::PROPERTY,
            graph::ARRAY,
            0,
            object::BOX_BASE,
        ]);
        if !self.library.tables[REGEX].is_empty() {
            let tag = self.box_tag(Kind::Pattern)?;
            self.library.pattern = Some(tag);
            header[11] = tag;
        }
        let mut tags = [0; MODULES];
        for (i, tag) in tags.iter_mut().enumerate() {
            if let Some(k) = self.library.arrays[i] {
                *tag = self.box_tag(k)?;
            }
        }
        for &k in &self.box_kinds {
            header.push(descriptor(k)?);
        }
        header[0] = header.len() as u32;
        for (i, tag) in tags.into_iter().enumerate() {
            if self.library.tables[i].is_empty() {
                continue;
            }
            self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
            for at in std::mem::take(&mut self.library.tables[i]) {
                self.here(at)?;
            }
            // Screen operations return records, never arrays. Their
            // otherwise unused array tag carries the process state address.
            header[7] = if i == SCREEN {
                self.library.screen.expect("screen state")
            } else {
                tag
            };
            for word in &header {
                self.emit(&word.to_le_bytes());
            }
        }
        Ok(())
    }

    pub(super) fn finish_libraries(&mut self, base: u64) -> Result<(), String> {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        let blobs: [&[u8]; MODULES] = [
            include_bytes!(concat!(env!("OUT_DIR"), "/numeric.bin")),
            include_bytes!(concat!(env!("OUT_DIR"), "/regex.bin")),
            include_bytes!(concat!(env!("OUT_DIR"), "/tui.bin")),
            include_bytes!(concat!(env!("OUT_DIR"), "/screen.bin")),
        ];
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
        let blobs: [&[u8]; MODULES] = [&[]; MODULES];
        for (i, blob) in blobs.into_iter().enumerate() {
            let calls = std::mem::take(&mut self.library.calls[i]);
            self.append_service(base, blob, calls)?;
        }
        Ok(())
    }
}
