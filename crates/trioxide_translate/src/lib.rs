//! Translates TypeScript and JavaScript modules into Rust, one to one.
//!
//! The output calls [`trioxide_ecma`](https://docs.rs/trioxide_ecma), whose functions are the
//! abstract operations of ECMA-262: `a.b` becomes `js::get_v_at(&a, js::site!("b"))?`, `f(x)`
//! becomes `js::evaluate_call(…)?`, and `?` passes throw completions on. Each module becomes a
//! Rust module, each function a Rust function, each statement a Rust statement.
//!
//! Before lowering, [`analysis`] decides which variables need the counted bindings of the
//! naive translation and which are plain Rust variables, `f64`s and constants.
//!
//! Node's own modules are JavaScript too ([`library`]), and are translated with the program that
//! imports them.

mod analysis;
mod arguments;
mod bigints;
mod block_functions;
mod block_variables;
mod bound_methods;
mod bounds;
mod called_values;
mod catch_variables;
mod class_variables;
mod commonjs;
mod comparisons;
mod copies;
mod declared;
mod default_exports;
mod direct_evals;
mod environment;
mod facts;
mod features;
mod forwards;
mod globals;
mod guards;
mod guesses;
mod held_patterns;
mod infallible;
mod integers;
mod intrinsics;
mod keys;
mod known_dates;
mod library;
mod lower;
mod members;
mod methods;
mod module;
mod named_callbacks;
mod names;
mod namespaces;
mod narrowed;
mod natives;
mod no_results;
mod older_fields;
mod parameter_scopes;
mod patterns;
mod reads;
mod regexps;
mod rests;
mod scripts;
mod sequences;
mod shared;
mod slices;
mod stack;
mod statics;
mod strings;
mod structs;
mod tail_calls;
mod target;
mod unrolled;
mod with_statements;

use std::{collections::BTreeSet, path::Path};

use oxc_allocator::Allocator;
use oxc_span::SourceType;
use oxc_transformer::TransformOptions;
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_analysis::Facts;
use trioxide_common::{Diagnostic, ModuleId};

use crate::{
    analysis::Analysis,
    copies::Copies,
    facts::Known,
    features::Features,
    forwards::Forwards,
    keys::Constants,
    library::Library,
    members::Members,
    module::{DEFER, Graph, Module, Parsed},
    natives::Natives,
    rests::Rests,
    statics::Statics,
};
pub use crate::{
    declared::{
        OBJECTS, any_receiver, declared_list, declared_value, declared_value_as, instance_name,
        instance_result, letter_of, letter_of_class, primitive_result, shared_name, typed_fields,
        typed_name, typed_property, written_key,
    },
    environment::{CustomEnvironment, Environment, EnvironmentPreset},
    intrinsics::Changes,
    target::Target,
};

pub(crate) const CODE: &str = "trioxide(native)";

/// The code of what is wrong with how a program's modules fit together, which no engine would run.
pub(crate) const LINK_CODE: &str = "trioxide(link)";

/// Whether an error is about what can't be compiled, and not about the program.
pub fn is_unsupported(error: &Diagnostic) -> bool {
    error.code.as_deref() == Some(CODE)
}

/// One module of the program.
#[derive(Debug, Clone, Copy)]
pub struct SourceModule<'s> {
    /// Its id in the module graph.
    pub id: ModuleId,
    /// Its path.
    pub path: &'s Path,
    /// Its source.
    pub source: &'s str,
    /// How to parse it.
    pub source_type: SourceType,
    /// Its imports: each specifier with the module it resolved to, if it is in the program.
    pub imports: &'s [(String, Option<ModuleId>)],
}

/// The program to compile.
#[derive(Debug, Clone, Copy)]
pub struct Input<'s> {
    /// Every module of the program.
    pub modules: &'s [SourceModule<'s>],
    /// The module to run.
    pub entry: ModuleId,
    /// The modules that its workers run, or other processes of it.
    pub workers: &'s [ModuleId],
    /// How to strip TypeScript.
    pub transform: &'s TransformOptions,
    /// What the whole-program analysis found out about exactly these modules.
    pub facts: Option<&'s Facts>,
    /// How functions were written, by how passes print them.
    pub texts: &'s FxHashMap<String, String>,
    /// The names of the classes and functions that had type parameters.
    pub generics: &'s FxHashSet<String>,
    /// What there is besides the language where it runs.
    pub environment: &'s Environment,
    /// How many threads run copies of a server, with 0 for one on each core. `None` for the usual
    /// one thread.
    pub server_threads: Option<usize>,
    /// What runs it.
    pub target: Target,
}

/// A generated Rust program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// `src/main.rs`.
    pub main: String,
    /// A file in `src` for each module: path and contents.
    pub modules: Vec<(String, String)>,
    /// `src/index.js` for [`Target::Workers`], which gives the engine what the entry exports.
    pub script: Option<String>,
    /// The features of the runtime it needs.
    pub features: Vec<&'static str>,
    /// The modules of `trioxide_host` it calls, which are also that crate's features.
    pub host: Vec<String>,
    /// Whether it has TypeScript's syntax for `CommonJS` modules, which JS has no equal of.
    pub has_commonjs: bool,
    /// Uses of globals that its environment lacks.
    pub warnings: Vec<Diagnostic>,
    /// Variables of its modules that functions change, so that copies of a server on several
    /// threads would each have their own. There can be other state that this doesn't find.
    pub shared: Vec<Diagnostic>,
}

/// Translates `input` to Rust, or says why it can't be.
pub fn translate(input: &Input<'_>) -> Result<Program, Vec<Diagnostic>> {
    let missing = input.environment.missing()?;
    let allocator = Allocator::default();
    let mut diagnostics = Vec::new();
    let mut parsed: FxHashMap<ModuleId, Parsed<'_>> = FxHashMap::default();
    let transform = input.transform;
    for module in input.modules {
        let none = FxHashSet::default();
        let result = module::parse(
            &allocator,
            *module,
            transform,
            true,
            Some(&none),
            &mut diagnostics,
        );
        parsed.extend(result.map(|result| (module.id, result)));
    }
    let changes = parsed
        .values()
        .map(|it| Changes::of(it.program, &it.scoping, &it.nodes))
        .fold(Changes::default(), Changes::join)
        .settle();
    let assigned = parsed.values().flat_map(|it| &it.methods.assigned);
    let assigned: FxHashSet<String> = assigned.cloned().collect();
    for module in input.modules {
        let Some(found) = parsed.get(&module.id) else {
            continue;
        };
        if changes.arrays && found.has_swaps || !assigned.is_disjoint(&found.methods.bound) {
            // What it has to say about the module was said the first time.
            let result = module::parse(
                &allocator,
                *module,
                transform,
                !changes.arrays,
                Some(&assigned),
                &mut Vec::new(),
            );
            parsed.extend(result.map(|result| (module.id, result)));
        }
    }
    let mut warnings = Vec::new();
    for module in input.modules {
        if let Some(parsed) = parsed.get(&module.id) {
            warnings.extend(missing.warnings(parsed));
        }
    }
    let shared = input.modules.iter();
    let shared = shared.filter_map(|module| parsed.get(&module.id));
    let shared = shared.flat_map(shared::find).collect();
    let mentions = |name: &str| {
        let mut modules = input.modules.iter();
        modules.any(|module| module.source.contains(name))
    };
    let has_workers = !input.workers.is_empty() && mentions("worker_threads");
    let library = library::add(
        &allocator,
        input.transform,
        has_workers,
        &mut parsed,
        &missing,
        input.target,
        &mut diagnostics,
    );
    if diagnostics.iter().any(Diagnostic::is_error) {
        return Err(diagnostics);
    }

    let prelude = library.get(library::WORKER_PRELUDE, true);
    let roots = std::iter::once(input.entry)
        .chain(prelude.filter(|_| has_workers))
        .chain(input.workers.iter().copied());
    let order = evaluation_order(roots, &parsed, &library, &mut diagnostics, &mut warnings);
    let cyclic = cyclic_modules(&order, &parsed, &library);
    let paths: Vec<&Path> = order.iter().map(|id| parsed[id].module.path).collect();
    let mut graph = Graph(Vec::new());
    let mut known = Vec::new();
    let mut sources = Vec::new();
    let mut features = Features::default();
    let mut has_commonjs = false;
    for (id, name) in order.iter().zip(module::module_names(&paths)) {
        let Some(parsed) = parsed.remove(id) else {
            continue;
        };
        known.push(match input.facts {
            Some(facts) if !parsed.is_library => {
                Known::new(facts, &parsed.module, &parsed.nodes, &parsed.said)
            }
            _ => Known::default(),
        });
        let requests = requests(&parsed, &library);
        let syntax = (parsed.required.clone(), parsed.has_export_assignment);
        // With types in it, the text couldn't be run again.
        let keeps_source = !parsed.is_library && !parsed.module.source_type.is_typescript();
        sources.push((parsed.module, syntax));
        let own_features = Features::of(
            &parsed.nodes,
            &parsed.scoping,
            !parsed.is_library && trioxide_common::sloppy::is_sloppy(parsed.module.source),
        );
        features = features.union(own_features);
        has_commonjs |= parsed.has_export_assignment || !parsed.required.is_empty();
        graph.0.push(Module {
            id: *id,
            path: parsed.module.path,
            source: parsed.module.source,
            program: parsed.program,
            is_async: false,
            is_typescript: parsed.module.source_type.is_typescript(),
            order: parsed
                .specifiers
                .iter()
                .filter_map(|specifier| {
                    Some(module::ModuleRequest {
                        id: *requests.get(specifier)?,
                        is_deferred: specifier.starts_with(DEFER),
                    })
                })
                .collect(),
            requests,
            dynamic: parsed.dynamic,
            analysis: Analysis::default(),
            scoping: parsed.scoping,
            nodes: parsed.nodes,
            name,
            is_library: parsed.is_library,
            keeps_source,
            runs_code: own_features.interpret,
            tracks_calls: false,
            has_html_dda: parsed.module.source.contains("IsHTMLDDA"),
            texts: input.texts,
            imports: parsed.imports,
            helpers: parsed.helpers,
            block_assignments: parsed.block_assignments,
            exports: parsed.exports,
            stars: parsed.stars,
            has_export_assignment: parsed.has_export_assignment,
            said: parsed.said,
        });
    }
    if !diagnostics.is_empty() {
        return Err(diagnostics);
    }
    for module in &mut graph.0 {
        module.keeps_source &= features.source;
        module.tracks_calls = features.callers;
    }
    graph.resolve_required();
    let unresolved = graph.unresolved();
    if !unresolved.is_empty() {
        return Err(unresolved);
    }
    let mut links = graph.links(&cyclic);
    let statics = Statics::find(&graph, &links);
    let rests = Rests::find(&graph, &links);
    let forwards = Forwards::find(&graph, &links);
    let mut constants = Constants::find(&graph, &links);
    let members = Members::find(&graph, &links);
    let mut natives = Natives::find(&graph, &links, changes.globals);
    let mut changed = Vec::new();
    let moved: BTreeSet<usize> = statics
        .modules()
        .chain(rests.modules())
        .chain(forwards.modules())
        .chain(constants.modules())
        .chain(members.modules())
        .chain(natives.modules())
        .collect();
    for place in moved {
        let (program, mut imports) = statics.moved(&allocator, &graph, &links, place);
        rests.lower(&allocator, program, &graph.0[place], &links[place], place);
        forwards.lower(&allocator, program, place);
        constants.lower(&allocator, program, place);
        imports.extend(members.lower(&allocator, program, &graph, &links, place));
        natives.lower(&allocator, program, place);
        let (source, syntax) = &sources[place];
        let syntax = module::Syntax {
            program,
            required: syntax.0.clone(),
            has_export_assignment: syntax.1,
            has_swaps: false,
            is_moved: true,
        };
        let exports = statics.exports(&graph, place);
        let parsed = module::analyse(*source, syntax, &mut diagnostics);
        let Some(parsed) = parsed else {
            return Err(diagnostics);
        };
        changed.push((place, parsed, imports, exports));
    }
    let ids: Vec<ModuleId> = graph.0.iter().map(|it| it.id).collect();
    let has_changed = !changed.is_empty();
    for (place, parsed, imports, exports) in changed {
        if let Some(facts) = input.facts {
            known[place] = Known::new(facts, &parsed.module, &parsed.nodes, &graph.0[place].said);
        }
        let imports = imports.into_iter();
        let requests = imports.map(|(specifier, from)| (specifier, ids[from]));
        let syntaxes = module::Syntaxes::new(parsed, requests.collect(), exports);
        graph.0[place].replace(syntaxes);
    }
    if has_changed {
        graph.resolve_required();
        links = graph.links(&cyclic);
    }
    let renew = |known: &mut Vec<Known>, graph: &Graph<'_>, changed: &[usize]| {
        for &place in changed {
            if let Some(facts) = input.facts {
                let module = &graph.0[place];
                known[place] = Known::new(facts, &sources[place].0, &module.nodes, &module.said);
            }
        }
    };
    let reanalyse = |known: &Vec<Known>, graph: &Graph<'_>, changed: &[usize]| {
        let mut known = known.clone();
        renew(&mut known, graph, changed);
        analysis::analyse(graph, &graph.links(&cyclic), known, changes)
    };
    let parse = |place: usize, program| {
        let (source, syntax) = &sources[place];
        let syntax = module::Syntax {
            program,
            required: syntax.0.clone(),
            has_export_assignment: syntax.1,
            has_swaps: false,
            is_moved: true,
        };
        module::analyse(*source, syntax, &mut Vec::new())
    };
    // Static methods only became functions above.
    if statics.modules().next().is_some()
        && let Some(places) = rests::lower_moved(&allocator, &mut graph, &links, &parse)
    {
        renew(&mut known, &graph, &places);
        links = graph.links(&cyclic);
    }
    let original = analysis::analyse(&graph, &links, known.clone(), changes);
    let mut apart = None;
    if input.facts.is_some() {
        let analyse = |graph: &Graph<'_>, changed: &[usize]| reanalyse(&known, graph, changed);
        apart = narrowed::set_apart(&allocator, &mut graph, &original, &analyse, &parse);
    }
    if let Some(it) = &apart {
        renew(&mut known, &graph, &it.places);
        links = graph.links(&cyclic);
    }
    let specialised = Copies::find(&graph, &links, input.generics).and_then(|copies| {
        let analyses = apart.as_ref().map_or(&original, |it| &it.analyses);
        let analyse = |graph: &Graph<'_>, changed: &[usize]| reanalyse(&known, graph, changed);
        copies.specialise(&allocator, &mut graph, &links, analyses, &analyse, &parse)
    });
    let structs = |all: &[Analysis]| all.first().map_or(0, |it| it.structs.all.len());
    let analyses = match (specialised, apart) {
        (Some(it), _) => it,
        (None, Some(it)) if structs(&it.analyses) > structs(&original) => it.analyses,
        (None, apart) => {
            // New objects cost more than the same ones, so they have to make more structs.
            if let Some(it) = apart {
                it.undo(&mut graph);
            }
            original
        }
    };
    // Any module may be another one by now.
    let all: Vec<usize> = (0..graph.0.len()).collect();
    let analyse = |graph: &Graph<'_>, _: &[usize]| reanalyse(&known, graph, &all);
    let guessed = guesses::guess(&allocator, &mut graph, &analyses, &analyse, &parse);
    let analyses = guessed.unwrap_or(analyses);
    let settled = guards::settle(&allocator, &mut graph, &analyses, &analyse, &parse);
    let mut analyses = settled.unwrap_or(analyses);
    if let Some(it) = unrolled::settle(&allocator, &mut graph, &analyses, &analyse, &parse) {
        // What tests ask about has types of its own now.
        let settled = guards::settle(&allocator, &mut graph, &it, &analyse, &parse);
        analyses = settled.unwrap_or(it);
    }
    for (module, analysis) in graph.0.iter_mut().zip(analyses) {
        module.is_async = analysis.suspending.contains(&module.program.node_id.get());
        module.analysis = analysis;
    }
    let threads = prelude
        .filter(|_| has_workers)
        .map(|prelude| lower::Threads {
            prelude,
            workers: input.workers,
        });
    let mut processes = Vec::new();
    let cluster = library.get(library::CLUSTER, true);
    if mentions("child_process") || cluster.is_some() {
        processes.push(input.entry);
        let others = input.workers.iter().filter(|id| **id != input.entry);
        processes.extend(others);
    }
    let own_copies = match input.target {
        Target::Workers => Some("Cloudflare starts copies of a Worker itself"),
        Target::Native => {
            cluster.map(|_| "the program starts copies of itself with `node:cluster`")
        }
    };
    let server_threads = input.server_threads.filter(|_| own_copies.is_none());
    if let (Some(reason), Some(_)) = (own_copies, input.server_threads) {
        warnings.push(Diagnostic::warning(format!(
            "`serverThreads` is ignored, because {reason}"
        )));
    }
    let program = lower::program(
        &mut graph,
        input.entry,
        threads.as_ref(),
        &lower::Copies {
            processes: &processes,
            cluster,
            server_threads,
        },
        &cyclic,
        &missing.globals,
        input.target,
    )?;
    Ok(Program {
        features: features.list(),
        has_commonjs,
        warnings,
        shared,
        ..program
    })
}

fn requests(parsed: &Parsed<'_>, library: &Library<'_>) -> FxHashMap<String, ModuleId> {
    let own = parsed.module.imports.iter();
    let specifiers = parsed.specifiers.iter().chain(&parsed.dynamic);
    let deferred = specifiers.clone().filter_map(|specifier| {
        let requested = specifier.strip_prefix(DEFER)?;
        let mut own = parsed.module.imports.iter();
        let id = own.find(|(own, _)| own == requested)?.1?;
        Some((specifier.clone(), id))
    });
    own.filter_map(|(specifier, id)| Some((specifier.clone(), (*id)?)))
        .chain(deferred)
        // As in Node, its own modules win over packages with their names.
        .chain(specifiers.filter_map(|specifier| {
            Some((
                specifier.clone(),
                library.get(
                    specifier.strip_prefix(DEFER).unwrap_or(specifier),
                    parsed.is_library,
                )?,
            ))
        }))
        .collect()
}

/// The modules that the entry and the workers need, each after those it imports. The order of
/// modules that `import()` loads is only known at run time.
fn evaluation_order(
    roots: impl Iterator<Item = ModuleId>,
    parsed: &FxHashMap<ModuleId, Parsed<'_>>,
    library: &Library<'_>,
    diagnostics: &mut Vec<Diagnostic>,
    warnings: &mut Vec<Diagnostic>,
) -> Vec<ModuleId> {
    fn visit(
        id: ModuleId,
        parsed: &FxHashMap<ModuleId, Parsed<'_>>,
        library: &Library<'_>,
        seen: &mut FxHashSet<ModuleId>,
        order: &mut Vec<ModuleId>,
        diagnostics: &mut Vec<Diagnostic>,
        warnings: &mut Vec<Diagnostic>,
    ) {
        if !seen.insert(id) {
            return;
        }
        let Some(module) = parsed.get(&id) else {
            return;
        };
        let requests = requests(module, library);
        for specifier in module.specifiers.iter().chain(&module.dynamic) {
            match requests.get(specifier) {
                Some(target) if parsed.contains_key(target) => {
                    visit(*target, parsed, library, seen, order, diagnostics, warnings);
                }
                None if module.is_library && library::native(specifier).is_some() => {}
                None if let Some(name) = specifier.strip_prefix(library::REQUIRE) => {
                    warnings.push(
                        Diagnostic::warning(format!(
                            "requiring \"{name}\" will throw: of Node's modules only {} can be \
                             compiled",
                            library.list()
                        ))
                        .with_code(CODE)
                        .with_file(module.module.path),
                    );
                }
                None if !module.specifiers.contains(specifier) => warnings.push(
                    Diagnostic::warning(format!(
                        "importing \"{}\" will fail: it can't be found, or has no source",
                        specifier.strip_prefix(DEFER).unwrap_or(specifier)
                    ))
                    .with_code(CODE)
                    .with_file(module.module.path)
                    .with_label(module.spans[specifier], None),
                ),
                None if !library.is_missing(specifier) && !specifier.starts_with("node:") => {
                    diagnostics.push(
                        Diagnostic::error(format!(
                            "Cannot find module \"{specifier}\": only modules with source in the \
                             program can be compiled to Rust"
                        ))
                        .with_code(LINK_CODE)
                        .with_file(module.module.path)
                        .with_label(module.spans[specifier], None),
                    );
                }
                _ => diagnostics.push(
                    Diagnostic::error(if library.is_missing(specifier) {
                        library.missing_message(specifier)
                    } else {
                        format!(
                            "\"{specifier}\" can't be compiled to Rust: of Node's modules only \
                             {} can be imported",
                            library.list()
                        )
                    })
                    .with_code(CODE)
                    .with_file(module.module.path)
                    .with_label(module.spans[specifier], None),
                ),
            }
        }
        order.push(id);
    }
    let mut order = Vec::new();
    let mut seen = FxHashSet::default();
    for root in roots {
        visit(
            root,
            parsed,
            library,
            &mut seen,
            &mut order,
            diagnostics,
            warnings,
        );
    }
    order
}

/// The modules that import themselves through others: some of their code may run before they
/// are evaluated.
fn cyclic_modules(
    order: &[ModuleId],
    parsed: &FxHashMap<ModuleId, Parsed<'_>>,
    library: &Library<'_>,
) -> FxHashSet<ModuleId> {
    let imports: FxHashMap<ModuleId, Vec<ModuleId>> = order
        .iter()
        .map(|id| (*id, requests(&parsed[id], library).into_values().collect()))
        .collect();
    order
        .iter()
        .copied()
        .filter(|start| {
            let mut stack = imports[start].clone();
            let mut seen = FxHashSet::default();
            while let Some(id) = stack.pop() {
                if id == *start {
                    return true;
                }
                if seen.insert(id) {
                    stack.extend(imports.get(&id).into_iter().flatten());
                }
            }
            false
        })
        .collect()
}
