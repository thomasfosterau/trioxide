//! `var`s that might as well be `let`s.
//!
//! A `var` belongs to the whole function and is `undefined` until its declaration runs, which
//! code compiled for older engines rarely uses. Where every use is after the declaration and in
//! the block around it, `let` means the same. Then the variable needs no value before, and it is
//! known to never be `undefined` for that reason.

use oxc_ast::ast::{Program, VariableDeclaration, VariableDeclarationKind};
use oxc_ast_visit::{VisitMut, walk_mut};
use oxc_semantic::{AstNodes, Scoping, SemanticBuilder, SymbolFlags};
use oxc_syntax::{node::NodeId, symbol::SymbolId};
use rustc_hash::FxHashSet;
use trioxide_analysis::block_variables::declarators;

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
