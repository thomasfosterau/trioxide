//! Rest parameters that a function only passes on or reads, which need no array.
//!
//! `(...args) => original(...args)` makes an array only to take it apart again. If a function does
//! nothing with the array but spread it, pass it to `apply`, and read its length and elements, then
//! nothing can tell whether there is one, and the arguments can stay where the caller has them.

use oxc_ast::{
    AstKind,
    ast::{BindingPattern, CallExpression, Expression, FormalParameters},
};
use oxc_syntax::{node::NodeId, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    analysis::applied,
    module::{Links, Module, Variable},
    stack::{code_of, is_read},
    statics::resolve,
};

/// The variables of these parameters. The program must not change how arrays are iterated.
pub fn find(module: &Module<'_>, links: &Links) -> FxHashSet<SymbolId> {
    let functions = module.nodes.iter();
    let rests = functions.filter_map(|node| Some((node.id(), rest_of(node.kind())?)));
    let slices = rests.filter(|(function, symbol)| is_slice(module, links, *function, *symbol));
    slices.map(|(_, symbol)| symbol).collect()
}

/// The rest parameter of a function that has its arguments for as long as it runs.
fn rest_of(kind: AstKind<'_>) -> Option<SymbolId> {
    let params: &FormalParameters<'_> = match kind {
        AstKind::Function(it) if !it.r#async && !it.generator => &it.params,
        AstKind::ArrowFunctionExpression(it) if !it.r#async => &it.params,
        _ => return None,
    };
    let rest = params.rest.as_ref()?;
    match &rest.rest.argument {
        BindingPattern::BindingIdentifier(id) if rest.decorators.is_empty() => id.symbol_id.get(),
        _ => None,
    }
}

fn is_slice(module: &Module<'_>, links: &Links, function: NodeId, symbol: SymbolId) -> bool {
    let (nodes, scoping) = (&module.nodes, &module.scoping);
    if links.opaque.contains(&symbol)
        || scoping.symbol_is_mutated(symbol)
        || !scoping.symbol_redeclarations(symbol).is_empty()
    {
        return false;
    }
    let mut references = scoping.get_resolved_references(symbol);
    references.all(|reference| {
        let node = reference.node_id();
        let around = nodes.ancestor_kinds(node).take_while(|it| {
            !matches!(
                it,
                AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)
            )
        });
        // A default value could use it too early, and a closure could use it too late.
        let is_in_body = !around
            .into_iter()
            .any(|it| matches!(it, AstKind::FormalParameters(_)));
        is_in_body
            && code_of(nodes, node) == Some(function)
            && match nodes.parent_kind(node) {
                AstKind::SpreadElement(_) => !is_kept(module, nodes.parent_id(node)),
                AstKind::CallExpression(it) => is_applied(it, node),
                _ => is_read(nodes, node),
            }
    })
}

/// Whether an argument is one of `super(…)` in a class that extends `Array`, which keeps them.
fn is_kept(module: &Module<'_>, argument: NodeId) -> bool {
    let nodes = &module.nodes;
    let AstKind::CallExpression(call) = nodes.parent_kind(argument) else {
        return false;
    };
    let mut around = nodes.ancestor_kinds(argument);
    let class = around.find_map(|it| match it {
        AstKind::Class(it) => Some(it),
        _ => None,
    });
    let heritage = class.and_then(|it| it.heritage.as_ref());
    matches!(call.callee, Expression::Super(_))
        && heritage.is_some_and(
            |it| matches!(&it.expression, Expression::Identifier(id) if id.name == "Array"),
        )
}

/// Whether a call is `f.apply(…, list)`, where `list` is the node.
fn is_applied(it: &CallExpression<'_>, list: NodeId) -> bool {
    applied(it).is_some_and(|(_, [_, last])| last.node_id() == list)
}

/// Which of the functions that only one name stands for should keep their rest parameter, instead
/// of taking a list: those that pass it to code that the compiler doesn't know, which couldn't be
/// given the list.
pub fn passed_on(
    modules: &[Module<'_>],
    links: &[Links],
    functions: &FxHashMap<Variable, usize>,
) -> FxHashSet<Variable> {
    // The functions of `functions` that each passes it to.
    let mut found: FxHashMap<Variable, Vec<Variable>> = FxHashMap::default();
    for (place, (module, links)) in modules.iter().zip(links).enumerate() {
        for node in module.nodes.iter() {
            let AstKind::Function(it) = node.kind() else {
                continue;
            };
            let name = it.id.as_ref().filter(|_| it.is_declaration());
            let Some(function) = name.and_then(|id| Some((place, id.symbol_id.get()?))) else {
                continue;
            };
            let Some(rest) = rest_of(node.kind()) else {
                continue;
            };
            if !functions.contains_key(&function) || !is_slice(module, links, node.id(), rest) {
                continue;
            }
            let mut known = Vec::new();
            let mut is_passed_on = false;
            for reference in module.scoping.get_resolved_references(rest) {
                match receiver(module, reference.node_id()) {
                    Some(Expression::Identifier(id)) => {
                        let callee = resolve(module, links, place, id);
                        match callee.filter(|it| functions.contains_key(it)) {
                            Some(callee) => known.push(callee),
                            None => is_passed_on |= callee.is_some(),
                        }
                    }
                    Some(_) => is_passed_on = true,
                    None => {}
                }
            }
            if is_passed_on {
                found.insert(function, known);
            }
        }
    }
    // The others would have to make an array for a function that takes a list.
    loop {
        let takes_list = |it: &Variable| !found.contains_key(it);
        let last: Vec<Variable> = found
            .iter()
            .filter(|(_, known)| known.iter().any(takes_list))
            .map(|(function, _)| *function)
            .collect();
        if last.is_empty() {
            return found.into_keys().collect();
        }
        for function in last {
            found.remove(&function);
        }
    }
}

/// What a use of a rest parameter passes it to: a function, or the object with the method. A
/// global has no symbol.
fn receiver<'m, 'a>(module: &'m Module<'a>, node: NodeId) -> Option<&'m Expression<'a>> {
    let nodes = &module.nodes;
    let parent = nodes.parent_node(node);
    let mut callee = match parent.kind() {
        AstKind::SpreadElement(_) => match nodes.parent_kind(parent.id()) {
            AstKind::CallExpression(it) => &it.callee,
            AstKind::NewExpression(it) => &it.callee,
            _ => return None,
        },
        AstKind::CallExpression(it) => &applied(it)?.0.object,
        _ => return None,
    };
    while let Some(member) = callee.as_member_expression() {
        callee = member.object();
    }
    Some(callee)
}
