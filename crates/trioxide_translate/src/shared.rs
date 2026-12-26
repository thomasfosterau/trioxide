//! State that a server keeps between requests: variables of its modules that functions change.
//!
//! This is for a hint to those who turn `serverThreads` on, not a proof. It doesn't look at what
//! other names an object has, at packages, or at files and other things outside the program.

use oxc_ast::{AstKind, ast::Expression};
use oxc_semantic::NodeId;
use oxc_span::GetSpan as _;
use trioxide_common::Diagnostic;

use crate::module::Parsed;

/// The first change of each such variable, in source order.
pub fn find(module: &Parsed<'_>) -> Vec<Diagnostic> {
    let is_package = |name: &std::ffi::OsStr| name == "node_modules";
    if module.is_library || module.module.path.iter().any(is_package) {
        return Vec::new();
    }
    let scoping = &module.scoping;
    let mut found = Vec::new();
    for symbol in scoping.iter_bindings_in(scoping.root_scope_id()) {
        let changes = scoping.get_resolved_references(symbol).filter(|it| {
            let node = it.node_id();
            (it.is_write() || changes_object(module, node)) && is_in_function(module, node)
        });
        let spans = changes.map(|it| module.nodes.kind(it.node_id()).span());
        if let Some(span) = spans.min_by_key(|span| span.start) {
            found.push((span, scoping.symbol_name(symbol)));
        }
    }
    found.sort_unstable_by_key(|(span, _)| span.start);
    let found = found.into_iter().map(|(span, name)| {
        Diagnostic::warning(format!("`{name}` changes after the start"))
            .with_file(module.module.path)
            .with_label(span, None)
    });
    found.collect()
}

fn is_in_function(module: &Parsed<'_>, node: NodeId) -> bool {
    module.nodes.ancestor_kinds(node).any(|it| {
        matches!(
            it,
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)
        )
    })
}

/// Whether a use of a variable assigns to a property of its value, or calls a method that changes
/// a list, a `Map` or a `Set`.
fn changes_object(module: &Parsed<'_>, node: NodeId) -> bool {
    let nodes = &module.nodes;
    let span = nodes.kind(node).span();
    let member = nodes.parent_node(node);
    let method = match member.kind() {
        AstKind::StaticMemberExpression(it) if it.object.span() == span => {
            Some(it.property.name.as_str())
        }
        AstKind::ComputedMemberExpression(it) if it.object.span() == span => None,
        _ => return false,
    };
    let is_member = |it: &Expression<'_>| it.span() == member.kind().span();
    match nodes.parent_kind(member.id()) {
        AstKind::AssignmentExpression(it) => it.left.span() == member.kind().span(),
        AstKind::UpdateExpression(_) => true,
        AstKind::UnaryExpression(it) => it.operator.is_delete(),
        AstKind::CallExpression(it) if is_member(&it.callee) => method.is_some_and(|method| {
            matches!(
                method,
                "set"
                    | "add"
                    | "delete"
                    | "clear"
                    | "push"
                    | "pop"
                    | "shift"
                    | "unshift"
                    | "splice"
            )
        }),
        _ => false,
    }
}
