//! Standalone display of aggregate graphs. The graph is acyclic and no JX code
//! runs during formatting, so each active ancestor can lend its two graph
//! words to the printer. Shared subgraphs are printed once per occurrence.
use super::{Code, Kind, Op, Program, graph, object};
use crate::value::{private_field, record_label};
use std::collections::HashSet;

#[derive(Default)]
struct Walk {
    enter: usize,
    resumes: Vec<usize>,
    failed: Vec<usize>,
    finished: Vec<usize>,
    leaves: Vec<usize>,
}

impl Walk {
    fn check(&mut self, c: &mut Code) {
        c.emit(&[0x85, 0xc0]);
        self.failed.push(c.offset(&[0x0f, 0x8e]));
    }
    fn literal(&mut self, c: &mut Code, text: &str, separator: u8) -> Result<(), String> {
        let offset = c.pool.intern(text)?;
        c.emit(&[0xbf]);
        c.emit(&offset.to_le_bytes());
        c.emit(&[0xbe, separator, 0, 0, 0]);
        c.print_with_separator(Kind::Text);
        self.check(c);
        Ok(())
    }
    fn descend(&mut self, c: &mut Code) -> Result<(), String> {
        // Store a checked continuation number, never a code pointer in data.
        c.emit(&[0x41, 0xc7, 0x45, 16]);
        c.emit(&(self.resumes.len() as u32).to_le_bytes());
        let jump = c.offset(&[0xe9]);
        c.patch(jump, self.enter)?;
        self.resumes.push(c.bytes.len());
        Ok(())
    }
    fn field(&mut self, c: &mut Code, kind: Kind, separator: u8) -> Result<(), String> {
        match kind {
            k if k.record_graph() => {
                self.descend(c)?;
                c.print_byte(separator)?;
            }
            Kind::Text | Kind::Bool | Kind::Int | Kind::Long | Kind::ULong | Kind::Float => {
                if kind == Kind::Bool {
                    c.bool_text()?;
                    c.emit(&[0x89, 0xc7]);
                }
                c.emit(&[0xbe, separator, 0, 0, 0]);
                c.print_with_separator(kind);
            }
            k if k.array() => c.print_array(k, separator)?,
            _ => return Err("unsupported JX backend display field layout".into()),
        }
        self.check(c);
        Ok(())
    }
    // A box is transparent to the traversal. Only the enclosing object,
    // array or record owns a continuation. A top-level leaf has no parent.
    fn variant(&mut self, c: &mut Code, boxed: &HashSet<Kind>) -> Result<(), String> {
        c.emit(&[0x85, 0xff]); // null has no backing storage
        let defined = c.offset(&[0x0f, 0x85]);
        self.literal(c, "null", 0)?;
        self.leaves.push(c.offset(&[0xe9]));
        c.here(defined)?;
        c.emit(&[0xf7, 0xdf, 0x8b, 0x47, 8]); // untag, read layout
        for i in 0..c.box_kinds.len() {
            let kind = c.box_kinds[i];
            if !boxed.contains(&kind) {
                continue;
            }
            c.emit(&[0x3d]);
            c.emit(&(object::BOX_BASE + i as u32).to_le_bytes());
            let other = c.offset(&[0x0f, 0x85]);
            if kind == Kind::Pattern {
                self.literal(c, "<regex>", 0)?;
                self.leaves.push(c.offset(&[0xe9]));
                c.here(other)?;
                continue;
            }
            if kind.wide() {
                c.emit(&[0x48]);
            }
            c.emit(&[0x8b, 0x7f, 20]); // payload
            if kind.record_graph() {
                let again = c.offset(&[0xe9]);
                c.patch(again, self.enter)?;
            } else {
                self.field(c, kind, 0)?;
                self.leaves.push(c.offset(&[0xe9]));
            }
            c.here(other)?;
        }
        Ok(())
    }
    fn object(&mut self, c: &mut Code) -> Result<(), String> {
        c.print_byte(b'{')?;
        self.check(c);
        c.emit(&[0x41, 0x8b, 0x45, 20, 0x85, 0xc0]); // first property
        let empty = c.offset(&[0x0f, 0x84]);
        let next = c.bytes.len();
        // Save the raw property address in this object's private cursor.
        c.emit(&[0xf7, 0xd8, 0x41, 0x89, 0x45, 28, 0x8b, 0x78, 20]);
        c.emit(&[0xbe, b':', 0, 0, 0]);
        c.print_with_separator(Kind::Text);
        self.check(c);
        c.print_byte(b' ')?;
        self.check(c);
        c.emit(&[0x41, 0x8b, 0x45, 28, 0x8b, 0x78, 28]); // boxed value
        self.descend(c)?;
        c.emit(&[0x41, 0x8b, 0x45, 28, 0x8b, 0x40, 24, 0x85, 0xc0]);
        let end = c.offset(&[0x0f, 0x84]);
        c.emit(&[0x41, 0x89, 0x45, 28]); // preserve next handle across output
        self.literal(c, ",", b' ')?;
        c.emit(&[0x41, 0x8b, 0x45, 28]);
        let more = c.offset(&[0xe9]);
        c.patch(more, next)?;
        c.here(empty)?;
        c.here(end)?;
        c.print_byte(b'}')?;
        self.check(c);
        Ok(())
    }
    fn records(&mut self, c: &mut Code) -> Result<(), String> {
        c.print_byte(b'[')?;
        self.check(c);
        // Array descriptors have an unused word at 20 before the data pointer.
        c.emit(&[0x41, 0xc7, 0x45, 20, 0, 0, 0, 0, 0x41, 0x83, 0x7d, 32, 0]);
        let empty = c.offset(&[0x0f, 0x84]);
        let next = c.bytes.len();
        c.emit(&[0x49, 0x8b, 0x45, 24, 0x41, 0x8b, 0x4d, 20, 0x8b, 0x3c, 0x88]);
        self.descend(c)?;
        c.emit(&[
            0x41, 0xff, 0x45, 20, 0x41, 0x8b, 0x45, 20, 0x41, 0x3b, 0x45, 32,
        ]);
        let end = c.offset(&[0x0f, 0x84]);
        self.literal(c, ",", b' ')?;
        let more = c.offset(&[0xe9]);
        c.patch(more, next)?;
        c.here(empty)?;
        c.here(end)?;
        c.print_byte(b']')?;
        self.check(c);
        Ok(())
    }
}

impl Code {
    pub(super) fn emit_display(&mut self, program: &Program<'_>) -> Result<(), String> {
        if self.record_prints.is_empty() {
            return Ok(());
        }
        for at in std::mem::take(&mut self.record_prints) {
            self.here(at)?;
        }
        // EDI=tagged child, R13D=raw parent, saved RSI=final separator.
        self.emit(&[0x56, 0x45, 0x31, 0xed]);
        let mut walk = Walk {
            enter: self.bytes.len(),
            ..Walk::default()
        };
        // Equality and type checks may reserve tags without ever creating
        // a box. Only concrete payloads need printers and runtime helpers.
        let mut boxed = HashSet::new();
        let mut objects = false;
        for (_, op) in program.functions.iter().flat_map(|f| &f.ops) {
            match op {
                // Scoped lease choices share the tag table but never flow
                // into the ordinary dynamic-property printer.
                Op::BoxValue(dst, value) if dst.1 == Kind::Variant => {
                    boxed.insert(value.1);
                }
                Op::JsonParse(_, _, array, _) => {
                    objects = true;
                    boxed.extend([
                        Kind::Text,
                        Kind::Int,
                        Kind::Long,
                        Kind::Bool,
                        Kind::Float,
                        Kind::Object,
                        *array,
                    ]);
                }
                Op::Builtin(_, b, _) | Op::DeferBuiltin(_, b, _, _)
                    if matches!(
                        b,
                        crate::stdlib::Builtin::Regex(_) | crate::stdlib::Builtin::Numeric(_)
                    ) || matches!(b, crate::stdlib::Builtin::Tui(op) if op.interactive()) =>
                {
                    objects = true;
                    boxed.extend([
                        Kind::Text,
                        Kind::Int,
                        Kind::Bool,
                        Kind::Object,
                        Kind::Pattern,
                    ]);
                    boxed.extend(self.library.arrays.into_iter().flatten());
                }
                Op::Object(_) => objects = true,
                _ => {}
            }
        }
        walk.variant(self, &boxed)?;
        self.emit(&[0x44, 0x89, 0x6f, 12, 0x41, 0x89, 0xfd, 0x3d]);
        self.emit(&graph::LAST_ARRAY.to_le_bytes());
        let array = self.offset(&[0x0f, 0x86]);
        if objects {
            self.emit(&[0x3d]);
            self.emit(&object::OBJECT.to_le_bytes());
            let nominal = self.offset(&[0x0f, 0x85]);
            walk.object(self)?;
            walk.finished.push(self.offset(&[0xe9]));
            self.here(nominal)?;
        }
        for (&id, layout) in &program.displays {
            self.emit(&[0x3d]);
            self.emit(&(!(id as u32)).to_le_bytes());
            let other = self.offset(&[0x0f, 0x85]);
            walk.literal(self, &format!("{} ", record_label(&layout.name)), b'{')?;
            let mut fields = layout
                .fields
                .iter()
                .scan(20u32, |offset, field| {
                    let start = *offset;
                    *offset += if field.1.wide() { 8 } else { 4 };
                    Some((start, field))
                })
                .filter(|(_, (name, _))| !private_field(name))
                .peekable();
            if fields.peek().is_none() {
                self.print_byte(b'}')?;
                walk.check(self);
            }
            let mut space = "";
            while let Some((offset, (name, kind))) = fields.next() {
                walk.literal(self, &format!("{space}{name}:"), b' ')?;
                self.emit(&[if kind.wide() { 0x49 } else { 0x41 }, 0x8b, 0xbd]);
                self.emit(&offset.to_le_bytes());
                walk.field(
                    self,
                    *kind,
                    if fields.peek().is_some() { b',' } else { b'}' },
                )?;
                space = " ";
            }
            walk.finished.push(self.offset(&[0xe9]));
            self.here(other)?;
        }
        self.emit(&[0x0f, 0x0b]); // verifier guarantees an allocated layout
        self.here(array)?;
        walk.records(self)?;
        for at in walk.finished {
            self.here(at)?;
        }
        self.display_pop();
        for at in walk.leaves {
            self.here(at)?;
        }
        self.emit(&[0x45, 0x85, 0xed]);
        let root = self.offset(&[0x0f, 0x84]);
        self.emit(&[0x41, 0x8b, 0x45, 16]);
        for (i, target) in walk.resumes.into_iter().enumerate() {
            self.emit(&[0x3d]);
            self.emit(&(i as u32).to_le_bytes());
            let at = self.offset(&[0x0f, 0x84]);
            self.patch(at, target)?;
        }
        self.emit(&[0x0f, 0x0b]);
        self.here(root)?;
        self.emit(&[0x5e, 0xbf]);
        let empty = self.pool.intern("")?;
        self.emit(&empty.to_le_bytes());
        self.print_with_separator(Kind::Text);
        self.emit(&[0xc3]);
        // Restore traversal words before errdefer or graph release, preserving
        // the original write error in EAX even at arbitrary nesting depth.
        for at in walk.failed {
            self.here(at)?;
        }
        let unwind = self.bytes.len();
        self.emit(&[0x45, 0x85, 0xed]);
        let done = self.offset(&[0x0f, 0x84]);
        self.display_pop();
        let more = self.offset(&[0xe9]);
        self.patch(more, unwind)?;
        self.here(done)?;
        self.emit(&[0x5e, 0xc3]);
        Ok(())
    }
    fn display_pop(&mut self) {
        self.emit(&[0x44, 0x89, 0xef, 0x44, 0x8b, 0x6f, 12]);
        self.emit(&[0x48, 0xc7, 0x47, 12, 0, 0, 0, 0]);
        // Clear layout-specific cursors without changing any nominal fields.
        self.emit(&[0x81, 0x7f, 8]);
        self.emit(&object::OBJECT.to_le_bytes());
        self.emit(&[0x75, 7, 0xc7, 0x47, 28, 0, 0, 0, 0]);
        self.emit(&[0x81, 0x7f, 8]);
        self.emit(&graph::LAST_ARRAY.to_le_bytes());
        self.emit(&[0x77, 7, 0xc7, 0x47, 20, 0, 0, 0, 0]);
    }
}
