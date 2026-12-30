//! Render observations about lowered entry declarations, not annotation edits.
use super::*;

pub(super) fn collect(prepared: &Prepared<'_>) -> Vec<(Pos, String)> {
    let Some((entry, linked)) = prepared.modules.iter().enumerate().next_back() else {
        return Vec::new();
    };
    let defs = &prepared.defs;
    let mut names = HashMap::new();
    for (&name, binding) in &linked.symbols {
        if let Symbol::Struct { id, .. } = binding.symbol
            && !name.starts_with('#')
        {
            // Prefer the defining spelling if visible, then a stable local alias.
            let original = defs.structs[id.0].name.as_str();
            let best = names.entry(id).or_insert(name);
            if (name != original, name) < (*best != original, *best) {
                *best = name;
            }
        }
    }
    let constructors: HashSet<_> = linked
        .symbols
        .values()
        .filter_map(|b| match b.symbol {
            Symbol::Struct { constructor, .. } => constructor,
            _ => None,
        })
        .collect();
    let mut hints = Vec::new();
    for sig in &defs.functions {
        if sig.module != entry || sig.template || constructors.contains(&sig.decl) {
            continue;
        }
        let base = &defs.functions[sig.decl];
        let decl = &prepared.declarations[sig.decl];
        if let Some(text) = signature_hint(decl, base, sig, &names) {
            hints.push((decl.pos, text));
        }
    }
    for decl in &linked.globals {
        let bindings = match &decl.stmt.kind {
            Statement::DefinePattern(pattern, ..) => &pattern.bindings,
            Statement::Define(param, ..) => {
                if let Some(text) = global_hint(&param.name, &defs.globals[decl.first], &names) {
                    hints.push((param.pos, text));
                }
                continue;
            }
            _ => unreachable!("only variable declarations allocate global slots"),
        };
        for (i, binding) in bindings.iter().enumerate() {
            if let Some(text) = global_hint(&binding.name, &defs.globals[decl.first + i], &names) {
                hints.push((binding.name_pos, text));
            }
        }
    }
    hints.sort_unstable_by(|(a, x), (b, y)| (a.line, a.col, x).cmp(&(b.line, b.col, y)));
    hints.dedup();
    hints
}

type TypeNames<'a> = HashMap<StructId, &'a str>;

fn jx_type(ty: &Type, names: &TypeNames<'_>) -> Option<String> {
    Some(match ty {
        Type::Nullable(inner) => format!("?{}", jx_type(inner, names)?),
        Type::I32 => "i32".into(),
        Type::I64 => "i64".into(),
        Type::U64 => "u64".into(),
        Type::Number => "f64".into(),
        Type::Bool => "bool".into(),
        Type::String => "string".into(),
        Type::Array(elem, len) => format!("[{}; {len}]", jx_type(elem, names)?),
        Type::DynArray(elem) => format!("{}[]", jx_type(elem, names)?),
        // An inaccessible name might refer to a different type in the entry.
        Type::Struct(id) => {
            let name = names.get(&poly::layout(*id))?;
            crate::value::closure_interface(name)
                .unwrap_or(name)
                .to_string()
        }
        Type::Dynamic
        | Type::Buffer
        | Type::Lease
        | Type::TaskSlot
        | Type::Ticket
        | Type::Process
        | Type::Socket
        | Type::Regex
        | Type::Device
        | Type::Work
        | Type::Kernel
        | Type::Named(_) => return None,
    })
}

fn global_hint(name: &str, global: &Global, names: &TypeNames<'_>) -> Option<String> {
    if global.annotated || name.starts_with('#') {
        return None;
    }
    let ty = jx_type(global.ty.as_ref()?, names)?;
    Some(format!("{name}: {ty}"))
}

fn signature_hint(
    decl: &FunctionDecl<'_>,
    base: &Signature,
    sig: &Signature,
    names: &TypeNames<'_>,
) -> Option<String> {
    // The private value helper's signature is not the source borrow contract.
    if decl.name.ends_with("#borrow")
        || (!base.inferred_result && !decl.params.iter().any(|p| p.ty == Type::Dynamic))
    {
        return None;
    }
    let (prefix, skip) = if base.method_of.is_some() {
        ("", 1) // The owner is already in `decl.name`; omit the lowered receiver.
    } else {
        ("fn ", 0)
    };
    // Keep the input that justifies a narrower return type visible. Otherwise
    // `id(x: I) => x` can look like it returns A for *every* I, and inherited
    // `return this` can look like it returns B even on a plain A.
    let mut context = Vec::new();
    if skip == 1 && jx_type(&base.params[0], names) != jx_type(&sig.params[0], names) {
        context.push(format!("this: {}", jx_type(&sig.params[0], names)?));
    }
    let mut inferred = false;
    let mut text = format!("{prefix}{}(", decl.name);
    for (i, param) in decl.params.iter().enumerate().skip(skip) {
        if i > skip {
            text.push_str(", ");
        }
        if let Some(pattern) = &param.pattern {
            write_pattern(&mut text, pattern);
        } else {
            if param.rest {
                text.push_str("...");
            }
            text.push_str(&param.name);
        }
        let implicit = param.ty == Type::Dynamic;
        let actual = jx_type(&sig.params[i], names);
        let ty = if implicit {
            actual
        } else {
            let declared = jx_type(&base.params[i], names);
            if declared != actual {
                let name = if param.pattern.is_some() {
                    format!("arg {}", i + 1 - skip)
                } else {
                    param.name.clone()
                };
                context.push(format!("{name}: {}", actual?));
            }
            declared
        };
        if let Some(ty) = ty {
            inferred |= implicit;
            write!(text, ": {ty}").unwrap();
        }
    }
    text.push(')');
    if !sig.unit
        && let Some(ty) = jx_type(base.result_bound.as_ref().unwrap_or(&sig.result), names)
    {
        inferred |= base.inferred_result;
        write!(text, ": {ty}").unwrap();
    }
    if !context.is_empty() {
        write!(text, " [for {}]", context.join(", ")).unwrap();
    }
    inferred.then_some(text)
}

fn write_pattern(text: &mut String, pattern: &Pattern) {
    let delimiters = |kind| match kind {
        PatternKind::Array => ('[', ']'),
        PatternKind::Object => ('{', '}'),
    };
    let (open, close) = delimiters(pattern.kind);
    text.push(open);
    let mut ends = vec![close];
    let mut names = pattern.bindings.iter();
    for step in pattern.reads.iter() {
        while ends.len() > step.depth + 1 {
            text.push(ends.pop().unwrap());
        }
        if step.index > 0 {
            text.push_str(", ");
        }
        if let Some((kind, _)) = step.nested {
            if let Some(field) = &step.field {
                write!(text, "{field}: ").unwrap();
            }
            let (open, close) = delimiters(kind);
            text.push(open);
            ends.push(close);
        } else {
            let name = &names.next().unwrap().name;
            if let Some(field) = &step.field
                && field != name
            {
                write!(text, "{field}: ").unwrap();
            }
            if step.rest.is_some() {
                text.push_str("...");
            }
            text.push_str(name);
            if step.default.is_some() {
                text.push_str(" = …");
            }
        }
    }
    text.extend(ends.into_iter().rev());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::{Program, parse};

    fn linked_hints(mut graph: ModuleGraph) -> ModuleResult<Vec<(Pos, String)>> {
        crate::inheritance::link_graph(&mut graph)?;
        type_hints(&graph)
    }

    fn source_hints(source: &str) -> ModuleResult<Vec<(Pos, String)>> {
        let graph = ModuleGraph::from_program(
            parse(source).unwrap(),
            "entry.jx",
            Path::new(""),
            None,
            |_| None,
        )?;
        linked_hints(graph)
    }

    fn texts(hints: &[(Pos, String)]) -> Vec<&str> {
        hints.iter().map(|(_, text)| text.as_str()).collect()
    }

    #[test]
    fn specializations_keep_correlated_signatures_and_are_sorted_and_deduplicated() {
        let prefix = "fn add(a, b) => a + b\nconst total = add(1, 2)\n";
        let a = source_hints(&format!("{prefix}add('a', 'b'); add(3, 4); add('c', 'd')")).unwrap();
        let b = source_hints(&format!("{prefix}add(3, 4); add('a', 'b')")).unwrap();
        assert_eq!(a, b);
        assert_eq!(
            a,
            [
                (
                    Pos { line: 1, col: 1 },
                    "fn add(a: i32, b: i32): i32".into()
                ),
                (
                    Pos { line: 1, col: 1 },
                    "fn add(a: string, b: string): string".into()
                ),
                (Pos { line: 2, col: 7 }, "total: i32".into()),
            ]
        );
    }

    #[test]
    fn narrowed_results_identify_the_relevant_receiver_and_arguments() {
        let hints=source_hints("class A { me()=>this }\nclass B:A\nfn id(x:A)=>x\nprint(id(A()),id(B()),A().me(),B().me())").unwrap();
        assert!(
            texts(&hints).contains(&"fn id(x: A): B [for x: B]"),
            "{hints:?}"
        );
        assert!(
            texts(&hints).contains(&"A.me(): B [for this: B]"),
            "{hints:?}"
        );
    }

    #[test]
    fn nested_pattern_hints_keep_aliases_and_empty_children() {
        let hints = source_hints(
            r#"
            struct Row {cells:[i32;2], tag:string}
            fn total({cells:[x,y],tag:t}:Row, [[],[z]]:[[i32;1];2])=>x+y+z
            print(total(Row{cells:[1,2],tag:"hi"},[[3],[4]]))
        "#,
        )
        .unwrap();
        assert_eq!(
            texts(&hints),
            ["fn total({cells: [x, y], tag: t}: Row, [[], [z]]: [[i32; 1]; 2]): i32"]
        );
    }

    #[test]
    fn methods_defaults_and_patterns_use_source_names() {
        let hints = source_hints(
            r#"
            class Counter(n: i32) {
                add(delta = 1) => n + delta
                echo(value) => value
                log(value) { print(value) }
                fixed(): bool => true
            }
            fn first([head, tail]) => head
            fn pick({n: value}: Counter) => value
            const counter = Counter(2)
            const {n: count} = counter
            const [left, right] = [false, true]
            const row: i32[] = [1]; const rows = [row]
            const total: i32 = counter.add()
            counter.echo('count'); counter.echo(2)
            counter.log('count'); first([true, false]); pick(counter)
        "#,
        )
        .unwrap();
        assert_eq!(
            texts(&hints),
            [
                "Counter.add(delta: i32): i32",
                "Counter.echo(value: i32): i32",
                "Counter.echo(value: string): string",
                "Counter.log(value: string)",
                "fn first([head, tail]: [bool; 2]): bool",
                "fn pick({n: value}: Counter): i32",
                "counter: Counter",
                "count: i32",
                "left: bool",
                "right: bool",
                "rows: [i32[]; 1]",
            ]
        );
    }

    fn module(program: Program, source: &str) -> Module {
        Module {
            path: None,
            source: source.into(),
            imports: Vec::new(),
            exports: program.exports,
            loans: Default::default(),
            trust: Default::default(),
            builtins: &[],
            parents: program.parents,
            components: program.components,
            interfaces: program.interfaces,
            forwards: Default::default(),
            implements: Default::default(),
            hidden: Default::default(),
            shape: None,
            body: program.body,
        }
    }

    #[test]
    fn the_whole_graph_supplies_types_but_only_visible_entry_hints_are_reported() {
        let target = Path::new("lib.jx").to_path_buf();
        let mut lib = module(
            parse(
                r#"
            export class Item(n: i32)
            class Private(n: i32)
            export fn wrap(x) => Item(x)
            export fn secret() => Private(0)
            const library_global = true
        "#,
            )
            .unwrap(),
            "lib.jx",
        );
        lib.path = Some(target.clone());
        let mut entry = parse(
            r#"
            import {Item as Zed, Item as Alias, wrap, secret} from './lib.jx'
            fn make(n) => wrap(n)
            const visible = make(42)
            const opaque = secret()
        "#,
        )
        .unwrap();
        let names = entry.imports.pop().unwrap().names;
        let mut entry = module(entry, "entry.jx");
        entry.imports.push(crate::module::Import { target, names });
        let hints = linked_hints(ModuleGraph {
            modules: vec![lib, entry],
        })
        .unwrap();
        assert_eq!(texts(&hints), ["fn make(n: i32): Alias", "visible: Alias"]);
    }

    #[test]
    fn lowering_errors_are_reported_but_the_program_is_never_run() {
        let hints = source_hints("let remainder = 1 % 0; remainder = 5").unwrap();
        assert_eq!(texts(&hints), ["remainder: i32"]);
        for (source, message) in [
            ("let x = 1; x = true", "expected I32"),
            ("fn unused(a, b) => a + b", "without a call"),
            ("const x = i64(1) + 1.5", "explicit conversion"),
        ] {
            let error = source_hints(source).unwrap_err();
            assert_eq!(error.source, "entry.jx");
            assert!(error.error.message.contains(message), "{error}");
        }
    }
}
