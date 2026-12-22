//! Standalone JSON encoding and decoding. The writer validates and measures
//! the graph before allocating. The reader consumes compiler-generated layout
//! tables and publishes the parsed graph only after complete validation.
use super::{Code, Pos, Program, Runtime, Slot, compare::descriptor};
use crate::value::{closure_interface, private_field};

impl Code {
    pub(super) fn json_stringify(&mut self, dst: Slot, src: Slot, pos: Pos) -> Result<(), String> {
        self.load(7, src);
        self.emit(&[0xbe]);
        self.emit(&descriptor(src.1)?.to_le_bytes());
        self.emit(&[0x31, 0xd2]); // edx = 0 for measurement
        let measure = self.offset(&[0xe8]);
        self.json_writers.push(measure);
        // The walker restores both arguments and the stack on every exit.
        for (i, message) in [
            "JSON output exceeds 16 MiB",
            "JSON.stringify value limit exceeded",
            "JSON.stringify nesting limit exceeded",
            "JSON.stringify expects finite numbers",
            "JSON.stringify does not support private fields",
            "JSON.stringify unsupported value",
        ]
        .into_iter()
        .enumerate()
        {
            self.emit(&[0x83, 0xf8, !i as u8]); // cmp eax,-(i+1)
            self.guard(0x75, pos, message);
        }
        self.emit(&[0x89, 0xc1]); // ecx = exact byte count
        self.alloc_text();
        self.check_text(pos);
        self.emit(&[0x89, 0xc2]); // edx = untagged destination
        let fill = self.offset(&[0xe8]);
        self.json_writers.push(fill);
        self.emit(&[0x3b, 0x42, 4]); // confirm measurement before publication
        self.guard(0x74, pos, "inconsistent JSON output length");
        self.emit(&[0x89, 0x4a, 8, 0x89, 0xd0]); // scalar count, result in eax
        self.finish_text(dst);
        Ok(())
    }

    pub(super) fn emit_json_writer(
        &mut self,
        program: &Program<'_>,
        runtime: &Runtime,
    ) -> Result<(), String> {
        if self.json_writers.is_empty() {
            return Ok(());
        }
        for at in std::mem::take(&mut self.json_writers) {
            self.here(at)?;
        }
        let pool = self.offset(&[0x48, 0x8d, 0x0d]); // rcx
        self.pool.references.push(pool);
        let table = self.offset(&[0x4c, 0x8d, 0x0d]); // r9
        let decimal = self.offset(&[0x4c, 0x8d, 0x15]); // r10
        self.decimal_calls.push(decimal);
        self.emit(Runtime::helper(runtime.json_writer, "JSON writer")?);
        self.emit_box_descriptors()?;
        self.here(table)?;
        // Use the actual record tag even through base-class views. A negative
        // count rejects the entire record before emitting any field names.
        let start = self.bytes.len();
        let count = program.displays.keys().next_back().map_or(0, |id| id + 1);
        self.bytes.resize(start + count * 4, 0);
        for (&id, layout) in &program.displays {
            let at = start + id * 4;
            let offset = (self.bytes.len() - start) as u32;
            self.bytes[at..at + 4].copy_from_slice(&offset.to_le_bytes());
            if closure_interface(&layout.name).is_some()
                || layout.fields.iter().any(|(key, _)| private_field(key))
            {
                self.emit(&(-1i32).to_le_bytes());
                continue;
            }
            self.emit(&(layout.fields.len() as u32).to_le_bytes());
            for (key, kind) in &layout.fields {
                let name = self.pool.intern(key)?;
                self.emit(&name.to_le_bytes());
                self.emit(&descriptor(*kind)?.to_le_bytes());
            }
        }
        Ok(())
    }
}

use super::{Kind, graph, object};
use std::collections::HashMap;

impl Code {
    pub(super) fn json_parse(
        &mut self,
        dst: Slot,
        src: Slot,
        array: Kind,
        pos: Pos,
        binding: Pos,
    ) -> Result<(), String> {
        if self.windows.is_some() || !self.text.managed {
            return Err("JSON.parse requires the Linux x86-64 heap".into());
        }
        self.load(7, src);
        self.text_address();
        self.emit(&[0x48, 0x8d, 0x7e, 8, 0x8b, 0x36]); // rdi=bytes, esi=length
        let meta = self.offset(&[0x48, 0x8d, 0x15]);
        self.json_layouts.push((meta, dst.1, array));
        let error = u32::try_from(self.reserve_scratch(256)?)
            .map_err(|_| "JSON diagnostic address overflow")?;
        self.emit(&[0xb9]);
        self.emit(&error.to_le_bytes());
        // Preserve arena bounds and expose the private free list by address.
        // Internal frames need not meet SysV stack alignment.
        self.emit(&[
            0x41, 0x50, 0x41, 0x51, 0x41, 0x54, 0x49, 0x89, 0xe0, 0x48, 0x83, 0xe4, 0xf0, 0x48,
            0x83, 0xec, 16, 0x4c, 0x89, 0x04, 0x24,
        ]);
        let call = self.offset(&[0xe8]);
        self.json_readers.push(call);
        self.emit(&[
            0x48, 0x8b, 0x24, 0x24, 0x41, 0x5c, 0x41, 0x59, 0x41, 0x58, 0x48, 0x89, 0xc1, 0x48,
            0xc1, 0xe9, 32,
        ]);
        // Syntax and nominal field checks belong to the method call.
        // A failed array constraint belongs to the declaration or return.
        if dst.1 != Kind::Variant {
            self.emit(&[0x83, 0xf9, 2]);
            self.json_guard(0x75, binding, "JSON.parse binding failed", error)?;
            self.emit(&[0x85, 0xc9]);
        }
        self.json_guard(0x74, pos, "JSON.parse failed", error)?;
        self.save_owned(dst);
        Ok(())
    }

    pub(super) fn json_guard(
        &mut self,
        success: u8,
        pos: Pos,
        message: &'static str,
        error: u32,
    ) -> Result<(), String> {
        if !self.exceptions || self.secondary.is_some() {
            let index = self.errors.len();
            self.guard(success, pos, message);
            if self.errors.len() != index {
                self.json_errors.insert(index, error + 4);
            }
            return Ok(());
        }
        self.buffer_guard(success, pos, message, error)
    }

    // Header words 1..7 are the box tags, 8..10 the heap tags, 11 the
    // dynamic schema and 12 the root schema offset. Intern layouts before
    // traversing fields so recursive structs always have a finite table.
    pub(super) fn emit_json_layouts(&mut self, program: &Program<'_>) -> Result<(), String> {
        let mut tables = HashMap::new();
        for (at, kind, array) in std::mem::take(&mut self.json_layouts) {
            if let Some(&start) = tables.get(&kind) {
                self.patch(at, start)?;
                continue;
            }
            self.text.children.insert(object::OBJECT, vec![20]);
            self.text
                .children
                .insert(object::PROPERTY, vec![20, 24, 28]);
            let mut words = vec![0];
            for ty in [
                Kind::Bool,
                Kind::Int,
                Kind::Long,
                Kind::Float,
                Kind::Text,
                Kind::Object,
                array,
            ] {
                words.push(self.box_tag(ty)?);
            }
            words.extend([object::OBJECT, object::PROPERTY, graph::ARRAY, 0, 0]);
            let mut schemas = HashMap::from([(Kind::Variant, 11)]);
            let mut pending = vec![(12, kind)];
            while let Some((slot, ty)) = pending.pop() {
                if let Some(&offset) = schemas.get(&ty) {
                    words[slot] = offset;
                    continue;
                }
                let offset = words.len() as u32;
                words[slot] = offset;
                schemas.insert(ty, offset);
                if let Some(elem) = ty.element() {
                    let fixed = ty.fixed_len();
                    let tag = graph::ARRAY
                        + u32::from(elem.managed())
                        + 2 * u32::from(fixed.is_some())
                        + 4 * u32::from(elem.wide());
                    pending.push((words.len() + 2, elem));
                    words.extend([7, tag, 0, fixed.map_or(u32::MAX, |n| n as u32)]);
                } else if let Kind::Record(id) = ty {
                    let layout = program
                        .displays
                        .get(&id.0)
                        .ok_or("missing JSON record layout")?;
                    let tag = !(id.0 as u32);
                    if tag <= object::LAST_BOX {
                        return Err("invalid JSON record layout".into());
                    }
                    let size = words.len() + 2;
                    words.extend([6, tag, 0, layout.fields.len() as u32]);
                    name(&mut words, &layout.name);
                    let mut bytes = 20;
                    let mut children = Vec::new();
                    for (key, field) in &layout.fields {
                        pending.push((words.len(), *field));
                        words.extend([0, bytes]);
                        name(&mut words, key);
                        if field.managed() {
                            children.push(bytes)
                        }
                        bytes += if field.wide() { 8 } else { 4 };
                    }
                    words[size] = bytes;
                    if !children.is_empty() {
                        self.text.children.insert(tag, children);
                    }
                } else {
                    words.push(match ty {
                        Kind::Bool => 1,
                        Kind::Int => 2,
                        Kind::Long => 3,
                        Kind::Float => 4,
                        Kind::Text => 5,
                        _ => return Err("unsupported JSON.parse field type".into()),
                    });
                }
            }
            words[0] = words.len() as u32;
            self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
            self.here(at)?;
            tables.insert(kind, self.bytes.len());
            for word in words {
                self.emit(&word.to_le_bytes())
            }
        }
        Ok(())
    }

    // Resolve only R_X86_64_RELATIVE entries in the bundled freestanding
    // helper. These constants are read-only in the finished static ELF.
    pub(in crate::machine) fn finish_services(&mut self, base: u64) -> Result<(), String> {
        self.finish_libraries(base)?;
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        let blob: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/json_reader.bin"));
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
        let blob: &[u8] = &[];
        let calls = std::mem::take(&mut self.json_readers);
        self.append_service(base, blob, calls)
    }

    pub(super) fn append_service(
        &mut self,
        base: u64,
        blob: &[u8],
        calls: Vec<usize>,
    ) -> Result<(), String> {
        if calls.is_empty() {
            return Ok(());
        }
        let invalid = "invalid or unavailable Linux runtime service";
        if blob.len() < 16 {
            return Err(invalid.into());
        }
        let word = |i| u32::from_le_bytes(blob[i..i + 4].try_into().unwrap()) as usize;
        let entry = word(0);
        let len = word(4);
        let rel = word(8);
        if entry >= len || len + rel != blob.len() || !rel.is_multiple_of(24) {
            return Err(invalid.into());
        }
        let start = (base as usize + self.bytes.len()).next_multiple_of(16) - base as usize;
        self.bytes.resize(start, 0);
        self.emit(&blob[..len]);
        for record in blob[len..].as_chunks::<24>().0 {
            let read = |i| u64::from_le_bytes(record[i..i + 8].try_into().unwrap());
            let addr = read(0) as usize;
            let value = read(16);
            if read(8) != 8 || addr > len.saturating_sub(8) || value >= len as u64 {
                return Err(invalid.into());
            }
            self.bytes[start + addr..start + addr + 8]
                .copy_from_slice(&(base + start as u64 + value).to_le_bytes());
        }
        for at in calls {
            self.patch(at, start + entry)?
        }
        Ok(())
    }
}

fn name(words: &mut Vec<u32>, name: &str) {
    words.push(name.len() as u32);
    for chunk in name.as_bytes().chunks(4) {
        let mut bytes = [0; 4];
        bytes[..chunk.len()].copy_from_slice(chunk);
        words.push(u32::from_le_bytes(bytes));
    }
}
