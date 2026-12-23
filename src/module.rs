//! Source loading and dependency order, shared independently of the backend.
use crate::lexer::{Error, Pos};
use crate::safety::functions::{self, Scope};
use crate::stdlib::StandardModule;
use crate::syntax::{ImportDecl, ImportName, Program, parse_unlinked as parse};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct ModuleError {
    pub source: String,
    pub error: Error,
    pub origin: Origin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    File,
    Compile,
    Runtime,
}

// Paths may contain newlines or terminal escapes. Only escape diagnostic
// labels, never the paths used to resolve imports or identify modules.
pub(crate) fn diagnostic_text(text: &str) -> String {
    let mut label = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_control() {
            label.extend(ch.escape_default());
        } else {
            label.push(ch);
        }
    }
    label
}

impl ModuleError {
    pub fn new(source: &str, mut error: Error) -> Self {
        error.message = diagnostic_text(&error.message);
        Self {
            source: diagnostic_text(source),
            error,
            origin: Origin::Compile,
        }
    }

    pub fn runtime(source: &str, error: Error) -> Self {
        Self {
            origin: Origin::Runtime,
            ..Self::new(source, error)
        }
    }

    pub fn at_start(source: &str, message: impl Into<String>) -> Self {
        Self {
            origin: Origin::File,
            ..Self::new(source, Pos { line: 1, col: 1 }.error(message))
        }
    }
}

impl fmt::Display for ModuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.origin == Origin::File {
            return write!(f, "{}: {}", self.source, self.error.message);
        }
        write!(
            f,
            "{}:{}: {}",
            self.source, self.error.pos, self.error.message
        )
    }
}

pub type ModuleResult<T> = Result<T, ModuleError>;

pub struct Import {
    pub target: PathBuf,
    pub names: Vec<ImportName>,
}

pub struct Module {
    pub path: Option<PathBuf>, // None for a virtual entry.
    pub source: String,
    pub imports: Vec<Import>,
    pub exports: HashSet<String>,
    pub(crate) loans: Scope,
    // Source trust boundary, recorded before borrows are lowered.
    pub(crate) trust: crate::safety::trust::Record,
    pub(crate) builtins: &'static [crate::stdlib::Builtin],
    pub parents: HashMap<String, crate::syntax::Parent>,
    pub components: HashMap<String, crate::syntax::Composition>,
    // Declaring class -> method -> private receiver field. Inheritance
    // follows the same parent chain as for ordinary method implementations.
    pub forwards: HashMap<String, HashMap<String, String>>,
    pub interfaces: HashMap<String, Vec<crate::syntax::InterfaceMethod>>,
    // Direct nominal implementations after resolving the colon list.
    pub implements: HashMap<String, Vec<(String, Pos)>>,
    // Compiler-only bindings for inherited annotations and defaults. These
    // names cannot be spelled by source code and are never re-exported.
    pub hidden: Vec<(String, PathBuf, String)>,
    pub body: Vec<crate::syntax::Stmt>,
}

pub struct ModuleGraph {
    // DFS postorder: dependencies first, the entry last. A session may supply
    // dependencies that were already loaded and initialized in a previous graph.
    pub modules: Vec<Module>,
}

#[derive(Clone, Copy)]
enum State {
    Visiting(usize), // Index in the DFS stack.
    Loaded(usize),
    Cached,
}

// Share only immutable source bytes across isolated VMs, never parsed values.
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
use crate::host::file::Source as SourceText;
#[cfg(not(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
)))]
type SourceText = String;

pub(crate) struct FileSource {
    path: PathBuf,
    source: String,
    text: SourceText,
}

struct Pending {
    module: Module,
    nullable_syntax: bool,
    recovery_syntax: bool,
    module_loans: bool,
    loan_functions: HashSet<Pos>,
    base: PathBuf,
    imports: std::vec::IntoIter<ImportDecl>,
}

impl Pending {
    fn new(program: Program, source: String, path: Option<PathBuf>, base: PathBuf) -> Self {
        Self {
            nullable_syntax: program.nullable_syntax,
            recovery_syntax: program.recovery_syntax,
            module_loans: program.module_loans,
            loan_functions: program.loan_functions,
            module: Module {
                loans: Scope::default(),
                trust: Default::default(),
                path,
                source,
                imports: Vec::new(),
                exports: program.exports,
                builtins: &[],
                parents: program.parents,
                components: program.components,
                forwards: HashMap::new(),
                interfaces: program.interfaces,
                implements: HashMap::new(),
                hidden: Vec::new(),
                body: program.body,
            },
            base,
            imports: program.imports.into_iter(),
        }
    }

    fn file(path: PathBuf, source: String) -> ModuleResult<Self> {
        FileSource::read(path, source)?.entry()
    }

    fn standard(
        path: PathBuf,
        name: String,
        module: StandardModule,
        collection: Option<crate::syntax::Collection>,
    ) -> ModuleResult<Self> {
        let (program, builtins) = match module {
            StandardModule::Collections => {
                let program = match collection {
                    Some(spec) => spec.program().map_err(|e| ModuleError::new(&name, e))?,
                    None => Program::default(),
                };
                let builtins: &'static [_] =
                    if collection.is_some_and(crate::syntax::Collection::uses_string_hash) {
                        &[crate::stdlib::Builtin::HashString]
                    } else {
                        &[]
                    };
                (program, builtins)
            }
            StandardModule::Source(text, functions) => {
                let program = parse(text).map_err(|e| ModuleError::new(&name, e))?;
                (program, functions)
            }
            StandardModule::Builtins(functions) => (Program::default(), functions),
        };
        let mut pending = Self::new(program, name, Some(path), PathBuf::new());
        pending.module.builtins = builtins;
        pending
            .module
            .exports
            .extend(builtins.iter().map(|f| f.name().to_owned()));
        Ok(pending)
    }
}

impl FileSource {
    pub(crate) fn contents(&self) -> &str {
        &self.text
    }

    fn read(path: PathBuf, source: String) -> ModuleResult<Self> {
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let text =
            SourceText::read(&path).map_err(|e| ModuleError::at_start(&source, e.to_string()))?;
        #[cfg(not(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )))]
        let text = {
            let metadata =
                fs::metadata(&path).map_err(|e| ModuleError::at_start(&source, e.to_string()))?;
            if !metadata.is_file() {
                return Err(ModuleError::at_start(&source, "not a regular source file"));
            }

            fs::read_to_string(&path).map_err(|e| ModuleError::at_start(&source, e.to_string()))?
        };
        Ok(Self { path, source, text })
    }

    fn entry(&self) -> ModuleResult<Pending> {
        Self::parse_entry(&self.path, &self.source, &self.text)
    }

    fn parse_entry(path: &Path, source: &str, text: &str) -> ModuleResult<Pending> {
        let (program, builtins) = if path.extension().is_some_and(|ext| ext == "proto") {
            crate::proto::compile(text).map_err(|e| ModuleError::new(source, e))?
        } else {
            (
                parse(text).map_err(|e| ModuleError::new(source, e))?,
                &[][..],
            )
        };
        let base = path
            .parent()
            .expect("canonical file path has a parent")
            .to_path_buf();
        let mut pending = Pending::new(
            program,
            diagnostic_text(source),
            Some(path.to_owned()),
            base,
        );
        pending.module.builtins = builtins;
        Ok(pending)
    }
}

const SOURCE_EXT: &str = "jx";

pub(crate) fn is_source_path(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == SOURCE_EXT)
}

// The editor may have opened a new file before it exists on disk. Keep the
// canonical directory identity shared with imports from saved modules.
pub(crate) fn editor_path(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || !is_source_path(path) {
        return None;
    }
    let actual = fs::canonicalize(path).ok().or_else(|| {
        Some(
            fs::canonicalize(path.parent()?)
                .ok()?
                .join(path.file_name()?),
        )
    })?;
    is_source_path(&actual).then_some(actual)
}

type Overlay<'a> = dyn FnMut(&Path) -> Option<std::rc::Rc<str>> + 'a;

fn resolve_path(
    base: &Path,
    spec: &str,
    overlay: &mut Option<&mut Overlay<'_>>,
) -> Result<PathBuf, String> {
    if !spec.starts_with("./") && !spec.starts_with("../") {
        return Err(format!(
            "import path '{spec}' must start with './' or '../'"
        ));
    }
    let mut path = base.join(spec);
    if spec.ends_with('/') || matches!(spec.rsplit('/').next(), Some("." | "..")) {
        return Err(format!("import path '{spec}' must name a .jx file"));
    }
    match path.extension() {
        Some(ext) if ext != SOURCE_EXT && ext != "proto" => {
            return Err(format!(
                "import path '{spec}' must use the .jx extension or explicitly name a .proto file"
            ));
        }
        Some(_) => {}
        None => {
            path.set_extension(SOURCE_EXT);
        }
    }
    let canonical = match fs::canonicalize(&path) {
        Ok(path) => path,
        Err(e) => {
            if let Some(lookup) = overlay
                && let Some(candidate) = editor_path(&path)
                && lookup(&candidate).is_some()
            {
                return Ok(candidate);
            }
            return Err(format!(
                "cannot resolve import '{spec}' ({}): {e}",
                path.display()
            ));
        }
    };
    if canonical.extension() != path.extension() {
        let ext = if spec.ends_with(".proto") {
            "proto"
        } else {
            SOURCE_EXT
        };
        return Err(format!(
            "import path '{spec}' resolves to {}; expected a .{ext} file",
            canonical.display()
        ));
    }
    Ok(canonical)
}

impl FileSource {
    pub(crate) fn proto_text(path: &Path) -> ModuleResult<impl std::ops::Deref<Target = str>> {
        let source = path.display().to_string();
        let canonical =
            fs::canonicalize(path).map_err(|e| ModuleError::at_start(&source, e.to_string()))?;
        if path.extension().is_none_or(|ext| ext != "proto")
            || path.extension() != canonical.extension()
        {
            return Err(ModuleError::at_start(&source, "expected a .proto file"));
        }
        Ok(Self::read(canonical, source)?.text)
    }

    pub(crate) fn open(path: &Path) -> ModuleResult<Self> {
        let source = path.display().to_string();
        if !is_source_path(path) {
            return Err(ModuleError::at_start(&source, "expected a .jx file"));
        }
        let canonical =
            fs::canonicalize(path).map_err(|e| ModuleError::at_start(&source, e.to_string()))?;
        if !is_source_path(&canonical) {
            return Err(ModuleError::at_start(
                &source,
                format!(
                    "source path resolves to {}; expected a .jx file",
                    canonical.display()
                ),
            ));
        }
        Self::read(canonical, source)
    }

    pub(crate) fn coroutine_graph(&self) -> ModuleResult<ModuleGraph> {
        self.task_graph(false)
    }

    pub(crate) fn task_graph(&self, network: bool) -> ModuleResult<ModuleGraph> {
        let entry = self.entry()?;
        // Reject before loan lowering erases the lifetime information. This
        // mode cannot yet prove a borrow is safe across a suspension point.
        if entry.module_loans
            || !entry.loan_functions.is_empty()
            || entry
                .imports
                .as_slice()
                .iter()
                .any(|item| !network || item.path != "std.net")
        {
            return Err(ModuleError::at_start(
                &entry.module.source,
                "coroutines require a single module without imports or borrows",
            ));
        }
        ModuleGraph::load(entry, None, |_| None)
    }
}

impl ModuleGraph {
    pub fn from_file(path: &Path) -> ModuleResult<Self> {
        Self::load(FileSource::open(path)?.entry()?, None, |_| None)
    }

    // Type hints use the formatter's in-memory entry, including migrations,
    // while imports and cycle checks still use the canonical file identity.
    pub(crate) fn from_file_text(path: &Path, source: &str, text: &str) -> ModuleResult<Self> {
        Self::load(FileSource::parse_entry(path, source, text)?, None, |_| None)
    }

    pub(crate) fn from_buffer(
        path: &Path,
        uri: &str,
        text: &str,
        lookup: &mut Overlay<'_>,
    ) -> ModuleResult<Self> {
        Self::load_sources(
            FileSource::parse_entry(path, uri, text)?,
            None,
            |_| None,
            Some(lookup),
        )
    }

    pub fn from_program<'a>(
        program: Program,
        source: &str,
        base: &Path,
        session: Option<&Scope>,
        cached: impl Fn(&Path) -> Option<&'a Scope>,
    ) -> ModuleResult<Self> {
        Self::load(
            Pending::new(program, source.into(), None, base.into()),
            session,
            cached,
        )
    }

    fn load<'a>(
        entry: Pending,
        session: Option<&Scope>,
        cached: impl Fn(&Path) -> Option<&'a Scope>,
    ) -> ModuleResult<Self> {
        Self::load_sources(entry, session, cached, None)
    }

    fn load_sources<'a>(
        entry: Pending,
        session: Option<&Scope>,
        cached: impl Fn(&Path) -> Option<&'a Scope>,
        mut overlay: Option<&mut Overlay<'_>>,
    ) -> ModuleResult<Self> {
        let mut states = HashMap::new();
        if let Some(path) = &entry.module.path {
            states.insert(path.clone(), State::Visiting(0));
        }
        let mut stack = vec![entry];
        let mut modules: Vec<Module> = Vec::new();
        while let Some(current) = stack.last_mut() {
            let Some(import) = current.imports.next() else {
                let pending = stack.pop().unwrap();
                let mut finished = pending.module;
                // Validate in postorder, before either backend sees the body.
                // A cached dependency must use its original summary, never a
                // fresh parse of a file that might have changed on disk.
                let previous = if finished.path.is_none() {
                    session
                } else {
                    None
                };
                functions::prepare(
                    &mut finished,
                    pending.nullable_syntax,
                    pending.module_loans,
                    pending.loan_functions,
                    previous,
                    |path| match states[path] {
                        State::Loaded(index) => &modules[index].loans,
                        State::Cached => cached(path).expect("cached dependency"),
                        State::Visiting(_) => unreachable!(),
                    },
                )
                .map_err(|e| ModuleError::new(&finished.source, e))?;
                finished.loans.results.syntax = pending.recovery_syntax;
                if let Some(path) = &finished.path {
                    states.insert(path.clone(), State::Loaded(modules.len()));
                }
                modules.push(finished);
                continue;
            };
            // File identities are canonical absolute paths. Only registered
            // standard modules get a relative key, never passed to the OS.
            let mut standard = crate::stdlib::lookup(&import.path);
            let target = if let Some(spec) = import.collection {
                PathBuf::from(format!("std.collections/{}", spec.name()))
            } else if let Some(StandardModule::Source(_, functions)) = standard
                && !functions.is_empty()
                && import
                    .names
                    .iter()
                    .all(|name| functions.iter().any(|op| op.name() == name.exported))
            {
                // Mixed standard modules have no initializers. A builtin-only
                // import need not link their classes or formatting code. Keep
                // a distinct cache key so a later import can load the source.
                standard = Some(StandardModule::Builtins(functions));
                PathBuf::from(&import.path).join("builtins")
            } else if standard.is_some() {
                PathBuf::from(&import.path)
            } else if import.path.starts_with("std.") {
                return Err(ModuleError::new(
                    &current.module.source,
                    import
                        .pos
                        .error(format!("unknown standard module '{}'", import.path)),
                ));
            } else {
                resolve_path(&current.base, &import.path, &mut overlay).map_err(|message| {
                    ModuleError::new(&current.module.source, import.pos.error(message))
                })?
            };
            current.module.imports.push(Import {
                target: target.clone(),
                names: import.names,
            });
            match states.get(&target) {
                Some(State::Loaded(_) | State::Cached) => {}
                Some(&State::Visiting(start)) => {
                    let source = current.module.source.clone();
                    let cycle = stack[start..]
                        .iter()
                        .filter_map(|p| p.module.path.as_ref())
                        .chain(std::iter::once(&target))
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(" -> ");
                    return Err(ModuleError::new(
                        &source,
                        import
                            .pos
                            .error(format!("circular import detected: {cycle}")),
                    ));
                }
                None if cached(&target).is_some() => {
                    states.insert(target, State::Cached);
                }
                None => {
                    let pending = if let Some(module) = standard {
                        Pending::standard(target.clone(), import.path, module, import.collection)?
                    } else if let Some(lookup) = &mut overlay
                        && let Some(text) = lookup(&target)
                    {
                        FileSource::parse_entry(&target, &target.display().to_string(), &text)?
                    } else {
                        Pending::file(target.clone(), target.display().to_string())?
                    };
                    states.insert(target, State::Visiting(stack.len()));
                    stack.push(pending);
                }
            }
        }
        Ok(Self { modules })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    pub struct Fixture(pub PathBuf);

    impl Fixture {
        pub fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            loop {
                let path = std::env::temp_dir().join(format!(
                    "jx-module-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("{e}"),
                }
            }
        }

        pub fn write(&self, path: &str, source: &str) -> PathBuf {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, source).unwrap();
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn relative_paths_use_the_importing_file_and_default_to_jx() {
        let f = Fixture::new();
        let math = f.write("math.jx", "export const n = 7;");
        f.write("math.js", "export const n = 8;");
        for spec in ["../math", "../math.jx"] {
            let entry = f.write("sub/main.jx", &format!("import {{n,}} from '{spec}';"));
            let graph = ModuleGraph::from_file(&entry).unwrap();
            assert_eq!(graph.modules.len(), 2);
            assert_eq!(graph.modules[0].path, Some(math.canonicalize().unwrap()));
        }
        for spec in [
            "./math.js",
            "./math.txt",
            "math",
            &math.display().to_string(),
        ] {
            let program = parse(&format!("\nimport {{n}} from '{spec}';")).unwrap();
            let err = ModuleGraph::from_program(program, "<test>", &f.0, None, |_| None)
                .err()
                .unwrap();
            assert!(err.to_string().starts_with("<test>:2:1: "));
            assert!(err.error.message.contains("import path"), "{err}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn deduplicates_symlinks_and_checks_the_canonical_extension() {
        use std::os::unix::fs::symlink;
        let f = Fixture::new();
        let original = f.write("original.jx", "export const n = 1;");
        symlink(original, f.0.join("alias.jx")).unwrap();
        let main = f.write(
            "main.jx",
            "import {n} from './alias'; import {} from './original';",
        );
        assert_eq!(ModuleGraph::from_file(&main).unwrap().modules.len(), 2);

        let wrong_target = f.write("other.js", "export const n = 2;");
        let wrong_link = f.0.join("wrong.jx");
        symlink(wrong_target, &wrong_link).unwrap();
        let main = f.write("main.jx", "import {n} from './wrong';");
        for path in [&main, &wrong_link] {
            let err = ModuleGraph::from_file(path).err().unwrap();
            assert!(err.error.message.contains("expected a .jx file"), "{err}");
            assert!(err.error.message.contains("other.js"), "{err}");
        }
        let wrong_name = f.0.join("alias.js");
        symlink(f.0.join("original.jx"), &wrong_name).unwrap();
        let err = ModuleGraph::from_file(&wrong_name).err().unwrap();
        assert!(err.error.message.contains("expected a .jx file"), "{err}");
    }

    #[test]
    fn diagnostic_labels_escape_controls_without_changing_module_identity() {
        let f = Fixture::new();
        let entry = f.write("中文\n\x1b.jx", "import {} from './missing\\nfile';");
        let error = ModuleGraph::from_file(&entry).err().unwrap().to_string();
        assert!(!error.contains(char::is_control), "{error:?}");
        assert!(error.contains(r"中文\n\u{1b}.jx:1:1:"));
        assert!(error.contains(r"./missing\nfile"));

        let dep = f.write("missing\nfile.jx", "export const answer = 42;");
        let graph = ModuleGraph::from_file(&entry).unwrap();
        assert_eq!(graph.modules[0].path, Some(dep.canonicalize().unwrap()));
        assert!(graph.modules[0].source.ends_with(r"missing\nfile.jx"));
    }

    #[test]
    fn detects_cycle_with_full_path_and_closing_import_location() {
        let f = Fixture::new();
        let a = f.write("a.jx", "import {} from './b';");
        let b = f.write("b.jx", "import {} from './c';");
        let c = f.write("c.jx", "\n  import {} from './a.jx';");
        let err = ModuleGraph::from_file(&a).err().unwrap().to_string();
        let [a, b, c] = [a, b, c].map(|path| path.canonicalize().unwrap().display().to_string());
        assert_eq!(
            err,
            format!("{c}:2:3: circular import detected: {a} -> {b} -> {c} -> {a}")
        );
    }
}
