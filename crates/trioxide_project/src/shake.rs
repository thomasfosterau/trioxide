//! Finding the code of packages that a program can't reach ("tree shaking").
//!
//! Programs import a few names of a package whose entry exports hundreds of modules. Where a
//! bundler comes first, it leaves out the rest. `trioxide native` compiles what the program imports
//! itself, so it has to do the same, by the rules that packages are written for:
//!
//! - A module in `node_modules` whose `package.json` says that it has no `sideEffects` is only
//!   evaluated if something it exports is used.
//! - In an evaluated module, a statement stays if it may have side effects or if something that
//!   stays refers to what it declares. `/* @__PURE__ */` calls have none.
//! - `namespace.name` only uses that export, also through `export * as namespace`.
//!
//! The program's own modules stay as they are, and so do modules that the graph made of `CommonJS`
//! files. What goes is replaced by spaces, which keeps every other position.

use std::path::{Path, PathBuf};

use oxc_allocator::{Allocator, GetAllocator};
use oxc_ast::{
    AstKind,
    ast::{
        AssignmentOperator, AssignmentTarget, Declaration, ExportDefaultDeclarationKind,
        ExportSpecifier, Expression, IdentifierReference, ImportDeclarationSpecifier, ImportPhase,
        ModuleExportName, Program, Statement,
    },
    builder::{AstBuilder, GetAstBuilder},
};
use oxc_ecmascript::{
    BoundNames as _, GlobalContext,
    constant_evaluation::ConstantEvaluationCtx,
    side_effects::{MayHaveSideEffects as _, MayHaveSideEffectsContext, PropertyReadSideEffects},
};
use oxc_parser::Parser;
use oxc_semantic::{AstNodes, NodeId, Scoping, SemanticBuilder};
use oxc_span::{GetSpan, Span};
use oxc_syntax::symbol::SymbolId;
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_common::{MODULE_SOURCE, ModuleId};

use crate::{ImportKind, ImportTarget, Module, ModuleGraph, graph::is_in_package};

/// A top-level statement.
struct Part {
    span: Span,
    /// Whether it has to run whenever its module is evaluated.
    has_effects: bool,
    uses: Vec<Use>,
}

/// A reference to something declared at the top level of a module: what, and the names of the
/// properties that are read of it (`a.b.c`).
#[derive(Clone)]
struct Use {
    symbol: SymbolId,
    path: Vec<String>,
}

/// What an exported name is.
enum Export {
    /// Something the module declares or imports.
    Local(SymbolId),
    /// `export default <expression>`: a part.
    Part(usize),
    /// `export { name } from "…"`.
    From(ModuleId, String),
    /// `export * as name from "…"`.
    Namespace(ModuleId),
    /// It comes from a module that isn't in the graph.
    Outside,
}

/// What an imported name is. A namespace has no name.
struct Imported {
    from: Option<ModuleId>,
    name: Option<String>,
}

/// An `import` or `export … from` statement, or `export { … }`.
struct Link {
    span: Span,
    source: Source,
    /// The clause between `import` or `export` and `from`, unless there is none.
    clause: Option<Span>,
    /// Each name, in source order: where it is, and whether the braces hold it.
    names: Vec<(Span, bool, Name)>,
}

/// The module a [`Link`] names.
#[derive(Clone, Copy)]
enum Source {
    /// None: `export { … }` of the module's own names.
    Own,
    Module(ModuleId),
    /// One that isn't in the graph.
    Outside,
}

impl Source {
    fn of(from: Option<ModuleId>) -> Self {
        from.map_or(Self::Outside, Self::Module)
    }

    fn module(self) -> Option<ModuleId> {
        match self {
            Self::Module(id) => Some(id),
            Self::Own | Self::Outside => None,
        }
    }
}

/// What makes a name in a [`Link`] used.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Name {
    Import(SymbolId),
    Export(String),
}

/// What shaking has to know about a module.
struct Shape {
    /// Whether every statement stays.
    is_whole: bool,
    /// Whether it only has to be evaluated if something it exports is used.
    is_optional: bool,
    parts: Vec<Part>,
    declared: FxHashMap<SymbolId, Vec<usize>>,
    imports: FxHashMap<SymbolId, Imported>,
    exports: FxHashMap<String, Export>,
    stars: Vec<ModuleId>,
    links: Vec<Link>,
    /// The modules it imports, in the order they are evaluated.
    evaluates: Vec<ModuleId>,
    /// Those that `import()` loads.
    dynamic: Vec<ModuleId>,
}

/// What the program can reach.
#[derive(Default)]
struct Reached {
    evaluated: FxHashSet<ModuleId>,
    parts: FxHashSet<(ModuleId, usize)>,
    names: FxHashSet<(ModuleId, Name)>,
    namespaces: FxHashSet<ModuleId>,
    /// Exports already followed, with the properties that are read of them.
    seen: FxHashSet<(ModuleId, String, Vec<String>)>,
    /// Parts whose uses are still to be followed.
    pending: Vec<(ModuleId, usize)>,
}

/// The modules of the graph that lose something, with what is left of their sources.
pub(crate) fn shake(graph: &ModuleGraph) -> Vec<(PathBuf, String)> {
    let mut packages = Packages::default();
    if !graph.modules().iter().any(|it| is_in_package(&it.path)) {
        return Vec::new();
    }
    let shapes: Vec<Shape> = graph
        .modules()
        .iter()
        .map(|module| Shape::of(module, &mut packages))
        .collect();
    let mut shaker = Shaker {
        shapes: &shapes,
        reached: Reached::default(),
    };
    for entry in graph.entries() {
        shaker.evaluate(*entry);
        shaker.namespace(*entry);
    }
    shaker.run();
    let reached = shaker.reached;

    // Modules in a cycle may rely on the order they are evaluated in, which leaving out imports can
    // change. Then every import stays, for nothing but the order.
    let order = |edges: &dyn Fn(ModuleId) -> Vec<ModuleId>| {
        let mut order = Vec::new();
        let mut seen = FxHashSet::default();
        for entry in graph.entries() {
            visit(*entry, edges, &mut seen, &mut order);
        }
        order.retain(|id| reached.evaluated.contains(id));
        order
    };
    let before = order(&|id| shapes[id.index()].all_edges());
    let after = order(&|id| shapes[id.index()].kept_edges(id, &shapes, &reached));
    let keep_order = before != after;

    let modules = graph.modules().iter().zip(&shapes);
    modules
        .filter(|(_, shape)| !shape.is_whole)
        .filter_map(|(module, shape)| {
            let source = shape.render(module, &shapes, &reached, keep_order);
            (source != *module.source).then(|| (module.path.clone(), source))
        })
        .collect()
}

fn visit(
    id: ModuleId,
    edges: &dyn Fn(ModuleId) -> Vec<ModuleId>,
    seen: &mut FxHashSet<ModuleId>,
    order: &mut Vec<ModuleId>,
) {
    if seen.insert(id) {
        for next in edges(id) {
            visit(next, edges, seen, order);
        }
        order.push(id);
    }
}

struct Shaker<'s> {
    shapes: &'s [Shape],
    reached: Reached,
}

impl Shaker<'_> {
    fn run(&mut self) {
        while let Some((id, part)) = self.reached.pending.pop() {
            for used in &self.shapes[id.index()].parts[part].uses {
                self.symbol(id, used.symbol, &used.path);
            }
        }
    }

    fn part(&mut self, id: ModuleId, part: usize) {
        if self.reached.parts.insert((id, part)) {
            self.reached.pending.push((id, part));
        }
    }

    fn evaluate(&mut self, id: ModuleId) {
        if !self.reached.evaluated.insert(id) {
            return;
        }
        let shapes = self.shapes;
        let shape = &shapes[id.index()];
        for (index, part) in shape.parts.iter().enumerate() {
            if part.has_effects || shape.is_whole {
                self.part(id, index);
            }
        }
        for target in &shape.evaluates {
            if !shapes[target.index()].is_optional {
                self.evaluate(*target);
            }
        }
        for target in &shape.dynamic {
            self.namespace(*target);
        }
        if shape.is_whole {
            // Its source stays as it is, so what it names has to be there, used or not.
            let nothing = [NOTHING.to_owned()];
            for (symbol, import) in &shape.imports {
                if import.name.as_deref() != Some(ONLY_TYPE) {
                    self.symbol(id, *symbol, &nothing);
                }
            }
            for name in shape.exports.keys() {
                self.export(id, name, &nothing);
            }
        }
    }

    fn symbol(&mut self, id: ModuleId, symbol: SymbolId, path: &[String]) {
        let shapes = self.shapes;
        let shape = &shapes[id.index()];
        for part in shape.declared.get(&symbol).into_iter().flatten() {
            self.part(id, *part);
        }
        let Some(import) = shape.imports.get(&symbol) else {
            return;
        };
        self.reached.names.insert((id, Name::Import(symbol)));
        let Some(from) = import.from else { return };
        match (&import.name, path) {
            (Some(name), path) => self.export(from, name, path),
            (None, [name, path @ ..]) => {
                self.evaluate(from);
                self.export(from, name, path);
            }
            (None, []) => self.namespace(from),
        }
    }

    /// Everything a module exports.
    fn namespace(&mut self, id: ModuleId) {
        if !self.reached.namespaces.insert(id) {
            return;
        }
        self.evaluate(id);
        let shape = &self.shapes[id.index()];
        for name in shape.exports.keys() {
            self.export(id, name, &[]);
        }
        for star in &shape.stars {
            self.namespace(*star);
        }
    }

    fn export(&mut self, id: ModuleId, name: &str, path: &[String]) {
        let key = (id, name.to_owned(), path.to_vec());
        if !self.reached.seen.insert(key) {
            return;
        }
        self.evaluate(id);
        let shapes = self.shapes;
        let shape = &shapes[id.index()];
        let Some(export) = shape.exports.get(name) else {
            for star in &shape.stars {
                if self.exports(*star, name, &mut FxHashSet::default()) {
                    self.export(*star, name, path);
                }
            }
            return;
        };
        let used = Name::Export(name.to_owned());
        self.reached.names.insert((id, used));
        match export {
            Export::Local(symbol) => self.symbol(id, *symbol, path),
            Export::Part(part) => self.part(id, *part),
            Export::From(from, name) => self.export(*from, name, path),
            Export::Namespace(from) => match path {
                [name, path @ ..] => {
                    self.evaluate(*from);
                    self.export(*from, name, path);
                }
                [] => self.namespace(*from),
            },
            Export::Outside => {}
        }
    }

    /// Whether `export *` of a module gives the name.
    fn exports(&self, id: ModuleId, name: &str, seen: &mut FxHashSet<ModuleId>) -> bool {
        let shape = &self.shapes[id.index()];
        name != "default"
            && seen.insert(id)
            && (shape.exports.contains_key(name)
                || shape.stars.iter().any(|it| self.exports(*it, name, seen)))
    }
}

/// The name of an import that only types refer to, which TypeScript leaves out.
const ONLY_TYPE: &str = "\0type";

/// A property that is read of what only has to be there: no namespace exports it.
const NOTHING: &str = "\0nothing";

impl Shape {
    fn of(module: &Module, packages: &mut Packages) -> Self {
        let is_whole = !is_in_package(&module.path)
            || module.origin.is_some()
            || !module.source_type.is_module();
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, &module.source, module.source_type).parse();
        let semantic = SemanticBuilder::new()
            .with_build_nodes(true)
            .build(&parsed.program)
            .semantic;
        let is_optional = !is_whole && packages.has_no_effects(&module.path);
        let targets = |kind: ImportKind| {
            module
                .imports
                .iter()
                .filter(move |import| import.kind == kind)
                .filter_map(|import| match import.target {
                    ImportTarget::Module(id) => Some(id),
                    _ => None,
                })
        };
        let mut shape = Self {
            is_whole: is_whole || !parsed.diagnostics.is_empty(),
            is_optional,
            parts: Vec::new(),
            declared: FxHashMap::default(),
            imports: FxHashMap::default(),
            exports: FxHashMap::default(),
            stars: Vec::new(),
            links: Vec::new(),
            evaluates: targets(ImportKind::Static).collect(),
            dynamic: targets(ImportKind::Dynamic).collect(),
        };
        let ast = AstBuilder::from_program(&allocator, &parsed.program);
        let effects = Effects {
            ast: &ast,
            scoping: semantic.scoping(),
            is_optional,
        };
        let resolved: FxHashMap<&str, ModuleId> = module
            .imports
            .iter()
            .filter_map(|import| match import.target {
                ImportTarget::Module(id) => Some((&*import.specifier, id)),
                _ => None,
            })
            .collect();
        for statement in &parsed.program.body {
            shape.add(statement, &resolved, &effects);
        }
        shape.attach_prototypes(&parsed.program, semantic.scoping(), &effects);
        shape.find_uses(semantic.scoping(), semantic.nodes());
        shape
    }

    fn add(
        &mut self,
        statement: &Statement<'_>,
        resolved: &FxHashMap<&str, ModuleId>,
        effects: &Effects<'_, '_>,
    ) {
        let target = |source: &str| resolved.get(source).copied();
        let span = statement.span();
        match statement {
            Statement::ImportDeclaration(it) => {
                let from = target(&it.source.value.display().to_string());
                let mut names = Vec::new();
                for specifier in it.specifiers.iter().flatten() {
                    let (name, is_braced) = match specifier {
                        ImportDeclarationSpecifier::ImportSpecifier(it) => {
                            (Some(name_of(&it.imported)), true)
                        }
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                            let is_source = it.phase == Some(ImportPhase::Source);
                            let name = if is_source { MODULE_SOURCE } else { "default" };
                            (Some(name.to_owned()), false)
                        }
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => (None, false),
                    };
                    let symbol = specifier.local().symbol_id();
                    names.push((specifier.span(), is_braced, Name::Import(symbol)));
                    self.imports.insert(symbol, Imported { from, name });
                }
                let clause = it
                    .specifiers
                    .is_some()
                    .then(|| Span::new(it.span.start + 6, it.source.span.start));
                self.links.push(Link {
                    span,
                    source: Source::of(from),
                    clause,
                    names,
                });
            }
            Statement::ExportAllDeclaration(it) => {
                let from = target(&it.source.value.display().to_string());
                let mut names = Vec::new();
                if let Some(exported) = &it.exported {
                    let name = name_of(exported);
                    let clause = Span::new(it.span.start + 6, exported.span().end);
                    names.push((clause, false, Name::Export(name.clone())));
                    let export = from.map_or(Export::Outside, Export::Namespace);
                    self.exports.insert(name, export);
                } else {
                    self.stars.extend(from);
                }
                self.links.push(Link {
                    span,
                    source: Source::of(from),
                    clause: it
                        .exported
                        .is_some()
                        .then(|| Span::new(it.span.start + 6, it.source.span.start)),
                    names,
                });
            }
            Statement::ExportNamedDeclaration(it) => {
                let mut names = Vec::new();
                for specifier in &it.specifiers {
                    let symbol = match &specifier.local {
                        ModuleExportName::IdentifierReference(local) => effects.symbol(local),
                        _ => None,
                    };
                    let export = symbol.map_or(Export::Outside, Export::Local);
                    names.push(self.export_specifier(specifier, export));
                }
                self.links.push(Link {
                    span,
                    source: Source::Own,
                    clause: Some(Span::new(it.span.start + 6, it.span.end)),
                    names,
                });
            }
            Statement::ExportFromDeclaration(it) => {
                let from = target(&it.source.value.display().to_string());
                let mut names = Vec::new();
                for specifier in &it.specifiers {
                    let export = from.map_or(Export::Outside, |from| {
                        Export::From(from, name_of(&specifier.local))
                    });
                    names.push(self.export_specifier(specifier, export));
                }
                self.links.push(Link {
                    span,
                    source: Source::of(from),
                    clause: Some(Span::new(it.span.start + 6, it.source.span.start)),
                    names,
                });
            }
            Statement::ExportDeclaration(it) => {
                let has_effects = effects.declaration(&it.declaration);
                let part = self.push(span, has_effects);
                self.declare(&it.declaration, part, true);
            }
            Statement::ExportDefaultDeclaration(it) => {
                let has_effects = match &it.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(_) => false,
                    ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                        class.may_have_side_effects(effects)
                    }
                    ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => true,
                    other => other.to_expression().may_have_side_effects(effects),
                };
                let part = self.push(span, has_effects);
                let id = match &it.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(it) => it.id.as_ref(),
                    ExportDefaultDeclarationKind::ClassDeclaration(it) => it.id.as_ref(),
                    _ => None,
                };
                if let Some(id) = id {
                    self.declared.entry(id.symbol_id()).or_default().push(part);
                }
                self.exports
                    .insert("default".to_owned(), Export::Part(part));
            }
            _ => {
                if let Some(declaration) = statement.as_declaration() {
                    let part = self.push(span, effects.declaration(declaration));
                    self.declare(declaration, part, false);
                } else {
                    let mut has_effects = statement.may_have_side_effects(effects);
                    // `var` inside a statement.
                    has_effects |= !matches!(statement, Statement::ExpressionStatement(_));
                    self.push(span, has_effects);
                }
            }
        }
    }

    fn export_specifier(
        &mut self,
        specifier: &ExportSpecifier<'_>,
        export: Export,
    ) -> (Span, bool, Name) {
        let exported = name_of(&specifier.exported);
        self.exports.insert(exported.clone(), export);
        (specifier.span, true, Name::Export(exported))
    }

    fn push(&mut self, span: Span, has_effects: bool) -> usize {
        self.parts.push(Part {
            span,
            has_effects,
            uses: Vec::new(),
        });
        self.parts.len() - 1
    }

    fn declare(&mut self, declaration: &Declaration<'_>, part: usize, is_exported: bool) {
        declaration.bound_names(&mut |id| {
            let symbol = id.symbol_id();
            self.declared.entry(symbol).or_default().push(part);
            if is_exported {
                self.exports
                    .insert(id.name.to_string(), Export::Local(symbol));
            }
        });
    }

    /// `f.prototype = …` only matters to those who use `f`, if nothing else can be reached through
    /// it.
    fn attach_prototypes(
        &mut self,
        program: &Program<'_>,
        scoping: &Scoping,
        effects: &Effects<'_, '_>,
    ) {
        for statement in &program.body {
            let Statement::ExpressionStatement(it) = statement else {
                continue;
            };
            let Expression::AssignmentExpression(it) = &it.expression else {
                continue;
            };
            let AssignmentTarget::StaticMemberExpression(target) = &it.left else {
                continue;
            };
            let Expression::Identifier(object) = &target.object else {
                continue;
            };
            let Some(symbol) = effects.symbol(object) else {
                continue;
            };
            let is_fresh = scoping.symbol_flags(symbol).is_function()
                && !scoping.symbol_is_mutated(symbol)
                && self.declared.get(&symbol).is_some_and(|it| it.len() == 1);
            if it.operator != AssignmentOperator::Assign
                || target.property.name != "prototype"
                || !is_fresh
                || it.right.may_have_side_effects(effects)
            {
                continue;
            }
            let start = statement.span().start;
            if let Some(part) = self.parts.iter().position(|it| it.span.start == start) {
                self.parts[part].has_effects = false;
                self.declared.entry(symbol).or_default().push(part);
            }
        }
    }

    fn find_uses(&mut self, scoping: &Scoping, nodes: &AstNodes<'_>) {
        let root = scoping.root_scope_id();
        for symbol in scoping.iter_bindings_in(root) {
            let mut references = 0;
            let mut values = 0;
            for reference in scoping.get_resolved_references(symbol) {
                references += 1;
                if reference.is_type() && !reference.is_value() {
                    continue;
                }
                values += 1;
                let node = reference.node_id();
                let start = nodes.get_node(node).kind().span().start;
                let after = self.parts.partition_point(|part| part.span.start <= start);
                // Otherwise it's in `export { … }`.
                if let Some(part) = after.checked_sub(1)
                    && start < self.parts[part].span.end
                {
                    let path = path_of(node, nodes);
                    self.parts[part].uses.push(Use { symbol, path });
                }
            }
            if references > 0
                && values == 0
                && let Some(import) = self.imports.get_mut(&symbol)
            {
                import.name = Some(ONLY_TYPE.to_owned());
            }
        }
    }

    /// The modules it loads before anything is left out, in order.
    fn all_edges(&self) -> Vec<ModuleId> {
        self.evaluates
            .iter()
            .chain(&self.dynamic)
            .copied()
            .collect()
    }

    /// Those it still loads.
    fn kept_edges(&self, id: ModuleId, shapes: &[Self], reached: &Reached) -> Vec<ModuleId> {
        if self.is_whole {
            return self.all_edges();
        }
        let links = self.links.iter();
        links
            .filter(|link| link.stays(id, shapes, reached))
            .filter_map(|link| link.source.module())
            .chain(self.dynamic.iter().copied())
            .collect()
    }

    /// What is left of the module's source.
    fn render(
        &self,
        module: &Module,
        shapes: &[Self],
        reached: &Reached,
        keep_order: bool,
    ) -> String {
        let is_evaluated = reached.evaluated.contains(&module.id);
        if !is_evaluated && !keep_order {
            return String::new();
        }
        let mut source = module.source.as_bytes().to_vec();
        for (index, part) in self.parts.iter().enumerate() {
            if !reached.parts.contains(&(module.id, index)) {
                blank(&mut source, part.span);
            }
        }
        for link in &self.links {
            let stays = is_evaluated && link.stays(module.id, shapes, reached);
            let is_for_order = keep_order && link.source.module().is_some();
            if !stays && !is_for_order {
                blank(&mut source, link.span);
                continue;
            }
            let is_used = |name: &Name| reached.names.contains(&(module.id, name.clone()));
            if link.names.iter().all(|(.., name)| is_used(name)) {
                continue;
            }
            let Some(clause) = link.clause else { continue };
            link.keep(&mut source, clause, &is_used);
        }
        String::from_utf8(source).expect("whole characters are replaced by ASCII")
    }
}

impl Link {
    /// Whether the statement still does something.
    fn stays(&self, id: ModuleId, shapes: &[Shape], reached: &Reached) -> bool {
        let mut names = self.names.iter();
        if names.any(|(.., name)| reached.names.contains(&(id, name.clone()))) {
            return true;
        }
        match self.source {
            Source::Module(target) => {
                reached.evaluated.contains(&target)
                    && (self.clause.is_none() || !shapes[target.index()].is_optional)
            }
            Source::Outside => self.clause.is_none(),
            Source::Own => false,
        }
    }

    /// Leaves only the used names in the clause of an import or export.
    fn keep(&self, source: &mut [u8], clause: Span, is_used: &dyn Fn(&Name) -> bool) {
        let mut text = Vec::new();
        let mut braced = Vec::new();
        for (span, is_braced, name) in &self.names {
            if !is_used(name) {
                continue;
            }
            let name = &source[span.start as usize..span.end as usize];
            let (list, start) = if *is_braced {
                (&mut braced, b',')
            } else {
                (&mut text, b' ')
            };
            if !list.is_empty() || !is_braced {
                list.push(start);
            }
            list.extend(name);
        }
        if text.is_empty() || !braced.is_empty() {
            if !text.is_empty() {
                text.push(b',');
            }
            text.push(b'{');
            text.extend(braced);
            text.push(b'}');
        }
        blank(source, clause);
        let start = clause.start as usize;
        source[start..start + text.len()].copy_from_slice(&text);
        if !matches!(self.source, Source::Own) {
            let end = clause.end as usize;
            source[end - 4..end].copy_from_slice(b"from");
        }
    }
}

/// Replaces everything but line breaks by spaces.
fn blank(source: &mut [u8], span: Span) {
    for byte in &mut source[span.start as usize..span.end as usize] {
        if !matches!(byte, b'\n' | b'\r') {
            *byte = b' ';
        }
    }
}

fn name_of(name: &ModuleExportName<'_>) -> String {
    match name {
        ModuleExportName::IdentifierName(it) => it.name.to_string(),
        ModuleExportName::IdentifierReference(it) => it.name.to_string(),
        ModuleExportName::StringLiteral(it) => it.value.display().to_string(),
    }
}

/// The names of the properties that are read of a reference.
fn path_of(node: NodeId, nodes: &AstNodes<'_>) -> Vec<String> {
    let mut path = Vec::new();
    let mut current = node;
    loop {
        let span = nodes.get_node(current).kind().span();
        current = nodes.parent_id(current);
        match nodes.get_node(current).kind() {
            AstKind::StaticMemberExpression(it) if it.object.span() == span => {
                path.push(it.property.name.to_string());
            }
            _ => return path,
        }
    }
}

/// Decides whether statements of one module may have side effects.
struct Effects<'a, 's> {
    ast: &'s AstBuilder<'a>,
    scoping: &'s Scoping,
    is_optional: bool,
}

impl Effects<'_, '_> {
    fn symbol(&self, reference: &IdentifierReference<'_>) -> Option<SymbolId> {
        let id = reference.reference_id.get()?;
        self.scoping.get_reference(id).symbol_id()
    }

    fn declaration<'a>(&self, declaration: &Declaration<'a>) -> bool
    where
        Self: MayHaveSideEffectsContext<'a>,
    {
        match declaration {
            Declaration::VariableDeclaration(_)
            | Declaration::FunctionDeclaration(_)
            | Declaration::ClassDeclaration(_) => declaration.may_have_side_effects(self),
            _ => true,
        }
    }
}

impl<'a> GlobalContext<'a> for Effects<'a, '_> {
    fn is_global_reference(&self, reference: &IdentifierReference<'a>) -> bool {
        reference.reference_id.get().is_some() && self.symbol(reference).is_none()
    }
}

impl<'a> MayHaveSideEffectsContext<'a> for Effects<'a, '_> {
    fn annotations(&self) -> bool {
        true
    }

    fn manual_pure_functions(&self, _: &Expression) -> bool {
        false
    }

    fn property_read_side_effects(&self) -> PropertyReadSideEffects {
        // A package that may be left out as a whole doesn't rely on getters that run early.
        if self.is_optional {
            PropertyReadSideEffects::None
        } else {
            PropertyReadSideEffects::All
        }
    }

    fn unknown_global_side_effects(&self) -> bool {
        true
    }
}

impl<'a> GetAstBuilder<'a> for Effects<'a, '_> {
    type Builder = AstBuilder<'a>;

    fn builder(&self) -> &AstBuilder<'a> {
        self.ast
    }
}

impl<'a> GetAllocator<'a> for Effects<'a, '_> {
    fn allocator(&self) -> &'a Allocator {
        self.ast.allocator()
    }
}

impl<'a> ConstantEvaluationCtx<'a> for Effects<'a, '_> {}

/// What the `package.json` files say about side effects.
#[derive(Default)]
struct Packages(FxHashMap<PathBuf, Option<(PathBuf, SideEffects)>>);

#[derive(Clone)]
enum SideEffects {
    Any,
    /// Only in the files these patterns match.
    In(Vec<String>),
}

impl Packages {
    /// Whether the package says that the module has no side effects.
    fn has_no_effects(&mut self, path: &Path) -> bool {
        let Some(directory) = path.parent() else {
            return false;
        };
        let Some((root, SideEffects::In(patterns))) = self.of(directory) else {
            return false;
        };
        let Ok(relative) = path.strip_prefix(&root) else {
            return false;
        };
        let relative = relative.to_string_lossy();
        !patterns
            .iter()
            .any(|pattern| fast_glob::glob_match(pattern, &*relative))
    }

    /// The nearest package around a directory.
    fn of(&mut self, directory: &Path) -> Option<(PathBuf, SideEffects)> {
        if let Some(known) = self.0.get(directory) {
            return known.clone();
        }
        let found = match std::fs::read_to_string(directory.join("package.json")) {
            Ok(text) => {
                let package: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
                Some((
                    directory.to_owned(),
                    SideEffects::of(&package["sideEffects"]),
                ))
            }
            Err(_) => directory.parent().and_then(|parent| self.of(parent)),
        };
        self.0.insert(directory.to_owned(), found.clone());
        found
    }
}

impl SideEffects {
    fn of(value: &serde_json::Value) -> Self {
        let pattern = |it: &serde_json::Value| {
            let it = it.as_str()?;
            let it = it.strip_prefix("./").unwrap_or(it);
            // As bundlers do, one without a directory matches in all of them.
            Some(if it.contains('/') {
                it.trim_start_matches('/').to_owned()
            } else {
                format!("**/{it}")
            })
        };
        match value {
            serde_json::Value::Bool(false) => Self::In(Vec::new()),
            serde_json::Value::String(_) => Self::In(pattern(value).into_iter().collect()),
            serde_json::Value::Array(items) => Self::In(items.iter().filter_map(pattern).collect()),
            _ => Self::Any,
        }
    }
}
