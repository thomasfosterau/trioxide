//! Module Records: parsing modules and resolving what they import and export
//! (ECMA-262 §16.2.1).

use std::path::Path;

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{
        Declaration, ExportDefaultDeclarationKind, Expression, ImportDeclarationSpecifier,
        ImportExpression, ImportPhase, ModuleDeclaration, ModuleExportName, Program, StringLiteral,
        WithClause,
    },
};
use oxc_parser::{ParseOptions, Parser};
use oxc_semantic::{AstNodes, Scoping, SemanticBuilder};
use oxc_span::{GetSpan as _, Span};
use oxc_str::Ident;
use oxc_syntax::{
    node::NodeId,
    symbol::{SymbolFlags, SymbolId},
};
use oxc_transformer::{TransformOptions, Transformer};
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_common::{
    Diagnostic, IMPORT_TYPES, MODULE_SOURCE, ModuleId, import_call_type,
    sloppy::{is_own_error, is_script, is_sloppy},
    typed_specifier,
};
use trioxide_types::Written;

use crate::{
    CODE, LINK_CODE, SourceModule,
    analysis::Analysis,
    annotations, arguments, block_functions, block_variables,
    bound_methods::{self, Methods},
    called_values, catch_variables, class_variables, commonjs, comparisons, declared,
    default_exports, direct_evals, keys, methods,
    names::Names,
    namespaces::{Namespaces, given_specifiers},
    older_fields, parameter_scopes, patterns, scripts, sequences,
    statics::is_hidden_export,
    tail_calls, with_statements,
};

/// What a name of a module refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportEntry {
    /// A variable of the module.
    Local(SymbolId),
    /// The value of `export default` when it has no name.
    Default,
    /// An export of another module, by its specifier.
    Indirect(String, String),
    /// Another module's namespace object.
    Namespace(String),
    /// The one of `import defer`.
    DeferredNamespace(String),
}

/// What an imported name refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolved {
    Variable(ModuleId, SymbolId),
    Default(ModuleId),
    Namespace(ModuleId),
    DeferredNamespace(ModuleId),
}

/// The runtime's function for a helper that the TypeScript transform imports.
fn helper(specifier: &str) -> Option<&'static str> {
    match specifier.strip_prefix("@oxc-project/runtime/helpers/")? {
        "decorate" => Some("legacy_decorate"),
        "decorateMetadata" => Some("legacy_decorate_metadata"),
        "decorateParam" => Some("legacy_decorate_param"),
        _ => None,
    }
}

/// One module: its syntax without TypeScript, and what is known about it.
#[derive(Debug)]
pub struct Module<'a> {
    pub id: ModuleId,
    pub path: &'a Path,
    pub source: &'a str,
    pub program: &'a Program<'a>,
    pub scoping: Scoping,
    pub nodes: AstNodes<'a>,
    pub analysis: Analysis,
    /// Its Rust module's name.
    pub name: String,
    /// Whether it is one of Node's.
    pub is_library: bool,
    /// Whether its functions keep their source text.
    pub keeps_source: bool,
    /// Whether it may run texts as code, which may have an `import()`.
    pub runs_code: bool,
    /// Whether the runtime has to know of each call of a function.
    pub tracks_calls: bool,
    /// Whether it may have an object that is loosely equal to `undefined`, as `document.all` is. Of all
    /// hosts that programs are compiled for, only Test262's has one.
    pub has_html_dda: bool,
    /// How functions of the program were written, by how passes print them.
    pub texts: &'a FxHashMap<String, String>,
    /// The module each specifier stands for.
    pub requests: FxHashMap<String, ModuleId>,
    /// The specifiers in the order they are evaluated.
    pub order: Vec<ModuleRequest>,
    /// What `import()`s may request.
    pub dynamic: Vec<String>,
    pub imports: FxHashMap<SymbolId, (String, ImportName)>,
    /// Imports that are functions of the runtime.
    pub helpers: FxHashMap<SymbolId, &'static str>,
    /// The variables that functions in blocks of sloppy code assign, by the functions.
    pub block_assignments: FxHashMap<NodeId, SymbolId>,
    pub exports: Vec<(String, ExportEntry)>,
    /// `export * from`.
    pub stars: Vec<String>,
    /// Whether its default export is the value of an `export =`.
    pub has_export_assignment: bool,
    /// See [`Parsed::written`].
    pub written: FxHashMap<Span, Written>,
    /// Whether it uses `await` outside functions.
    pub is_async: bool,
    pub is_typescript: bool,
}

/// What a module's program is and what was found out about it, besides its analysis.
pub struct Syntaxes<'a> {
    program: &'a Program<'a>,
    scoping: Scoping,
    nodes: AstNodes<'a>,
    /// Those that it adds to the ones that it has, or all of them.
    requests: FxHashMap<String, ModuleId>,
    imports: FxHashMap<SymbolId, (String, ImportName)>,
    helpers: FxHashMap<SymbolId, &'static str>,
    block_assignments: FxHashMap<NodeId, SymbolId>,
    exports: Vec<(String, ExportEntry)>,
}

impl<'a> Syntaxes<'a> {
    /// `requests` are what the module imports from besides what its source does, and `exports` the
    /// names of the variables that other modules of the program import.
    pub fn new(
        parsed: Parsed<'a>,
        requests: FxHashMap<String, ModuleId>,
        names: Vec<(String, String)>,
    ) -> Self {
        let mut exports = parsed.exports;
        for (export, name) in names {
            let symbol = parsed.scoping.get_root_binding(Ident::from(name.as_str()));
            exports.extend(symbol.map(|it| (export, ExportEntry::Local(it))));
        }
        Self {
            program: parsed.program,
            scoping: parsed.scoping,
            nodes: parsed.nodes,
            requests,
            imports: parsed.imports,
            helpers: parsed.helpers,
            block_assignments: parsed.block_assignments,
            exports,
        }
    }
}

impl<'a> Module<'a> {
    /// Gives the module another program, and returns what it had.
    pub fn replace(&mut self, mut with: Syntaxes<'a>) -> Syntaxes<'a> {
        let had = self.requests.iter();
        let had = had.map(|(specifier, id)| (specifier.clone(), *id));
        // Requests that nothing uses do no harm.
        with.requests.extend(had);
        Syntaxes {
            program: std::mem::replace(&mut self.program, with.program),
            scoping: std::mem::replace(&mut self.scoping, with.scoping),
            nodes: std::mem::replace(&mut self.nodes, with.nodes),
            requests: std::mem::replace(&mut self.requests, with.requests),
            imports: std::mem::replace(&mut self.imports, with.imports),
            helpers: std::mem::replace(&mut self.helpers, with.helpers),
            block_assignments: std::mem::replace(
                &mut self.block_assignments,
                with.block_assignments,
            ),
            exports: std::mem::replace(&mut self.exports, with.exports),
        }
    }
}

impl Module<'_> {
    /// Whether nothing can see a variable before its declaration runs: a function has its value from
    /// the start, and using others but `var`s throws.
    fn has_no_early_value(&self, symbol: SymbolId) -> bool {
        let flags = self.scoping.symbol_flags(symbol);
        flags.is_function() || !flags.intersects(SymbolFlags::FunctionScopedVariable)
    }

    /// Whether this is a `var` whose declaration runs once for each of its bindings.
    pub fn is_declared_once(&self, symbol: SymbolId) -> bool {
        let declaration = self.scoping.symbol_declaration(symbol);
        matches!(self.nodes.kind(declaration), AstKind::VariableDeclarator(_))
            && self.scoping.symbol_redeclarations(symbol).is_empty()
            && !self.block_assignments.values().any(|it| *it == symbol)
            && !self
                .nodes
                .ancestor_kinds(declaration)
                .take_while(|kind| !kind.is_function_like())
                .any(AstKind::is_iteration_statement)
    }

    /// Whether it loads modules while it runs.
    pub fn has_dynamic_import(&self) -> bool {
        !self.dynamic.is_empty()
            || self
                .nodes
                .iter()
                .any(|node| matches!(node.kind(), AstKind::ImportExpression(_)))
    }
}

/// The start of the specifiers of what `import defer` requests, which can be requested without
/// `defer` too.
pub const DEFER: &str = "defer:";

/// What an import takes from its module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportName {
    Named(String),
    Namespace,
    /// `import defer * as`: the namespace object that runs the module once it is used.
    DeferredNamespace,
    /// What `require` gives: the value of the module's `export =`, or its namespace object.
    /// [`Graph::resolve_required`] turns it into one of the others.
    Required,
}

/// A variable of the module at this place in the [`Graph`].
pub type Variable = (usize, SymbolId);

/// A module that another one imports, statically.
#[derive(Debug, Clone, Copy)]
pub struct ModuleRequest {
    pub id: ModuleId,
    /// `import defer`.
    pub is_deferred: bool,
}

/// How a module's variables are tied to those of others.
#[derive(Debug, Default)]
pub struct Links {
    /// The variables that others import.
    pub exported: FxHashSet<SymbolId>,
    /// Those of them that may be used other than through [`Links::imports`].
    pub opaque: FxHashSet<SymbolId>,
    /// The variables that its imports stand for, where those are initialised before any code
    /// that uses the import runs. In a cycle of imports code could run before that, and throws, so
    /// no program does it that works.
    pub imports: FxHashMap<SymbolId, Variable>,
    /// Whether other modules may run code of this one before it is evaluated.
    pub is_cyclic: bool,
}

/// A module after parsing and stripping, before analysis.
pub struct Parsed<'a> {
    pub module: SourceModule<'a>,
    /// Whether it is one of Node's.
    pub is_library: bool,
    /// Whether arrays that are only made to be taken apart were replaced.
    pub has_swaps: bool,
    /// The methods that it binds and assigns.
    pub methods: Methods,
    pub program: &'a Program<'a>,
    pub scoping: Scoping,
    pub nodes: AstNodes<'a>,
    pub imports: FxHashMap<SymbolId, (String, ImportName)>,
    /// Imports that are functions of the runtime.
    pub helpers: FxHashMap<SymbolId, &'static str>,
    /// The variables that functions in blocks of sloppy code assign, by the functions.
    pub block_assignments: FxHashMap<NodeId, SymbolId>,
    pub exports: Vec<(String, ExportEntry)>,
    pub stars: Vec<String>,
    /// Every specifier, in source order.
    pub specifiers: Vec<String>,
    /// What `import()`s may request.
    pub dynamic: Vec<String>,
    /// Where each specifier is first requested.
    pub spans: FxHashMap<String, Span>,
    /// The imports that were `import x = require(…)`.
    pub required: Vec<Span>,
    /// Whether its default export is the value of an `export =`.
    pub has_export_assignment: bool,
    /// What assignments to an `object[key]`, or deleting it, can reach by the program's types, where
    /// they say so. By where that is.
    pub written: FxHashMap<Span, Written>,
}

/// Parses a module and removes its TypeScript. `can_swap` is as for [`patterns::lower`],
/// and `assigned` as for [`bound_methods::lower`], if that may change the module.
pub fn parse<'a>(
    allocator: &'a Allocator,
    module: SourceModule<'a>,
    options: &TransformOptions,
    can_swap: bool,
    assigned: Option<&FxHashSet<String>>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Parsed<'a>> {
    let parsed = Parser::new(allocator, module.source, module.source_type)
        .with_options(ParseOptions {
            preserve_parens: false,
            // The errors in regular expressions are errors of the program too.
            parse_regular_expression: true,
            ..ParseOptions::default()
        })
        .parse();
    let mut report = |errors: &mut dyn Iterator<Item = Diagnostic>| {
        let before = diagnostics.len();
        diagnostics.extend(errors);
        diagnostics[before..].iter().any(Diagnostic::is_error)
    };
    let path = Some(module.path.to_path_buf());
    let program = allocator.alloc(parsed.program);
    let written = declared::unwrap_keys(allocator, program);
    if report(
        &mut parsed
            .diagnostics
            .iter()
            .filter(|error| is_own_error(module.source, error))
            .map(|error| Diagnostic::from_oxc(error, path.clone())),
    ) {
        return None;
    }
    trioxide_js::keep_anonymous(allocator, program);
    let commonjs = commonjs::lower(allocator, program);
    let replaces_eval = is_sloppy(module.source) && tail_calls::replaces_eval(module.source);
    if replaces_eval {
        tail_calls::name_functions(allocator, program);
    }
    let mut scoping = trioxide_js::rebuild_scoping(program);
    let (is_changed, errors) = trioxide_js::lower_namespace_variables(allocator, program, &scoping);
    if report(
        &mut errors
            .iter()
            .map(|error| Diagnostic::from_oxc(error, path.clone())),
    ) {
        return None;
    }
    let has_loops = tail_calls::lower(allocator, program, &scoping, replaces_eval);
    if is_changed || has_loops {
        scoping = trioxide_js::rebuild_scoping(program);
    }
    if assigned.is_none() {
        annotations::note(allocator, program, &scoping);
        scoping = trioxide_js::rebuild_scoping(program);
    }
    let transformed =
        Transformer::new(allocator, module.path, options).build_with_scoping(scoping, program);
    if report(
        &mut transformed
            .diagnostics
            .iter()
            .map(|error| Diagnostic::from_oxc(error, path.clone())),
    ) {
        return None;
    }
    declared::name_properties(allocator, program);
    if module.source.contains("catch") || is_sloppy(module.source) {
        catch_variables::lower(allocator, program);
    }
    if is_script(module.source) {
        scripts::lower(allocator, program, module.source);
    }
    // Before the calls look up `eval` in the objects around them.
    let has_eval = direct_evals::is_in(program);
    with_statements::lower(allocator, program);
    // Strict code can't assign it.
    if is_sloppy(module.source) && module.source.contains("arguments") {
        arguments::lower(allocator, program);
    }
    keys::unquote(allocator, program);
    comparisons::turn(program);
    sequences::unwrap(allocator, program);
    methods::lower(allocator, program);
    class_variables::separate(allocator, program);
    class_variables::declare(allocator, program);
    older_fields::restore(allocator, program);
    let methods = assigned.map_or_else(Methods::default, |assigned| {
        bound_methods::lower(allocator, program, assigned)
    });
    if !commonjs.has_export_assignment {
        default_exports::name(allocator, program);
    }
    // Code from strings can use any variable around it.
    if module.source.contains("var") && !has_eval {
        block_variables::declare(program, is_script(module.source));
    }
    let has_swaps = patterns::lower(allocator, program, can_swap);
    called_values::separate(allocator, program);
    let syntax = Syntax {
        program,
        required: commonjs.required,
        has_export_assignment: commonjs.has_export_assignment,
        has_swaps,
        is_moved: false,
    };
    let parsed = analyse(module, syntax, diagnostics)?;
    Some(Parsed {
        methods,
        written,
        ..parsed
    })
}

/// The syntax of a module after all changes.
pub struct Syntax<'a> {
    pub program: &'a Program<'a>,
    /// See [`Parsed::required`].
    pub required: Vec<Span>,
    /// See [`Parsed::has_export_assignment`].
    pub has_export_assignment: bool,
    /// See [`Parsed::has_swaps`].
    pub has_swaps: bool,
    /// Whether this was analysed before, and static members are moved out of their classes now.
    pub is_moved: bool,
}

/// Finds the variables, imports and exports of a module.
pub fn analyse<'a>(
    module: SourceModule<'a>,
    syntax: Syntax<'a>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Parsed<'a>> {
    let program = syntax.program;
    let path = Some(module.path.to_path_buf());
    let built = SemanticBuilder::new()
        .with_build_nodes(true)
        .with_check_syntax_error(true)
        .build(program);
    let before = diagnostics.len();
    let errors = built.diagnostics.iter();
    // Moved static members can use private names where the program couldn't.
    let errors = errors.filter(|error| !syntax.is_moved && is_own_error(module.source, error));
    diagnostics.extend(errors.map(|error| Diagnostic::from_oxc(error, path.clone())));
    if diagnostics[before..].iter().any(Diagnostic::is_error) {
        return None;
    }
    let (mut scoping, nodes) = built.semantic.into_scoping_and_nodes();
    let block_assignments = if is_sloppy(module.source) {
        block_functions::find(&mut scoping, &nodes, &scripts::scopes(&nodes))
    } else {
        FxHashMap::default()
    };
    parameter_scopes::find(&mut scoping, &nodes);
    block_variables::find(&mut scoping, &nodes);
    let mut parsed = Parsed {
        module,
        is_library: false,
        has_swaps: syntax.has_swaps,
        methods: Methods::default(),
        program,
        scoping,
        nodes,
        imports: FxHashMap::default(),
        helpers: FxHashMap::default(),
        block_assignments,
        exports: Vec::new(),
        stars: Vec::new(),
        specifiers: Vec::new(),
        dynamic: Vec::new(),
        spans: FxHashMap::default(),
        required: syntax.required,
        has_export_assignment: syntax.has_export_assignment,
        written: FxHashMap::default(),
    };
    parsed.collect(diagnostics);
    Some(parsed)
}

fn export_name(name: &ModuleExportName<'_>) -> String {
    match name {
        ModuleExportName::StringLiteral(text) => text.value.display().to_string(),
        name => name.name().to_string(),
    }
}

/// The specifier of an `import()`, if it is always the same.
pub fn constant_specifier(source: &Expression<'_>) -> Option<String> {
    match source {
        Expression::StringLiteral(text) => Some(text.value.display().to_string()),
        Expression::TemplateLiteral(it) if it.expressions.is_empty() => {
            Some(it.quasis.first()?.value.cooked?.display().to_string())
        }
        _ => None,
    }
}

/// What the module that an `import()` loads is requested by.
pub fn requested_by(it: &ImportExpression<'_>, specifier: &str) -> String {
    let specifier = match import_call_type(it, specifier) {
        Some(kind) => typed_specifier(kind, specifier),
        None => specifier.to_owned(),
    };
    match it.phase {
        Some(ImportPhase::Defer) => format!("{DEFER}{specifier}"),
        _ => specifier,
    }
}

impl Parsed<'_> {
    fn collect(&mut self, diagnostics: &mut Vec<Diagnostic>) {
        for statement in &self.program.body {
            let Some(declaration) = statement.as_module_declaration() else {
                continue;
            };
            self.collect_declaration(declaration, diagnostics);
        }
        for node in self.nodes.iter() {
            let (specifiers, span) = match node.kind() {
                AstKind::ImportExpression(it) => {
                    let specifiers = constant_specifier(&it.source)
                        .map(|specifier| vec![requested_by(it, &specifier)]);
                    (specifiers.unwrap_or_else(|| self.requests_of(it)), it.span)
                }
                AstKind::IdentifierReference(it)
                    if matches!(it.name.as_str(), "eval" | "ShadowRealm")
                        || it.name == "Function"
                            && crate::features::can_make_functions(&self.nodes, node) =>
                {
                    (self.paths(None), it.span)
                }
                _ => continue,
            };
            for specifier in specifiers {
                if !self.dynamic.contains(&specifier) {
                    self.spans.entry(specifier.clone()).or_insert(span);
                    self.dynamic.push(specifier);
                }
            }
        }
    }

    /// What an `import()` without a constant specifier may request.
    fn requests_of(&self, it: &ImportExpression<'_>) -> Vec<String> {
        let mut paths = self.paths(it.phase);
        if let Some(given) = given_specifiers(&self.scoping, &self.nodes, it) {
            paths.retain(|path| given.contains(&path.strip_prefix(DEFER).unwrap_or(path)));
        }
        paths
    }

    /// What an `import()` may request whose specifier is only known at run time: any of the
    /// program's modules that the file has the path of.
    fn paths(&self, phase: Option<ImportPhase>) -> Vec<String> {
        let imports = self.module.imports.iter();
        let known = imports.filter(|(path, id)| path.starts_with('.') && id.is_some());
        let prefix = if phase == Some(ImportPhase::Defer) {
            DEFER
        } else {
            ""
        };
        known.map(|(path, _)| format!("{prefix}{path}")).collect()
    }

    fn request(
        &mut self,
        source: &StringLiteral<'_>,
        attributes: Option<&WithClause<'_>>,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> String {
        self.request_as(source, attributes, "", diagnostics)
    }

    /// Requests a module by its specifier after `prefix`.
    fn request_as(
        &mut self,
        source: &StringLiteral<'_>,
        attributes: Option<&WithClause<'_>>,
        prefix: &str,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> String {
        let mut specifier = source.value.display().to_string();
        for attribute in attributes.iter().flat_map(|it| &it.with_entries) {
            let (key, value) = (attribute.key.as_js_str(), attribute.value.value);
            let kind = IMPORT_TYPES
                .into_iter()
                .find(|it| value.as_str() == Some(it));
            match kind {
                Some(kind) if key.as_str() == Some("type") => {
                    specifier = typed_specifier(kind, &specifier);
                }
                _ => diagnostics.push(
                    Diagnostic::error(format!(
                        "import attribute \"{}\" with value \"{}\" is not supported",
                        key.display(),
                        value.display()
                    ))
                    .with_code(LINK_CODE)
                    .with_file(self.module.path)
                    .with_label(attribute.span, None),
                ),
            }
        }
        specifier.insert_str(0, prefix);
        if !self.specifiers.contains(&specifier) {
            self.specifiers.push(specifier.clone());
            self.spans.entry(specifier.clone()).or_insert(source.span);
        }
        specifier
    }

    fn collect_declaration(
        &mut self,
        declaration: &ModuleDeclaration<'_>,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        match declaration {
            ModuleDeclaration::ImportDeclaration(it)
                if let Some(helper) = it.source.value.as_str().and_then(helper) =>
            {
                for import in it.specifiers.iter().flatten() {
                    if let Some(symbol) = import.local().symbol_id.get() {
                        self.helpers.insert(symbol, helper);
                    }
                }
            }
            ModuleDeclaration::ImportDeclaration(it) => {
                let is_deferred = it.phase == Some(ImportPhase::Defer);
                let is_source = it.phase == Some(ImportPhase::Source);
                let specifier = self.request_as(
                    &it.source,
                    it.with_clause.as_deref(),
                    if is_deferred { DEFER } else { "" },
                    diagnostics,
                );
                for import in it.specifiers.iter().flatten() {
                    let (name, local) = match import {
                        ImportDeclarationSpecifier::ImportSpecifier(it) => {
                            (ImportName::Named(export_name(&it.imported)), &it.local)
                        }
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(it) => {
                            let name = if is_source {
                                ImportName::Named(MODULE_SOURCE.into())
                            } else if self.required.contains(&it.local.span) {
                                ImportName::Required
                            } else {
                                ImportName::Named("default".into())
                            };
                            (name, &it.local)
                        }
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(it) => {
                            let name = if is_deferred {
                                ImportName::DeferredNamespace
                            } else {
                                ImportName::Namespace
                            };
                            (name, &it.local)
                        }
                    };
                    if let Some(symbol) = local.symbol_id.get() {
                        self.imports.insert(symbol, (specifier.clone(), name));
                    }
                }
            }
            ModuleDeclaration::ExportAllDeclaration(it) => {
                let specifier = self.request(&it.source, it.with_clause.as_deref(), diagnostics);
                match &it.exported {
                    Some(name) => self
                        .exports
                        .push((export_name(name), ExportEntry::Namespace(specifier))),
                    None => self.stars.push(specifier),
                }
            }
            ModuleDeclaration::ExportFromDeclaration(it) => {
                let specifier = self.request(&it.source, it.with_clause.as_deref(), diagnostics);
                for export in &it.specifiers {
                    let entry =
                        ExportEntry::Indirect(specifier.clone(), export_name(&export.local));
                    self.exports.push((export_name(&export.exported), entry));
                }
            }
            ModuleDeclaration::ExportNamedDeclaration(it) => {
                for export in &it.specifiers {
                    if let ModuleExportName::IdentifierReference(id) = &export.local
                        && let Some(symbol) = id
                            .reference_id
                            .get()
                            .and_then(|reference| self.scoping.get_reference(reference).symbol_id())
                    {
                        self.export_symbol(export_name(&export.exported), symbol);
                    }
                }
            }
            ModuleDeclaration::ExportDeclaration(it) => {
                let mut ids = Vec::new();
                match &it.declaration {
                    Declaration::VariableDeclaration(it) => {
                        for declarator in &it.declarations {
                            ids.extend(declarator.id.get_binding_identifiers());
                        }
                    }
                    Declaration::FunctionDeclaration(it) => ids.extend(&it.id),
                    Declaration::ClassDeclaration(it) => ids.extend(&it.id),
                    _ => {}
                }
                for id in ids {
                    if let Some(symbol) = id.symbol_id.get() {
                        self.export_symbol(id.name.to_string(), symbol);
                    }
                }
            }
            ModuleDeclaration::ExportDefaultDeclaration(it) => {
                let id = match &it.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(it) => it.id.as_ref(),
                    ExportDefaultDeclarationKind::ClassDeclaration(it) => it.id.as_ref(),
                    _ => None,
                };
                let entry = match id.and_then(|id| id.symbol_id.get()) {
                    Some(symbol) => ExportEntry::Local(symbol),
                    None => ExportEntry::Default,
                };
                self.exports.push(("default".into(), entry));
            }
            other => diagnostics.push(
                Diagnostic::error("this TypeScript module syntax can't be compiled to Rust")
                    .with_code(CODE)
                    .with_file(self.module.path)
                    .with_label(other.span(), None),
            ),
        }
    }

    /// Exports a variable; exporting an import passes it on.
    fn export_symbol(&mut self, name: String, symbol: SymbolId) {
        let entry = match self.imports.get(&symbol) {
            None => ExportEntry::Local(symbol),
            Some((specifier, ImportName::Named(import))) => {
                ExportEntry::Indirect(specifier.clone(), import.clone())
            }
            Some((specifier, ImportName::Namespace | ImportName::Required)) => {
                ExportEntry::Namespace(specifier.clone())
            }
            Some((specifier, ImportName::DeferredNamespace)) => {
                ExportEntry::DeferredNamespace(specifier.clone())
            }
        };
        self.exports.push((name, entry));
    }
}

/// Every module of the program.
#[derive(Debug)]
pub struct Graph<'a>(pub Vec<Module<'a>>);

impl<'a> Graph<'a> {
    pub fn module(&self, id: ModuleId) -> &Module<'a> {
        self.0
            .iter()
            .find(|module| module.id == id)
            .expect("only linked modules are looked up")
    }

    /// Decides what each `import x = require(…)` stands for.
    pub fn resolve_required(&mut self) {
        let assigned: FxHashSet<ModuleId> = self
            .0
            .iter()
            .filter(|module| module.has_export_assignment)
            .map(|module| module.id)
            .collect();
        for module in &mut self.0 {
            for (specifier, name) in module.imports.values_mut() {
                if *name == ImportName::Required {
                    let target = module.requests.get(specifier);
                    *name = if target.is_some_and(|target| assigned.contains(target)) {
                        ImportName::Named("default".into())
                    } else {
                        ImportName::Namespace
                    };
                }
            }
        }
    }

    /// Finds which variables the modules use of each other. `cyclic` are those that import
    /// themselves through others.
    pub fn links(&self, cyclic: &FxHashSet<ModuleId>) -> Vec<Links> {
        let places: FxHashMap<ModuleId, usize> = self.0.iter().map(|it| it.id).zip(0..).collect();
        let mut links: Vec<Links> = self
            .0
            .iter()
            .map(|module| Links {
                is_cyclic: cyclic.contains(&module.id),
                ..Links::default()
            })
            .collect();
        let Namespaces { used, deferred } = self.namespaces();
        let mut objects: FxHashSet<ModuleId> = used.union(&deferred).copied().collect();
        for (place, module) in self.0.iter().enumerate() {
            // Programs get those of Node's modules that they can import, also by a name at run time.
            if module.is_library && !crate::library::is_internal_path(module.path) {
                objects.insert(module.id);
            }
            for (local, (specifier, name)) in &module.imports {
                let Some(&target) = module.requests.get(specifier) else {
                    continue;
                };
                let ImportName::Named(name) = name else {
                    if let Some(read) = self.members_read(place, *local) {
                        for (id, symbol) in read {
                            links[places[&id]].exported.insert(symbol);
                            links[places[&id]].opaque.insert(symbol);
                        }
                    }
                    continue;
                };
                let resolved = self.resolve_export(target, name);
                // Otherwise it is a property of the value that the module exports.
                let is_direct = resolved.is_some();
                let resolved = resolved.or_else(|| self.resolve_export(target, "default"));
                let Some(Resolved::Variable(id, symbol)) = resolved else {
                    continue;
                };
                let home = places[&id];
                links[home].exported.insert(symbol);
                let is_initialised = !links[place].is_cyclic && !links[home].is_cyclic;
                if is_direct && (is_initialised || self.0[home].has_no_early_value(symbol)) {
                    links[place].imports.insert(*local, (home, symbol));
                } else {
                    links[home].opaque.insert(symbol);
                }
            }
        }
        // Their namespace objects have every export.
        for id in objects {
            for name in self.exported_names(id) {
                if let Some(Resolved::Variable(id, symbol)) = self.resolve_export(id, &name) {
                    let home = &mut links[places[&id]];
                    home.exported.insert(symbol);
                    home.opaque.insert(symbol);
                }
            }
        }
        links
    }

    /// Says which imports and exports name what a module doesn't export, or what is ambiguous.
    /// TypeScript's can be types.
    pub fn unresolved(&self) -> Vec<Diagnostic> {
        let mut found = Vec::new();
        for module in &self.0 {
            if module.is_library || module.is_typescript {
                continue;
            }
            let imports = module.imports.iter();
            let imports = imports.filter_map(|(symbol, (specifier, name))| {
                let ImportName::Named(name) = name else {
                    return None;
                };
                Some((specifier, name, module.scoping.symbol_span(*symbol)))
            });
            let exports = module.exports.iter().filter_map(|(_, entry)| match entry {
                ExportEntry::Indirect(specifier, name) => Some((specifier, name, Span::default())),
                _ => None,
            });
            for (specifier, name, span) in imports.chain(exports) {
                let target = module.requests.get(specifier).map(|id| self.module(*id));
                let is_known = target.is_none_or(|target| {
                    target.is_library
                        || target.has_export_assignment
                        || self.resolve_export(target.id, name).is_some()
                });
                if !is_known {
                    found.push(
                        Diagnostic::error(format!(
                            "\"{specifier}\" does not provide an export named \"{name}\""
                        ))
                        .with_code(LINK_CODE)
                        .with_file(module.path)
                        .with_label(span, None),
                    );
                }
            }
        }
        found
    }

    /// Whether a module, or one that it imports, has a top-level `await`.
    pub fn waits(&self, id: ModuleId) -> bool {
        let mut seen = FxHashSet::default();
        let mut next = vec![id];
        while let Some(id) = next.pop() {
            if seen.insert(id) {
                let module = self.module(id);
                if module.is_async {
                    return true;
                }
                next.extend(module.order.iter().map(|request| request.id));
            }
        }
        false
    }

    /// Whether the modules don't simply run one after the other: some are deferred, or some don't
    /// depend on one before them that has a top-level `await`, so they don't wait for it.
    pub fn has_other_orders(&self) -> bool {
        let is_deferred = |module: &Module<'_>| module.order.iter().any(|it| it.is_deferred);
        self.0.iter().any(is_deferred)
            || self.0.iter().enumerate().any(|(place, module)| {
                module.is_async
                    && self.0[place + 1..]
                        .iter()
                        .any(|later| !self.depends_on(later.id, module.id))
            })
    }

    /// Whether a module imports another one, maybe through others.
    fn depends_on(&self, id: ModuleId, on: ModuleId) -> bool {
        let mut seen = FxHashSet::default();
        let mut next = vec![id];
        while let Some(id) = next.pop() {
            if id == on {
                return true;
            }
            if seen.insert(id) {
                next.extend(self.module(id).order.iter().map(|request| request.id));
            }
        }
        false
    }

    /// Where a module is, relative to the directory all of the program's own modules share.
    pub fn relative_path(&self, id: ModuleId) -> String {
        let is_in_package = |path: &Path| {
            let mut parts = path.components();
            parts.any(|part| part.as_os_str() == "node_modules")
        };
        let mut shared = self.0.iter().filter(|module| !module.is_library);
        let mut shared = shared
            .find(|module| !is_in_package(module.path))
            .unwrap_or_else(|| self.module(id))
            .path
            .parent()
            .unwrap_or(Path::new(""));
        for module in self.0.iter().filter(|module| !module.is_library) {
            while !is_in_package(module.path) && !module.path.starts_with(shared) {
                shared = shared.parent().unwrap_or(Path::new(""));
            }
        }
        // The module that registers a CommonJS file has a path of its own.
        let path = trioxide_common::relative_path(shared, self.module(id).path);
        match path.strip_suffix(".json.js") {
            Some(json) => json.replace("?commonjs", ".json"),
            None => path.replace("?commonjs", ""),
        }
    }

    /// `ResolveExport`: `None` if there is no such export, or it is ambiguous.
    pub fn resolve_export(&self, module: ModuleId, name: &str) -> Option<Resolved> {
        self.resolve(module, name, &mut Vec::new())
    }

    fn resolve(
        &self,
        id: ModuleId,
        name: &str,
        seen: &mut Vec<(ModuleId, String)>,
    ) -> Option<Resolved> {
        if seen.iter().any(|(seen, of)| *seen == id && of == name) {
            return None;
        }
        seen.push((id, name.to_owned()));
        let module = self.module(id);
        let request = |specifier: &str| module.requests.get(specifier).copied();
        if let Some((_, entry)) = module.exports.iter().find(|(export, _)| export == name) {
            return match entry {
                ExportEntry::Local(symbol) => Some(Resolved::Variable(id, *symbol)),
                ExportEntry::Default => Some(Resolved::Default(id)),
                ExportEntry::Namespace(specifier) => request(specifier).map(Resolved::Namespace),
                ExportEntry::DeferredNamespace(specifier) => {
                    request(specifier).map(Resolved::DeferredNamespace)
                }
                ExportEntry::Indirect(specifier, name) => {
                    self.resolve(request(specifier)?, name, seen)
                }
            };
        }
        if name == "default" {
            return None;
        }
        let mut found = None;
        for star in &module.stars {
            if let Some(resolved) = self.resolve(request(star)?, name, seen) {
                match found {
                    None => found = Some(resolved),
                    Some(other) if other == resolved => {}
                    // Ambiguous.
                    Some(_) => return None,
                }
            }
        }
        found
    }

    /// `GetExportedNames`, in the order a namespace object lists them.
    pub fn exported_names(&self, id: ModuleId) -> Vec<String> {
        fn collect(
            graph: &Graph<'_>,
            id: ModuleId,
            seen: &mut Vec<ModuleId>,
            names: &mut Vec<String>,
        ) {
            if seen.contains(&id) {
                return;
            }
            let is_root = seen.is_empty();
            seen.push(id);
            let module = graph.module(id);
            for (name, _) in &module.exports {
                if is_hidden_export(name) {
                    continue;
                }
                if (is_root || name != "default") && !names.contains(name) {
                    names.push(name.clone());
                }
            }
            for star in &module.stars {
                if let Some(target) = module.requests.get(star) {
                    collect(graph, *target, seen, names);
                }
            }
        }
        let mut names = Vec::new();
        collect(self, id, &mut Vec::new(), &mut names);
        names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        names
    }
}

/// The Rust module for each file: its stem, or more of its path if several share it.
pub fn module_names(paths: &[&Path]) -> Vec<String> {
    let mut names = Names::default();
    // Their files are at the root of a crate, whose own is one of these.
    names.unique("main".into());
    names.unique("lib".into());
    paths
        .iter()
        .map(|path| {
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let stem = stem.strip_suffix(".d").unwrap_or(&stem);
            if stem == "index"
                && let Some(parent) = path.parent().and_then(Path::file_name)
            {
                return names.variable(&parent.to_string_lossy());
            }
            names.variable(stem)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn modules_have_other_names_than_the_roots_of_crates() {
        let paths = ["main.js", "openai/lib/index.js", "lib.js"].map(Path::new);
        let names = super::module_names(&paths);
        assert!(
            !names.iter().any(|it| it == "main" || it == "lib"),
            "{names:?}"
        );
    }
}
