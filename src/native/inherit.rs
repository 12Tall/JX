//! Nominal lookup is independent of the concrete layout used to emit a body.
use super::*;

pub(super) fn method_name<'a>(name: &'a str, params: &[Param]) -> Option<&'a str> {
    if params.first().is_some_and(|p| p.name == "#this") {
        let (_, method) = name.strip_prefix('#')?.split_once('.')?;
        Some(method)
    } else {
        None
    }
}

pub(super) fn display_method(method: &str) -> &str {
    if method.starts_with("#super.") {
        &method[1..]
    } else {
        method
    }
}

// Hidden names only occur in shared expansion output. Resolve them after
// reserving local declarations (including constructors), and follow ordinary
// or hidden aliases in dependencies without consulting their export lists.
pub(super) fn link_hidden<'a>(
    module: &'a Module,
    symbols: &mut Symbols<'a>,
    linked: &HashMap<&Path, usize>,
    dependencies: &[Linked<'a>],
) -> Result<()> {
    let aliases: HashMap<_, _> = module
        .hidden
        .iter()
        .map(|(local, path, remote)| (local.as_str(), (path.as_path(), remote.as_str())))
        .collect();
    for (local, _, _) in &module.hidden {
        let mut names = Vec::new();
        let mut name = local.as_str();
        let binding = loop {
            if let Some(&binding) = symbols.get(name) {
                break Some(binding);
            }
            let Some(&(path, remote)) = aliases.get(name) else {
                break None;
            };
            if names.len() == aliases.len() {
                break None;
            }
            names.push(name);
            if module.path.as_deref() != Some(path) {
                break linked
                    .get(path)
                    .and_then(|&i| dependencies[i].symbols.get(remote))
                    .copied();
            }
            name = remote;
        }
        .ok_or_else(|| {
            Pos { line: 1, col: 1 }
                .error(format!("strict AOT cannot link internal alias '{local}'"))
        })?;
        for name in names {
            symbols.insert(
                name,
                Binding {
                    imported: true,
                    ..binding
                },
            );
        }
    }
    Ok(())
}

pub(super) struct Method {
    pub decl: usize,
    pub receiver: StructId,
    pub fields: Vec<usize>,
}

pub(super) fn project_receiver(mut text: String, fields: &[usize]) -> String {
    if !fields.is_empty() {
        text = format!("({text})");
        for slot in fields {
            write!(text, ".get_f{slot}()").unwrap();
        }
    }
    text
}

impl Definitions {
    pub(super) fn link_parents(&mut self, module: &Module, symbols: &Symbols) -> Result<()> {
        for stmt in &module.body {
            let Statement::StructDecl(name, _, RecordDecl::Class) = &stmt.kind else {
                continue;
            };
            let Some(parent) = module.parents.get(name) else {
                continue;
            };
            let Symbol::Struct { id: child, .. } = symbols[name.as_str()].symbol else {
                unreachable!("reserved class declaration");
            };
            let Some(Symbol::Struct { id, .. }) =
                symbols.get(parent.name.as_str()).map(|b| b.symbol)
            else {
                return Err(parent
                    .pos
                    .error(format!("unknown parent class '{}'", parent.name)));
            };
            if !self.class_methods.contains_key(&id.0) {
                return Err(parent
                    .pos
                    .error(format!("'{}' is not a class", parent.name)));
            }
            self.parents.insert(child, id);
            self.classes_with_children.insert(id);
        }
        Ok(())
    }

    pub(super) fn find_method(
        &self,
        receiver: StructId,
        name: &str,
        pos: Pos,
    ) -> Result<Option<Method>> {
        self.find_method_from(receiver, receiver, name, pos)
    }

    fn find_method_from(
        &self,
        mut receiver: StructId,
        mut class: StructId,
        name: &str,
        pos: Pos,
    ) -> Result<Option<Method>> {
        let mut fields = Vec::new();
        loop {
            if let Some(&decl) = self.class_methods.get(&class.0).and_then(|m| m.get(name)) {
                return Ok(Some(Method {
                    decl,
                    receiver,
                    fields,
                }));
            }
            if let Some(field) = self.forwards.get(&class).and_then(|m| m.get(name)) {
                if fields.len() == NESTING_LIMIT {
                    return Err(pos.error(format!(
                        "component forwarding exceeds {NESTING_LIMIT} levels"
                    )));
                }
                // Lookup starts at the declaring class (or lexical super), but
                // the slot must be read on the actual receiver's layout.
                let def = &self.structs[receiver.0];
                let Some(slot) = def.slot(field) else {
                    return Err(pos.error("missing strict AOT component field"));
                };
                let Type::Struct(id) = def.field_types()[slot] else {
                    return Err(pos.error("strict AOT requires an exact component type"));
                };
                if poly::layout(id) != id {
                    return Err(pos.error("strict AOT requires an exact component type"));
                }
                fields.push(slot);
                receiver = id;
                class = id;
            } else if let Some(&parent) = self.parents.get(&class) {
                class = parent;
            } else {
                return Ok(None);
            }
        }
    }

    pub(super) fn method(
        &self,
        receiver: StructId,
        name: &str,
        owner: Owner,
        pos: Pos,
    ) -> Result<Option<Method>> {
        if let Some(method) = name.strip_prefix("#super.") {
            let parent = match owner {
                Owner::Function(id) => self.functions[id]
                    .method_of
                    .and_then(|class| self.parents.get(&class)),
                Owner::Module(_) => None,
            };
            let parent = parent.ok_or_else(|| pos.error("super requires a parent class"))?;
            return self
                .find_method_from(receiver, *parent, method, pos)?
                .map(Some)
                .ok_or_else(|| pos.error(format!("unknown parent method '{method}'")));
        }
        if self.class_methods.contains_key(&receiver.0) {
            self.find_method(receiver, name, pos)?
                .map(Some)
                .ok_or_else(|| pos.error(format!("unknown method '{name}'")))
        } else {
            Ok(None)
        }
    }

    // An open class annotation is a bound, not proof of an exact layout.
    pub(super) fn open_class(&self, ty: &Type) -> bool {
        poly::bound_id(ty).is_some_and(|id| self.classes_with_children.contains(&id))
    }

    pub(super) fn subtype(&self, actual: &Type, bound: &Type) -> bool {
        if actual == bound {
            return true;
        }
        let (&Type::Struct(id), &Type::Struct(bound)) = (actual, bound) else {
            return false;
        };
        self.nominal_subtype(poly::layout(id), poly::layout(bound))
    }

    pub(super) fn require_subtype(&self, actual: &Type, bound: &Type, pos: Pos) -> Result<()> {
        if self.subtype(actual, bound) {
            Ok(())
        } else {
            require(actual, bound, pos)
        }
    }
}
