//! What a function's parameters can't see of its body.
//!
//! oxc has one scope for both, so in `(x = y) => { let y; }` it takes the `y` of the parameters
//! for that of the body. ECMA-262 evaluates parameters in an environment around the body's
//! (§10.2.11), where the name means what it does outside of the function.

use oxc_ast::AstKind;
use oxc_semantic::{AstNodes, Scoping};
use oxc_syntax::{
    node::NodeId,
    reference::{Reference, ReferenceId},
    scope::ScopeId,
    symbol::SymbolId,
};

use crate::{arguments, direct_evals::SCOPE};

/// Resolves the names in parameters that oxc found in the body.
pub fn find(scoping: &mut Scoping, nodes: &AstNodes<'_>) {
    let mut found = Vec::new();
    let mut objects = Vec::new();
    let own = scoping.root_unresolved_references().get(arguments::OWN);
    for reference in own.into_iter().flatten() {
        // Like the objects of `eval`, but each function has one of the same name.
        let scope = scoping.get_reference(*reference).scope_id();
        let mut around = scoping.scope_ancestors(scope);
        let symbol = around.find_map(|it| scoping.get_binding(it, arguments::OWN.into()));
        objects.extend(symbol.map(|symbol| (symbol, arguments::OWN.to_owned(), *reference)));
    }
    for symbol in scoping.symbol_ids() {
        if scoping.symbol_name(symbol) == arguments::OWN {
            continue;
        }
        if scoping.symbol_name(symbol).starts_with(SCOPE) {
            // The body starts with it, but it exists before the parameters, where oxc doesn't see it.
            let name = scoping.symbol_name(symbol).to_owned();
            let unresolved = scoping.root_unresolved_references();
            let unresolved = unresolved.get(name.as_str()).into_iter().flatten();
            objects.extend(unresolved.map(|reference| (symbol, name.clone(), *reference)));
            continue;
        }
        let scope = scoping.symbol_scope_id(symbol);
        let function = scoping.get_node_id(scope);
        let own_name = match nodes.kind(function) {
            AstKind::Function(it) => it.id.as_ref().and_then(|id| id.symbol_id.get()),
            AstKind::ArrowFunctionExpression(_) => None,
            _ => continue,
        };
        let mut declarations = scoping.symbol_declarations(symbol);
        if own_name == Some(symbol)
            || declarations.any(|it| it == function || is_in_parameters(nodes, it, function))
        {
            continue;
        }
        let references = scoping.get_resolved_reference_ids(symbol).iter();
        found.extend(references.filter_map(|id| {
            let node = scoping.get_reference(*id).node_id();
            is_in_parameters(nodes, node, function).then_some((symbol, scope, *id))
        }));
    }
    for (symbol, name, reference) in objects {
        scoping.delete_root_unresolved_reference(name.as_str().into(), reference);
        scoping.get_reference_mut(reference).set_symbol_id(symbol);
        scoping.add_resolved_reference(symbol, reference);
    }
    for (symbol, scope, reference) in found {
        resolve_outside(scoping, nodes, symbol, scope, reference);
    }
}

pub fn is_in_parameters(nodes: &AstNodes<'_>, node: NodeId, function: NodeId) -> bool {
    let mut around = nodes
        .ancestor_ids(node)
        .take_while(|it| *it != function)
        .skip_while(|it| nodes.parent_id(*it) != function);
    around
        .next()
        .is_some_and(|it| matches!(nodes.kind(it), AstKind::FormalParameters(_)))
}

/// Has a reference to `symbol` mean what its name does around `scope`.
pub fn resolve_outside(
    scoping: &mut Scoping,
    nodes: &AstNodes<'_>,
    symbol: SymbolId,
    scope: ScopeId,
    reference: ReferenceId,
) {
    let name = scoping.symbol_name(symbol).to_owned();
    let has_arguments =
        |scope| matches!(nodes.kind(scoping.get_node_id(scope)), AstKind::Function(_));
    let mut outer = None;
    if !(name == "arguments" && has_arguments(scope)) {
        for scope in scoping.scope_ancestors(scope).skip(1) {
            outer = scoping.get_binding(scope, name.as_str().into());
            if outer.is_some() || name == "arguments" && has_arguments(scope) {
                break;
            }
        }
    }
    scoping.delete_resolved_reference(symbol, reference);
    if let Some(outer) = outer {
        scoping.get_reference_mut(reference).set_symbol_id(outer);
        scoping.add_resolved_reference(outer, reference);
        return;
    }
    let old = scoping.get_reference(reference);
    let unresolved = Reference::new(old.node_id(), old.scope_id(), old.flags());
    *scoping.get_reference_mut(reference) = unresolved;
    scoping.add_root_unresolved_reference(name.as_str().into(), reference);
}
