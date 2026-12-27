//! `var`s that might as well be `let`s.
//!
//! A `var` belongs to the whole function and is `undefined` until its declaration runs, which
//! code compiled for older engines rarely uses. Where every use is after the declaration and in
//! the block around it, `let` means the same. Then the variable needs no value before, and it is
//! known to never be `undefined` for that reason.

use oxc_ast::{
    AstKind,
    ast::{Program, VariableDeclaration, VariableDeclarationKind},
};
use oxc_ast_visit::{VisitMut, walk_mut};
use oxc_semantic::{AstNodes, Scoping, SemanticBuilder, SymbolFlags};
use oxc_syntax::{node::NodeId, symbol::SymbolId};
use rustc_hash::FxHashSet;

/// Turns declarations with only such variables into `let`s. A variable that is declared in several
/// blocks, like the `i` of one loop after another, becomes several. Those of a script are
/// properties of the global object, so outside of functions they stay if `is_script`.
pub fn declare(program: &mut Program<'_>, is_script: bool) {
    let built = SemanticBuilder::new().with_build_nodes(true).build(program);
    let (scoping, nodes) = built.semantic.into_scoping_and_nodes();
    let root = scoping.root_scope_id();
    // Sloppy functions in blocks also assign a `var` of their name around them, but no `let`.
    let functions: FxHashSet<&str> = scoping
        .symbol_ids()
        .filter(|it| scoping.symbol_flags(*it).is_function())
        .filter(|it| {
            let scope = scoping.symbol_scope_id(*it);
            !scoping.scope_flags(scope).is_var()
        })
        .map(|it| scoping.symbol_name(it))
        .collect();
    let found: FxHashSet<(NodeId, SymbolId)> = scoping
        .symbol_ids()
        .filter(|it| !is_script || scoping.symbol_scope_id(*it) != root)
        .filter(|it| !functions.contains(scoping.symbol_name(*it)))
        .flat_map(|symbol| {
            let declarators = declarators(&scoping, &nodes, symbol).unwrap_or_default();
            declarators.into_iter().map(move |it| (it, symbol))
        })
        .collect();
    let is_changed = |it: &VariableDeclaration<'_>| {
        it.kind.is_var()
            && it.declarations.iter().all(|declarator| {
                let mut ids = declarator.id.get_binding_identifiers().into_iter();
                ids.all(|id| {
                    let symbol = id.symbol_id.get();
                    symbol.is_some_and(|it| found.contains(&(declarator.node_id.get(), it)))
                })
            })
    };
    let changed: FxHashSet<NodeId> = nodes
        .iter()
        .filter_map(|node| node.kind().as_variable_declaration())
        .filter(|it| is_changed(it))
        .map(|it| it.node_id.get())
        .collect();
    if !changed.is_empty() {
        Declaring(changed).visit_program(program);
    }
}

struct Declaring(FxHashSet<NodeId>);

impl<'a> VisitMut<'a> for Declaring {
    fn visit_variable_declaration(&mut self, it: &mut VariableDeclaration<'a>) {
        if self.0.contains(&it.node_id.get()) {
            it.kind = VariableDeclarationKind::Let;
        }
        walk_mut::walk_variable_declaration(self, it);
    }
}

/// Gives the others, which share a declaration with variables that aren't such, the flags of a
/// `let`.
pub fn find(scoping: &mut Scoping, nodes: &AstNodes<'_>) {
    let found: Vec<SymbolId> = scoping
        .symbol_ids()
        .filter(|symbol| {
            scoping.symbol_scope_id(*symbol) != scoping.root_scope_id()
                && declarators(scoping, nodes, *symbol).is_some_and(|it| it.len() == 1)
        })
        .collect();
    for symbol in found {
        let flags = scoping.symbol_flags_mut(symbol);
        flags.remove(SymbolFlags::FunctionScopedVariable);
        flags.insert(SymbolFlags::BlockScopedVariable);
    }
}

/// The declarations of such a variable, each with uses of its own.
fn declarators(scoping: &Scoping, nodes: &AstNodes<'_>, symbol: SymbolId) -> Option<Vec<NodeId>> {
    let flags = scoping.symbol_flags(symbol);
    if !flags.contains(SymbolFlags::FunctionScopedVariable)
        || flags.is_function()
        || flags.is_catch_variable()
        || matches!(scoping.symbol_name(symbol), "arguments" | "let")
    {
        return None;
    }
    let mut declarators = vec![scoping.symbol_declaration(symbol)];
    for it in scoping.symbol_redeclarations(symbol) {
        if !declarators.contains(&it.declaration) {
            declarators.push(it.declaration);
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
        let mut places = blocks
            .iter()
            .map(|it| (it, place(nodes, reference.node_id(), it)));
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
    /// There, in a function that is made there.
    Captured,
    Elsewhere,
}

fn place(nodes: &AstNodes<'_>, reference: NodeId, block: &Block) -> Place {
    let Block {
        node: block,
        declarator,
        is_item,
        ..
    } = *block;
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
