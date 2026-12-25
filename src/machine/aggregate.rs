//! Linux AArch64 and Windows x64 use a process-lifetime arena, independent
//! of the call stack. A handle is a byte offset, never a truncated address.
//! Word zero holds the next free offset. Records start with the layout ID,
//! followed by fields in IR order. Virtual calls inspect the ID in place.
//! Array headers are [length, capacity, data offset] followed by the initial
//! elements. Growth replaces only the data offset, preserving aliases.
use super::ir::{Kind, Op, PackItem, Program, Slot};
use crate::stdlib::Builtin;

pub(super) const BYTES: u32 = 8 * 1024 * 1024;
pub(super) const HEADER: u32 = 12;
pub(super) const FULL: &str = "aggregate storage exhausted";

pub(super) fn aggregate(k: Kind) -> bool {
    matches!(k, Kind::Record(_)) || matches!(k.element(), Some(Kind::Int | Kind::Bool))
}

pub(super) fn required(program: &Program<'_>) -> bool {
    program
        .functions
        .iter()
        .any(|f| f.slots.iter().copied().any(aggregate))
}

pub(super) fn math(b: Builtin) -> bool {
    use Builtin::*;
    matches!(b, Min | Max | Abs | Clamp | IsEven | IsOdd)
}

// Each array element is one word. Record fields take one word, or two for
// f64, which only Windows accepts. Record references can
// only be installed at construction, so later writes cannot create cycles.
pub(super) fn check(op: &Op) -> Result<(), &'static str> {
    match op {
        Op::SetField(_, _, v) if v.1.record_graph() => Err("record reference update unavailable"),
        Op::Print(args)
        | Op::Defer {
            target: None, args, ..
        } if args.iter().any(|v| aggregate(v.1)) => Err("print individual fields or elements"),
        Op::Stage(..) => Err("staged array literals unavailable"),
        _ => Ok(()),
    }
}

pub(super) enum Word {
    Literal(u32),
    Local(Slot),
    DataOffset,
}

impl Word {
    pub(super) fn element(item: &PackItem) -> Result<Self, &'static str> {
        match item {
            PackItem::Int(n) => Ok(Self::Literal(*n as u32)),
            PackItem::Bool(b) => Ok(Self::Literal(u32::from(*b))),
            PackItem::Slot(s) => Ok(Self::Local(*s)),
            _ => Err("unsupported array initializer"),
        }
    }
}

// Both instruction selectors consume this layout. Check the full allocation
// before emitting any stores, including for empty records (distinct identity).
pub(super) trait Storage {
    fn allocate(&mut self, bytes: u32, pos: crate::lexer::Pos);
    fn append(&mut self, word: Word);
    fn finish(&mut self, dst: Slot);

    fn construct(&mut self, op: &Op, pos: crate::lexer::Pos) -> Result<(), String> {
        match op {
            Op::Record(dst, fields) => {
                let Kind::Record(id) = dst.1 else {
                    return Err("invalid record layout".into());
                };
                let words = fields.iter().map(|v| 1 + usize::from(v.1.wide())).sum();
                self.allocate(size(words, 4)?, pos);
                self.append(Word::Literal(
                    u32::try_from(id.0).map_err(|_| "record ID too large")?,
                ));
                for &v in fields {
                    self.append(Word::Local(v));
                }
                self.finish(*dst);
            }
            Op::Pack(dst, items) => {
                self.allocate(size(items.len(), HEADER)?, pos);
                self.append(Word::Literal(items.len() as u32));
                self.append(Word::Literal(items.len() as u32));
                self.append(Word::DataOffset);
                for v in items {
                    self.append(Word::element(v)?);
                }
                self.finish(*dst);
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}

fn size(count: usize, header: u32) -> Result<u32, String> {
    if count > ((BYTES - 4 - header) / 4) as usize {
        return Err("aggregate literal exceeds storage limit".into());
    }
    Ok(header + count as u32 * 4)
}
