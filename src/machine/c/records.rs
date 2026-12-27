//! Struct and class layouts of a C export. Every record type has its own C
//! structure, so the C compiler checks and optimizes field accesses.
use super::{ir::RecordLayout, quoted, tag, ty};
use crate::{
    machine::ir::Kind,
    value::{StructId, private_field, record_label},
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fmt::Write,
};

const LAYOUT: &str = "interface values, or structs and classes with dynamic fields";

pub(super) struct Records<'a> {
    layouts: &'a HashMap<StructId, RecordLayout>,
    /// Types that can contain a value of the same type.
    recursive: HashSet<StructId>,
    /// The types to declare, by layout number, and whether one is created.
    used: BTreeMap<usize, (StructId, bool)>,
    /// Whether some write is checked for cycles.
    pub graph: bool,
}

impl<'a> Records<'a> {
    pub fn new(layouts: &'a HashMap<StructId, RecordLayout>) -> Self {
        let recursive = layouts
            .keys()
            .copied()
            .filter(|&id| inner(layouts, id).contains(&id))
            .collect();
        Self {
            layouts,
            recursive,
            used: BTreeMap::new(),
            graph: false,
        }
    }

    /// Why a value of this type, or a part of it, is unavailable in C.
    pub fn check(&self, k: Kind) -> Result<(), &'static str> {
        ty(k)?;
        let Some(id) = k.record_leaf() else {
            return Ok(());
        };
        for id in inner(self.layouts, id).into_iter().chain([id]) {
            for (_, field) in &self.layouts.get(&id).ok_or(LAYOUT)?.fields {
                ty(*field)?;
            }
        }
        Ok(())
    }

    fn layout(&self, k: Kind) -> &'a RecordLayout {
        let Kind::Record(id) = k else {
            unreachable!("verified record operation")
        };
        &self.layouts[&id]
    }

    /// The number of the C type of a new record, and of its fields.
    pub fn create(&mut self, k: Kind) -> (usize, usize) {
        let layout = self.layout(k);
        self.mention(k, true);
        (layout.id, layout.fields.len())
    }

    /// The place of a field. The verifier replaced its index by the number of
    /// 32-bit words before it.
    pub fn field(&mut self, base: usize, k: Kind, word: usize) -> String {
        let layout = self.layout(k);
        self.mention(k, false);
        let mut words = 0;
        let index = layout
            .fields
            .iter()
            .position(|(_, field)| {
                let found = words == word;
                words += 1 + usize::from(field.wide());
                found
            })
            .expect("verified field offset");
        format!("((R{} *)s{base})->v{index}", layout.id)
    }

    fn mention(&mut self, k: Kind, created: bool) {
        let Kind::Record(id) = k else { return };
        let entry = self
            .used
            .entry(self.layouts[&id].id)
            .or_insert((id, created));
        entry.1 |= created;
    }

    pub fn recursive(&self, k: Kind) -> bool {
        k.record_leaf()
            .is_some_and(|id| self.recursive.contains(&id))
    }

    pub fn declarations(&self) -> String {
        let mut out = String::new();
        for (number, (id, created)) in &self.used {
            let layout = &self.layouts[id];
            write!(out, "typedef struct {{ jxrt_record head;").unwrap();
            for (i, (_, k)) in layout.fields.iter().enumerate() {
                write!(out, " {} v{i};", ty(*k).unwrap()).unwrap();
            }
            writeln!(out, " }} R{number};").unwrap();
            if !created {
                continue;
            }
            let count = layout.fields.len();
            if count != 0 {
                writeln!(out, "static const jxrt_field e{number}[] = {{").unwrap();
                for (i, (name, k)) in layout.fields.iter().enumerate() {
                    let label = if private_field(name) {
                        "NULL".into()
                    } else {
                        quoted(name)
                    };
                    writeln!(
                        out,
                        "    {{{label}, offsetof(R{number}, v{i}), {}}},",
                        tag(*k)
                    )
                    .unwrap();
                }
                out.push_str("};\n");
            }
            let fields = if count == 0 {
                "NULL".into()
            } else {
                format!("e{number}")
            };
            writeln!(
                out,
                "static const jxrt_layout d{number} = {{{}, {fields}, {count}}};",
                quoted(&record_label(&layout.name))
            )
            .unwrap();
        }
        out
    }
}

/// The record types that a value of this type can contain, at any depth.
fn inner(layouts: &HashMap<StructId, RecordLayout>, id: StructId) -> HashSet<StructId> {
    let mut found = HashSet::new();
    let mut queue = vec![id];
    while let Some(id) = queue.pop() {
        for (_, field) in layouts.get(&id).iter().flat_map(|l| &l.fields) {
            queue.extend(field.record_leaf().filter(|&id| found.insert(id)));
        }
    }
    found
}
