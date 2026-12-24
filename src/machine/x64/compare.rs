//! Structural comparison is opt-in. Scalar leaves use the existing equality
//! instructions. Container comparisons need the real record tag and a pair
//! of array element types, including for differently typed empty arrays.
use super::{Code, Kind, Pos, Program, Slot, object};
use crate::stdlib::compare::{LIMIT, LIMIT_ERROR};

const _: () = assert!(LIMIT.is_power_of_two());

// The high byte counts remaining array levels, independent of fixed vs
// dynamic layout. Keep distinct scalar tags even for equal-sized words.
pub(super) fn descriptor(mut kind: Kind) -> Result<u32, String> {
    let mut depth = 0;
    while let Some(element) = kind.element() {
        kind = element;
        depth += 1;
    }
    let leaf = match kind {
        Kind::Int => 0,
        Kind::Bool => 1,
        Kind::Text => 2,
        Kind::Record(_) => 3,
        Kind::Buffer => 4,
        Kind::Lease => 5,
        Kind::Endpoint => 6,
        Kind::Ticket => 7,
        Kind::Work => 8,
        Kind::Long => 9,
        Kind::Float => 10,
        Kind::Object => 11,
        Kind::Variant => 12,
        Kind::Pattern => 13,
        Kind::ULong => 14,
        _ => return Err("unsupported JX backend comparison layout".into()),
    };
    Ok(depth * 256 + leaf)
}

impl Code {
    pub(super) fn deep_equal(
        &mut self,
        dst: Slot,
        a: Slot,
        b: Slot,
        pos: Pos,
    ) -> Result<(), String> {
        use Kind::*;
        match (a.1, b.1) {
            (Text, Text) => return self.text_binary(dst, "==", a, b, pos),
            (Float, Int | Float) | (Int, Float) => {
                self.load(0, a);
                self.load(1, b);
                if a.1 == Int {
                    self.widen(0, Int);
                } else if b.1 == Int {
                    self.widen(1, Int);
                }
                self.float_binary("==")?;
            }
            (Record(_), Record(_)) | (Object, Object) | (Variant, _) | (_, Variant) => {
                self.compare_graph(a, b, pos)?
            }
            (x, y) if x.array() && y.array() => self.compare_graph(a, b, pos)?,
            (Int, Long) | (Long, Int) => {
                self.load(0, a);
                self.load(1, b);
                if a.1 == Int {
                    self.emit(&[0x48, 0x63, 0xc0]); // movsxd rax,eax
                } else {
                    self.emit(&[0x48, 0x63, 0xc9]); // movsxd rcx,ecx
                }
                self.integer_binary("==", pos, Long)?;
            }
            (x, y) if x == y => {
                self.load(0, a);
                self.load(1, b);
                self.integer_binary("==", pos, x)?;
            }
            _ => self.emit(&[0x31, 0xc0]),
        }
        self.save(0, dst);
        Ok(())
    }

    fn compare_graph(&mut self, a: Slot, b: Slot, pos: Pos) -> Result<(), String> {
        self.load(7, a);
        self.load(6, b);
        self.emit(&[0xba]); // edx = paired type descriptors
        self.emit(&(descriptor(a.1)? | descriptor(b.1)? << 16).to_le_bytes());
        let call = self.offset(&[0xe8]);
        self.comparisons.push(call);
        self.emit(&[0x85, 0xc0]); // negative result denotes exhausted budget
        self.guard(0x79, pos, LIMIT_ERROR);
        Ok(())
    }

    pub(super) fn emit_comparison(
        &mut self,
        program: &Program<'_>,
        runtime: &super::Runtime,
    ) -> Result<(), String> {
        if self.comparisons.is_empty() {
            return Ok(());
        }
        for at in std::mem::take(&mut self.comparisons) {
            self.here(at)?;
        }
        // One demand-zero region per image. Walks cannot call back into JX.
        // Two buckets per pair, one occupied index and one ancestor frame.
        let scratch = self.reserve_scratch(LIMIT * (2 * 8 + 4 + 32))?;
        self.emit(&[0x49, 0xba]); // movabs r10,scratch
        self.emit(&scratch.to_le_bytes());
        let pool = self.offset(&[0x48, 0x8d, 0x0d]); // lea rcx,[rip+pool]
        self.pool.references.push(pool);
        let table = self.offset(&[0x4c, 0x8d, 0x0d]); // lea r9,[rip+table]
        self.emit(super::Runtime::helper(runtime.compare, "comparison")?);
        self.emit_box_descriptors()?;
        self.here(table)?;
        // Only constructed records have a runtime tag. Each table entry
        // points at [field count, paired field descriptors...] by byte offset.
        let start = self.bytes.len();
        let count = program.displays.keys().next_back().map_or(0, |id| id + 1);
        self.bytes.resize(start + count * 4, 0);
        for (&id, layout) in &program.displays {
            let at = start + id * 4;
            let offset = (self.bytes.len() - start) as u32;
            self.bytes[at..at + 4].copy_from_slice(&offset.to_le_bytes());
            self.emit(&(layout.fields.len() as u32).to_le_bytes());
            for &(_, kind) in &layout.fields {
                let field = descriptor(kind)?;
                self.emit(&(field | field << 16).to_le_bytes());
            }
        }
        Ok(())
    }

    pub(super) fn emit_box_descriptors(&mut self) -> Result<(), String> {
        // The word immediately before the record table is the exclusive
        // upper bound of the box tags. Subtract it from a tag to index the
        // preceding array of u16 descriptors with a negative displacement.
        for i in 0..self.box_kinds.len() {
            let kind = descriptor(self.box_kinds[i])?;
            self.emit(&(kind as u16).to_le_bytes());
        }
        self.emit(&(object::BOX_BASE + self.box_kinds.len() as u32).to_le_bytes());
        Ok(())
    }
}
