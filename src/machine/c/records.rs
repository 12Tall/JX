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

const LAYOUT: &str = "structs and classes with dynamic fields";

pub(super) struct Records<'a> {
    layouts: &'a HashMap<StructId, RecordLayout>,
    /// Types whose instances can contain another instance of the same class.
    recursive: HashSet<StructId>,
    /// The types to declare, by layout number, and whether one is created.
    used: BTreeMap<usize, (StructId, bool)>,
    /// Whether some write is checked for cycles.
    pub graph: bool,
}

impl<'a> Records<'a> {
    pub fn new(layouts: &'a HashMap<StructId, RecordLayout>) -> Self {
        Self {
            layouts,
            recursive: HashSet::new(),
            used: BTreeMap::new(),
            graph: false,
        }
    }

    /// Why a value of this type, or a part of it, is unavailable in C. The
    /// fields that only a subclass has are checked where one is created.
    pub fn check(&self, k: Kind) -> Result<(), &'static str> {
        ty(k)?;
        let mut queue = k.record_leaf().into_iter().collect::<Vec<_>>();
        let mut seen = queue.iter().copied().collect::<HashSet<_>>();
        while let Some(id) = queue.pop() {
            for (_, field) in &self.layouts.get(&id).ok_or(LAYOUT)?.fields {
                ty(*field)?;
                queue.extend(field.record_leaf().filter(|&id| seen.insert(id)));
            }
        }
        Ok(())
    }

    /// Note every type that the program creates, before any code is written.
    pub fn create(&mut self, kinds: impl Iterator<Item = Kind>) {
        for k in kinds {
            let Kind::Record(id) = k else {
                unreachable!("verified record operation")
            };
            self.mention(id);
            self.used.get_mut(&self.layouts[&id].id).unwrap().1 = true;
        }
        let loops = self
            .used
            .values()
            .map(|&(id, _)| id)
            .filter(|&id| self.inner(id).contains(&id))
            .collect::<HashSet<_>>();
        self.recursive = self
            .layouts
            .iter()
            .filter(|(_, layout)| layout.variants.iter().any(|id| loops.contains(id)))
            .map(|(&id, _)| id)
            .collect();
    }

    /// The types of all instances that one of this type can contain, at any
    /// depth.
    fn inner(&self, id: StructId) -> HashSet<StructId> {
        let mut found = HashSet::new();
        let mut queue = vec![id];
        while let Some(id) = queue.pop() {
            for id in self.layouts[&id]
                .fields
                .iter()
                .filter_map(|(_, k)| k.record_leaf())
                .flat_map(|id| &self.layouts[&id].variants)
            {
                if self.created(*id).is_some() && found.insert(*id) {
                    queue.push(*id);
                }
            }
        }
        found
    }

    /// The number of the C type of a new record, and its fields.
    pub fn members(&self, k: Kind) -> (usize, Vec<String>) {
        let Kind::Record(id) = k else {
            unreachable!("verified record operation")
        };
        let layout = &self.layouts[&id];
        let fields = (0..layout.fields.len())
            .map(|i| match self.owner(id, i) {
                owner if owner == id => format!("n->v{i}"),
                owner => format!("((R{} *)n)->v{i}", self.layouts[&owner].id),
            })
            .collect();
        (layout.id, fields)
    }

    /// The layouts of a method's receivers, except those that never exist.
    pub fn created(&self, id: StructId) -> Option<usize> {
        self.used
            .get(&id.0)
            .filter(|(_, created)| *created)
            .map(|_| id.0)
    }

    /// The class that declares a field. Every access goes through its C type,
    /// as C lets different structures share only their first member.
    fn owner(&self, mut id: StructId, index: usize) -> StructId {
        while let Some(parent) = self.layouts[&id].parent
            && index < self.layouts[&parent].fields.len()
        {
            id = parent;
        }
        id
    }

    /// The place of a field. The verifier replaced its index by the number of
    /// 32-bit words before it.
    pub fn field(&mut self, base: usize, k: Kind, word: usize) -> String {
        let Kind::Record(id) = k else {
            unreachable!("verified record operation")
        };
        let mut words = 0;
        let index = self.layouts[&id]
            .fields
            .iter()
            .position(|(_, field)| {
                let found = words == word;
                words += 1 + usize::from(field.wide());
                found
            })
            .expect("verified field offset");
        let owner = self.owner(id, index);
        self.mention(owner);
        format!("((R{} *)s{base})->v{index}", self.layouts[&owner].id)
    }

    /// Declare a type and its parents.
    fn mention(&mut self, id: StructId) {
        let mut next = Some(id);
        while let Some(id) = next {
            let layout = &self.layouts[&id];
            self.used.entry(layout.id).or_insert((id, false));
            next = layout.parent;
        }
    }

    pub fn recursive(&self, k: Kind) -> bool {
        k.record_leaf()
            .is_some_and(|id| self.recursive.contains(&id))
    }

    pub fn declarations(&self) -> String {
        let mut out = String::new();
        let mut done = HashSet::new();
        for (id, _) in self.used.values() {
            // A parent can come later in the source, but not in C.
            let mut chain = Vec::new();
            let mut next = Some(*id);
            while let Some(id) = next {
                chain.push(id);
                next = self.layouts[&id].parent;
            }
            for id in chain.into_iter().rev() {
                if done.insert(self.layouts[&id].id) {
                    self.declare(&mut out, id);
                }
            }
        }
        out
    }

    fn declare(&self, out: &mut String, id: StructId) {
        let layout = &self.layouts[&id];
        let number = layout.id;
        let inherited = match layout.parent {
            Some(parent) => {
                let parent = &self.layouts[&parent];
                debug_assert!(layout.fields.starts_with(&parent.fields));
                write!(out, "typedef struct {{ R{} base;", parent.id).unwrap();
                parent.fields.len()
            }
            None => {
                write!(out, "typedef struct {{ jxrt_record head;").unwrap();
                0
            }
        };
        for (i, (_, k)) in layout.fields.iter().enumerate().skip(inherited) {
            write!(out, " {} v{i};", ty(*k).unwrap()).unwrap();
        }
        writeln!(out, " }} R{number};").unwrap();
        if self.created(StructId(number)).is_none() {
            return;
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
                let owner = self.layouts[&self.owner(id, i)].id;
                writeln!(
                    out,
                    "    {{{label}, offsetof(R{owner}, v{i}), {}}},",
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
}
