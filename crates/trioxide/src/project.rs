use rustc_hash::{FxHashMap, FxHashSet};
use std::path::{Path, PathBuf};

use trioxide_analysis::{Analysis, AnalysisOptions, Facts};
use trioxide_common::{
    Diagnostic, ModuleId,
    log::ModuleLog,
    sloppy::{is_script, is_sloppy},
};
use trioxide_js::{EmitOptions, PassOptions, transform_options};
use trioxide_native::{NativeProgram, Runtime};
use trioxide_partition::{
    FileOverride, Partition, PartitionMode, PartitionOptions, Partitioner, Placement, SourceModule,
};
use trioxide_project::{
    CompilerSettings, ContentCache, ContentHash, GraphOptions, ImportTarget, ModuleGraph,
    find_tsconfig, source_type_of,
};
use trioxide_svelte::SvelteProgram;
use trioxide_translate::Target;
use trioxide_types::{SourceText, TypeOracle, default_oracle};
use trioxide_wasm::{IslandBuilder, IslandSource};

use crate::{
    BuildOutput, Environment, Error, ExplainQuery, GlueMode, Invalidation, Mode, ModuleOutput,
    Options, OverrideTarget, Report, Result, ServerThreads, World,
    analysis::{self, FactRefresher, analysis_inputs},
    called_and_passed, called_functions, complete, declared_names, function_texts, function_values,
    generics, given_generators, groups, helpers, islands, iterated, iterator_methods, json_types,
    mixins, named_keys, omitted, one_or_many,
    originals::Originals,
    own_iterators, own_prototypes,
    pipeline::{ModuleCompiler, ModuleSource},
    plainer,
    report::ModuleReport,
};

/// A TypeScript project being compiled: the module graph plus every cache (PLAN D8).
///
/// The core is whole-program: [`build`](Self::build) loads the graph from entry points, asks
/// the type oracle about every module, analyses, partitions and emits. Per-file consumers
/// (the Vite plugin's `transform` hook) call [`transform`](Self::transform), which serves
/// cached results and compiles modules it hasn't seen on demand. [`update`](Self::update)
/// feeds edits in.
///
/// Outputs are cached by content hash (module source combined with the options), so repeated
/// transforms of unchanged modules are free.
pub struct Project {
    root: PathBuf,
    options: Options,
    settings: CompilerSettings,
    graph: ModuleGraph,
    oracle: Box<dyn TypeOracle>,
    analysis: Analysis,
    compiler: ModuleCompiler,
    /// How modules are stripped before they are compiled to Rust.
    native_transform: oxc_transformer::TransformOptions,
    /// What programs are compiled to Rust for.
    native_target: Target,
    options_hash: ContentHash,
    outputs: ContentCache<ModuleOutput>,
    logs: Vec<ModuleLog>,
    built_from_entries: bool,
    /// Whether the analysis has run (else every fact is unknown, which is safe).
    analysed: bool,
    /// Whether the facts may not match the graph: a source changed, an entry was added, or
    /// they were computed from other text. The next [`transform`](Self::transform)
    /// re-analyses first.
    stale: bool,
    diagnostics: Vec<Diagnostic>,
    debug_islands: Vec<IslandSource>,
    island_builder: Option<Box<dyn IslandBuilder>>,
    /// Fact refreshes during compilation, and the time they took.
    refreshes: (usize, std::time::Duration),
    /// Modules whose last compile dropped exports no module used: an edit elsewhere may start
    /// using one, so [`update`](Self::update) invalidates them too.
    unexported: FxHashSet<ModuleId>,
    partition: Partition,
    /// Islands from the partition that built: calls to their exports go to their glue.
    links: Vec<islands::IslandLink>,
}

/// How often the passes run over a program before it is compiled to Rust.
const NATIVE_ROUNDS: usize = 3;

/// The file name of the module that starts a program whose target calls it.
const START_MODULE: &str = ".trioxide-start.mjs";

impl std::fmt::Debug for Project {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Project")
            .field("root", &self.root)
            .field("graph", &self.graph)
            .finish_non_exhaustive()
    }
}

impl Project {
    /// Creates a project rooted at `root` (relative paths are resolved against it; a relative
    /// `root` against the working directory). The root need not exist, e.g. when only
    /// in-memory sources are transformed.
    ///
    /// Reads the tsconfig (`options.tsconfig`, else the nearest `tsconfig.json` at or above
    /// `root`). Nothing else is loaded until [`build`](Self::build) or
    /// [`transform`](Self::transform).
    pub fn new(root: PathBuf, options: Options) -> Result<Self> {
        let root = if root.is_absolute() {
            root
        } else {
            let cwd = std::env::current_dir().map_err(|source| Error::Io {
                path: root.clone(),
                source,
            })?;
            cwd.join(root)
        };
        let root = std::fs::canonicalize(&root).unwrap_or(root);
        let tsconfig = match &options.tsconfig {
            Some(path) => Some(root.join(path)),
            None => find_tsconfig(&root),
        };
        let mut settings = match &tsconfig {
            Some(path) => CompilerSettings::load(path)?,
            None => CompilerSettings::without_tsconfig(),
        };
        if let Some(target) = &options.target {
            settings.target = Some(target.to_ascii_lowercase());
        }

        let (transform, warnings) = transform_options(&settings);
        // Rust doesn't need new syntax lowered to old.
        let (native_transform, _) = transform_options(&CompilerSettings {
            target: None,
            ..settings.clone()
        });
        let compiler = ModuleCompiler {
            emit: EmitOptions {
                transform,
                source_map: options.sourcemap,
            },
            passes: PassOptions {
                enabled: options.passes.clone(),
                trust_types: options.trust_types,
                is_native: false,
            },
        };
        let options_hash = ContentHash::of(
            serde_json::to_string(&(&options, &settings))
                .expect("options serialise")
                .as_bytes(),
        );
        let analysis = Analysis::empty(AnalysisOptions {
            trust_types: options.trust_types,
            ..AnalysisOptions::default()
        });
        let graph = ModuleGraph::new(GraphOptions {
            root: root.clone(),
            tsconfig,
        });
        Ok(Self {
            root,
            options,
            settings,
            graph,
            oracle: default_oracle(),
            analysis,
            compiler,
            native_transform,
            native_target: Target::default(),
            options_hash,
            outputs: ContentCache::default(),
            logs: Vec::new(),
            built_from_entries: false,
            analysed: false,
            stale: false,
            diagnostics: warnings,
            debug_islands: Vec::new(),
            island_builder: None,
            refreshes: (0, std::time::Duration::ZERO),
            unexported: FxHashSet::default(),
            partition: Partition::default(),
            links: Vec::new(),
        })
    }

    /// The canonical project root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The options the project was created with.
    pub fn options(&self) -> &Options {
        &self.options
    }

    /// The tsconfig settings in effect.
    pub fn compiler_settings(&self) -> &CompilerSettings {
        &self.settings
    }

    /// The module graph.
    pub fn graph(&self) -> &ModuleGraph {
        &self.graph
    }

    /// Compiles the whole program reachable from `entries` (PLAN §2 steps 1–8).
    ///
    /// Fails only if an entry can't be read; per-module problems are diagnostics on the
    /// outputs.
    pub fn build(&mut self, entries: &[PathBuf]) -> Result<BuildOutput> {
        self.graph.add_entries(entries)?;
        self.built_from_entries = true;
        self.analyse();

        // Islands first: modules only call the islands that built.
        let islands = self.build_islands();
        let mut modules = Vec::with_capacity(self.graph.modules().len());
        for index in 0..self.graph.modules().len() {
            let id = ModuleId::new(u32::try_from(index).expect("module count fits u32"));
            modules.push(self.compile(id));
        }
        Ok(BuildOutput {
            modules,
            islands,
            report: self.report(),
        })
    }

    /// Everything [`build`](Self::build) decides about the program reachable from `entries`,
    /// without building islands: analysis, partitioning and the JS passes, whose decision log
    /// [`explain`](Self::explain) then reports (`trioxide explain`). Fails only if an entry
    /// can't be read.
    pub fn plan(&mut self, entries: &[PathBuf]) -> Result<Report> {
        self.graph.add_entries(entries)?;
        self.built_from_entries = true;
        self.analyse();
        // Without a toolchain a build would run every island as JS; say so now.
        if !self.island_sources().is_empty() {
            let toolchain = trioxide_wasm::toolchain::Toolchain::detect();
            if !toolchain.can_build_islands() {
                let missing: Vec<&str> = toolchain.missing().iter().map(|m| m.what).collect();
                let ids: Vec<_> = self
                    .partition
                    .islands
                    .iter()
                    .map(|p| p.id.clone())
                    .collect();
                self.fall_back_to_js(
                    &ids,
                    &format!(
                        "a build would run it as JS: {} is missing (`trioxide check-toolchain`)",
                        missing.join(" and ")
                    ),
                );
            }
        }
        for index in 0..self.graph.modules().len() {
            let id = ModuleId::new(u32::try_from(index).expect("module count fits u32"));
            self.compile(id);
        }
        Ok(self.report())
    }

    /// Records in the decision log that the islands `ids` run as JS, and why.
    fn fall_back_to_js(&mut self, ids: &[trioxide_wasm::IslandId], why: &str) {
        for (_, decision) in &mut self.partition.decisions {
            if decision.target == trioxide_common::log::Target::Wasm
                && decision
                    .island
                    .as_ref()
                    .is_some_and(|island| ids.iter().any(|id| id.0 == *island))
            {
                decision.target = trioxide_common::log::Target::Js;
                decision.reason = format!("{}, but {why}", decision.reason);
            }
        }
    }

    /// Adds an island to every following [`build`](Self::build), as if the partitioner had
    /// chosen it: a debug and test hook for hand-written islands. Its glue is not wired into
    /// any module; callers import it themselves.
    pub fn add_debug_island(&mut self, island: IslandSource) {
        self.debug_islands.push(island);
    }

    /// Replaces the island builder. By default islands are built with cargo, cached in
    /// [`Options::cache_dir`](crate::Options::cache_dir).
    pub fn set_island_builder(&mut self, builder: Box<dyn IslandBuilder>) {
        self.island_builder = Some(builder);
    }

    /// The Rust sources of the islands a [`build`](Self::build) of `entries` would compile,
    /// without compiling them (`--emit=rust`). Fails only if an entry can't be read.
    pub fn rust_islands(&mut self, entries: &[PathBuf]) -> Result<Vec<IslandSource>> {
        self.graph.add_entries(entries)?;
        self.built_from_entries = true;
        self.analyse();
        Ok(self.island_sources())
    }

    /// Sets what [`native_program`](Self::native_program) compiles for. By default that is a binary
    /// for this machine.
    ///
    /// The [environment](crate::Options::environment) stays what the options say, so a caller
    /// may want to set [the target's](Target::environment).
    pub fn set_native_target(&mut self, target: Target) {
        self.native_target = target;
    }

    /// Compiles the program `entry` starts to Rust, without building it (experimental).
    ///
    /// `node:http` servers that keep to the subset of [`trioxide_native`] become typed Rust.
    /// Everything else goes through [`trioxide_translate`], which compiles the whole language;
    /// [`NativeProgram::untyped_because`] then says what kept a server out of the subset.
    /// Unlike everywhere else a construct that can't be compiled is an error in the inner
    /// result: there is no JS to fall back to.
    pub fn native_program(
        &mut self,
        entry: &Path,
    ) -> Result<std::result::Result<NativeProgram, Vec<Diagnostic>>> {
        self.graph.include_packages();
        if !self.options.environment.has_node_modules() {
            self.graph.leave_out_require();
        }
        let original = |graph: &ModuleGraph, diagnostics: Vec<Diagnostic>| {
            let diagnostics = diagnostics.into_iter();
            diagnostics.map(|it| graph.original(it)).collect()
        };
        Ok(match self.compile_native(entry)? {
            Ok(mut program) => {
                program.warnings = original(&self.graph, program.warnings);
                Ok(program)
            }
            Err(errors) => Err(original(&self.graph, errors)),
        })
    }

    fn compile_native(
        &mut self,
        entry: &Path,
    ) -> Result<std::result::Result<NativeProgram, Vec<Diagnostic>>> {
        let entry = self.start_module(entry)?;
        let entry = self.graph.add_entries(&[entry])?[0];
        self.graph.leave_out_unreached();
        let (workers, warnings) = self.graph.add_workers();
        if !workers.is_empty() {
            self.graph.leave_out_unreached();
        }
        let is_server = self.graph.modules().iter().any(|module| {
            module
                .imports
                .iter()
                .any(|import| matches!(&*import.specifier, "node:http" | "http"))
        });
        // The subset doesn't look at the environment, so only what keeps to that can use it.
        let fits_environment = || {
            self.options.environment == Environment::default()
                || self
                    .graph_errors()
                    .and_then(|()| {
                        self.translate(
                            entry,
                            &workers,
                            None,
                            &FxHashMap::default(),
                            &FxHashSet::default(),
                        )
                    })
                    .is_ok_and(|program| program.warnings.is_empty())
        };
        let is_binary = self.native_target == Target::Native;
        let untyped_because = if is_server && is_binary && fits_environment() {
            match self.typed_server(entry) {
                Ok(program) => return Ok(Ok(program)),
                Err(reasons) => reasons,
            }
        } else {
            Vec::new()
        };
        Ok(self.translated_program(entry, &workers).map(|program| {
            // What can't be found but is only required.
            let modules = self.graph.modules().iter();
            let missing = modules.flat_map(|module| module.diagnostics.iter().cloned());
            let warnings = warnings.into_iter().chain(missing);
            NativeProgram {
                untyped_because,
                warnings: warnings.chain(program.warnings).collect(),
                ..program
            }
        }))
    }

    /// The module that starts the program: `entry`, or one that isn't on disk and gives `entry` to
    /// what calls it. That one is part of the graph so that the analysis sees it.
    fn start_module(&mut self, entry: &Path) -> Result<PathBuf> {
        let path = self.root.join(entry);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let Some(source) = self.native_target.entry(&format!("./{name}")) else {
            return Ok(entry.to_path_buf());
        };
        if !path.is_file() {
            // The error for a missing entry, not for a missing import.
            self.graph.add_entries(std::slice::from_ref(&path))?;
        }
        let start = path.with_file_name(START_MODULE);
        self.graph.set_source(&start, Some(source));
        Ok(start)
    }

    /// Compiles a `node:http` server with its types, if it keeps to the subset that allows.
    fn typed_server(
        &mut self,
        entry: ModuleId,
    ) -> std::result::Result<NativeProgram, Vec<Diagnostic>> {
        self.analyse_trusted()?;
        let imports = self.module_imports();
        let module_ids = targets(&imports);
        let modules = self.source_modules(&module_ids);
        trioxide_native::compile(&trioxide_native::Input {
            modules: &modules,
            entry,
            imports: &imports[entry.index()],
            facts: &self.analysis.facts,
            server_threads: self.options.server_threads.map(ServerThreads::count),
        })
    }

    /// Optimises the graph's modules and translates them to Rust.
    fn translated_program(
        &mut self,
        entry: ModuleId,
        workers: &[ModuleId],
    ) -> std::result::Result<NativeProgram, Vec<Diagnostic>> {
        // Errors have to point at the program as it was written.
        let mut warnings = Vec::new();
        let (unchanged, none) = (FxHashMap::default(), FxHashSet::default());
        let program = loop {
            let result = self.graph_errors();
            match result.and_then(|()| self.translate(entry, workers, None, &unchanged, &none)) {
                Ok(program) => break program,
                Err(errors) => {
                    let errors: Vec<_> = errors.into_iter().filter(Diagnostic::is_error).collect();
                    let roots = [&[entry], workers].concat();
                    let can_fail_later = !errors.iter().any(trioxide_translate::is_unsupported);
                    let found = can_fail_later
                        .then(|| self.graph.fail_later(&roots, &errors))
                        .flatten();
                    let Some(found) = found else {
                        return Err(errors);
                    };
                    warnings.extend(found);
                }
            }
        };
        let program = trioxide_translate::Program {
            warnings: warnings.iter().cloned().chain(program.warnings).collect(),
            ..program
        };
        if program.has_commonjs {
            // The passes print JS, where this syntax is CommonJS itself: calls of `require` and
            // assignments to `module.exports`.
            return Ok(ecma_program(program));
        }
        let has_texts = program
            .features
            .iter()
            .any(|it| matches!(*it, "source" | "interpret"));
        let texts = has_texts.then(|| function_texts::of(self.graph.modules()));
        let texts = texts.unwrap_or_default();
        let generics = generics::names(self.graph.modules());
        let optimised = self
            .optimised_for_native(entry, workers, has_texts)
            .and_then(|(project, entry, workers)| {
                let facts = &project.analysis.facts;
                project
                    .translate(entry, &workers, Some(facts), &texts, &generics)
                    .ok()
            });
        debug_assert!(
            optimised.is_some(),
            "passes only write what can be compiled"
        );
        let optimised = optimised.map(|program| trioxide_translate::Program {
            warnings: warnings.into_iter().chain(program.warnings).collect(),
            ..program
        });
        let shared = program.shared.clone();
        Ok(NativeProgram {
            shared,
            ..ecma_program(optimised.unwrap_or(program))
        })
    }

    /// The program after the JS passes: a project of its own, its entry, and the modules that
    /// workers run.
    ///
    /// No JIT compiler comes after this, so inlining and scalar replacement are on: they keep
    /// objects off the heap. What one round inlines shows the next that more objects don't
    /// escape.
    fn optimised_for_native(
        &self,
        entry: ModuleId,
        workers: &[ModuleId],
        has_texts: bool,
    ) -> Option<(Self, ModuleId, Vec<ModuleId>)> {
        let mut passes = self.options.passes.clone();
        for pass in ["inline-fn", "scalar"] {
            passes.entry(pass.to_owned()).or_insert(true);
        }
        let mut project = Self::new(
            self.root.clone(),
            Options {
                mode: Mode::JsOnly,
                world: Some(World::App),
                target: Some("esnext".to_owned()),
                sourcemap: false,
                check: false,
                passes,
                wasm: crate::WasmOptions {
                    enabled: false,
                    ..self.options.wasm.clone()
                },
                ..self.options.clone()
            },
        )
        .ok()?;
        // Overriding the target can't change how the program's own settings read.
        project.compiler.emit.transform = self.native_transform.clone();
        project.native_transform = self.native_transform.clone();
        project.native_target = self.native_target;
        project.compiler.passes.is_native = true;
        project.graph.include_packages();
        if !self.options.environment.has_node_modules() {
            project.graph.leave_out_require();
        }
        for module in self.graph.modules() {
            project
                .graph
                .set_source(&module.path, Some(module.source.to_string()));
        }
        let paths: Vec<PathBuf> = std::iter::once(&entry)
            .chain(workers)
            .map(|id| self.graph.module(*id).path.clone())
            .collect();
        let mut workers = project.graph.add_entries(&paths).ok()?;
        let entry = workers.remove(0);
        project.built_from_entries = true;
        let objects = own_prototypes::declare(project.graph.modules());
        project.replace_sources(objects);
        let classes = mixins::declare(project.graph.modules());
        project.replace_sources(classes);
        let functions = groups::declare(project.graph.modules());
        project.replace_sources(functions);
        let loops = iterated::declare(project.graph.modules());
        project.replace_sources(loops);
        let parts = plainer::declare_parts(project.graph.modules());
        project.replace_sources(parts);
        let copies = omitted::declare(project.graph.modules());
        project.replace_sources(copies);
        named_keys::split(&mut project.graph, named_keys::For::Lists);
        function_values::declare(&mut project.graph);
        project.analyse();
        let has_types = project.describe_types();
        let has_helpers = project.copy_helpers();
        if project.name_keys() || has_helpers || has_types {
            project.analyse();
        }
        for round in 0..NATIVE_ROUNDS {
            if round > 0 {
                project.analyse();
            }
            let outputs: Vec<ModuleOutput> = (0..project.graph.modules().len())
                // Scripts run at the global object level; sloppy CommonJS modules run strict-safe
                // subsets of the passes.
                .filter_map(|index| {
                    if is_script(&project.graph.modules()[index].source) {
                        return None;
                    }
                    let id = ModuleId::new(u32::try_from(index).expect("module count fits u32"));
                    Some(project.compile(id))
                })
                .collect();
            let mut changed = false;
            for output in outputs {
                if output.has_errors() {
                    return None;
                }
                let id = project.graph.get(&output.path);
                if id.is_some_and(|id| {
                    let old = &project.graph.module(id).source;
                    if is_sloppy(old) && !is_sloppy(&output.code) {
                        return false;
                    }
                    **old != *output.code
                }) {
                    changed = true;
                    project.graph.set_source(&output.path, Some(output.code));
                }
            }
            if !changed {
                if project.name_functions(has_texts) {
                    project.analyse();
                }
                return Some((project, entry, workers));
            }
        }
        project.name_functions(has_texts);
        // The translation needs facts about the last round's output.
        project.analyse();
        Some((project, entry, workers))
    }

    /// Has functions be constants of which the translator knows all calls. Returns whether there
    /// are any. Those with other code than the program's have to stay if it reads their text.
    fn name_functions(&mut self, has_texts: bool) -> bool {
        let named = called_functions::declare(self.graph.modules());
        let has_named = self.replace_sources(named);
        if has_texts {
            return has_named;
        }
        let given = given_generators::declare(self.graph.modules());
        let has_given = self.replace_sources(given);
        let split = called_and_passed::declare(self.graph.modules());
        self.replace_sources(split) || has_given || has_named
    }

    /// Gives the modules at some places other sources. Returns whether there are any.
    fn replace_sources(&mut self, sources: Vec<(usize, String)>) -> bool {
        let modules = self.graph.modules();
        let sources = sources.into_iter();
        let sources: Vec<_> = sources
            .map(|(place, source)| (modules[place].path.clone(), source))
            .collect();
        let has_any = !sources.is_empty();
        for (path, source) in sources {
            self.graph.set_source(&path, Some(source));
        }
        has_any
    }

    /// Copies functions for the names of properties that they get. Returns whether there are any.
    fn name_keys(&mut self) -> bool {
        named_keys::split(&mut self.graph, named_keys::For::Keys)
    }

    /// Copies small functions into the modules that call them. Returns whether there are any.
    fn copy_helpers(&mut self) -> bool {
        let copied = helpers::copy(self.graph.modules());
        self.replace_sources(copied)
    }

    /// Writes the types of variables, and those that calls of `JSON.parse` are declared to return,
    /// into their modules. Returns whether there are any.
    fn describe_types(&mut self) -> bool {
        // Otherwise a declaration doesn't say what can be `null`.
        if !self.settings.strict_null_checks {
            return false;
        }
        let ends = complete::declare(&mut *self.oracle, self.graph.modules());
        if self.replace_sources(ends) {
            self.analyse();
        }
        let generators = own_iterators::declare(&mut *self.oracle, self.graph.modules());
        if self.replace_sources(generators) {
            self.analyse();
        }
        let empties = plainer::declare_empties(&mut *self.oracle, self.graph.modules());
        if self.replace_sources(empties) {
            self.analyse();
        }
        let numbered = plainer::declare_numbered(&mut *self.oracle, self.graph.modules());
        if self.replace_sources(numbered) {
            self.analyse();
        }
        let same = plainer::declare_comparisons(&mut *self.oracle, self.graph.modules());
        if self.replace_sources(same) {
            self.analyse();
        }
        let split = one_or_many::split(&mut *self.oracle, self.graph.modules());
        let mut has_any = self.replace_sources(split);
        if has_any {
            self.analyse();
        }
        // Those copies say which iterators are of lists.
        let loops = iterator_methods::declare(&mut *self.oracle, self.graph.modules());
        if self.replace_sources(loops) {
            self.analyse();
        }
        for index in 0..2 {
            // The first step changes where they are.
            let oracle = &mut *self.oracle;
            let modules = self.graph.modules();
            let classes = (index == 1).then(|| declared_names::Classes::of(oracle, modules));
            let modules = self.graph.modules().iter();
            let described: Vec<_> = modules
                .filter_map(|it| {
                    let (id, source, source_type) = (it.id, &it.source, it.source_type);
                    let source = match &classes {
                        None => json_types::describe_parsed(oracle, id, source, source_type)?,
                        Some(classes) => declared_names::describe_variables(
                            oracle,
                            classes,
                            id,
                            source,
                            source_type,
                            &self.analysis.facts,
                        )?,
                    };
                    Some((it.path.clone(), source))
                })
                .collect();
            let is_changed = !described.is_empty();
            for (path, source) in described {
                self.graph.set_source(&path, Some(source));
            }
            has_any |= is_changed;
            if is_changed && index == 0 {
                self.analyse();
            }
        }
        if let Some((mut originals, classes)) = Originals::of(self.graph.modules(), &self.root) {
            let modules = self.graph.modules().iter();
            let described: Vec<_> = modules
                .filter_map(|it| {
                    let source = declared_names::describe_bundled(
                        &mut originals,
                        &classes,
                        it.id,
                        &it.source,
                        it.source_type,
                        &self.analysis.facts,
                    )?;
                    Some((it.path.clone(), source))
                })
                .collect();
            for (path, source) in described {
                self.graph.set_source(&path, Some(source));
                has_any = true;
            }
        }
        has_any
    }

    /// Translates the graph's modules to Rust. `facts` are what an analysis of the graph as it
    /// is now found.
    fn translate(
        &self,
        entry: ModuleId,
        workers: &[ModuleId],
        facts: Option<&Facts>,
        texts: &FxHashMap<String, String>,
        generics: &FxHashSet<String>,
    ) -> std::result::Result<trioxide_translate::Program, Vec<Diagnostic>> {
        let imports = self.module_imports();
        let modules: Vec<trioxide_translate::SourceModule<'_>> = self
            .graph
            .modules()
            .iter()
            .zip(&imports)
            .map(|(module, imports)| trioxide_translate::SourceModule {
                id: module.id,
                path: &module.path,
                source: &module.source,
                source_type: module.source_type,
                imports,
            })
            .collect();
        trioxide_translate::translate(&trioxide_translate::Input {
            modules: &modules,
            entry,
            workers,
            transform: &self.native_transform,
            facts,
            texts,
            generics,
            environment: &self.options.environment,
            server_threads: self.options.server_threads.map(ServerThreads::count),
            target: self.native_target,
        })
    }

    /// The errors in the graph's modules, if there are any.
    fn graph_errors(&self) -> std::result::Result<(), Vec<Diagnostic>> {
        let errors: Vec<Diagnostic> = self
            .graph
            .modules()
            .iter()
            .flat_map(|module| &module.diagnostics)
            .filter(|diagnostic| diagnostic.is_error())
            .cloned()
            .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Analyses the program for [`native_program`](Self::native_program) and
    /// [`svelte_program`](Self::svelte_program), or returns the errors in its modules.
    fn analyse_trusted(&mut self) -> std::result::Result<(), Vec<Diagnostic>> {
        self.built_from_entries = true;
        // Sound here: the generated code checks every argument it passes to a numeric function
        // against the parameter's type, and no other code of the program can call one.
        let trust_types = std::mem::replace(&mut self.options.trust_types, true);
        self.analyse();
        self.options.trust_types = trust_types;
        self.stale = true;
        self.graph_errors()
    }

    /// Every module of the graph, given the modules each imports.
    fn source_modules<'s>(&'s self, imports: &'s [Vec<ModuleId>]) -> Vec<SourceModule<'s>> {
        self.graph
            .modules()
            .iter()
            .zip(imports)
            .map(|(module, imports)| SourceModule {
                id: module.id,
                path: &module.path,
                source: &module.source,
                source_type: module.source_type,
                imports,
            })
            .collect()
    }

    /// Compiles the SvelteKit app in the project's root to a Rust program for WASM, without
    /// building it (experimental, [`trioxide_svelte`]). As with
    /// [`native_program`](Self::native_program), what it can't compile is an error in the
    /// inner result. It runs `node` with the app's own Svelte to parse the components.
    pub fn svelte_program(
        &mut self,
    ) -> Result<std::result::Result<SvelteProgram, Vec<Diagnostic>>> {
        let app = trioxide_svelte::app::read(&self.root).map_err(|message| Error::Io {
            path: self.root.clone(),
            source: std::io::Error::other(message),
        })?;
        self.graph.add_entries(&app.modules)?;
        if let Err(errors) = self.analyse_trusted() {
            return Ok(Err(errors));
        }
        let imports = self.module_imports();
        let module_ids = targets(&imports);
        let modules = self.source_modules(&module_ids);
        Ok(trioxide_svelte::compile(&trioxide_svelte::Input {
            app: &app,
            modules: &modules,
            imports: &imports,
            facts: &self.analysis.facts,
        }))
    }

    /// Builds a [`svelte_program`](Self::svelte_program) with cargo, in
    /// [`Options::cache_dir`](crate::Options::cache_dir), and writes the site to `out`.
    pub fn build_svelte(&self, program: &SvelteProgram, out: &Path) -> Result<()> {
        let options = trioxide_svelte::BuildOptions {
            staging_dir: islands::cache_dir(&self.root, &self.options).join("svelte"),
            island_runtime: self.island_runtime_dir()?,
            root: self.root.clone(),
        };
        trioxide_svelte::build(program, &options, out).map_err(|error| Error::Io {
            path: out.to_path_buf(),
            source: std::io::Error::other(error.to_string()),
        })
    }

    /// Builds a [`native_program`](Self::native_program) with cargo, in
    /// [`Options::cache_dir`](crate::Options::cache_dir), and writes the binary to `out`.
    ///
    /// `training` is a shell command that runs the program, whose path is in `TRIOXIDE_PROGRAM`,
    /// the way it will be used. The program is then built twice, the second time for what ran.
    pub fn build_native(
        &self,
        program: &NativeProgram,
        training: Option<&str>,
        out: &Path,
    ) -> Result<()> {
        let options = trioxide_native::BuildOptions {
            staging_dir: islands::cache_dir(&self.root, &self.options).join("native"),
            island_runtime: self.island_runtime_dir()?,
            training: training.map(str::to_owned),
        };
        trioxide_native::build(program, &options, out).map_err(|error| Error::Io {
            path: out.to_path_buf(),
            source: std::io::Error::other(error.to_string()),
        })
    }

    /// Writes a [`native_program`](Self::native_program) for [`Target::Workers`] as a `workers-rs`
    /// project to the directory `out`, which has to be new, empty or an earlier such project.
    pub fn write_worker(&self, program: &NativeProgram, out: &Path) -> Result<()> {
        let name = self.root.file_name().unwrap_or_default().to_string_lossy();
        trioxide_native::write_worker(program, &name, &self.island_runtime_dir()?, out).map_err(
            |error| Error::Io {
                path: out.to_path_buf(),
                source: std::io::Error::other(error.to_string()),
            },
        )
    }

    /// Each module's import specifiers, with the graph modules they resolve to.
    fn module_imports(&self) -> Vec<Vec<(String, Option<ModuleId>)>> {
        self.graph
            .modules()
            .iter()
            .map(|module| {
                module
                    .imports
                    .iter()
                    .map(|import| {
                        let target = match import.target {
                            ImportTarget::Module(id) => Some(id),
                            _ => None,
                        };
                        (import.specifier.clone(), target)
                    })
                    .collect()
            })
            .collect()
    }

    /// Writes the `trioxide_rt` crate islands depend on into the island cache and returns
    /// its directory, so emitted island crates can depend on it by path.
    pub fn island_runtime_dir(&self) -> Result<PathBuf> {
        islands::cargo_builder(&self.root, &self.options)
            .materialize_runtime()
            .map_err(|error| Error::Io {
                path: islands::cache_dir(&self.root, &self.options),
                source: std::io::Error::other(error.to_string()),
            })
    }

    /// The islands this build compiles: debug islands and the partition's.
    fn island_sources(&self) -> Vec<IslandSource> {
        if !self.options.wasm.enabled {
            return Vec::new();
        }
        let mut sources = self.debug_islands.clone();
        for plan in &self.partition.islands {
            let Some(mut source) = plan.source.clone() else {
                continue;
            };
            // Ready-mode glue runs the JS versions until the island is instantiated.
            if (plan.needs_fallback || self.options.wasm.glue == GlueMode::Ready)
                && let Some(module) = plan.module
            {
                let path = &self.graph.module(module).path;
                source.spec.fallback = Some(islands::fallback_specifier(path));
            }
            sources.push(source);
        }
        sources
    }

    /// Builds the planned islands, recording fallbacks and failures as diagnostics.
    fn build_islands(&mut self) -> Vec<trioxide_wasm::IslandArtifact> {
        let sources = self.island_sources();
        if sources.is_empty() {
            return Vec::new();
        }
        let builder = self
            .island_builder
            .get_or_insert_with(|| Box::new(islands::cargo_builder(&self.root, &self.options)));
        let (artifacts, diagnostics) =
            islands::build(builder.as_ref(), &sources, self.options.wasm.require);
        self.diagnostics.extend(diagnostics);
        let failed: Vec<_> = self
            .partition
            .islands
            .iter()
            .filter(|plan| !artifacts.iter().any(|a| a.spec.id == plan.id))
            .map(|plan| plan.id.clone())
            .collect();
        self.fall_back_to_js(
            &failed,
            "its island wasn't built, so it runs as JS (see the warnings)",
        );
        self.links = self
            .partition
            .islands
            .iter()
            .filter(|plan| artifacts.iter().any(|a| a.spec.id == plan.id))
            .filter_map(|plan| {
                Some(islands::IslandLink {
                    id: plan.id.clone(),
                    module: plan.module?,
                    bindings: plan.bindings.clone(),
                    members: plan.functions.clone(),
                    // Ready-mode glue has no top-level await, so the module it falls back to
                    // may import it too (it only calls the JS versions until ready).
                    local_calls: self.options.wasm.glue == GlueMode::Ready || !plan.needs_fallback,
                    fallback: plan.needs_fallback || self.options.wasm.glue == GlueMode::Ready,
                })
            })
            .collect();
        // Outputs compiled before now don't call the islands.
        self.outputs.clear();
        artifacts
    }

    /// Records a change to `path`: new in-memory contents (`Some`), or "re-read from disk"
    /// (`None`). Returns what needs invalidating. Paths not in the graph are remembered and
    /// used if they are loaded later.
    pub fn update(&mut self, path: &Path, source: Option<String>) -> Result<Invalidation> {
        let Some(id) = self.graph.set_source(path, source) else {
            return Ok(Invalidation::default());
        };
        let module = self.graph.module(id);
        self.oracle.update(SourceText {
            module: id,
            path: &module.path,
            source: &module.source,
        });
        self.stale = true;
        let mut dependants = self.graph.dependants(id);
        // A module that dropped an export the edit may now import compiles differently.
        dependants.extend(self.unexported.iter().copied());
        dependants.sort_unstable();
        dependants.dedup();
        Ok(Invalidation {
            changed: Some(module.path.clone()),
            dependants: dependants
                .into_iter()
                .filter(|&dependant| dependant != id)
                .map(|dependant| self.graph.module(dependant).path.clone())
                .collect(),
        })
    }

    /// The compiled form of one module, for per-file consumers such as the Vite plugin.
    ///
    /// Served from cache when the module and options are unchanged. A module that isn't in
    /// the graph yet is added as an entry (with everything it imports). Once the program has
    /// been analysed, a transform after an [`update`](Self::update) or a new entry analyses
    /// it again first, so passes never see facts about other text.
    pub fn transform(&mut self, path: &Path) -> Result<ModuleOutput> {
        let id = if let Some(id) = self.graph.get(path) {
            id
        } else {
            self.stale = true;
            self.graph.add_entries(&[path.to_path_buf()])?[0]
        };
        if self.analysed && self.stale {
            self.analyse();
        }
        Ok(self.compile(id))
    }

    /// The analysis facts for the module at `path`, rendered for humans
    /// (`trioxide --emit=facts`). Analyses the program reachable from it (adding it as an
    /// entry if it isn't in the graph yet) under the configured world assumption.
    pub fn facts(&mut self, path: &Path) -> Result<String> {
        let id = match self.graph.get(path) {
            Some(id) => id,
            None => self.graph.add_entries(&[path.to_path_buf()])?[0],
        };
        self.analyse();
        let inputs = analysis_inputs(&self.graph);
        let module = inputs
            .iter()
            .find(|input| input.id == id)
            .expect("the module is in the graph");
        Ok(trioxide_analysis::render(
            &self.analysis.facts,
            module,
            &inputs,
        ))
    }

    /// The analysis facts from the last build or [`facts`](Self::facts) call.
    pub fn analysis(&self) -> &Facts {
        &self.analysis.facts
    }

    /// The decision log, narrowed to `query`. Reflects the last
    /// [`build`](Self::build) or [`transform`](Self::transform) of each module.
    pub fn explain(&self, query: &ExplainQuery) -> Report {
        self.report().filter(query)
    }

    /// Re-analyses the program with some modules' sources replaced, e.g. by the regenerated
    /// (still TypeScript) source of a module the passes rewrote, and returns the new facts.
    ///
    /// The type oracle reloads the replaced sources too. Node ids in the facts are those a
    /// fresh parse of each source gets (`Parser::new(..)` with the module's source type, then
    /// `SemanticBuilder` building the nodes), so a pass manager continues on a reparse of the text it passed.
    /// Modules not listed keep their graph sources; a path that isn't in the graph is ignored.
    ///
    /// The project keeps these facts (and the oracle the replaced text) until the next
    /// [`build`](Self::build), [`facts`](Self::facts) or [`transform`](Self::transform), which
    /// analyse the graph's own sources again. Cached outputs are dropped.
    pub fn reanalyse(&mut self, sources: &[(PathBuf, String)]) -> &Facts {
        let overrides: FxHashMap<ModuleId, &str> = sources
            .iter()
            .filter_map(|(path, source)| Some((self.graph.get(path)?, source.as_str())))
            .collect();
        let diagnostics = self.run_analysis(&overrides);
        self.diagnostics.extend(diagnostics);
        self.outputs.clear();
        self.analysed = true;
        self.stale = true;
        &self.analysis.facts
    }

    /// Runs the whole-program stages: type oracle, analysis and partitioning.
    fn analyse(&mut self) {
        let mut diagnostics = self.run_analysis(&FxHashMap::default());
        self.analysed = true;
        self.stale = false;
        let partitioner = Partitioner::new(PartitionOptions {
            mode: match self.options.mode {
                Mode::JsOnly => PartitionMode::JsOnly,
                Mode::Auto => PartitionMode::Auto,
                Mode::WasmPreferred => PartitionMode::WasmPreferred,
            },
            wasm: self.options.wasm.enabled,
            cost: self.options.cost_model,
            overrides: self
                .options
                .overrides
                .iter()
                .map(|o| FileOverride {
                    files: o.files.clone(),
                    placement: match o.target {
                        OverrideTarget::Js => Placement::Js,
                        OverrideTarget::Wasm => Placement::Wasm,
                    },
                })
                .collect(),
            root: self.root.clone(),
        });
        let imports: Vec<Vec<ModuleId>> = self
            .graph
            .modules()
            .iter()
            .map(|module| {
                module
                    .imports
                    .iter()
                    .filter_map(|import| match import.target {
                        ImportTarget::Module(id) => Some(id),
                        _ => None,
                    })
                    .collect()
            })
            .collect();
        let sources: Vec<SourceModule<'_>> = self
            .graph
            .modules()
            .iter()
            .zip(&imports)
            .map(|(module, imports)| SourceModule {
                id: module.id,
                path: &module.path,
                source: &module.source,
                source_type: module.source_type,
                imports,
            })
            .collect();
        self.partition = partitioner.partition_sources(&self.analysis.facts, &sources);
        diagnostics.extend(self.partition.diagnostics.iter().cloned());
        self.links.clear();

        // The facts changed, so outputs computed against older facts are stale.
        self.outputs.clear();
        self.diagnostics
            .retain(|diagnostic| diagnostic.code.as_deref() == Some("trioxide(target)"));
        self.diagnostics.extend(diagnostics);
    }

    /// What an analysis run of this project needs besides the graph and the oracle.
    fn setup(&self) -> analysis::Setup {
        let world = self.options.world_or(self.built_from_entries);
        let (jsx_factory, jsx_fragment_factory) = analysis::jsx_factories(&self.settings);
        analysis::Setup {
            root: self.root.clone(),
            tsconfig: self.settings.path.clone(),
            check: self.options.check,
            options: AnalysisOptions {
                closed_world: world == World::App,
                trust_types: self.options.trust_types,
                jsx_factory,
                jsx_fragment_factory,
                entries: self.graph.entries().to_vec(),
                ..AnalysisOptions::default()
            },
        }
    }

    /// Loads the oracle and analyses the graph, with `overrides` in place of some modules'
    /// sources. Returns the diagnostics.
    fn run_analysis(&mut self, overrides: &FxHashMap<ModuleId, &str>) -> Vec<Diagnostic> {
        let setup = self.setup();
        let (analysis, diagnostics) =
            analysis::analyse_graph(&mut *self.oracle, &self.graph, &setup, overrides);
        self.analysis = analysis;
        diagnostics
    }

    /// How many times compiling modules has re-analysed the program to refresh facts after a
    /// pass group rewrote one (PLAN §3 "Refreshing facts"), and the time that took, since the
    /// project was created.
    pub fn refresh_stats(&self) -> (usize, std::time::Duration) {
        self.refreshes
    }

    /// The id of the graph module at `path`, if it is in the graph.
    pub fn module_id(&self, path: &Path) -> Option<ModuleId> {
        self.graph.get(path)
    }

    /// The project's facts as a [`FactSource`](trioxide_js::FactSource) whose `refresh`
    /// re-analyses a rewritten module (see [`FactRefresher`]), for a pass manager to run with.
    ///
    /// The facts it refreshes replace the project's (and the oracle keeps the rewritten
    /// text) until the next [`build`](Self::build), [`facts`](Self::facts) or
    /// [`transform`](Self::transform), which analyse the graph's own sources again. Cached
    /// outputs are dropped.
    pub fn fact_refresher(&mut self) -> FactRefresher<'_> {
        self.stale = true;
        self.outputs.clear();
        let setup = self.setup();
        FactRefresher::new(&mut *self.oracle, &self.graph, setup, &mut self.analysis)
    }

    fn compile(&mut self, id: ModuleId) -> ModuleOutput {
        let module = self.graph.module(id);
        let key = module.hash.combine(self.options_hash);
        if let Some(cached) = self.outputs.get(id, key) {
            return cached.clone();
        }
        let setup = self.setup();
        let module = self.graph.module(id);
        if self.logs.len() <= id.index() {
            self.logs.resize_with(id.index() + 1, ModuleLog::default);
        }
        let log = &mut self.logs[id.index()];
        *log = ModuleLog::default();
        // Island functions stay, and so do the exports the glue's JS fallback calls.
        let mut keep = trioxide_js::Keep::default();
        for island in &self.partition.islands {
            // Calls anywhere into an island stay calls.
            keep.functions.extend(island.functions.iter().copied());
            keep.exports |= island.module == Some(id)
                || island
                    .functions
                    .iter()
                    .any(|function| function.module == id);
        }
        let input = ModuleSource {
            id,
            path: &module.path,
            source: &module.source,
            source_type: module.source_type,
            keep: &keep,
        };
        let rewrite = (!self.links.is_empty()).then(|| islands::Rewrite {
            module: id,
            links: &self.links,
            imports: module
                .imports
                .iter()
                .map(|import| {
                    let target = match import.target {
                        ImportTarget::Module(id) => Some(id),
                        _ => None,
                    };
                    (import.specifier.clone(), target)
                })
                .collect(),
            member_spans: self
                .links
                .iter()
                .flat_map(|link| &link.members)
                .filter(|member| member.module == id)
                .filter_map(|&member| self.analysis.facts.function(member).map(|f| f.span))
                .collect(),
        });
        // Passes see facts refreshed after each group that changes the module; other modules
        // compile against the program's own facts, so those come back afterwards.
        let mut facts =
            FactRefresher::new(&mut *self.oracle, &self.graph, setup, &mut self.analysis);
        let mut output = self
            .compiler
            .compile(&input, &mut facts, log, true, rewrite.as_ref());
        self.refreshes.0 += facts.refreshes();
        self.refreshes.1 += facts.refresh_time();
        facts.restore();
        let unexported = log
            .passes
            .iter()
            .any(|event| event.message.as_deref() == Some(trioxide_js::passes::UNEXPORTED));
        if unexported {
            self.unexported.insert(id);
        } else {
            self.unexported.remove(&id);
        }
        log.functions.extend(
            self.partition
                .decisions
                .iter()
                .filter(|(module, _)| *module == id)
                .map(|(_, decision)| decision.clone()),
        );
        let mut diagnostics = module.diagnostics.clone();
        diagnostics.append(&mut output.diagnostics);
        output.diagnostics = diagnostics;
        self.outputs.insert(id, key, output.clone());
        output
    }

    fn report(&self) -> Report {
        Report {
            type_oracle: self.oracle.name().to_string(),
            modules: self
                .graph
                .modules()
                .iter()
                .map(|module| ModuleReport {
                    path: module.path.clone(),
                    log: self
                        .logs
                        .get(module.id.index())
                        .cloned()
                        .unwrap_or_default(),
                })
                .collect(),
            diagnostics: self.diagnostics.clone(),
        }
    }
}

fn ecma_program(program: trioxide_translate::Program) -> NativeProgram {
    NativeProgram {
        runtime: Runtime::Ecma,
        features: program.features,
        main: program.main,
        modules: program.modules,
        script: program.script,
        host: program.host,
        warnings: program.warnings,
        shared: program.shared,
        untyped_because: Vec::new(),
        islands: Vec::new(),
    }
}

/// Strips TypeScript from one module without analysis or optimisation: plain
/// `oxc_transformer` output with the same tsconfig handling as a [`Project`].
///
/// This is the baseline the differential suite compares trioxide's output against.
pub fn strip_types(
    root: &Path,
    path: &Path,
    source: &str,
    options: &Options,
) -> Result<ModuleOutput> {
    let project = Project::new(root.to_path_buf(), options.clone())?;
    let source_type = source_type_of(path);
    let mut facts = Facts::new(false);
    let mut log = ModuleLog::default();
    let keep = trioxide_js::Keep::default();
    let input = ModuleSource {
        id: ModuleId::new(0),
        path,
        source,
        source_type,
        keep: &keep,
    };
    Ok(project
        .compiler
        .compile(&input, &mut facts, &mut log, false, None))
}

/// The modules each module's imports refer to.
fn targets(imports: &[Vec<(String, Option<ModuleId>)>]) -> Vec<Vec<ModuleId>> {
    imports
        .iter()
        .map(|imports| imports.iter().filter_map(|(_, id)| *id).collect())
        .collect()
}

#[cfg(test)]
mod tests {
    use trioxide_common::sloppy::is_sloppy;

    use crate::{Mode, Options, Project};

    fn function_slice<'a>(code: &'a str, name: &str) -> &'a str {
        let decl = format!("function {name}(");
        let prop = format!("{name}: function(");
        let (start, marker_len) = code
            .find(&decl)
            .map(|start| (start, decl.len()))
            .or_else(|| code.find(&prop).map(|start| (start, prop.len())))
            .unwrap_or_else(|| panic!("missing `{decl}` or `{prop}` in:\n{code}"));
        let rest = &code[start..];
        let open = marker_len
            + rest[marker_len..]
                .find('{')
                .unwrap_or_else(|| panic!("missing body `{{` for `{name}` in:\n{code}"));
        let mut depth = 0usize;
        for (offset, ch) in rest[open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return &rest[..=open + offset];
                    }
                }
                _ => {}
            }
        }
        panic!("unterminated body for `{name}` in:\n{code}");
    }

    #[test]
    fn sloppy_commonjs_runs_strict_safe_passes_and_preserves_semantics() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join("package.json"), "{}\n").unwrap();
        std::fs::write(
            root.join("main.js"),
            r#"const caller = require('./caller_reader.js');
const dynamic = require('./dynamic.js');

function strictHelper(x) {
  "use strict";
  return x + 41;
}

function strictCaller(x) {
  "use strict";
  return strictHelper(x) * 2;
}

function sloppyCallsStrict(x) {
  return strictHelper(x) * 3;
}

function sloppyHelper(x) {
  return x + 17;
}

function sloppyCaller(x) {
  return sloppyHelper(x) * 2;
}

function strictCallsSloppy(x) {
  "use strict";
  return sloppyHelper(x) * 3;
}

function annexBHolder() {
  if (false) {
    function annexB() {
      return 1;
    }
  }
  return typeof annexB;
}

function dupParam(a, a) {
  return a + 100;
}

function callDup(x, y) {
  return dupParam(x, y);
}

module.exports = {
  caller,
  dynamic,
  strictCaller,
  sloppyCallsStrict,
  sloppyCaller,
  strictCallsSloppy,
  annexBHolder,
  callDup,
};
"#,
        )
        .unwrap();
        std::fs::write(
            root.join("caller_reader.js"),
            r"function callerHelper(x) {
  return x + 9;
}

function callerReader(x) {
  return callerHelper(x) + (callerReader.caller ? 1 : 0);
}

module.exports = { callerReader };
",
        )
        .unwrap();
        std::fs::write(
            root.join("dynamic.js"),
            r#"function withAndEval(o) {
  with (o) {
    return eval("1");
  }
}

module.exports = { withAndEval };
"#,
        )
        .unwrap();

        let mut project = Project::new(
            root.clone(),
            Options {
                mode: Mode::JsOnly,
                ..Options::default()
            },
        )
        .unwrap();
        project.graph.include_packages();
        let entry = project.graph.add_entries(&[root.join("main.js")]).unwrap()[0];
        let (opt, _, _) = project
            .optimised_for_native(entry, &[], false)
            .expect("optimised_for_native succeeded");

        let sloppy_source = |file: &str| -> String {
            opt.graph
                .modules()
                .iter()
                .find(|m| m.path.to_string_lossy().contains(file) && is_sloppy(&m.source))
                .unwrap_or_else(|| panic!("expected wrapped sloppy module for {file}"))
                .source
                .to_string()
        };

        let main = sloppy_source("main?commonjs.js");
        assert!(is_sloppy(&main));
        assert!(
            !function_slice(&main, "strictCaller").contains("strictHelper("),
            "expected strict -> strict inline in:\n{main}"
        );
        assert!(
            !function_slice(&main, "sloppyCaller").contains("sloppyHelper("),
            "expected strict-safe sloppy -> sloppy inline in:\n{main}"
        );
        assert!(
            function_slice(&main, "sloppyCallsStrict").contains("strictHelper("),
            "expected strict -> sloppy boundary preserved in:\n{main}"
        );
        assert!(
            function_slice(&main, "strictCallsSloppy").contains("sloppyHelper("),
            "expected sloppy -> strict boundary preserved in:\n{main}"
        );
        assert!(
            function_slice(&main, "annexBHolder").contains("function annexB("),
            "expected Annex B block function preserved in:\n{main}"
        );
        assert!(
            function_slice(&main, "callDup").contains("dupParam("),
            "expected duplicate sloppy parameters not inlined in:\n{main}"
        );

        let caller_reader = sloppy_source("caller_reader?commonjs.js");
        assert!(is_sloppy(&caller_reader));
        assert!(
            function_slice(&caller_reader, "callerReader").contains("callerHelper("),
            "expected .caller guard to block sloppy inlining in:\n{caller_reader}"
        );

        let dynamic = sloppy_source("dynamic?commonjs.js");
        assert!(is_sloppy(&dynamic));
        assert!(dynamic.contains("with (") || dynamic.contains("with("));
        assert!(dynamic.contains("eval("));
    }
}
