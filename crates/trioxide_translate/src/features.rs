//! Which optional parts of the runtime a program needs.

use oxc_ast::{AstKind, ast::Expression};
use oxc_semantic::AstNodes;

/// Whether a module may use `Intl`, or a method that needs its data.
///
/// `Intl` counts wherever it is written, since `globalThis.Intl` and `globalThis["Intl"]` are the
/// same object.
pub fn uses_intl(nodes: &AstNodes<'_>) -> bool {
    nodes.iter().any(|node| match node.kind() {
        AstKind::IdentifierReference(it) => it.name == "Intl",
        AstKind::IdentifierName(it) => matches!(&*it.name, "Intl" | "localeCompare"),
        AstKind::StringLiteral(it) => matches!(it.value.as_str(), Some("Intl" | "localeCompare")),
        AstKind::CallExpression(call) => {
            !call.arguments.is_empty()
                && matches!(
                    call.callee.without_parentheses(),
                    Expression::StaticMemberExpression(member)
                        if matches!(
                            &*member.property.name,
                            "toLocaleLowerCase" | "toLocaleString" | "toLocaleUpperCase"
                        )
                )
        }
        _ => false,
    })
}
