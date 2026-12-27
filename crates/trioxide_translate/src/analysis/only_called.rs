//! Finds the parameters that functions only call, or pass on to other such parameters. Nothing can
//! tell a function in one from another function that calls it. So where the program knows of what
//! kind the functions are that it passes, one that it knows nothing of can be made one of the kind.

use oxc_ast::{AstKind, ast::Argument};
use oxc_semantic::AstNodes;
use oxc_syntax::{node::NodeId, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

use super::Draft;

/// A parameter of a function in the module at this place.
type Parameter = (usize, SymbolId);

/// Finds them for all modules.
pub(super) fn find(drafts: &[Draft<'_, '_>]) -> Vec<FxHashSet<SymbolId>> {
    let mut found: Vec<FxHashSet<SymbolId>> = vec![FxHashSet::default(); drafts.len()];
    let mut passes: Vec<(Parameter, Parameter)> = Vec::new();
    for (place, draft) in drafts.iter().enumerate() {
        let arguments = arguments(place, drafts);
        let parameters = draft.direct.values().flat_map(|direct| {
            let count = direct.parameters.len() - usize::from(direct.rest().is_some());
            direct.parameters.iter().take(count)
        });
        for symbol in parameters {
            if let Some(to) = passed_to(draft, *symbol, &arguments) {
                found[place].insert(*symbol);
                passes.extend(to.into_iter().map(|to| ((place, *symbol), to)));
            }
        }
    }
    loop {
        let is_found = |(place, symbol): &Parameter| found[*place].contains(symbol);
        let lost = passes
            .iter()
            .filter(|(of, to)| is_found(of) && !is_found(to));
        let lost: Vec<Parameter> = lost.map(|it| it.0).collect();
        if lost.is_empty() {
            return found;
        }
        for (place, symbol) in lost {
            found[place].remove(&symbol);
        }
    }
}

/// The parameters that code passes a parameter on to, if all else it does with that is calling it.
fn passed_to(
    draft: &Draft<'_, '_>,
    symbol: SymbolId,
    arguments: &FxHashMap<NodeId, Parameter>,
) -> Option<Vec<Parameter>> {
    let (scoping, nodes) = (draft.collector.scoping, draft.collector.nodes);
    let is_plain = draft
        .variables
        .get(&symbol)
        .is_some_and(|it| !it.is_checked)
        && !scoping.symbol_is_mutated(symbol)
        && scoping.symbol_redeclarations(symbol).is_empty();
    if !is_plain {
        return None;
    }
    let mut to = Vec::new();
    for reference in scoping.get_resolved_references(symbol) {
        let node = reference.node_id();
        if let Some(other) = arguments.get(&result(node, nodes)) {
            to.push(*other);
            continue;
        }
        let is_call = matches!(nodes.parent_kind(node), AstKind::CallExpression(call)
            if !call.optional
                && call.callee.node_id() == node
                && !call.arguments.iter().any(Argument::is_spread));
        if !is_call {
            return None;
        }
    }
    Some(to)
}

/// The outermost expression around a node that evaluates to the same value whenever it uses that.
fn result(node: NodeId, nodes: &AstNodes<'_>) -> NodeId {
    let is_result = match nodes.parent_kind(node) {
        AstKind::ParenthesizedExpression(_) => true,
        AstKind::ConditionalExpression(it) => it.test.node_id() != node,
        AstKind::LogicalExpression(it) => it.right.node_id() == node,
        _ => false,
    };
    if is_result {
        return result(nodes.parent_id(node), nodes);
    }
    node
}

/// The parameters that direct calls in a module give each of their arguments to.
fn arguments(place: usize, drafts: &[Draft<'_, '_>]) -> FxHashMap<NodeId, Parameter> {
    let draft = &drafts[place];
    let mut found = FxHashMap::default();
    for node in draft.collector.nodes.iter() {
        let AstKind::CallExpression(call) = node.kind() else {
            continue;
        };
        let id = call.node_id.get();
        let own = draft.direct_calls.get(&id).map(|it| (place, *it));
        let Some((home, function)) = own.or_else(|| draft.imported_calls.get(&id).copied()) else {
            continue;
        };
        let direct = drafts[home].direct.get(&function);
        // Another gets its arguments as values.
        let Some(direct) = direct.filter(|it| !it.needs_object) else {
            continue;
        };
        let count = direct.parameters.len() - usize::from(direct.rest().is_some());
        let arguments = call.arguments.iter().take(count);
        let arguments = arguments.map_while(Argument::as_expression);
        for (argument, symbol) in arguments.zip(&direct.parameters) {
            found.insert(argument.node_id(), (home, *symbol));
        }
    }
    found
}
