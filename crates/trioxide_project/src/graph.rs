use std::{
    borrow::Cow,
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::Arc,
};

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    AssignmentOperator, AssignmentTarget, BinaryOperator, Expression, ImportExpression, Program,
    Statement, StringLiteral, TSModuleReference, TemplateElement, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::{ParseOptions, Parser};
use oxc_resolver::{
    ResolveOptions, Resolver, TsconfigDiscovery, TsconfigOptions, TsconfigReferences,
};
use oxc_span::{GetSpan as _, SourceType, Span};
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_common::{
    Diagnostic, IMPORT_TYPES, ModuleId, Severity, import_call_type, relative_path,
    sloppy::is_sloppy, typed_specifier,
};

use crate::call_targets::throw_later;
use crate::{
    ContentHash, ProjectError,
    commonjs::{self, Required, Virtual},
    evals::name_evals,
};

/// Extensions of files trioxide compiles. Declaration files (`.d.ts`) are excluded separately.
const MODULE_EXTENSIONS: [&str; 8] = ["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// Whether `path` is a source file trioxide compiles: TS or JS, not a declaration file, and
/// not inside `node_modules`.
pub fn is_module_path(path: &Path) -> bool {
    has_module_extension(path) && !is_in_package(path)
}

fn has_module_extension(path: &Path) -> bool {
    let has_module_extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| MODULE_EXTENSIONS.contains(&ext));
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    // `x.d.ts`, `x.d.mts`, and arbitrary-extension declarations such as `x.d.css.ts`.
    let is_declaration = name.contains(".d.")
        && Path::new(name).extension().is_some_and(|ext| {
            ["ts", "mts", "cts"]
                .iter()
                .any(|ts| ext.eq_ignore_ascii_case(ts))
        });
    has_module_extension && !is_declaration
}

/// The language and module kind to parse `path` as.
///
/// `.mts`, `.cts`, `.mjs` and `.cjs` say which they are. Other files are ES modules if the
/// nearest `package.json` has `"type": "module"`, as in Node; otherwise the parser decides
/// from their syntax. A file without imports or exports would otherwise pass for a script, and
/// the helpers that lowering adds to it would be `require`d, which fails in an ES module.
pub fn source_type_of(path: &Path) -> SourceType {
    let source_type = SourceType::from_path(path).unwrap_or_else(|_| SourceType::ts());
    if source_type.is_unambiguous() && in_module_package(path) {
        source_type.with_module(true)
    } else {
        source_type
    }
}

struct Loaded {
    source: Arc<str>,
    source_type: SourceType,
    origin: Option<(PathBuf, u32)>,
}

fn is_json(path: &Path) -> bool {
    path.extension().is_some_and(|it| it == "json")
}

/// Whether Node knows that the file is an ES module without looking into it.
fn is_es_module(path: &Path) -> bool {
    match path.extension().and_then(|it| it.to_str()) {
        Some("mjs" | "mts") => true,
        Some("cjs" | "cts") => false,
        _ => in_module_package(path),
    }
}

/// Whether the nearest `package.json` above `path` has `"type": "module"`.
fn in_module_package(path: &Path) -> bool {
    path.ancestors()
        .skip(1)
        .find_map(|dir| std::fs::read(dir.join("package.json")).ok())
        .and_then(|json| serde_json::from_slice::<serde_json::Value>(&json).ok())
        .is_some_and(|package| package["type"] == "module")
}

/// How the module graph resolves imports.
#[derive(Debug, Clone, Default)]
pub struct GraphOptions {
    /// The project root. Relative entry paths are resolved against it.
    pub root: PathBuf,
    /// The `tsconfig.json` whose `paths` / `baseUrl` apply, if any.
    pub tsconfig: Option<PathBuf>,
}

/// How a module refers to another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImportKind {
    /// `import … from`, `import "…"`, or `export … from`.
    Static,
    /// `import("…")` with a string literal.
    Dynamic,
}

/// What an import resolved to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportTarget {
    /// A module in this graph.
    Module(ModuleId),
    /// Something trioxide doesn't compile: a package in `node_modules`, a JSON or CSS file, or
    /// a bare specifier that didn't resolve (left to the bundler). `path` is the resolved file
    /// if there is one.
    External {
        /// The resolved file, if resolution succeeded.
        path: Option<PathBuf>,
    },
    /// A relative or absolute specifier that points at nothing.
    Unresolved,
}

/// One import of a module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Import {
    /// The specifier as written.
    pub specifier: String,
    /// The specifier string literal's span.
    pub span: Span,
    /// Static or dynamic.
    pub kind: ImportKind,
    /// What it resolved to.
    pub target: ImportTarget,
}

/// One source file in the graph.
#[derive(Debug, Clone)]
pub struct Module {
    /// The module's id.
    pub id: ModuleId,
    /// Absolute path (canonical when the file exists on disk).
    pub path: PathBuf,
    /// The source text trioxide compiles: an in-memory override if set, else the file.
    pub source: Arc<str>,
    /// Hash of `source`.
    pub hash: ContentHash,
    /// Language and module kind, from [`source_type_of`].
    pub source_type: SourceType,
    /// Value imports in source order. Type-only imports are erased and not followed.
    pub imports: Vec<Import>,
    /// Problems found while loading (unreadable file, unresolved imports).
    pub diagnostics: Vec<Diagnostic>,
    /// The file it was made from, and how much comes before that in the source, if the graph made it
    /// (see [`ModuleGraph::include_packages`]).
    pub origin: Option<(PathBuf, u32)>,
}

/// How Node resolves what a program requires and imports.
struct Packages {
    imports: Resolver,
    requires: Resolver,
    /// Whether an import `with { type: "json" }` gives the object that `require` does.
    shares_json: bool,
}

impl Packages {
    /// For files in `node_modules`, which are what Node would run: no `a.js` is an `a.ts` there.
    fn new() -> Self {
        let resolver = |kind: &str| {
            Resolver::new(ResolveOptions {
                extensions: [".js", ".json", ".cjs", ".mjs"].map(String::from).to_vec(),
                condition_names: vec!["node".into(), kind.into(), "default".into()],
                main_fields: vec!["main".into()],
                ..ResolveOptions::default()
            })
        };
        Self {
            imports: resolver("import"),
            requires: resolver("require"),
            shares_json: true,
        }
    }
}

pub(crate) fn is_in_package(path: &Path) -> bool {
    path.components()
        .any(|part| part.as_os_str() == "node_modules")
}

/// The module graph of a project (PLAN §2 step 1).
///
/// Modules are discovered from entry points by following value imports. Ids are assigned in
/// discovery order and stay stable across [`set_source`](Self::set_source) updates.
pub struct ModuleGraph {
    options: GraphOptions,
    resolver: Resolver,
    packages: Option<Packages>,
    modules: Vec<Module>,
    by_path: FxHashMap<PathBuf, ModuleId>,
    overrides: FxHashMap<PathBuf, Arc<str>>,
    entries: Vec<ModuleId>,
    entry_paths: FxHashSet<PathBuf>,
    /// The modules that lost code nothing reaches.
    shaken: Vec<PathBuf>,
}

impl std::fmt::Debug for ModuleGraph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleGraph")
            .field("root", &self.options.root)
            .field("modules", &self.modules.len())
            .finish_non_exhaustive()
    }
}

impl ModuleGraph {
    /// An empty graph.
    pub fn new(options: GraphOptions) -> Self {
        let tsconfig = options.tsconfig.clone().map(|config_file| {
            TsconfigDiscovery::Manual(TsconfigOptions {
                config_file,
                references: TsconfigReferences::Auto,
            })
        });
        let resolver = Resolver::new(ResolveOptions {
            tsconfig,
            extensions: [
                ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".json",
            ]
            .map(String::from)
            .to_vec(),
            // TypeScript's ESM convention: `./util.js` names `./util.ts`.
            extension_alias: vec![
                (
                    ".js".into(),
                    vec![".ts".into(), ".tsx".into(), ".js".into()],
                ),
                (".jsx".into(), vec![".tsx".into(), ".jsx".into()]),
                (".mjs".into(), vec![".mts".into(), ".mjs".into()]),
                (".cjs".into(), vec![".cts".into(), ".cjs".into()]),
            ],
            condition_names: vec!["import".into(), "module".into(), "default".into()],
            main_fields: vec!["module".into(), "main".into()],
            ..ResolveOptions::default()
        });
        Self {
            options,
            resolver,
            packages: None,
            modules: Vec::new(),
            by_path: FxHashMap::default(),
            overrides: FxHashMap::default(),
            entries: Vec::new(),
            entry_paths: FxHashSet::default(),
            shaken: Vec::new(),
        }
    }

    /// The options the graph was created with.
    pub fn options(&self) -> &GraphOptions {
        &self.options
    }

    /// From now on also loads packages in `node_modules`, `CommonJS` and JSON files, as ES modules
    /// with the same behaviour. This is for programs that are compiled whole, where nothing else
    /// loads them; nothing may have been loaded yet.
    ///
    /// A `CommonJS` file becomes two modules: one that registers its code, and one with the file's own
    /// path that ES modules import, which runs it.
    pub fn include_packages(&mut self) {
        self.packages = Some(Packages::new());
    }

    /// For programs that can't `require`, after [`Self::include_packages`]: JSON that is imported
    /// `with { type: "json" }` then needs nothing of Node's.
    pub fn leave_out_require(&mut self) {
        if let Some(packages) = &mut self.packages {
            packages.shares_json = false;
        }
    }

    /// Points a diagnostic about a module that the graph made at the file it was made from.
    pub fn original(&self, mut diagnostic: Diagnostic) -> Diagnostic {
        let file = diagnostic.file.as_deref();
        let module = file.and_then(|file| self.by_path.get(file));
        if let Some(id) = module
            && let Some((path, start)) = &self.modules[id.index()].origin
        {
            for label in &mut diagnostic.labels {
                label.span = Span::new(
                    label.span.start.saturating_sub(*start),
                    label.span.end.saturating_sub(*start),
                );
            }
            diagnostic.file = Some(path.clone());
        }
        diagnostic
    }

    /// Adds entry points and loads everything they reach. Returns the entries' ids.
    ///
    /// Fails only if an entry itself can't be read; problems further down are recorded as
    /// diagnostics on the importing module.
    pub fn add_entries(&mut self, entries: &[PathBuf]) -> Result<Vec<ModuleId>, ProjectError> {
        let mut ids = Vec::with_capacity(entries.len());
        for entry in entries {
            let path = self.normalize(entry);
            if !self.overrides.contains_key(&path)
                && let Err(source) = std::fs::metadata(&path)
            {
                return Err(ProjectError::Entry { path, source });
            }
            ids.push(self.load_entry(&path));
        }
        Ok(ids)
    }

    /// Loads the modules that the program's workers run (`node:worker_threads`), or other processes
    /// of it (`node:child_process`, `node:cluster`), which nothing imports. Returns their ids, and a
    /// warning for each worker whose module can't be told.
    pub fn add_workers(&mut self) -> (Vec<ModuleId>, Vec<Diagnostic>) {
        let mut ids = Vec::new();
        let mut warnings = Vec::new();
        let mut next = 0;
        // Any module can name a file that another one starts a worker with.
        let has_threads = |module: &Module| module.source.contains("worker_threads");
        let has_processes = |module: &Module| {
            let mut names = ["child_process", "cluster"].iter();
            names.any(|name| module.source.contains(name))
        };
        let mut modules = self.modules.iter();
        if !modules.any(|module| has_threads(module) || has_processes(module)) {
            return (ids, warnings);
        }
        while let Some(module) = self.modules.get(next) {
            next += 1;
            let allocator = Allocator::default();
            let parsed = Parser::new(&allocator, &module.source, module.source_type).parse();
            let found = crate::workers::find(&module.path, &parsed.program);
            if has_threads(module) {
                warnings.extend(found.unknown.into_iter().map(|span| {
                    Diagnostic::warning(
                        "can't tell which module this worker runs, so the program only has it if \
                         something else names it: write `new URL(\"./worker.js\", import.meta.url)`",
                    )
                    .with_code("trioxide(native)")
                    .with_file(&module.path)
                    .with_label(span, None)
                }));
            }
            let own = module.path.clone();
            for path in found.paths {
                let specifier = path.to_string_lossy();
                let Ok(resolved) = self.resolver.resolve_file(&own, &specifier) else {
                    continue;
                };
                let path = resolved.into_path_buf();
                if !is_module_path(&path) {
                    continue;
                }
                let id = self.load_entry(&path);
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        (ids, warnings)
    }

    /// Leaves out what the entries can't reach of the packages in `node_modules`, by the rules of
    /// bundlers. The modules keep their ids, and one that nothing needs has no code.
    ///
    /// Calling it again, with more entries, starts from the whole modules.
    pub fn leave_out_unreached(&mut self) {
        for path in std::mem::take(&mut self.shaken) {
            self.overrides.remove(&path);
            self.load(&path);
        }
        for (path, source) in crate::shake::shake(self) {
            self.overrides.insert(path.clone(), source.into());
            self.load(&path);
            self.shaken.push(path);
        }
    }

    /// Makes each `import()` of a module with one of `errors` fail, if the program only gets to
    /// those with `import()`: engines find out about them once they load the module. This makes
    /// the errors warnings. Otherwise nothing changes and this gives `None`.
    pub fn fail_later(
        &mut self,
        roots: &[ModuleId],
        errors: &[Diagnostic],
    ) -> Option<Vec<Diagnostic>> {
        let mut failing: FxHashMap<ModuleId, &Diagnostic> = FxHashMap::default();
        for error in errors {
            let id = *self.by_path.get(error.file.as_deref()?)?;
            failing.entry(id).or_insert(error);
        }
        let imports = |id: ModuleId| {
            let imports = self.modules[id.index()].imports.iter();
            imports.filter_map(|import| match import.target {
                ImportTarget::Module(id) if import.kind == ImportKind::Static => Some(id),
                _ => None,
            })
        };
        // A module fails with those that it imports.
        let mut has_changed = true;
        while has_changed {
            has_changed = false;
            for module in &self.modules {
                if !failing.contains_key(&module.id)
                    && let Some(error) = imports(module.id).find_map(|it| failing.get(&it).copied())
                {
                    failing.insert(module.id, error);
                    has_changed = true;
                }
            }
        }
        if roots.iter().any(|root| failing.contains_key(root)) {
            return None;
        }
        let sources: Vec<(PathBuf, String)> = failing
            .iter()
            .map(|(id, error)| {
                let message = serde_json::Value::from(&*error.message);
                let source = if error.message.starts_with("Cannot find") {
                    format!(
                        "throw Object.assign(new Error({message}), \
                         {{ code: \"ERR_MODULE_NOT_FOUND\" }});\nexport {{}};\n"
                    )
                } else {
                    format!("throw new SyntaxError({message});\nexport {{}};\n")
                };
                (self.modules[id.index()].path.clone(), source)
            })
            .collect();
        for (path, source) in sources {
            self.set_source(&path, Some(source));
        }
        let warnings = errors.iter().cloned();
        let warnings = warnings.map(|error| Diagnostic {
            severity: Severity::Warning,
            ..error
        });
        Some(warnings.collect())
    }

    /// Sets (`Some`) or clears (`None`) the in-memory source of `path`, which need not exist on
    /// disk. If the module is in the graph its source and imports are refreshed, and newly
    /// imported modules are loaded. Returns the module's id if it is in the graph.
    pub fn set_source(&mut self, path: &Path, source: Option<String>) -> Option<ModuleId> {
        let path = self.normalize(path);
        match source {
            Some(source) => {
                self.overrides.insert(path.clone(), source.into());
            }
            None => {
                self.overrides.remove(&path);
            }
        }
        let id = *self.by_path.get(&path)?;
        // An edit may come with files created or deleted; the resolver caches both.
        self.resolver.clear_cache();
        self.load(&path);
        Some(id)
    }

    /// The entry modules, in the order they were added.
    pub fn entries(&self) -> &[ModuleId] {
        &self.entries
    }

    /// Every module, indexed by id.
    pub fn modules(&self) -> &[Module] {
        &self.modules
    }

    /// The module with `id`.
    ///
    /// # Panics
    /// If `id` is not from this graph.
    pub fn module(&self, id: ModuleId) -> &Module {
        &self.modules[id.index()]
    }

    /// The id of the module at `path`, if it is in the graph.
    pub fn get(&self, path: &Path) -> Option<ModuleId> {
        self.by_path.get(&self.normalize(path)).copied()
    }

    /// Modules that import `id` directly.
    pub fn importers(&self, id: ModuleId) -> Vec<ModuleId> {
        self.modules
            .iter()
            .filter(|module| {
                module
                    .imports
                    .iter()
                    .any(|import| import.target == ImportTarget::Module(id))
            })
            .map(|module| module.id)
            .collect()
    }

    /// Modules that import `id` directly or transitively, excluding `id` itself unless it is
    /// part of a cycle. Sorted by id.
    pub fn dependants(&self, id: ModuleId) -> Vec<ModuleId> {
        let mut seen = FxHashSet::default();
        let mut queue = VecDeque::from([id]);
        while let Some(next) = queue.pop_front() {
            for importer in self.importers(next) {
                if seen.insert(importer) {
                    queue.push_back(importer);
                }
            }
        }
        let mut dependants: Vec<_> = seen.into_iter().collect();
        dependants.sort_unstable();
        dependants
    }

    /// Makes `path` absolute (against the root) and canonical if it exists.
    fn normalize(&self, path: &Path) -> PathBuf {
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.options.root.join(path)
        };
        std::fs::canonicalize(&absolute).unwrap_or(absolute)
    }

    /// Loads a module that a thread of the program starts with.
    fn load_entry(&mut self, path: &Path) -> ModuleId {
        if let Some(id) = self.by_path.get(path)
            && self.entries.contains(id)
        {
            return *id;
        }
        self.entry_paths.insert(path.to_path_buf());
        let id = self.load(path);
        self.entries.push(id);
        id
    }

    /// Loads (or reloads) `path` and everything it reaches that isn't loaded yet.
    fn load(&mut self, path: &Path) -> ModuleId {
        let first = self.load_one(path);
        let mut queue = VecDeque::from([first]);
        while let Some(id) = queue.pop_front() {
            let pending: Vec<PathBuf> = self.modules[id.index()]
                .imports
                .iter()
                .filter_map(|import| match &import.target {
                    ImportTarget::External { path: Some(path) } if self.has_source(path) => {
                        Some(path.clone())
                    }
                    _ => None,
                })
                .collect();
            for path in pending {
                let new = !self.by_path.contains_key(&path);
                let target = if new {
                    self.load_one(&path)
                } else {
                    self.by_path[&path]
                };
                for import in &mut self.modules[id.index()].imports {
                    if import.target
                        == (ImportTarget::External {
                            path: Some(path.clone()),
                        })
                    {
                        import.target = ImportTarget::Module(target);
                    }
                }
                if new {
                    queue.push_back(target);
                }
            }
        }
        first
    }

    /// Reads and scans one module, without following its imports. Imports of compilable files
    /// are left as `External { path: Some(..) }` for `load` to link up.
    fn load_one(&mut self, path: &Path) -> ModuleId {
        let mut diagnostics = Vec::new();
        let Loaded {
            source,
            source_type,
            origin,
        } = self.read(path, &mut diagnostics);
        let imports = self.scan_imports(path, &source, source_type, &mut diagnostics);
        let hash = ContentHash::of(source.as_bytes());

        let id = if let Some(&id) = self.by_path.get(path) {
            id
        } else {
            let id =
                ModuleId::new(u32::try_from(self.modules.len()).expect("fewer than 2^32 modules"));
            self.by_path.insert(path.to_path_buf(), id);
            self.modules.push(Module {
                id,
                path: path.to_path_buf(),
                source: Arc::clone(&source),
                hash,
                source_type,
                imports: Vec::new(),
                diagnostics: Vec::new(),
                origin: None,
            });
            id
        };
        let module = &mut self.modules[id.index()];
        module.source = source;
        module.hash = hash;
        module.source_type = source_type;
        module.imports = imports;
        module.diagnostics = diagnostics;
        module.origin = origin;
        id
    }

    /// Whether the graph loads the file.
    fn has_source(&self, path: &Path) -> bool {
        if self.packages.is_none() {
            return is_module_path(path);
        }
        let is_json = path.extension().is_some_and(|it| it == "json");
        is_json || has_module_extension(path)
    }

    /// The file that `specifier` means in the file at `from`.
    fn resolve(&self, from: &Path, specifier: &str, is_require: bool) -> Option<PathBuf> {
        let own = |specifier: &str| {
            let resolved = self.resolver.resolve_file(from, specifier).ok()?;
            Some(resolved.into_path_buf())
        };
        let Some(packages) = &self.packages else {
            return own(specifier);
        };
        // What a `CommonJS` file requires was resolved when it was read.
        if let Some(path) = specifier.strip_prefix(commonjs::REQUIRE) {
            let path = Path::new(path);
            return path.is_absolute().then(|| path.to_path_buf());
        }
        let path = Path::new(specifier);
        if commonjs::virtual_path(path).is_some() {
            return Some(path.to_path_buf());
        }
        if commonjs::built_in(specifier).is_some() {
            return None;
        }
        let is_path = specifier.starts_with(['.', '/']);
        if is_path && !is_in_package(from) {
            return own(specifier);
        }
        let resolver = if is_require {
            &packages.requires
        } else {
            &packages.imports
        };
        match resolver.resolve_file(from, specifier) {
            Ok(resolved) => Some(resolved.into_path_buf()),
            Err(_) if is_in_package(from) => None,
            Err(_) => own(specifier),
        }
    }

    /// The source of a module, which for some files isn't what they contain.
    fn read(&self, path: &Path, diagnostics: &mut Vec<Diagnostic>) -> Loaded {
        let source_type = source_type_of(path);
        if let Some(source) = self.overrides.get(path) {
            // What was made of a `CommonJS` file is an ES module.
            let is_made = self.packages.is_some() && source_type.is_commonjs();
            let source = match throw_later(source, source_type) {
                Cow::Owned(changed) if self.packages.is_some() => changed.into(),
                _ => Arc::clone(source),
            };
            return Loaded {
                source_type: if is_sloppy(&source) {
                    source_type.with_commonjs(true)
                } else if is_made {
                    source_type.with_module(true)
                } else {
                    source_type
                },
                source,
                origin: None,
            };
        }
        let (file, is_marked) = match commonjs::virtual_path(path) {
            Some(Virtual::Wrapped(file)) if self.packages.is_some() => (Some(file), false),
            Some(Virtual::Marked(file)) if self.packages.is_some() => (Some(file), true),
            _ => (None, false),
        };
        if let Some(Virtual::Typed(kind, file)) = commonjs::virtual_path(path)
            && let Some(packages) = &self.packages
        {
            // `require` gives the same object.
            if packages.shares_json && kind == "json" && is_json(&file) {
                return Loaded {
                    source: commonjs::same_default(&file.to_string_lossy()).into(),
                    source_type: source_type.with_module(true),
                    origin: Some((file, 0)),
                };
            }
            let content = std::fs::read(&file).unwrap_or_else(|error| {
                diagnostics.push(
                    Diagnostic::error(format!("cannot read {}: {error}", file.display()))
                        .with_code("trioxide(read)")
                        .with_file(&file),
                );
                Vec::new()
            });
            return Loaded {
                origin: Some((file, 0)),
                source: commonjs::typed(kind, &content).into(),
                source_type: source_type.with_module(true),
            };
        }
        let from = file.as_deref().unwrap_or(path);
        let source = match std::fs::read_to_string(from) {
            Ok(source) if self.packages.is_some() => {
                let source_type = source_type_of(from);
                let source = name_evals(&source, source_type);
                throw_later(&source, source_type).into_owned()
            }
            Ok(source) => source,
            Err(error) => {
                diagnostics.push(
                    Diagnostic::error(format!("cannot read {}: {error}", from.display()))
                        .with_code("trioxide(read)")
                        .with_file(from),
                );
                String::new()
            }
        };
        let (made, start) = if self.packages.is_none() {
            (None, 0)
        } else if is_marked {
            (Some(commonjs::marked(&from.to_string_lossy())), 0)
        } else {
            self.lower(from, &source, file.is_some(), diagnostics)
        };
        let source_type = match &made {
            Some(made) => source_type_of(from)
                .with_module(true)
                .with_commonjs(is_sloppy(made)),
            None => source_type,
        };
        Loaded {
            origin: made.is_some().then(|| (from.to_path_buf(), start)),
            source: made.unwrap_or(source).into(),
            source_type,
        }
    }

    /// Makes an ES module of a `CommonJS` or JSON file: the one that registers it if `is_wrapped`.
    /// Returns nothing for a file that is one already.
    fn lower(
        &self,
        path: &Path,
        source: &str,
        is_wrapped: bool,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> (Option<String>, u32) {
        let is_entry = self.entry_paths.contains(path);
        let source_type = source_type_of(path);
        let wrapped = commonjs::wrapped_path(path);
        let wrapped = wrapped.to_string_lossy();
        if is_json(path) {
            return if is_wrapped {
                (
                    Some(commonjs::wrap(&commonjs::json(source), &[], false).0),
                    0,
                )
            } else {
                (Some(commonjs::facade(&wrapped, &[], is_entry)), 0)
            };
        }
        let found = commonjs::find(
            source,
            source_type,
            is_es_module(path),
            is_entry && !is_wrapped,
        );
        let Some(found) = found else {
            if ["createRequire", "getBuiltinModule"]
                .iter()
                .any(|name| source.contains(name))
            {
                let requires = commonjs::find_created(source, source_type);
                if !requires.is_empty() {
                    let required = self.required(path, requires, diagnostics);
                    let (source, start) = commonjs::link(source, &required);
                    return (Some(source), start);
                }
            }
            return (None, 0);
        };
        if is_wrapped {
            let required = self.required(path, found.requires, diagnostics);
            let (source, start) = commonjs::wrap(source, &required, found.is_sloppy);
            return (Some(source), start);
        }
        let mut names = Vec::new();
        let mut seen = FxHashSet::from_iter([path.to_path_buf()]);
        self.add_names(path, found.names, &found.reexports, &mut seen, &mut names);
        if let Some(this) = &found.at_top {
            let required = self.required(path, found.requires, diagnostics);
            let (source, start) = commonjs::entry(source, this, &required, &names);
            return (Some(source), start);
        }
        (Some(commonjs::facade(&wrapped, &names, is_entry)), 0)
    }

    /// The names that ES modules can import from a `CommonJS` file, also those of what it exports.
    fn add_names(
        &self,
        path: &Path,
        own: Vec<String>,
        reexports: &[String],
        seen: &mut FxHashSet<PathBuf>,
        names: &mut Vec<String>,
    ) {
        for name in own {
            if name != "default" && !names.contains(&name) {
                names.push(name);
            }
        }
        for specifier in reexports {
            let Some(file) = self.resolve(path, specifier, true) else {
                continue;
            };
            if is_json(&file) || !self.has_source(&file) || !seen.insert(file.clone()) {
                continue;
            }
            let Ok(source) = std::fs::read_to_string(&file) else {
                continue;
            };
            let is_module = is_es_module(&file);
            if let Some(found) = commonjs::find(&source, source_type_of(&file), is_module, false) {
                self.add_names(&file, found.names, &found.reexports, seen, names);
            }
        }
    }

    /// What the specifiers mean that a file requires. A `require` of what isn't there throws, which
    /// programs may expect.
    fn required(
        &self,
        path: &Path,
        specifiers: Vec<String>,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Vec<(String, Required)> {
        let mut required = Vec::new();
        for specifier in specifiers {
            if let Some(name) = commonjs::built_in(&specifier) {
                let name = name.to_owned();
                required.push((specifier, Required::BuiltIn(name)));
                continue;
            }
            let file = self.resolve(path, &specifier, true);
            let Some(file) = file.filter(|file| self.has_source(file)) else {
                if !is_in_package(path) {
                    diagnostics.push(
                        Diagnostic::warning(format!(
                            "cannot resolve \"{specifier}\", so requiring it will throw"
                        ))
                        .with_code("trioxide(unresolved-import)")
                        .with_file(path),
                    );
                }
                continue;
            };
            let is_module = !is_json(&file)
                && std::fs::read_to_string(&file).is_ok_and(|source| {
                    let source_type = source_type_of(&file);
                    commonjs::find(&source, source_type, is_es_module(&file), false).is_none()
                });
            let target = if is_module {
                let source = std::fs::read_to_string(&file).unwrap_or_default();
                let marked = commonjs::needs_mark(&source, source_type_of(&file));
                let module = if marked {
                    commonjs::marked_path(&file)
                } else {
                    file.clone()
                };
                let directory = path.parent().unwrap_or(path);
                Required::Module {
                    path: module.to_string_lossy().into_owned(),
                    relative: relative_path(directory, &file),
                }
            } else {
                Required::Wrapped(commonjs::wrapped_path(&file).to_string_lossy().into_owned())
            };
            required.push((specifier, target));
        }
        required
    }

    fn scan_imports(
        &self,
        path: &Path,
        source: &str,
        source_type: SourceType,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Vec<Import> {
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, source, source_type)
            .with_options(ParseOptions {
                build_module_record: true,
                ..ParseOptions::default()
            })
            .parse();
        let record = parsed
            .module_record
            .as_ref()
            .expect("the parser was asked for the module record");

        let mut requests: Vec<(Span, String, ImportKind)> = record
            .requested_modules
            .iter()
            .flat_map(|(specifier, requests)| {
                requests
                    .iter()
                    .filter(|request| !request.is_type)
                    .map(move |request| (request.span, specifier.to_string(), ImportKind::Static))
            })
            .collect();
        requests.extend(parsed.program.body.iter().filter_map(|statement| {
            // `import x = require("m")`
            let Statement::TSImportEqualsDeclaration(it) = statement else {
                return None;
            };
            let TSModuleReference::ExternalModuleReference(reference) = &it.module_reference else {
                return None;
            };
            let specifier = reference.expression.value.as_str()?;
            (!it.import_kind.is_type()).then(|| {
                (
                    reference.expression.span,
                    specifier.to_owned(),
                    ImportKind::Static,
                )
            })
        }));
        // `ShadowRealm.prototype.importValue` takes any specifier too.
        let mut has_unknown = source.contains("ShadowRealm") && source.contains("importValue");
        for dynamic in &record.dynamic_imports {
            let text = dynamic.module_request.source_text(source);
            let unquoted = text
                .strip_prefix(['"', '\''])
                .and_then(|rest| rest.strip_suffix(['"', '\'']))
                .filter(|inner| !inner.contains(['"', '\'', '\\']));
            if let Some(specifier) = unquoted {
                requests.push((
                    dynamic.module_request,
                    specifier.to_string(),
                    ImportKind::Dynamic,
                ));
            } else {
                has_unknown = true;
            }
        }
        let has_code = source.contains("eval") || source.contains("Function(");
        if (has_unknown || has_code) && self.packages.is_some() {
            // The path is only known at run time. Those of the program's own modules that are in the
            // file's texts may be it.
            let mut paths = Paths {
                has_unknown,
                has_code,
                found: Vec::new(),
            };
            paths.visit_program(&parsed.program);
            if has_unknown {
                let mut constants = Constants::default();
                constants.visit_program(&parsed.program);
                paths.found.append(&mut constants.paths());
            }
            for (span, specifier) in paths.found {
                let is_new = requests.iter().all(|(_, other, _)| *other != specifier);
                if is_new && self.resolve(path, &specifier, false).is_some() {
                    requests.push((span, specifier, ImportKind::Dynamic));
                }
            }
        }
        requests.sort_by_key(|(span, ..)| span.start);
        requests.dedup_by_key(|(span, ..)| *span);
        let types = if self.packages.is_some() {
            import_types(&parsed.program)
        } else {
            FxHashMap::default()
        };

        requests
            .into_iter()
            .map(|(span, specifier, kind)| {
                let attribute = types.get(&span);
                let mut found = self.resolve(path, &specifier, false);
                let specifier = match attribute {
                    Some(kind) => {
                        found = found.map(|path| commonjs::typed_path(&path, kind));
                        typed_specifier(kind, &specifier)
                    }
                    None => specifier,
                };
                let target = match found {
                    Some(path) => ImportTarget::External { path: Some(path) },
                    None if specifier.starts_with('.') || specifier.starts_with('/') => {
                        diagnostics.push(
                            Diagnostic::warning(format!("cannot resolve import \"{specifier}\""))
                                .with_code("trioxide(unresolved-import)")
                                .with_file(path)
                                .with_label(span, None),
                        );
                        ImportTarget::Unresolved
                    }
                    None => ImportTarget::External { path: None },
                };
                Import {
                    specifier,
                    span,
                    kind,
                    target,
                }
            })
            .collect()
    }
}

/// The attribute `type` of the imports that have one, by where their specifiers are.
fn import_types(program: &Program<'_>) -> FxHashMap<Span, &'static str> {
    let imports = program.body.iter().filter_map(|statement| {
        let (source, attributes) = match statement {
            Statement::ImportDeclaration(it) => (&it.source, &it.with_clause),
            Statement::ExportAllDeclaration(it) => (&it.source, &it.with_clause),
            Statement::ExportFromDeclaration(it) => (&it.source, &it.with_clause),
            _ => return None,
        };
        let mut attributes = attributes.as_ref()?.with_entries.iter();
        let kind = attributes.find(|it| it.key.as_js_str().as_str() == Some("type"))?;
        let kind = IMPORT_TYPES
            .into_iter()
            .find(|known| *known == kind.value.value.as_str().unwrap_or_default())?;
        Some((source.span, kind))
    });
    let mut calls = ImportCalls(imports.collect());
    calls.visit_program(program);
    calls.0
}

struct ImportCalls(FxHashMap<Span, &'static str>);

impl<'a> Visit<'a> for ImportCalls {
    fn visit_import_expression(&mut self, it: &ImportExpression<'a>) {
        if let Expression::StringLiteral(specifier) = &it.source
            && let Some(kind) = import_call_type(it, specifier.value.as_str().unwrap_or_default())
        {
            self.0.insert(specifier.span, kind);
        }
        walk::walk_import_expression(self, it);
    }
}

/// Finds the relative paths in a file's texts that may be loaded at run time.
struct Paths {
    /// Whether some `import()` has a specifier that isn't a constant, which any text may be.
    has_unknown: bool,
    /// Whether texts may be run as code, where they may have an `import()`.
    has_code: bool,
    found: Vec<(Span, String)>,
}

impl Paths {
    fn add(&mut self, span: Span, text: Option<&str>) {
        let Some(text) = text else {
            return;
        };
        let is_path = |text: &str| text.starts_with("./") || text.starts_with("../");
        if self.has_unknown && is_path(text) {
            self.found.push((span, text.to_owned()));
        }
        if !self.has_code {
            return;
        }
        for (place, _) in text.match_indices("import(") {
            let argument = text[place + "import(".len()..].trim_start();
            let quote = argument.chars().next().filter(|it| "'\"`".contains(*it));
            let path = quote.and_then(|quote| argument[1..].split_once(quote));
            if let Some((path, _)) = path.filter(|(path, _)| is_path(path)) {
                // Each needs a span of its own.
                let start = span.start + u32::try_from(place).unwrap_or(0);
                let span = Span::new(start.min(span.end), span.end);
                self.found.push((span, path.to_owned()));
            }
        }
    }
}

impl<'a> Visit<'a> for Paths {
    fn visit_string_literal(&mut self, it: &StringLiteral<'a>) {
        self.add(it.span, it.value.as_str());
    }

    fn visit_template_element(&mut self, it: &TemplateElement<'a>) {
        let text = it.value.cooked.as_ref();
        self.add(it.span, text.and_then(|text| text.as_str()));
    }
}

/// How many texts an expression may have here.
const TEXTS: usize = 64;

/// A part of a text.
enum Piece {
    Text(String),
    /// The name of a variable.
    Variable(String),
}

/// Finds the paths that a file puts together from constants for an `import()`.
#[derive(Default)]
struct Constants {
    /// The texts that variables start as, by name.
    texts: FxHashMap<String, Vec<String>>,
    /// What each `import()` loads.
    imports: Vec<(Span, Vec<Piece>)>,
}

impl Constants {
    fn paths(self) -> Vec<(Span, String)> {
        let mut found = Vec::new();
        for (span, pieces) in &self.imports {
            let mut texts = vec![String::new()];
            for piece in pieces {
                let next = match piece {
                    Piece::Text(text) => std::slice::from_ref(text),
                    Piece::Variable(name) => self.texts.get(name).map_or(&[][..], |it| it),
                };
                let whole = texts.iter();
                let whole = whole.flat_map(|text| next.iter().map(move |it| format!("{text}{it}")));
                texts = whole.take(TEXTS).collect();
            }
            texts.retain(|it| it.starts_with("./") || it.starts_with("../"));
            // Each needs a span of its own.
            found.extend((0..).zip(texts).map(|(index, text)| {
                let start = (span.start + index).min(span.end);
                (Span::new(start, span.end), text)
            }));
        }
        found
    }
}

/// Adds the parts of a text. Returns whether they are all known.
fn pieces(it: &Expression<'_>, out: &mut Vec<Piece>) -> bool {
    match it.without_parentheses() {
        Expression::StringLiteral(it) => {
            let text = it.value.as_str();
            out.extend(text.map(|it| Piece::Text(it.to_owned())));
            text.is_some()
        }
        Expression::Identifier(it) => {
            out.push(Piece::Variable(it.name.to_string()));
            true
        }
        Expression::BinaryExpression(it) if it.operator == BinaryOperator::Addition => {
            pieces(&it.left, out) && pieces(&it.right, out)
        }
        Expression::AssignmentExpression(it) if it.operator == AssignmentOperator::Addition => {
            let AssignmentTarget::AssignmentTargetIdentifier(target) = &it.left else {
                return false;
            };
            out.push(Piece::Variable(target.name.to_string()));
            pieces(&it.right, out)
        }
        Expression::TemplateLiteral(it) => {
            let mut expressions = it.expressions.iter();
            it.quasis.iter().all(|quasi| {
                let text = quasi.value.cooked.as_ref().and_then(|it| it.as_str());
                out.extend(text.map(|it| Piece::Text(it.to_owned())));
                text.is_some() && expressions.next().is_none_or(|it| pieces(it, out))
            })
        }
        _ => false,
    }
}

impl<'a> Visit<'a> for Constants {
    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let Some(id) = it.id.get_binding_identifier()
            && let Some(Expression::StringLiteral(text)) = &it.init
            && let Some(text) = text.value.as_str()
        {
            let texts = self.texts.entry(id.name.to_string()).or_default();
            texts.push(text.to_owned());
        }
        walk::walk_variable_declarator(self, it);
    }

    fn visit_import_expression(&mut self, it: &ImportExpression<'a>) {
        let mut found = Vec::new();
        if pieces(&it.source, &mut found) && found.len() > 1 {
            self.imports.push((it.source.span(), found));
        }
        walk::walk_import_expression(self, it);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_paths() {
        assert!(is_module_path(Path::new("/a/b.ts")));
        assert!(is_module_path(Path::new("/a/b.tsx")));
        assert!(is_module_path(Path::new("/a/b.mjs")));
        assert!(!is_module_path(Path::new("/a/b.d.ts")));
        assert!(!is_module_path(Path::new("/a/b.json")));
        assert!(!is_module_path(Path::new("/a/node_modules/x/index.js")));
    }
}
