//! Which modules a program needs the namespace objects of.
//!
//! Anything can happen to the exports of such an object, so the program can't know every call of
//! them. `import * as shapes from "./shapes.js"` needs none as long as it only reads
//! `shapes.area`: that is the export itself.

use oxc_ast::{
    AstKind,
    ast::{Argument, Expression, ImportExpression},
};
use oxc_semantic::{AstNodes, Scoping};
use oxc_span::GetSpan as _;
use oxc_syntax::{node::NodeId, symbol::SymbolId};
use rustc_hash::FxHashSet;

use trioxide_common::ModuleId;

use crate::module::{DEFER, ExportEntry, Graph, ImportName, Module, Resolved};

/// The modules whose namespace objects something uses.
#[derive(Debug, Default)]
pub struct Namespaces {
    pub used: FxHashSet<ModuleId>,
    /// Those that `import defer` makes, which run the module.
    pub deferred: FxHashSet<ModuleId>,
}

impl Namespaces {
    fn insert(&mut self, id: ModuleId, is_deferred: bool) -> bool {
        if is_deferred {
            self.deferred.insert(id)
        } else {
            self.used.insert(id)
        }
    }
}

impl Graph<'_> {
    pub fn namespaces(&self) -> Namespaces {
        let mut found = Namespaces::default();
        let mut left: Vec<(ModuleId, bool)> = Vec::new();
        for (place, module) in self.0.iter().enumerate() {
            let request = |specifier: &String| {
                let target = module.requests.get(specifier)?;
                Some((*target, specifier.starts_with(DEFER)))
            };
            left.extend(module.dynamic.iter().filter_map(request));
            if module.is_library {
                // Programs get the objects of Node's modules, with all that they export.
                left.extend(module.exports.iter().filter_map(|(_, entry)| match entry {
                    ExportEntry::Namespace(specifier)
                    | ExportEntry::DeferredNamespace(specifier) => request(specifier),
                    _ => None,
                }));
            }
            for (local, (specifier, name)) in &module.imports {
                let Some((target, is_deferred)) = request(specifier) else {
                    continue;
                };
                let object = match name {
                    ImportName::Named(name) => match self.resolve_export(target, name) {
                        Some(Resolved::Namespace(id)) => (id, false),
                        Some(Resolved::DeferredNamespace(id)) => (id, true),
                        _ => continue,
                    },
                    _ => (target, is_deferred),
                };
                if self.members_read(place, *local).is_none() {
                    left.push(object);
                }
            }
        }
        while let Some((id, is_deferred)) = left.pop() {
            if !found.insert(id, is_deferred) {
                continue;
            }
            for name in self.exported_names(id) {
                match self.resolve_export(id, &name) {
                    Some(Resolved::Namespace(id)) => left.push((id, false)),
                    Some(Resolved::DeferredNamespace(id)) => left.push((id, true)),
                    _ => {}
                }
            }
        }
        found
    }

    /// The exports that a module reads from the namespace object that it imports as `local`, if it
    /// does nothing else with that.
    pub fn members_read(&self, place: usize, local: SymbolId) -> Option<Vec<(ModuleId, SymbolId)>> {
        let module = &self.0[place];
        let (specifier, name) = module.imports.get(&local)?;
        let target = *module.requests.get(specifier)?;
        if module.is_library || matches!(name, ImportName::Required | ImportName::DeferredNamespace)
        {
            return None;
        }
        let mut read = Vec::new();
        for reference in module.scoping.get_resolved_references(local) {
            let node = reference.node_id();
            // What an export passes on is only used if something uses that.
            let is_passed_on =
                matches!(module.nodes.parent_kind(node), AstKind::ExportSpecifier(_));
            if reference.is_type() || is_passed_on {
                continue;
            }
            if *name != ImportName::Namespace {
                return None;
            }
            let name = member_read(module, node)?;
            match self.resolve_export(target, &name)? {
                Resolved::Variable(id, symbol) => read.push((id, symbol)),
                Resolved::Default(_) => {}
                Resolved::Namespace(_) | Resolved::DeferredNamespace(_) => return None,
            }
        }
        Some(read)
    }
}

/// The name in `ns.name` where `ns` is `node`, if its value is all that the program uses of it.
fn member_read(module: &Module<'_>, node: NodeId) -> Option<String> {
    let nodes = &module.nodes;
    let member = nodes.parent_id(node);
    let AstKind::StaticMemberExpression(it) = nodes.kind(member) else {
        return None;
    };
    let span = it.span;
    let is_value = match nodes.parent_kind(member) {
        // The object is `this` in the function.
        AstKind::CallExpression(call) => call.callee.span() != span,
        AstKind::TaggedTemplateExpression(it) => it.tag.span() != span,
        AstKind::ParenthesizedExpression(_)
        | AstKind::ChainExpression(_)
        | AstKind::TSAsExpression(_)
        | AstKind::TSSatisfiesExpression(_)
        | AstKind::TSNonNullExpression(_)
        | AstKind::TSInstantiationExpression(_)
        | AstKind::TSTypeAssertion(_)
        | AstKind::UpdateExpression(_)
        | AstKind::ForInStatement(_)
        | AstKind::ForOfStatement(_)
        | AstKind::ArrayAssignmentTarget(_)
        | AstKind::AssignmentTargetWithDefault(_)
        | AstKind::AssignmentTargetPropertyProperty(_)
        | AstKind::AssignmentTargetRest(_) => false,
        AstKind::AssignmentExpression(it) => it.right.span() == span,
        AstKind::UnaryExpression(it) => !it.operator.is_delete(),
        _ => true,
    };
    (is_value && !it.optional).then(|| it.property.name.to_string())
}

/// What an `import()` gets, if that is a parameter of a function which is only ever called with
/// constant texts: `const load = (name) => import(name); load("node:crypto")`.
pub fn given_specifiers<'a>(
    scoping: &Scoping,
    nodes: &AstNodes<'a>,
    it: &ImportExpression<'a>,
) -> Option<Vec<&'a str>> {
    // Code in texts could call it too.
    let unresolved = scoping.root_unresolved_references();
    if unresolved.keys().any(|name| name == "eval") {
        return None;
    }
    let Expression::Identifier(id) = it.source.without_parentheses() else {
        return None;
    };
    let parameter = scoping
        .get_reference(id.reference_id.get()?)
        .symbol_id()
        .filter(|it| !scoping.symbol_is_mutated(*it))?;
    let declaration = scoping.symbol_declaration(parameter);
    let AstKind::FormalParameter(own) = nodes.kind(declaration) else {
        return None;
    };
    if own.initializer.is_some() || !own.pattern.is_binding_identifier() {
        return None;
    }
    let list = nodes.parent_id(declaration);
    let AstKind::FormalParameters(params) = nodes.kind(list) else {
        return None;
    };
    let index = params.items.iter().position(|it| it.span == own.span)?;
    let function = nodes.parent_id(list);
    // `arguments[0] = name` can assign to the parameter.
    let mut arguments = unresolved
        .iter()
        .filter(|(name, _)| *name == "arguments")
        .flat_map(|(_, references)| references);
    if arguments.any(|it| {
        let node = scoping.get_reference(*it).node_id();
        nodes.ancestor_ids(node).any(|it| it == function)
    }) {
        return None;
    }
    let symbol = match (nodes.kind(function), nodes.parent_kind(function)) {
        (AstKind::ArrowFunctionExpression(_), AstKind::VariableDeclarator(it)) => {
            it.id.get_binding_identifier()?.symbol_id.get()?
        }
        (AstKind::Function(it), _) if it.is_declaration() => it.id.as_ref()?.symbol_id.get()?,
        _ => return None,
    };
    // Other modules call it if the declaration is exported.
    let is_exported = nodes.ancestor_kinds(function).take(3).any(|it| {
        matches!(
            it,
            AstKind::ExportDeclaration(_) | AstKind::ExportDefaultDeclaration(_)
        )
    });
    if is_exported
        || scoping.symbol_is_mutated(symbol)
        || !scoping.symbol_redeclarations(symbol).is_empty()
    {
        return None;
    }
    let mut given = Vec::new();
    for reference in scoping.get_resolved_references(symbol) {
        let node = reference.node_id();
        let AstKind::CallExpression(call) = nodes.parent_kind(node) else {
            return None;
        };
        if call.callee.span() != nodes.kind(node).span()
            || call.arguments.iter().any(Argument::is_spread)
        {
            return None;
        }
        let Expression::StringLiteral(text) = call.arguments.get(index)?.as_expression()? else {
            return None;
        };
        given.push(text.value.as_str()?);
    }
    Some(given)
}
