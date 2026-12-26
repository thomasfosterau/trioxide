//! `var`s that might as well be `let`s.
//!
//! A `var` belongs to the whole function and is `undefined` until its declaration runs, which
//! code compiled for older engines rarely uses. Where every use is after the declaration and in
//! the block around it, `let` means the same. Then the variable needs no value before, and it is
//! known to never be `undefined` for that reason.

use oxc_ast::AstKind;
use oxc_semantic::{AstNodes, Scoping, SymbolFlags};
use oxc_syntax::{node::NodeId, symbol::SymbolId};

/// Gives those variables the flags of a `let`.
pub fn find(scoping: &mut Scoping, nodes: &AstNodes<'_>) {
    let found: Vec<SymbolId> = scoping
        .symbol_ids()
        .filter(|symbol| is_block_variable(scoping, nodes, *symbol))
        .collect();
    for symbol in found {
        let flags = scoping.symbol_flags_mut(symbol);
        flags.remove(SymbolFlags::FunctionScopedVariable);
        flags.insert(SymbolFlags::BlockScopedVariable);
    }
}

fn is_block_variable(scoping: &Scoping, nodes: &AstNodes<'_>, symbol: SymbolId) -> bool {
    let flags = scoping.symbol_flags(symbol);
    let home = scoping.symbol_scope_id(symbol);
    if !flags.contains(SymbolFlags::FunctionScopedVariable)
        || flags.is_function()
        || flags.is_catch_variable()
        || home == scoping.root_scope_id()
        || !scoping.symbol_redeclarations(symbol).is_empty()
        || scoping.symbol_name(symbol) == "arguments"
    {
        return false;
    }
    let declarator = scoping.symbol_declaration(symbol);
    let AstKind::VariableDeclarator(it) = nodes.kind(declarator) else {
        return false;
    };
    let block = nodes.parent_id(nodes.parent_id(declarator));
    let (is_loop, is_item) = match nodes.kind(block) {
        AstKind::FunctionBody(_)
        | AstKind::BlockStatement(_)
        | AstKind::SwitchCase(_)
        | AstKind::StaticBlock(_) => (false, false),
        AstKind::ForStatement(_) => (true, false),
        AstKind::ForInStatement(_) | AstKind::ForOfStatement(_) => (true, true),
        _ => return false,
    };
    // Without a value it keeps that of the iteration before.
    if it.init.is_none() && !is_item {
        return false;
    }
    // It could be the variable of a `catch` around it that the declaration assigns.
    let scope = nodes.get_node(declarator).scope_id();
    let mut around = scoping.scope_ancestors(scope).take_while(|it| *it != home);
    if around.any(|it| {
        scoping
            .get_binding(it, scoping.symbol_ident(symbol))
            .is_some()
    }) {
        return false;
    }
    let mut is_captured = false;
    for reference in scoping.get_resolved_references(symbol) {
        match place(nodes, reference.node_id(), declarator, block, is_item) {
            Place::After => {}
            Place::Captured => is_captured = true,
            Place::Elsewhere => return false,
        }
    }
    // Functions of all iterations share a `var`.
    !is_captured || !is_loop && !is_repeated(nodes, block)
}

/// Where a use of a variable is.
enum Place {
    /// After the declaration and in the block.
    After,
    /// There, in a function that is made there.
    Captured,
    Elsewhere,
}

/// `is_item` says that the block is a loop that gives the variable its items.
fn place(
    nodes: &AstNodes<'_>,
    reference: NodeId,
    declarator: NodeId,
    block: NodeId,
    is_item: bool,
) -> Place {
    // Nodes are numbered in the order of the source.
    if reference < declarator || matches!(nodes.kind(reference), AstKind::Function(_)) {
        return Place::Elsewhere;
    }
    let mut place = Place::After;
    let mut child = reference;
    for node in nodes.ancestor_ids(reference) {
        if node == block {
            let is_in_body = !is_item
                || match nodes.kind(block) {
                    AstKind::ForInStatement(it) => it.body.node_id() == child,
                    AstKind::ForOfStatement(it) => it.body.node_id() == child,
                    _ => false,
                };
            return if is_in_body { place } else { Place::Elsewhere };
        }
        match nodes.kind(node) {
            AstKind::VariableDeclarator(_) if node == declarator => return Place::Elsewhere,
            // It may be called before.
            AstKind::Function(it) if it.is_declaration() => return Place::Elsewhere,
            AstKind::PropertyDefinition(_)
            | AstKind::AccessorProperty(_)
            | AstKind::StaticBlock(_) => return Place::Elsewhere,
            kind if kind.is_function_like() => place = Place::Captured,
            _ => {}
        }
        child = node;
    }
    Place::Elsewhere
}

/// Whether a loop around a node can run it more than once in a call of the function around it.
fn is_repeated(nodes: &AstNodes<'_>, node: NodeId) -> bool {
    let mut around = nodes.ancestor_kinds(node);
    around
        .find(|kind| kind.is_iteration_statement() || kind.is_function_like())
        .is_some_and(AstKind::is_iteration_statement)
}
