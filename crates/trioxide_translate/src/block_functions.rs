//! Function declarations in blocks of sloppy code, which also assign a variable of the function
//! around the block (ECMA-262 §B.3.2).

use oxc_ast::{AstKind, ast::Function};
use oxc_semantic::{AstNodes, Reference, Scoping, SymbolFlags};
use oxc_syntax::{node::NodeId, reference::ReferenceFlags, scope::ScopeId, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

/// A function that is declared in a block or the like.
struct BlockFunction<'n, 'a> {
    node: NodeId,
    function: &'n Function<'a>,
    symbol: SymbolId,
    /// Where its declaration is.
    scope: ScopeId,
}

fn block_functions<'n, 'a>(
    scoping: &Scoping,
    nodes: &'n AstNodes<'a>,
) -> Vec<BlockFunction<'n, 'a>> {
    let mut found = Vec::new();
    for node in nodes.iter() {
        let AstKind::Function(function) = node.kind() else {
            continue;
        };
        let mut parents = nodes.ancestor_kinds(node.id());
        let parent = parents.find(|it| !matches!(it, AstKind::LabeledStatement(_)));
        let is_in_block = !matches!(
            parent,
            Some(
                AstKind::FunctionBody(_)
                    | AstKind::Program(_)
                    | AstKind::StaticBlock(_)
                    | AstKind::ExportDeclaration(_)
                    | AstKind::ExportDefaultDeclaration(_)
            )
        );
        let scope = node.scope_id();
        if is_in_block
            && function.is_declaration()
            && !function.r#async
            && !function.generator
            && !scoping.scope_flags(scope).is_strict_mode()
            && let Some(symbol) = function.id.as_ref().and_then(|id| id.symbol_id.get())
        {
            found.push(BlockFunction {
                node: node.id(),
                function,
                symbol,
                scope,
            });
        }
    }
    found
}

/// Has the functions that share their symbol with the variable use one of their own.
fn split(scoping: &mut Scoping, functions: &mut [BlockFunction<'_, '_>]) {
    let nodes: FxHashSet<NodeId> = functions.iter().map(|it| it.node).collect();
    for it in functions {
        let variable = it.symbol;
        if !scoping
            .scope_flags(scoping.symbol_scope_id(variable))
            .is_var()
        {
            continue;
        }
        let Some(id) = &it.function.id else {
            continue;
        };
        let flags = SymbolFlags::Function;
        it.symbol = scoping.create_symbol(id.span, id.name, flags, it.scope, it.node);
        id.symbol_id.set(Some(it.symbol));
        // What only the function itself can see, for `if (…) function f() {}`.
        let block = if scoping.scope_flags(it.scope).is_var() {
            it.function.scope_id.get().unwrap_or(it.scope)
        } else {
            scoping.add_binding(it.scope, id.name, it.symbol);
            it.scope
        };
        for id in scoping.get_resolved_reference_ids(variable).to_vec() {
            let scope = scoping.get_reference(id).scope_id();
            if scoping.scope_ancestors(scope).any(|it| it == block) {
                scoping.delete_resolved_reference(variable, id);
                scoping.get_reference_mut(id).set_symbol_id(it.symbol);
                scoping.add_resolved_reference(it.symbol, id);
            }
        }
        let others = scoping.symbol_redeclarations(variable).iter();
        let others = others.filter(|it| !nodes.contains(&it.declaration));
        let flags = others
            .map(|it| it.flags)
            .reduce(|all, flags| all | flags)
            .unwrap_or(SymbolFlags::FunctionScopedVariable);
        *scoping.symbol_flags_mut(variable) = flags;
    }
}

/// The variable that evaluating a function's declaration assigns, if there is one.
fn assigned_variable(
    scoping: &Scoping,
    nodes: &AstNodes<'_>,
    function: &BlockFunction<'_, '_>,
) -> Option<SymbolId> {
    let name = function.function.id.as_ref()?.name;
    let mut around = scoping.scope_ancestors(function.scope);
    if !scoping.scope_flags(function.scope).is_var() {
        around.next();
    }
    let variable = loop {
        let scope = around.next()?;
        let found = scoping.get_binding(scope, name);
        if scoping.scope_flags(scope).is_var() {
            break found?;
        }
        let Some(found) = found.map(|it| scoping.symbol_flags(it)) else {
            continue;
        };
        // `var` would be an error next to these. As in V8, other functions in blocks don't count.
        let is_plain =
            found.is_function() && !found.contains(SymbolFlags::AsyncOrGeneratorFunction);
        if !found.is_catch_variable() && !is_plain {
            return None;
        }
    };
    let flags = scoping.symbol_flags(variable);
    let is_variable = flags.is_function() || flags.contains(SymbolFlags::FunctionScopedVariable);
    let is_parameter = scoping.symbol_declarations(variable).any(|declaration| {
        matches!(
            nodes.kind(declaration),
            AstKind::FormalParameter(_) | AstKind::BindingRestElement(_)
        )
    });
    (is_variable && !is_parameter).then_some(variable)
}

/// Finds the variable that the declaration of each function in a block of sloppy code assigns.
/// Notes that as references, and gives each function a symbol of its own, which oxc doesn't
/// always do.
pub fn find(scoping: &mut Scoping, nodes: &AstNodes<'_>) -> FxHashMap<NodeId, SymbolId> {
    let mut functions = block_functions(scoping, nodes);
    split(scoping, &mut functions);
    let mut found = FxHashMap::default();
    for it in &functions {
        let Some(variable) = assigned_variable(scoping, nodes, it) else {
            continue;
        };
        found.insert(it.node, variable);
        for (symbol, flags) in [
            (it.symbol, ReferenceFlags::Read),
            (variable, ReferenceFlags::Write),
        ] {
            let reference = Reference::new_with_symbol_id(it.node, symbol, it.scope, flags);
            let id = scoping.create_reference(reference);
            scoping.add_resolved_reference(symbol, id);
        }
    }
    found
}
