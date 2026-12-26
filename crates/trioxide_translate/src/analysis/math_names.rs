//! Constants that hold a function of `Math`: `const fround = Math.fround` or
//! `const { fround } = Math`.

use oxc_ast::{
    AstKind,
    ast::{BindingPattern, Expression, VariableDeclarator},
};
use oxc_semantic::{AstNodes, Scoping};
use oxc_syntax::symbol::SymbolId;
use rustc_hash::FxHashMap;

use super::{MathFunction, is_math};

/// Finds them, with the functions that Rust code can call.
pub(super) fn find(scoping: &Scoping, nodes: &AstNodes<'_>) -> FxHashMap<SymbolId, MathFunction> {
    let mut names = FxHashMap::default();
    let mut note = |pattern: &BindingPattern<'_>, function: &str| {
        if let BindingPattern::BindingIdentifier(id) = pattern
            && let Some(symbol) = id.symbol_id.get()
            && !scoping.symbol_is_mutated(symbol)
            && scoping.symbol_redeclarations(symbol).is_empty()
            && let Some(function) = MathFunction::named(function)
        {
            names.insert(symbol, function);
        }
    };
    for node in nodes.iter() {
        let AstKind::VariableDeclarator(it) = node.kind() else {
            continue;
        };
        match (&it.id, &it.init) {
            (id, Some(Expression::StaticMemberExpression(member)))
                if !member.optional && is_math(scoping, &member.object) =>
            {
                note(id, &member.property.name);
            }
            (BindingPattern::ObjectPattern(pattern), Some(_)) if takes_from_math(scoping, it) => {
                for property in &pattern.properties {
                    if let Some(name) = property.key.static_name() {
                        note(&property.value, &name.display().to_string());
                    }
                }
            }
            _ => {}
        }
    }
    names
}

/// Whether a declarator only takes properties out of `Math`, by their names.
pub(super) fn takes_from_math(scoping: &Scoping, it: &VariableDeclarator<'_>) -> bool {
    let (BindingPattern::ObjectPattern(pattern), Some(init)) = (&it.id, &it.init) else {
        return false;
    };
    is_math(scoping, init) && pattern.rest.is_none()
}
