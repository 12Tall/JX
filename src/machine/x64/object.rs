//! Dynamic objects own an insertion-ordered list of property nodes. Each
//! node owns its successor and one immutable value. Reading a property
//! retains that value so an update in the RHS cannot change a snapshot.
//! All links use the ordinary graph walk, including partial construction.
use super::{Code, Kind, Pos, Slot, worker};

pub(super) const OBJECT: u32 = worker::WORK + 1;
pub(super) const PROPERTY: u32 = OBJECT + 1;
pub(super) const BOX_BASE: u32 = PROPERTY + 1;
pub(super) const LAST_BOX: u32 = BOX_BASE + 0x00ff_ffff;

pub(super) enum Key<'a> {
    Name(&'a str),
    Computed(Slot),
}

impl Code {
    pub(super) fn box_tag(&mut self, kind: Kind) -> Result<u32, String> {
        let id = self
            .box_kinds
            .iter()
            .position(|k| *k == kind)
            .unwrap_or_else(|| {
                self.box_kinds.push(kind);
                self.box_kinds.len() - 1
            });
        if id > (LAST_BOX - BOX_BASE) as usize {
            return Err("JX backend: too many property layouts".into());
        }
        let tag = BOX_BASE + id as u32;
        if kind.managed() {
            self.text.children.entry(tag).or_insert_with(|| vec![20]);
        }
        Ok(tag)
    }

    // 12 bytes of ordinary allocation header, 8 bytes of graph links,
    // then three initially zero words. Clear reused pages as well.
    fn object_node(&mut self, tag: u32, pos: Pos) {
        self.emit(&[0xb9, 20, 0, 0, 0]);
        self.alloc_text();
        self.emit(&[0x85, 0xc0]);
        self.guard(0x75, pos, "object allocation failed");
        self.emit(&[0xc7, 0x40, 8]);
        self.emit(&tag.to_le_bytes());
        self.emit(&[
            0x31, 0xc9, 0x48, 0x89, 0x48, 12, 0x48, 0x89, 0x48, 20, 0x89, 0x48, 28,
        ]);
    }

    pub(super) fn new_object(&mut self, dst: Slot, pos: Pos) {
        // Only the head owns a reference. Tail and display cursor are borrowed.
        self.text.children.entry(OBJECT).or_insert_with(|| vec![20]);
        self.object_node(OBJECT, pos);
        self.emit(&[0xf7, 0xd8]);
        self.save_owned(dst);
    }

    pub(super) fn box_value(&mut self, dst: Slot, value: Slot, pos: Pos) -> Result<(), String> {
        let tag = self.box_tag(value.1)?;
        self.object_node(tag, pos);
        self.emit(&[0x89, 0xc2]); // edx = box
        self.load(0, value);
        if value.1.managed() {
            self.retain_text();
        }
        if value.1 == Kind::Int {
            self.emit(&[0x48, 0x98]); // sign-extend so mixed integer equality is exact
        }
        if value.1.wide() || value.1 == Kind::Int {
            self.emit(&[0x48]);
        }
        self.emit(&[0x89, 0x42, 20, 0x89, 0xd0, 0xf7, 0xd8]);
        self.save_owned(dst);
        Ok(())
    }

    pub(super) fn is_kind(&mut self, dst: Slot, value: Slot, ty: Kind) -> Result<(), String> {
        let tag = self.box_tag(ty)?;
        self.load(0, value);
        self.emit(&[0xf7, 0xd8]); // neg eax, null already gives false
        let null = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x81, 0x78, 8]);
        self.emit(&tag.to_le_bytes());
        self.emit(&[0x0f, 0x94, 0xc0, 0x0f, 0xb6, 0xc0]);
        self.here(null)?;
        self.save(0, dst);
        Ok(())
    }

    pub(super) fn unbox(&mut self, dst: Slot, value: Slot, pos: Pos) -> Result<(), String> {
        let tag = self.box_tag(dst.1)?;
        self.load(0, value);
        self.emit(&[0xf7, 0xd8]);
        self.guard(0x75, pos, "unexpected null property");
        self.emit(&[0x81, 0x78, 8]);
        self.emit(&tag.to_le_bytes());
        self.guard(0x74, pos, "unexpected property type");
        if dst.1.wide() {
            self.emit(&[0x48]);
        }
        self.emit(&[0x8b, 0x40, 20]);
        self.save_borrowed(dst);
        Ok(())
    }

    // RDX and RSI point to resolved text headers. Compare byte lengths
    // before reading either payload. Preserve RAX and RDX for list walks.
    fn same_text_bytes(&mut self) {
        self.emit(&[0x8b, 0x0a, 0x48, 0x8d, 0x7a, 8, 0x48, 0x83, 0xc6, 8]);
        self.emit(&[0x3b, 0x4e, 0xf8, 0x75, 2, 0xf3, 0xa6]);
    }

    // EDI contains the query handle. Return the raw node in EDX and
    // raw receiver in EDI, including for computed and decoded keys.
    fn find_property(&mut self, base: Slot) -> Result<(), String> {
        // Computed strings need not share the interned property's handle.
        // Test the node itself, since an explicit null has a zero value.
        self.text_address();
        self.emit(&[0x48, 0x89, 0xf2]); // rdx = query header
        self.load(0, base);
        self.emit(&[0xf7, 0xd8, 0x8b, 0x40, 20]); // eax = head
        let next = self.bytes.len();
        self.emit(&[0xf7, 0xd8]); // untag node, zero means absent
        let absent = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x8b, 0x78, 20]); // edi = pooled or heap key
        self.text_address();
        self.same_text_bytes();
        let found = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x8b, 0x40, 24]); // eax = successor
        let more = self.offset(&[0xe9]);
        self.patch(more, next)?;
        self.here(found)?;
        self.here(absent)?;
        self.emit(&[0x89, 0xc2]);
        self.load(7, base);
        self.emit(&[0xf7, 0xdf]);
        Ok(())
    }
    fn parsed_object(&mut self, base: Slot, pos: Pos) {
        self.load(0, base);
        self.emit(&[0xf7, 0xd8, 0x83, 0x78, 4, 24]);
        self.guard(0x74, pos, "cannot index non-array");
    }
    pub(super) fn object_has(&mut self, dst: Slot, base: Slot, key: Slot) -> Result<(), String> {
        self.load(7, key);
        self.find_property(base)?;
        self.emit(&[0x31, 0xc0, 0x85, 0xd2, 0x0f, 0x95, 0xc0]);
        self.save(0, dst);
        Ok(())
    }

    pub(super) fn object_get(&mut self, dst: Slot, base: Slot, name: &str) -> Result<(), String> {
        let key = self.pool.intern(name)?;
        self.emit(&[0xbf]);
        self.emit(&key.to_le_bytes());
        self.read_key(dst, base)
    }
    pub(super) fn json_get(
        &mut self,
        dst: Slot,
        base: Slot,
        key: Slot,
        pos: Pos,
    ) -> Result<(), String> {
        self.parsed_object(base, pos);
        self.load(7, key);
        self.read_key(dst, base)
    }
    fn read_key(&mut self, dst: Slot, base: Slot) -> Result<(), String> {
        self.find_property(base)?;
        self.emit(&[0x31, 0xc0, 0x85, 0xd2, 0x74, 3, 0x8b, 0x42, 28]);
        self.save_borrowed(dst);
        Ok(())
    }

    pub(super) fn object_set(
        &mut self,
        base: Slot,
        name: Key<'_>,
        value: Slot,
        pos: Pos,
    ) -> Result<(), String> {
        self.text
            .children
            .entry(PROPERTY)
            .or_insert_with(|| vec![20, 24, 28]);
        if matches!(name, Key::Computed(_)) {
            self.parsed_object(base, pos)
        }
        self.check_edge(base, value, pos, "property assignment would create a cycle");
        let key = match name {
            Key::Name(name) => {
                let k = self.pool.intern(name)?;
                self.emit(&[0xbf]);
                self.emit(&k.to_le_bytes());
                Some(k)
            }
            Key::Computed(slot) => {
                self.load(7, slot);
                None
            }
        };
        self.find_property(base)?;
        self.emit(&[0x85, 0xd2]);
        let replace = self.offset(&[0x0f, 0x85]);
        // No mutation before allocation succeeds. alloc_text preserves RDI.
        self.object_node(PROPERTY, pos);
        if let Some(key) = key {
            self.emit(&[0xc7, 0x40, 20]);
            self.emit(&key.to_le_bytes());
        } else if let Key::Computed(slot) = name {
            self.emit(&[0x89, 0xc2]);
            self.load(0, slot);
            self.retain_text();
            self.emit(&[0x89, 0x42, 20, 0x89, 0xd0]);
        }
        self.append_property()?;
        self.here(replace)?;
        self.load(0, value);
        self.retain_text();
        self.emit(&[0x87, 0x42, 28]); // transfer the previous value to release
        self.release_text();
        Ok(())
    }

    // Append the new node in EAX to the raw object in EDI. EDX keeps
    // the raw node address and ESI is preserved.
    fn append_property(&mut self) -> Result<(), String> {
        self.emit(&[0x89, 0xc2, 0xf7, 0xd8, 0x8b, 0x4f, 24, 0x89, 0x47, 24]);
        self.emit(&[0xf7, 0xd9]); // ecx = previous tail
        let first = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x89, 0x41, 24]);
        let store = self.offset(&[0xe9]);
        self.here(first)?;
        self.emit(&[0x89, 0x47, 20]);
        self.here(store)?;
        Ok(())
    }

    // Reuse immutable boxes but never list links. A rest copy starts
    // empty. A literal spread can overwrite a previous key in place.
    pub(super) fn copy_properties(
        &mut self,
        dst: Slot,
        base: Slot,
        excluded: Option<&[String]>,
        pos: Pos,
    ) -> Result<(), String> {
        self.text
            .children
            .entry(PROPERTY)
            .or_insert_with(|| vec![20, 24, 28]);
        self.load(0, base);
        self.emit(&[0xf7, 0xd8, 0x8b, 0x40, 20]);
        let next = self.bytes.len();
        self.emit(&[0xf7, 0xd8]);
        let done = self.offset(&[0x0f, 0x84]);
        let mut skip = Vec::new();
        if excluded.is_none() {
            self.emit(&[0x50, 0x8b, 0x78, 20]); // save raw source while searching
            self.find_property(dst)?;
            self.emit(&[0x58, 0x85, 0xd2]); // restore source, test destination node
            let insert = self.offset(&[0x0f, 0x84]);
            self.emit(&[0x50, 0x8b, 0x40, 28]);
            self.retain_text();
            self.emit(&[0x87, 0x42, 28]);
            self.release_text();
            self.emit(&[0x58]);
            skip.push(self.offset(&[0xe9]));
            self.here(insert)?;
        }
        for name in excluded.unwrap_or_default() {
            let key = self.pool.intern(name)?;
            self.emit(&[0xbf]);
            self.emit(&key.to_le_bytes());
            self.text_address();
            self.emit(&[0x48, 0x89, 0xf2, 0x8b, 0x78, 20]);
            self.text_address();
            self.same_text_bytes();
            skip.push(self.offset(&[0x0f, 0x84]));
        }
        self.emit(&[0x89, 0xc7]); // allocation preserves source node in EDI
        self.object_node(PROPERTY, pos);
        self.emit(&[0x89, 0xc2]);
        for offset in [20, 28] {
            self.emit(&[0x8b, 0x47, offset]);
            self.retain_text();
            self.emit(&[0x89, 0x42, offset]);
        }
        self.emit(&[0x89, 0xfe]); // esi = source node
        self.load(7, dst);
        self.emit(&[0xf7, 0xdf, 0x89, 0xd0]);
        self.append_property()?;
        self.emit(&[0x89, 0xf0]);
        for jump in skip {
            self.here(jump)?;
        }
        self.emit(&[0x8b, 0x40, 24]);
        let more = self.offset(&[0xe9]);
        self.patch(more, next)?;
        self.here(done)?;
        Ok(())
    }

    pub(super) fn variant_equal(
        &mut self,
        dst: Slot,
        a: Slot,
        b: Slot,
        negate: bool,
        pos: Pos,
    ) -> Result<(), String> {
        let text = self.box_tag(Kind::Text)?;
        let float = self.box_tag(Kind::Float)?;
        let int = self.box_tag(Kind::Int)?;
        let long = self.box_tag(Kind::Long)?;
        self.load(7, a);
        self.load(6, b);
        self.emit(&[0xf7, 0xdf, 0xf7, 0xde, 0x85, 0xff]);
        let left_null = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x85, 0xf6]);
        let right_null = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x8b, 0x47, 8, 0x8b, 0x4e, 8]);
        // A boxed i32 can be compared to either floating-point or wide
        // integer values. Test the original tags before widening.
        let mut mixed = Vec::new();
        for (left, right) in [(float, int), (int, float), (float, long), (long, float)] {
            self.emit(&[0x3d]);
            self.emit(&left.to_le_bytes());
            let skip = self.offset(&[0x0f, 0x85]);
            self.emit(&[0x81, 0xf9]);
            self.emit(&right.to_le_bytes());
            if left == long || right == long {
                self.guard(0x75, pos, "i64 and f64 require an explicit conversion");
            } else {
                mixed.push(self.offset(&[0x0f, 0x84]));
            }
            self.here(skip)?;
        }
        if self.boxed_u64 {
            // Without a conversion a u64 compares only with a u64.
            let ulong = self.box_tag(Kind::ULong)?;
            for (other, reason) in [
                (int, "u64 and i32 require an explicit conversion"),
                (long, "u64 and i64 require an explicit conversion"),
                (float, "u64 and f64 require an explicit conversion"),
            ] {
                for (left, right) in [(ulong, other), (other, ulong)] {
                    self.emit(&[0x3d]);
                    self.emit(&left.to_le_bytes());
                    let skip = self.offset(&[0x0f, 0x85]);
                    self.emit(&[0x81, 0xf9]);
                    self.emit(&right.to_le_bytes());
                    self.guard(0x75, pos, reason);
                    self.here(skip)?;
                }
            }
        }
        // Compare equal integer widths after normalising the two tags.
        self.emit(&[0xba]);
        self.emit(&long.to_le_bytes());
        self.emit(&[0x3d]);
        self.emit(&int.to_le_bytes());
        self.emit(&[0x0f, 0x44, 0xc2, 0x81, 0xf9]);
        self.emit(&int.to_le_bytes());
        self.emit(&[0x0f, 0x44, 0xca, 0x39, 0xc8]);
        let unequal = self.offset(&[0x0f, 0x85]);
        self.emit(&[0x3d]);
        self.emit(&text.to_le_bytes());
        let string = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x3d]);
        self.emit(&float.to_le_bytes());
        let number = self.offset(&[0x0f, 0x84]);
        // All handles compare by identity. Narrow payloads have a zero or
        // sign-extended high word, including on free-list reuse.
        self.emit(&[0x48, 0x8b, 0x7f, 20, 0x48, 0x8b, 0x76, 20]);
        self.here(left_null)?;
        self.here(right_null)?;
        self.emit(&[0x48, 0x39, 0xf7]);
        let compared = self.offset(&[0xe9]);
        self.here(string)?;
        self.emit(&[0x8b, 0x56, 20, 0x8b, 0x7f, 20]);
        self.text_address();
        self.emit(&[0x89, 0xd7, 0x48, 0x89, 0xf2]);
        self.text_address();
        self.same_text_bytes();
        let strings = self.offset(&[0xe9]);
        self.here(number)?;
        self.emit(&[0xf2, 0x0f, 0x10, 0x47, 20, 0xf2, 0x0f, 0x10, 0x4e, 20]);
        let both_float = self.offset(&[0xe9]);
        self.here(mixed[0])?;
        self.emit(&[0xf2, 0x0f, 0x10, 0x47, 20, 0xf2, 0x0f, 0x2a, 0x4e, 20]);
        let right_int = self.offset(&[0xe9]);
        self.here(mixed[1])?;
        self.emit(&[0xf2, 0x0f, 0x2a, 0x47, 20, 0xf2, 0x0f, 0x10, 0x4e, 20]);
        self.here(both_float)?;
        self.here(right_int)?;
        self.emit(&[
            0xf2, 0x0f, 0xc2, 0xc1, 0, 0x66, 0x0f, 0x50, 0xc0, 0x83, 0xf8, 1,
        ]); // ordered equality
        self.here(strings)?;
        self.here(unequal)?;
        self.here(compared)?;
        self.emit(&[
            0x0f,
            if negate { 0x95 } else { 0x94 },
            0xc0,
            0x0f,
            0xb6,
            0xc0,
        ]);
        self.save(0, dst);
        Ok(())
    }
}
