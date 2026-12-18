//! Standalone display of nominal graphs. The graph is acyclic and no JX code
//! runs during formatting, so each active ancestor can lend its two graph
//! words to the printer. Shared subgraphs are printed once per occurrence.
use super::{Code, Kind, Program, graph};
use crate::value::COMPONENT_PREFIX;

#[derive(Default)]
struct Walk {
    enter: usize,
    resumes: Vec<usize>,
    failed: Vec<usize>,
    finished: Vec<usize>,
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
        c.print_with_separator(true);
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
            Kind::Text | Kind::Bool | Kind::Int => {
                if kind == Kind::Bool {
                    c.bool_text()?;
                    c.emit(&[0x89, 0xc7]);
                }
                c.emit(&[0xbe, separator, 0, 0, 0]);
                c.print_with_separator(kind != Kind::Int);
            }
            k if k.array() => c.print_array(k, separator)?,
            _ => return Err("unsupported JX backend display field layout".into()),
        }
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
        self.emit(&[0xf7, 0xdf, 0x44, 0x89, 0x6f, 12, 0x41, 0x89, 0xfd]);
        self.emit(&[0x8b, 0x47, 8, 0x3d]);
        self.emit(&graph::LAST_ARRAY.to_le_bytes());
        let array = self.offset(&[0x0f, 0x86]);
        for (&id, layout) in &program.displays {
            self.emit(&[0x3d]);
            self.emit(&(!(id as u32)).to_le_bytes());
            let other = self.offset(&[0x0f, 0x85]);
            walk.literal(self, &format!("{} ", layout.name), b'{')?;
            let mut fields = layout
                .fields
                .iter()
                .enumerate()
                .filter(|(_, (name, _))| !name.starts_with(COMPONENT_PREFIX))
                .peekable();
            if fields.peek().is_none() {
                self.print_byte(b'}')?;
                walk.check(self);
            }
            let mut space = "";
            while let Some((i, (name, kind))) = fields.next() {
                walk.literal(self, &format!("{space}{name}:"), b' ')?;
                self.emit(&[0x41, 0x8b, 0xbd]); // edi = [r13+field]
                self.emit(&(20 + 4 * i as u32).to_le_bytes());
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
        self.print_with_separator(true);
        self.emit(&[0xc3]);
        // Restore traversal words before errdefer or graph release, preserving
        // the original write error in EAX even at arbitrary nesting depth.
        for at in walk.failed {
            self.here(at)?;
        }
        let unwind = self.bytes.len();
        self.display_pop();
        let more = self.offset(&[0x0f, 0x85]);
        self.patch(more, unwind)?;
        self.emit(&[0x5e, 0xc3]);
        Ok(())
    }
    fn display_pop(&mut self) {
        self.emit(&[0x44, 0x89, 0xef, 0x44, 0x8b, 0x6f, 12]);
        self.emit(&[0x48, 0xc7, 0x47, 12, 0, 0, 0, 0, 0x45, 0x85, 0xed]);
    }
}
