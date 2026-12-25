//! Function declarations in blocks of sloppy code, which are also variables of the function around
//! the block (ECMA-262 §B.3.2).
//!
//! Where nothing else declares the variable, oxc's scopes have one symbol for both. Otherwise the
//! function has a symbol of its own, and evaluating its declaration assigns the variable.

use oxc_ast::{AstKind, ast::Function};
use oxc_semantic::{AstNodes, Reference, Scoping, SymbolFlags};
use oxc_syntax::{node::NodeId, reference::ReferenceFlags, scope::ScopeId, symbol::SymbolId};
use rustc_hash::FxHashMap;

/// Whether a function declaration in a block or the like is a variable of the function around it
/// with the same symbol.
pub fn is_block_function(scoping: &Scoping, nodes: &AstNodes<'_>, function: &Function<'_>) -> bool {
    let Some(symbol) = function.id.as_ref().and_then(|id| id.symbol_id.get()) else {
        return false;
    };
    let mut parents = nodes.ancestor_kinds(function.node_id.get());
    let parent = parents.find(|it| !matches!(it, AstKind::LabeledStatement(_)));
    function.is_declaration()
        && !matches!(
            parent,
            Some(
                AstKind::FunctionBody(_)
                    | AstKind::Program(_)
                    | AstKind::StaticBlock(_)
                    | AstKind::ExportDeclaration(_)
                    | AstKind::ExportDefaultDeclaration(_)
            )
        )
        && scoping
            .scope_flags(scoping.symbol_scope_id(symbol))
            .is_var()
}

/// The variable that evaluating a function's declaration in the block `scope` assigns.
fn assigned_variable(
    scoping: &Scoping,
    nodes: &AstNodes<'_>,
    function: &Function<'_>,
    scope: ScopeId,
) -> Option<SymbolId> {
    let name = function.id.as_ref()?.name;
    if function.r#async || function.generator || scoping.scope_flags(scope).is_var() {
        return None;
    }
    let around: Vec<ScopeId> = scoping.scope_ancestors(scope).skip(1).collect();
    let end = around
        .iter()
        .position(|it| scoping.scope_flags(*it).is_var())?;
    // `var` would be an error next to these. As in V8, other functions in blocks don't count.
    let is_lexical = |it: &ScopeId| {
        let flags = scoping
            .get_binding(*it, name)
            .map(|it| scoping.symbol_flags(it));
        let is_plain = |it: SymbolFlags| {
            it.is_function() && !it.contains(SymbolFlags::AsyncOrGeneratorFunction)
        };
        flags.is_some_and(|it| !it.is_catch_variable() && !is_plain(it))
    };
    if around[..end].iter().any(is_lexical) {
        return None;
    }
    let variable = scoping.get_binding(around[end], name)?;
    let flags = scoping.symbol_flags(variable);
    let is_kept = scoping.symbol_declarations(variable).any(|declaration| {
        matches!(
            nodes.kind(declaration),
            AstKind::FormalParameter(_) | AstKind::BindingRestElement(_)
        )
    });
    let is_variable = flags.is_function() || flags.contains(SymbolFlags::FunctionScopedVariable);
    (is_variable && !is_kept).then_some(variable)
}

/// The functions of sloppy code that also assign a variable with another symbol. Notes all
/// assignments that functions in blocks do as references.
pub fn find(scoping: &mut Scoping, nodes: &AstNodes<'_>) -> FxHashMap<NodeId, SymbolId> {
    let mut found = FxHashMap::default();
    let mut references = Vec::new();
    for node in nodes.iter() {
        let AstKind::Function(function) = node.kind() else {
            continue;
        };
        let scope = node.scope_id();
        let Some(own) = function.id.as_ref().and_then(|id| id.symbol_id.get()) else {
            continue;
        };
        if !function.is_declaration() || scoping.scope_flags(scope).is_strict_mode() {
            continue;
        }
        if is_block_function(scoping, nodes, function) {
            references.push((node.id(), scope, own, ReferenceFlags::Write));
        } else if let Some(variable) = assigned_variable(scoping, nodes, function, scope) {
            found.insert(node.id(), variable);
            references.push((node.id(), scope, own, ReferenceFlags::Read));
            references.push((node.id(), scope, variable, ReferenceFlags::Write));
        }
    }
    for (node, scope, symbol, flags) in references {
        let reference = Reference::new_with_symbol_id(node, symbol, scope, flags);
        let id = scoping.create_reference(reference);
        scoping.add_resolved_reference(symbol, id);
    }
    found
}
