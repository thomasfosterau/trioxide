//! Declared functions that a program also passes around.
//!
//! ```ts
//! function reduce(state: State, action: Action): State { … }
//! const store = createStore(reduce, start);
//! ```
//!
//! A function expression makes something new like a literal does, so the translator knows where it
//! ends up and what calls there pass. A declaration is what direct calls look for, and as a value it
//! is an object that anything could call. This makes a constant of those that are values too. In a
//! function it goes before the first statement that mentions it, so that constants which it uses
//! have their values already. In a module it is the first statement, so that nothing runs before
//! it. Other modules could see an exported one earlier if they import each other, which this
//! leaves out. Async functions inside others become constants also if they are only called.

use oxc_ast::{
    AstKind,
    ast::{CallExpression, Expression, Function, ImportDeclarationSpecifier, Statement, TSType},
};
use oxc_semantic::{Semantic, SymbolFlags};
use oxc_span::{GetSpan as _, Span};
use oxc_syntax::{node::NodeId, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_analysis::first_uses::first_use;
use trioxide_common::ModuleId;
use trioxide_project::{ImportTarget, Module, ModuleGraph};

use crate::{
    helpers::reaches,
    text_edits::{Edit, apply, read},
};

/// How deep such functions can be in each other.
const MOST_ROUNDS: usize = 8;

/// Changes the sources of a program. Returns whether there was anything to change.
pub(crate) fn declare(graph: &mut ModuleGraph) -> bool {
    let mut has_any = false;
    for _ in 0..MOST_ROUNDS {
        let changed = changes(graph.modules());
        if changed.is_empty() {
            break;
        }
        has_any = true;
        for (place, source) in changed {
            let path = graph.modules()[place].path.clone();
            graph.set_source(&path, Some(source));
        }
    }
    has_any
}

/// The sources of the modules that change, by their places. Functions with others in them wait.
fn changes(modules: &[Module]) -> Vec<(usize, String)> {
    let places: FxHashMap<ModuleId, usize> = modules.iter().map(|it| it.id).zip(0..).collect();
    let mut passed: FxHashSet<(usize, String)> = FxHashSet::default();
    for module in modules {
        passed.extend(imported_values(module, &places));
    }
    let mut changed = Vec::new();
    for (place, module) in modules.iter().enumerate() {
        let source = &*module.source;
        if !module.source_type.is_typescript() || !source.contains("function") {
            continue;
        }
        let is_passed = |name: &str| passed.contains(&(place, name.to_owned()));
        let is_in_cycle = || {
            let targets = module.imports.iter().filter_map(|it| match it.target {
                ImportTarget::Module(id) => places.get(&id),
                _ => None,
            });
            targets
                .copied()
                .any(|it| reaches(modules, &places, it, place))
        };
        let edits = read(module, |semantic, _| {
            edits(semantic, source, &is_passed, &is_in_cycle)
        });
        if !edits.is_empty() {
            let whole = Span::new(0, u32::try_from(source.len()).unwrap_or(u32::MAX));
            changed.push((place, apply(source, whole, edits)));
        }
    }
    changed
}

/// The exports of other modules that a module uses as values.
fn imported_values(module: &Module, places: &FxHashMap<ModuleId, usize>) -> Vec<(usize, String)> {
    let targets: FxHashMap<&str, usize> = module
        .imports
        .iter()
        .filter_map(|it| match it.target {
            ImportTarget::Module(id) => Some((it.specifier.as_str(), *places.get(&id)?)),
            _ => None,
        })
        .collect();
    if targets.is_empty() {
        return Vec::new();
    }
    read(module, |semantic, body| {
        let mut found = Vec::new();
        for it in body {
            let Statement::ImportDeclaration(it) = it else {
                continue;
            };
            let Some(&from) = targets.get(it.source.value.as_str().unwrap_or_default()) else {
                continue;
            };
            for specifier in it.specifiers.iter().flatten() {
                if let ImportDeclarationSpecifier::ImportSpecifier(it) = specifier
                    && let Some(symbol) = it.local.symbol_id.get()
                    && uses(semantic, symbol) == Uses::Passed
                {
                    found.push((from, it.imported.name().to_string()));
                }
            }
        }
        found
    })
}

/// What a program does with a function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Uses {
    Called,
    /// It is also a value, but nothing in its module uses that as an object.
    Passed,
    Object,
}

fn uses(semantic: &Semantic<'_>, symbol: SymbolId) -> Uses {
    let mut found = Uses::Called;
    for reference in semantic.scoping().get_resolved_references(symbol) {
        if reference.is_write() {
            return Uses::Object;
        }
        if !reference.is_read() {
            continue;
        }
        let node = reference.node_id();
        let span = semantic.nodes().kind(node).span();
        match semantic.nodes().parent_kind(node) {
            AstKind::CallExpression(it) if it.callee.span() == span || gives_to_list(it) => {}
            AstKind::ExportSpecifier(_) => {}
            AstKind::NewExpression(it) if it.callee.span() == span => return Uses::Object,
            AstKind::StaticMemberExpression(_)
            | AstKind::ComputedMemberExpression(_)
            | AstKind::TaggedTemplateExpression(_)
            | AstKind::UnaryExpression(_)
            | AstKind::BinaryExpression(_)
            | AstKind::Class(_)
            | AstKind::ExportDefaultDeclaration(_) => return Uses::Object,
            _ => found = Uses::Passed,
        }
    }
    found
}

/// Whether a call looks like one of a method of lists that calls what it is given. The translator
/// has those call the function by its name.
pub(crate) fn gives_to_list(it: &CallExpression<'_>) -> bool {
    matches!(&it.callee, Expression::StaticMemberExpression(it) if matches!(
        it.property.name.as_str(),
        "every" | "filter" | "find" | "findIndex" | "findLast" | "findLastIndex" | "flatMap"
            | "forEach" | "map" | "reduce" | "reduceRight" | "some" | "sort" | "toSorted"
    ))
}

fn edits(
    semantic: &Semantic<'_>,
    source: &str,
    is_passed: &dyn Fn(&str) -> bool,
    is_in_cycle: &dyn Fn() -> bool,
) -> Vec<Edit> {
    let nodes = semantic.nodes();
    let mut found: Vec<Constant> = Vec::new();
    for node in nodes.iter() {
        let AstKind::Function(it) = node.kind() else {
            continue;
        };
        if let Some(constant) = constant(semantic, source, node.id(), it, is_passed, is_in_cycle) {
            found.push(constant);
        }
    }
    let spans: Vec<Span> = found.iter().map(|it| it.span).collect();
    found.retain(|it| {
        let mut others = spans.iter();
        !others.any(|other| *other != it.span && it.span.contains_inclusive(*other))
    });
    let mut edits: Vec<Edit> = found
        .iter()
        .map(|it| Edit {
            span: it.span,
            text: String::new(),
        })
        .collect();
    let mut firsts: FxHashMap<u32, Vec<Constant>> = FxHashMap::default();
    for it in found {
        firsts.entry(it.start).or_default().push(it);
    }
    for (start, constants) in firsts {
        let text = in_order(semantic, constants);
        // What comes first there can be one of them.
        match edits.iter_mut().find(|it| it.span.start == start) {
            Some(edit) => edit.text = text,
            None => edits.push(Edit::insert(start, text)),
        }
    }
    edits
}

/// The declarations of constants that go to one place. Those that others use come first.
fn in_order(semantic: &Semantic<'_>, mut constants: Vec<Constant>) -> String {
    let nodes = semantic.nodes();
    let is_used_by = |it: &Constant, other: &Constant| {
        let mut uses = semantic.scoping().get_resolved_references(it.symbol);
        uses.any(|it| {
            let span = nodes.kind(it.node_id()).span();
            other.span.contains_inclusive(span)
        })
    };
    let mut text = String::new();
    while !constants.is_empty() {
        let is_free = |it: &Constant| {
            let mut others = constants.iter().filter(|other| other.symbol != it.symbol);
            !others.any(|other| is_used_by(other, it))
        };
        let next = constants.iter().position(is_free).unwrap_or(0);
        text.push_str(&constants.remove(next).text);
    }
    text
}

/// A function declaration that becomes a constant.
struct Constant {
    symbol: SymbolId,
    /// What declares it now.
    span: Span,
    /// Where the constant goes.
    start: u32,
    text: String,
}

/// The constant that a function declaration becomes, if it does.
fn constant(
    semantic: &Semantic<'_>,
    source: &str,
    node: NodeId,
    it: &Function<'_>,
    is_passed: &dyn Fn(&str) -> bool,
    is_in_cycle: &dyn Fn() -> bool,
) -> Option<Constant> {
    let id = it.id.as_ref().filter(|_| it.is_declaration())?;
    it.body.as_ref()?;
    let symbol = id.symbol_id.get()?;
    let scoping = semantic.scoping();
    // Others are functions with several signatures, or namespaces too.
    if scoping.symbol_flags(symbol) - SymbolFlags::AsyncOrGeneratorFunction != SymbolFlags::Function
        || !scoping.symbol_redeclarations(symbol).is_empty()
    {
        return None;
    }
    let returned = it.return_type.as_ref().map(|it| &it.type_annotation);
    if matches!(returned, Some(TSType::TSTypePredicate(it)) if it.asserts) {
        return None;
    }
    let nodes = semantic.nodes();
    let mut parent = nodes.parent_node(node);
    let mut span = it.span;
    let is_exported = matches!(parent.kind(), AstKind::ExportDeclaration(_));
    if is_exported {
        span = parent.kind().span();
        parent = nodes.parent_node(parent.id());
    }
    let (statements, directives) = match parent.kind() {
        AstKind::Program(it) => (&it.body, &it.directives),
        AstKind::FunctionBody(it) => (&it.statements, &it.directives),
        _ => return None,
    };
    let is_value = match uses(semantic, symbol) {
        Uses::Passed => true,
        Uses::Called => {
            // Calls only know declared async functions that are outside of others.
            let is_inside = matches!(parent.kind(), AstKind::FunctionBody(_));
            is_exported && is_passed(id.name.as_str()) || is_inside && it.r#async && !it.generator
        }
        Uses::Object => false,
    };
    if !is_value || is_exported && is_in_cycle() {
        return None;
    }
    let is_import = |it: &&Statement<'_>| matches!(it, Statement::ImportDeclaration(_));
    let imports = statements.iter().take_while(is_import).last();
    let after = imports.map(|it| it.span().end);
    let after = after.or_else(|| directives.last().map(|it| it.span.end));
    let first = first_use(scoping, nodes, node).map(|it| nodes.kind(it).span().start);
    let start = first.or(after);
    let start =
        start.unwrap_or_else(|| statements.first().map_or(span.start, |it| it.span().start));
    let export = if is_exported { "export " } else { "" };
    let suspends = if it.r#async { "async " } else { "" };
    let star = if it.generator { "*" } else { "" };
    let rest = Span::new(id.span.end, it.span.end).source_text(source);
    let name = id.name;
    let text = format!("\n{export}const {name} = {suspends}function{star} {rest};\n");
    Some(Constant {
        symbol,
        span,
        start,
        text,
    })
}
