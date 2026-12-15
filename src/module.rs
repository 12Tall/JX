//! Source loading and dependency order, shared independently of the backend.
use crate::lexer::{Error, Pos};
use crate::syntax::{ImportDecl, ImportName, Program, parse};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct ModuleError {
    pub source: String,
    pub error: Error,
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
        }
    }

    pub fn at_start(source: &str, message: impl Into<String>) -> Self {
        Self::new(source, Pos { line: 1, col: 1 }.error(message))
    }
}

impl fmt::Display for ModuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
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
    Loaded,
}

struct Pending {
    module: Module,
    base: PathBuf,
    imports: std::vec::IntoIter<ImportDecl>,
}

impl Pending {
    fn new(program: Program, source: String, path: Option<PathBuf>, base: PathBuf) -> Self {
        Self {
            module: Module {
                path,
                source,
                imports: Vec::new(),
                exports: program.exports,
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
        let metadata =
            fs::metadata(&path).map_err(|e| ModuleError::at_start(&source, e.to_string()))?;
        if !metadata.is_file() {
            return Err(ModuleError::at_start(&source, "not a regular source file"));
        }
        let text =
            fs::read_to_string(&path).map_err(|e| ModuleError::at_start(&source, e.to_string()))?;
        let program = parse(&text).map_err(|e| ModuleError::new(&source, e))?;
        let base = path
            .parent()
            .expect("canonical file path has a parent")
            .to_path_buf();
        Ok(Self::new(
            program,
            diagnostic_text(&source),
            Some(path),
            base,
        ))
    }
}

const SOURCE_EXT: &str = "jx";

pub(crate) fn is_source_path(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == SOURCE_EXT)
}

fn resolve_path(base: &Path, spec: &str) -> Result<PathBuf, String> {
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
        Some(ext) if ext != SOURCE_EXT => {
            return Err(format!("import path '{spec}' must use the .jx extension"));
        }
        Some(_) => {}
        None => {
            path.set_extension(SOURCE_EXT);
        }
    }
    let canonical = fs::canonicalize(&path)
        .map_err(|e| format!("cannot resolve import '{spec}' ({}): {e}", path.display()))?;
    if !is_source_path(&canonical) {
        return Err(format!(
            "import path '{spec}' resolves to {}; expected a .jx file",
            canonical.display()
        ));
    }
    Ok(canonical)
}

impl ModuleGraph {
    pub fn from_file(path: &Path) -> ModuleResult<Self> {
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
        Self::load(Pending::file(canonical, source)?, |_| false)
    }

    pub fn from_program(
        program: Program,
        source: &str,
        base: &Path,
        cached: impl Fn(&Path) -> bool,
    ) -> ModuleResult<Self> {
        Self::load(
            Pending::new(program, source.into(), None, base.into()),
            cached,
        )
    }

    fn load(entry: Pending, cached: impl Fn(&Path) -> bool) -> ModuleResult<Self> {
        let mut states = HashMap::new();
        if let Some(path) = &entry.module.path {
            states.insert(path.clone(), State::Visiting(0));
        }
        let mut stack = vec![entry];
        let mut modules = Vec::new();
        while let Some(current) = stack.last_mut() {
            let Some(import) = current.imports.next() else {
                let finished = stack.pop().unwrap().module;
                if let Some(path) = &finished.path {
                    states.insert(path.clone(), State::Loaded);
                }
                modules.push(finished);
                continue;
            };
            let target = resolve_path(&current.base, &import.path).map_err(|message| {
                ModuleError::new(&current.module.source, import.pos.error(message))
            })?;
            current.module.imports.push(Import {
                target: target.clone(),
                names: import.names,
            });
            match states.get(&target) {
                Some(State::Loaded) => {}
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
                None if cached(&target) => {
                    states.insert(target, State::Loaded);
                }
                None => {
                    let pending = Pending::file(target.clone(), target.display().to_string())?;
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
            let err = ModuleGraph::from_program(program, "<test>", &f.0, |_| false)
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
