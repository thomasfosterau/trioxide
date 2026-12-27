//! Finds the parameters that functions only call, or pass on to other such parameters. Nothing can
//! tell a function in one from another function that calls it. So where the program knows of what
//! kind the functions are that it passes, one that it knows nothing of can be made one of the kind.

use oxc_ast::{
    AstKind,
    ast::{Argument, CallExpression, Expression, MethodDefinitionKind},
};
use oxc_semantic::AstNodes;
use oxc_syntax::{node::NodeId, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Direct, Draft, FunctionPlace};
use crate::Graph;

/// A parameter of a function in the module at this place.
type Parameter = (usize, SymbolId);

/// Finds them for all modules.
pub(super) fn find(drafts: &[Draft<'_, '_>], graph: &Graph<'_>) -> Vec<FxHashSet<SymbolId>> {
    let mut found: Vec<FxHashSet<SymbolId>> = vec![FxHashSet::default(); drafts.len()];
    let mut passes: Vec<(Parameter, Parameter)> = Vec::new();
    let methods = methods(drafts, graph);
    for (place, draft) in drafts.iter().enumerate() {
        let arguments = arguments(place, drafts, &|name| {
            let key = (graph.0[place].is_library, name.to_owned());
            methods.get(&key).map(Vec::as_slice)
        });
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
    arguments: &FxHashMap<NodeId, Vec<Parameter>>,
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
            to.extend(other);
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

/// The methods with a name of the program's own classes or, with `true`, of those of the modules
/// that come with the compiler.
type Methods = FxHashMap<(bool, String), Vec<FunctionPlace>>;

fn methods(drafts: &[Draft<'_, '_>], graph: &Graph<'_>) -> Methods {
    let mut found = Methods::default();
    for (place, draft) in drafts.iter().enumerate() {
        for node in draft.collector.nodes.iter() {
            if let AstKind::MethodDefinition(it) = node.kind()
                && it.kind == MethodDefinitionKind::Method
                && let Some(name) = it.key.static_name()
                && let Some(name) = name.as_str()
            {
                let function = (place, it.value.node_id.get());
                found
                    .entry((graph.0[place].is_library, name.to_owned()))
                    .or_default()
                    .push(function);
            }
        }
    }
    found
}

/// The parameters that calls in a module give each of their arguments to: those of a function that
/// is called directly, or of all methods with the name. If a call turns out to be one of something
/// else, then [`keep_foreign`](crate::structs) finds it.
fn arguments<'m>(
    place: usize,
    drafts: &[Draft<'_, '_>],
    methods: &dyn Fn(&str) -> Option<&'m [FunctionPlace]>,
) -> FxHashMap<NodeId, Vec<Parameter>> {
    let draft = &drafts[place];
    let mut found: FxHashMap<NodeId, Vec<Parameter>> = FxHashMap::default();
    for node in draft.collector.nodes.iter() {
        let AstKind::CallExpression(call) = node.kind() else {
            continue;
        };
        let id = call.node_id.get();
        let own = draft.direct_calls.get(&id).map(|it| (place, *it));
        let function = own.or_else(|| draft.imported_calls.get(&id).copied());
        if let Some((home, function)) = function {
            // Another gets its arguments as values.
            if let Some(direct) = drafts[home].direct.get(&function)
                && !direct.needs_object
            {
                give(call, home, direct, &mut found);
            }
        } else if let Expression::StaticMemberExpression(member) = &call.callee
            && let Some(named) = methods(member.property.name.as_str())
        {
            let directs = named.iter().map(|(home, function)| {
                let direct = drafts[*home].direct.get(function)?;
                Some((*home, direct))
            });
            if let Some(directs) = directs.collect::<Option<Vec<_>>>() {
                for (home, direct) in directs {
                    give(call, home, direct, &mut found);
                }
            }
        }
    }
    found
}

/// Notes the parameters of a function that a call gives its arguments to.
fn give(
    call: &CallExpression<'_>,
    home: usize,
    direct: &Direct,
    found: &mut FxHashMap<NodeId, Vec<Parameter>>,
) {
    let count = direct.parameters.len() - usize::from(direct.rest().is_some());
    let arguments = call.arguments.iter().take(count);
    let arguments = arguments.map_while(Argument::as_expression);
    for (argument, symbol) in arguments.zip(&direct.parameters) {
        let to = found.entry(argument.node_id()).or_default();
        to.push((home, *symbol));
    }
}
