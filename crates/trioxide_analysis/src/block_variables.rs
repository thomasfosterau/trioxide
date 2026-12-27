//! `var`s that might as well be `let`s.
//!
//! A `var` belongs to the whole function and is `undefined` until its declaration runs, which
//! code compiled for older engines rarely uses. Where every use is after the declaration and in
//! the block around it, `let` means the same, and nothing sees it `undefined` for that reason.

use oxc_ast::AstKind;
use oxc_semantic::{AstNodes, Scoping, SymbolFlags};
use oxc_syntax::{node::NodeId, symbol::SymbolId};

/// How many function declarations that use a variable, or use others that do, this looks at. More
/// would take long in bundles that are one large function.
const MOST_FUNCTIONS: usize = 64;

/// The declarations of such a variable, each with uses of its own, or nothing if it is another one.
pub fn declarators(
    scoping: &Scoping,
    nodes: &AstNodes<'_>,
    symbol: SymbolId,
) -> Option<Vec<NodeId>> {
    let flags = scoping.symbol_flags(symbol);
    if !flags.contains(SymbolFlags::FunctionScopedVariable)
        || flags.is_function()
        || flags.is_catch_variable()
        || matches!(scoping.symbol_name(symbol), "arguments" | "let")
    {
        return None;
    }
    let all = scoping.symbol_redeclarations(symbol);
    let all: Vec<NodeId> = all.iter().map(|it| it.declaration).collect();
    // `var [x, x] = …` declares it twice at once, which no `let` can.
    if (1..all.len()).any(|it| all[..it].contains(&all[it])) {
        return None;
    }
    let mut declarators = vec![scoping.symbol_declaration(symbol)];
    for it in all {
        if !declarators.contains(&it) {
            declarators.push(it);
        }
    }
    let mut blocks = Vec::new();
    for declarator in &declarators {
        blocks.push(Block::of(scoping, nodes, symbol, *declarator)?);
    }
    let is_apart = |block: &Block| {
        !matches!(nodes.kind(block.node), AstKind::SwitchCase(_))
            && !nodes
                .ancestor_ids(block.node)
                .any(|node| blocks.iter().any(|it| it.node == node))
            && blocks.iter().filter(|it| it.node == block.node).count() == 1
    };
    if blocks.len() > 1 && !blocks.iter().all(is_apart) {
        return None;
    }
    for reference in scoping.get_resolved_references(symbol) {
        let mut places = blocks.iter().map(|it| {
            (
                it,
                place(scoping, nodes, reference.node_id(), it, &mut Vec::new()),
            )
        });
        // Functions of all iterations share a `var`.
        places.find(|(block, place)| match place {
            Place::After => true,
            Place::Captured => !block.is_loop && !is_repeated(nodes, block.node),
            Place::Elsewhere => false,
        })?;
    }
    Some(declarators)
}

/// A block, or a loop, with a declaration.
struct Block {
    node: NodeId,
    declarator: NodeId,
    is_loop: bool,
    /// Whether it is a loop that gives the variable its items.
    is_item: bool,
}

impl Block {
    /// The one of a declaration, if that always gives the variable a value.
    fn of(
        scoping: &Scoping,
        nodes: &AstNodes<'_>,
        symbol: SymbolId,
        declarator: NodeId,
    ) -> Option<Self> {
        let it = nodes.kind(declarator).as_variable_declarator()?;
        let node = nodes.parent_id(nodes.parent_id(declarator));
        let (is_loop, is_item) = match nodes.kind(node) {
            AstKind::FunctionBody(_)
            | AstKind::BlockStatement(_)
            | AstKind::SwitchCase(_)
            | AstKind::StaticBlock(_) => (false, false),
            AstKind::ForStatement(_) => (true, false),
            AstKind::ForInStatement(_) | AstKind::ForOfStatement(_) => (true, true),
            _ => return None,
        };
        // Without a value it keeps that of the iteration before.
        if it.init.is_none() && !is_item {
            return None;
        }
        // It could be the variable of a `catch` around it that the declaration assigns.
        let home = scoping.symbol_scope_id(symbol);
        let scope = nodes.get_node(declarator).scope_id();
        let mut around = scoping.scope_ancestors(scope).take_while(|it| *it != home);
        let is_hidden = around.any(|it| {
            scoping
                .get_binding(it, scoping.symbol_ident(symbol))
                .is_some()
        });
        (!is_hidden).then_some(Self {
            node,
            declarator,
            is_loop,
            is_item,
        })
    }
}

/// Where a use of a variable is.
enum Place {
    /// After the declaration and in the block.
    After,
    /// There, in a function that is made there, or used only there.
    Captured,
    Elsewhere,
}

/// `declared` are the function declarations around whose uses this already looks at.
fn place(
    scoping: &Scoping,
    nodes: &AstNodes<'_>,
    reference: NodeId,
    block: &Block,
    declared: &mut Vec<NodeId>,
) -> Place {
    let whole = block;
    let Block {
        node: block,
        declarator,
        is_item,
        ..
    } = *block;
    if matches!(nodes.kind(reference), AstKind::Function(_)) {
        return Place::Elsewhere;
    }
    // Nodes are numbered in the order of the source.
    let mut is_later = reference > declarator;
    let mut place = Place::After;
    let mut child = reference;
    for node in nodes.ancestor_ids(reference) {
        if node == block {
            if !is_later {
                return Place::Elsewhere;
            }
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
            // It exists before, so where it is used counts.
            AstKind::Function(it) if it.is_declaration() => {
                if !declared.contains(&node) {
                    if declared.len() == MOST_FUNCTIONS {
                        return Place::Elsewhere;
                    }
                    declared.push(node);
                    let Some(symbol) = it.id.as_ref().and_then(|id| id.symbol_id.get()) else {
                        return Place::Elsewhere;
                    };
                    let mut uses = scoping.get_resolved_references(symbol);
                    if uses.any(|it| {
                        let place = self::place(scoping, nodes, it.node_id(), whole, declared);
                        matches!(place, Place::Elsewhere)
                    }) {
                        return Place::Elsewhere;
                    }
                }
                is_later = true;
                place = Place::Captured;
            }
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
