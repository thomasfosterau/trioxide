//! Function declarations in blocks of sloppy code, which also assign a variable of the function
//! around the block (ECMA-262 §B.3.2).

use oxc_ast::{AstKind, ast::Function};
use oxc_semantic::{AstNodes, Reference, Scoping, SymbolFlags};
use oxc_syntax::{node::NodeId, reference::ReferenceFlags, scope::ScopeId, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::parameter_scopes::resolve_outside;

/// A function that is declared in a block or the like.
struct BlockFunction<'n, 'a> {
    node: NodeId,
    function: &'n Function<'a>,
    symbol: SymbolId,
    /// Where its declaration is.
    scope: ScopeId,
    /// Whether it is what an `if` runs, which is like a block with nothing else in it.
    is_alone: bool,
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
                is_alone: matches!(parent, Some(AstKind::IfStatement(_))),
            });
        }
    }
    found
}

/// Has the functions that share their symbol with the variable use one of their own. Returns the
/// variables that nothing else declares.
fn split(
    scoping: &mut Scoping,
    nodes: &AstNodes<'_>,
    functions: &mut [BlockFunction<'_, '_>],
) -> FxHashSet<SymbolId> {
    let mut only_functions = FxHashSet::default();
    let own: FxHashSet<NodeId> = functions.iter().map(|it| it.node).collect();
    let mut own_symbols: FxHashMap<(ScopeId, SymbolId), SymbolId> = FxHashMap::default();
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
        // Of several in one block, the last is the value of a variable they share.
        if let Some(&symbol) = own_symbols.get(&(it.scope, variable))
            && !it.is_alone
        {
            scoping.add_symbol_redeclaration(symbol, flags, it.node, id.span);
            id.symbol_id.set(Some(symbol));
            it.symbol = symbol;
            continue;
        }
        it.symbol = scoping.create_symbol(id.span, id.name, flags, it.scope, it.node);
        id.symbol_id.set(Some(it.symbol));
        // What only the function itself can see, for `if (…) function f() {}`.
        let block = if it.is_alone || scoping.scope_flags(it.scope).is_var() {
            it.function.scope_id.get().unwrap_or(it.scope)
        } else {
            scoping.add_binding(it.scope, id.name, it.symbol);
            own_symbols.insert((it.scope, variable), it.symbol);
            it.scope
        };
        // With the function out of its block, its uses there may mean what is between, too.
        let between = scoping.scope_ancestors(it.scope);
        let between = between.take_while(|it| !scoping.scope_flags(*it).is_var());
        let between = between.filter_map(|scope| scoping.get_binding(scope, id.name));
        let taken: FxHashSet<SymbolId> = between
            .filter(|other| *other != it.symbol)
            .chain([variable])
            .collect();
        for from in taken {
            for id in scoping.get_resolved_reference_ids(from).to_vec() {
                let scope = scoping.get_reference(id).scope_id();
                if scoping.scope_ancestors(scope).any(|it| it == block) {
                    scoping.delete_resolved_reference(from, id);
                    scoping.get_reference_mut(id).set_symbol_id(it.symbol);
                    scoping.add_resolved_reference(it.symbol, id);
                }
            }
        }
        let others = scoping.symbol_redeclarations(variable).iter();
        let others = others.filter(|it| !own.contains(&it.declaration));
        let flags = others.map(|it| it.flags).reduce(|all, flags| all | flags);
        // There are no redeclarations if the symbol has a single one.
        let declaration = scoping.symbol_declaration(variable);
        if flags.is_none() && own.contains(&declaration) {
            only_functions.insert(variable);
        }
        let is_var =
            |it: SymbolFlags| it.is_function() || it.contains(SymbolFlags::FunctionScopedVariable);
        if flags.is_some_and(|it| !is_var(it)) {
            move_back(scoping, nodes, variable);
        }
        *scoping.symbol_flags_mut(variable) = flags.unwrap_or(SymbolFlags::FunctionScopedVariable);
    }
    only_functions
}

/// Moves a `let` to its block, out of which oxc took it with a function of the same name in an `if`.
fn move_back(scoping: &mut Scoping, nodes: &AstNodes<'_>, variable: SymbolId) {
    let from = scoping.symbol_scope_id(variable);
    let block = nodes
        .get_node(scoping.symbol_declaration(variable))
        .scope_id();
    if block == from {
        return;
    }
    scoping.move_binding_by_symbol_id(from, block, variable);
    for reference in scoping.get_resolved_reference_ids(variable).to_vec() {
        let scope = scoping.get_reference(reference).scope_id();
        if !scoping.scope_ancestors(scope).any(|it| it == block) {
            resolve_outside(scoping, nodes, variable, from, reference);
        }
    }
}

/// Removes a variable that no function assigns after all.
fn remove(scoping: &mut Scoping, nodes: &AstNodes<'_>, variable: SymbolId) {
    let scope = scoping.symbol_scope_id(variable);
    for reference in scoping.get_resolved_reference_ids(variable).to_vec() {
        resolve_outside(scoping, nodes, variable, scope, reference);
    }
    let name = scoping.symbol_name(variable).to_owned();
    scoping.remove_binding(scope, name.as_str().into());
}

/// The variable that evaluating a function's declaration assigns, if there is one.
fn assigned_variable(
    scoping: &Scoping,
    nodes: &AstNodes<'_>,
    function: &BlockFunction<'_, '_>,
) -> Option<SymbolId> {
    let name = function.function.id.as_ref()?.name;
    let mut around = scoping.scope_ancestors(function.scope);
    if !function.is_alone && !scoping.scope_flags(function.scope).is_var() {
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
        // `var` would be an error next to these, and next to what `catch ({ … })` declares. As in
        // V8, other functions in blocks don't count.
        let is_plain =
            found.is_function() && !found.contains(SymbolFlags::AsyncOrGeneratorFunction);
        let is_caught =
            found.is_catch_variable() && found.contains(SymbolFlags::FunctionScopedVariable);
        if !is_caught && !is_plain {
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
/// always do. Those in the scopes of `scripts` assign global variables, which [`crate::scripts`] does.
pub fn find(
    scoping: &mut Scoping,
    nodes: &AstNodes<'_>,
    scripts: &FxHashSet<ScopeId>,
) -> FxHashMap<NodeId, SymbolId> {
    let mut functions = block_functions(scoping, nodes);
    let mut unassigned = split(scoping, nodes, &mut functions);
    let mut found = FxHashMap::default();
    for it in &functions {
        let Some(variable) = assigned_variable(scoping, nodes, it) else {
            continue;
        };
        if scripts.contains(&scoping.symbol_scope_id(variable)) {
            continue;
        }
        unassigned.remove(&variable);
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
    for variable in unassigned {
        remove(scoping, nodes, variable);
    }
    found
}
