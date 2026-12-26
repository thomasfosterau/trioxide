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

/// Resolves the names in parameters that oxc found in the body.
pub fn find(scoping: &mut Scoping, nodes: &AstNodes<'_>) {
    let mut found = Vec::new();
    for symbol in scoping.symbol_ids() {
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
    for (symbol, scope, reference) in found {
        resolve_outside(scoping, nodes, symbol, scope, reference);
    }
}

fn is_in_parameters(nodes: &AstNodes<'_>, node: NodeId, function: NodeId) -> bool {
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
