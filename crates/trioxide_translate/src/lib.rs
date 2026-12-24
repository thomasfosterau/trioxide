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
//!
//! What can't be compiled ahead of time (`eval`, `with`) is an error with its position.

mod analysis;
mod commonjs;
mod environment;
mod facts;
mod features;
mod intrinsics;
mod library;
mod lower;
mod module;
mod names;
mod structs;

use std::path::Path;

use oxc_allocator::Allocator;
use oxc_span::SourceType;
use oxc_syntax::symbol::SymbolId;
use oxc_transformer::TransformOptions;
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_analysis::Facts;
use trioxide_common::{Diagnostic, ModuleId};

pub use crate::environment::{CustomEnvironment, Environment, EnvironmentPreset};
use crate::{
    analysis::{ImportedFunction, Links},
    facts::Known,
    features::Features,
    library::Library,
    module::{ExportEntry, Graph, ImportName, Imported, Module, Parsed, Resolved},
};

pub(crate) const CODE: &str = "trioxide(native)";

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
    /// How to strip TypeScript.
    pub transform: &'s TransformOptions,
    /// What the whole-program analysis found out about exactly these modules.
    pub facts: Option<&'s Facts>,
    /// What there is besides the language where it runs.
    pub environment: &'s Environment,
}

/// A generated Rust program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// `src/main.rs`.
    pub main: String,
    /// A file in `src` for each module: path and contents.
    pub modules: Vec<(String, String)>,
    /// The features of the runtime it needs.
    pub features: Vec<&'static str>,
    /// The modules of `trioxide_host` it calls, which are also that crate's features.
    pub host: Vec<String>,
    /// Whether it has TypeScript's syntax for `CommonJS` modules, which JS has no equal of.
    pub has_commonjs: bool,
    /// Uses of globals that its environment lacks.
    pub warnings: Vec<Diagnostic>,
}

/// Translates `input` to Rust, or says why it can't be.
pub fn translate(input: &Input<'_>) -> Result<Program, Vec<Diagnostic>> {
    let missing = input.environment.missing()?;
    let allocator = Allocator::default();
    let mut diagnostics = Vec::new();
    let mut parsed: FxHashMap<ModuleId, Parsed<'_>> = FxHashMap::default();
    for module in input.modules {
        if let Some(result) = module::parse(&allocator, *module, input.transform, &mut diagnostics)
        {
            parsed.insert(module.id, result);
        }
    }
    let mut warnings = Vec::new();
    for module in input.modules {
        if let Some(parsed) = parsed.get(&module.id) {
            warnings.extend(missing.warnings(parsed));
        }
    }
    let library = library::add(
        &allocator,
        input.transform,
        &mut parsed,
        &missing,
        &mut diagnostics,
    );
    if diagnostics.iter().any(Diagnostic::is_error) {
        return Err(diagnostics);
    }

    let order = evaluation_order(input.entry, &parsed, &library, &mut diagnostics);
    let cyclic = cyclic_modules(&order, &parsed, &library);
    let paths: Vec<&Path> = order.iter().map(|id| parsed[id].module.path).collect();
    let can_change_prototypes = parsed
        .values()
        .any(|it| !it.is_library && intrinsics::can_change_prototypes(it.program, &it.scoping));
    let imported = imported_names(&order, &parsed, &library);
    let mut graph = Graph(Vec::new());
    let mut features = Features::default();
    let mut has_commonjs = false;
    for (id, name) in order.iter().zip(module::module_names(&paths)) {
        let Some(parsed) = parsed.remove(id) else {
            continue;
        };
        let known = match input.facts {
            Some(facts) if !parsed.is_library => Known::new(facts, &parsed.module, &parsed.nodes),
            _ => Known::default(),
        };
        let requests = requests(&parsed, &library);
        // What a module that isn't in a cycle imports has been analysed.
        let imported_functions = if cyclic.contains(id) {
            FxHashMap::default()
        } else {
            imported_functions(&parsed, &requests, &graph, &cyclic)
        };
        let links = Links {
            exported: parsed.exported_symbols(imported.get(id).unwrap_or(&Imported::Everything)),
            imported: imported_functions,
        };
        let analysis = analysis::analyse(
            parsed.program,
            &parsed.scoping,
            &parsed.nodes,
            known,
            &links,
            cyclic.contains(id),
            can_change_prototypes,
        );
        features = features.union(Features::of(&parsed.nodes));
        has_commonjs |= parsed.has_export_assignment || !parsed.required.is_empty();
        graph.0.push(Module {
            id: *id,
            path: parsed.module.path,
            source: parsed.module.source,
            program: parsed.program,
            is_async: analysis.suspending.contains(&parsed.program.node_id.get()),
            order: parsed
                .specifiers
                .iter()
                .filter_map(|specifier| requests.get(specifier).copied())
                .collect(),
            requests,
            dynamic: parsed.dynamic,
            analysis,
            scoping: parsed.scoping,
            nodes: parsed.nodes,
            name,
            is_library: parsed.is_library,
            imports: parsed.imports,
            helpers: parsed.helpers,
            exports: parsed.exports,
            stars: parsed.stars,
            has_export_assignment: parsed.has_export_assignment,
        });
    }
    if !diagnostics.is_empty() {
        return Err(diagnostics);
    }
    graph.resolve_required();
    let program = lower::program(&mut graph, input.entry, &cyclic, &missing.globals)?;
    Ok(Program {
        features: features.list(),
        has_commonjs,
        warnings,
        ..program
    })
}

fn requests(parsed: &Parsed<'_>, library: &Library<'_>) -> FxHashMap<String, ModuleId> {
    let own = parsed.module.imports.iter();
    let specifiers = parsed.specifiers.iter().chain(&parsed.dynamic);
    own.filter_map(|(specifier, id)| Some((specifier.clone(), (*id)?)))
        // As in Node, its own modules win over packages with their names.
        .chain(specifiers.filter_map(|specifier| {
            Some((
                specifier.clone(),
                library.get(specifier, parsed.is_library)?,
            ))
        }))
        .collect()
}

/// The modules the entry needs, each after those it imports. The order of modules that
/// `import()` loads is only known at run time.
fn evaluation_order(
    entry: ModuleId,
    parsed: &FxHashMap<ModuleId, Parsed<'_>>,
    library: &Library<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<ModuleId> {
    fn visit(
        id: ModuleId,
        parsed: &FxHashMap<ModuleId, Parsed<'_>>,
        library: &Library<'_>,
        seen: &mut FxHashSet<ModuleId>,
        order: &mut Vec<ModuleId>,
        diagnostics: &mut Vec<Diagnostic>,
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
                    visit(*target, parsed, library, seen, order, diagnostics);
                }
                None if module.is_library && library::native(specifier).is_some() => {}
                _ => diagnostics.push(
                    Diagnostic::error(if library.is_missing(specifier) {
                        library.missing_message(specifier)
                    } else if specifier.starts_with("node:") {
                        format!(
                            "\"{specifier}\" can't be compiled to Rust: of Node's modules only \
                             {} can be imported",
                            library.list()
                        )
                    } else {
                        format!(
                            "\"{specifier}\" can't be compiled to Rust: only modules with source \
                             in the program can be imported"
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
    visit(
        entry,
        parsed,
        library,
        &mut FxHashSet::default(),
        &mut order,
        diagnostics,
    );
    order
}

/// The functions that a module imports and can call directly.
fn imported_functions(
    parsed: &Parsed<'_>,
    requests: &FxHashMap<String, ModuleId>,
    graph: &Graph<'_>,
    cyclic: &FxHashSet<ModuleId>,
) -> FxHashMap<SymbolId, ImportedFunction> {
    let functions = parsed
        .imports
        .iter()
        .filter_map(|(local, (specifier, name))| {
            let ImportName::Named(name) = name else {
                return None;
            };
            let Resolved::Variable(id, symbol) =
                graph.resolve_export(*requests.get(specifier)?, name)?
            else {
                return None;
            };
            if cyclic.contains(&id) {
                return None;
            }
            let function = graph.module(id).analysis.exported_function(id, symbol)?;
            Some((*local, function))
        });
    functions.collect()
}

/// What other modules can get of each module.
fn imported_names(
    order: &[ModuleId],
    parsed: &FxHashMap<ModuleId, Parsed<'_>>,
    library: &Library<'_>,
) -> FxHashMap<ModuleId, Imported> {
    let modules = || order.iter().filter_map(|id| Some((*id, parsed.get(id)?)));
    let mut imported: FxHashMap<ModuleId, Imported> = modules()
        .map(|(id, module)| {
            let names = if module.is_library {
                Imported::Everything
            } else {
                Imported::Names(FxHashSet::default())
            };
            (id, names)
        })
        .collect();
    for (_, module) in modules() {
        let requests = requests(module, library);
        let imports = module.imports.values().map(|(specifier, name)| {
            let name = match name {
                ImportName::Named(name) => Some(name),
                ImportName::Namespace | ImportName::Required => None,
            };
            (specifier, name)
        });
        let exports = module.exports.iter().filter_map(|(_, entry)| match entry {
            ExportEntry::Indirect(specifier, name) => Some((specifier, Some(name))),
            ExportEntry::Namespace(specifier) => Some((specifier, None)),
            ExportEntry::Local(_) | ExportEntry::Default => None,
        });
        let whole = module.stars.iter().chain(&module.dynamic);
        let whole = whole.map(|specifier| (specifier, None));
        for (specifier, name) in imports.chain(exports).chain(whole) {
            let target = requests.get(specifier).and_then(|id| imported.get_mut(id));
            match (target, name) {
                (Some(Imported::Names(names)), Some(name)) => {
                    names.insert(name.clone());
                }
                (Some(target), None) => *target = Imported::Everything,
                _ => {}
            }
        }
    }
    imported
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
