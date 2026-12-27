//! What needs neither the heap nor a check of the stack.

use oxc_ast::{AstKind, ast::Expression};
use oxc_semantic::AstNodes;
use oxc_span::GetSpan as _;
use oxc_syntax::{node::NodeId, symbol::SymbolId};
use rustc_hash::FxHashSet;

use crate::analysis::Collector;

/// The variables that always hold an array literal of which the program only reads the length and
/// elements, so nothing can change it or keep it. That's what `for (const x of [a, b])` becomes.
pub(crate) fn arrays(collector: &Collector<'_, '_>) -> FxHashSet<SymbolId> {
    let nodes = collector.nodes;
    let is_literal = |symbol: SymbolId| {
        let declaration = collector.scoping.symbol_declaration(symbol);
        let AstKind::VariableDeclarator(it) = nodes.kind(declaration) else {
            return false;
        };
        let flags = collector.scoping.symbol_flags(symbol);
        flags.is_block_scoped()
            && !collector.scoping.symbol_is_mutated(symbol)
            && it.id.is_binding_identifier()
            && matches!(&it.init, Some(Expression::ArrayExpression(it))
                if it.elements.iter().all(|it| it.as_expression().is_some()))
    };
    let symbols = collector.scoping.symbol_ids();
    symbols
        .filter(|symbol| is_literal(*symbol))
        .filter(|symbol| {
            let mut references = collector.scoping.get_resolved_references(*symbol);
            let own = code_of(nodes, collector.scoping.symbol_declaration(*symbol));
            references.all(|it| is_read(nodes, it.node_id()) && code_of(nodes, it.node_id()) == own)
        })
        .collect()
}

/// Whether a use of a variable only reads the length or an element of what it holds.
pub(crate) fn is_read(nodes: &AstNodes<'_>, node: NodeId) -> bool {
    let id = nodes.kind(node).span();
    let member = nodes.parent_node(node);
    let is_object = match member.kind() {
        AstKind::ComputedMemberExpression(it) => !it.optional && it.object.span() == id,
        AstKind::StaticMemberExpression(it) => !it.optional && it.property.name == "length",
        _ => false,
    };
    is_object
        && match nodes.parent_kind(member.id()) {
            // These could change it, or pass it as `this`.
            AstKind::AssignmentExpression(it) => it.left.span() != member.kind().span(),
            AstKind::CallExpression(it) => it.callee.span() != member.kind().span(),
            AstKind::UpdateExpression(_)
            | AstKind::UnaryExpression(_)
            | AstKind::TaggedTemplateExpression(_)
            | AstKind::ParenthesizedExpression(_)
            | AstKind::ChainExpression(_)
            | AstKind::ArrayAssignmentTarget(_)
            | AstKind::AssignmentTargetWithDefault(_)
            | AstKind::AssignmentTargetPropertyProperty(_)
            | AstKind::AssignmentTargetRest(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_) => false,
            _ => true,
        }
}

/// The function or part of a class whose code a node is in. Another that uses a variable of it
/// could run at any time.
pub(crate) fn code_of(nodes: &AstNodes<'_>, node: NodeId) -> Option<NodeId> {
    let is_code = |node: &NodeId| {
        matches!(
            nodes.kind(*node),
            AstKind::Function(_)
                | AstKind::ArrowFunctionExpression(_)
                | AstKind::PropertyDefinition(_)
                | AstKind::AccessorProperty(_)
                | AstKind::StaticBlock(_)
        )
    };
    nodes.ancestor_ids(node).find(is_code)
}

/// What generated code can use without running any other function of the program.
const QUIET: [&str; 26] = [
    "Completion",
    "Instance",
    "Nullable",
    "OptionalBigInt",
    "OptionalBoolean",
    "OptionalInteger",
    "OptionalNumber",
    "OptionalString",
    "Value",
    "Viewed",
    "JsString",
    "integer_remainder",
    "is_at_least",
    "is_at_most",
    "is_greater",
    "is_less",
    "known_integer",
    "limit_below",
    "limit_up_to",
    "math",
    "number_exponentiate",
    "number_remainder",
    "number_to_boolean",
    "rounded_integer",
    "string",
    "text",
];

/// Whether the code of a function calls nothing that could call it again. Then its calls needn't
/// be counted to keep recursion from overflowing the stack.
pub fn is_leaf(code: &str) -> bool {
    let mut uses = code.split("js::").skip(1);
    uses.all(|rest| {
        let end = rest.find(|it: char| !it.is_alphanumeric() && it != '_');
        QUIET.contains(&&rest[..end.unwrap_or(rest.len())])
    }) && ![
        "self::", "super::", "crate::", ".code)(", ".call(", ".concat(", ".join(", ".sort(",
    ]
    .iter()
    .any(|it| code.contains(it))
}

#[cfg(test)]
mod tests {
    use super::is_leaf;

    #[test]
    fn functions_that_call_others_are_no_leaves() {
        assert!(is_leaf("return Ok(js::math::floor(this.x.get()));"));
        assert!(!is_leaf("return self::fib_direct(n);"));
        assert!(!is_leaf("Ok(js::add(a, b)?)"));
        assert!(!is_leaf("(listener.code)(&listener.captures)?"));
    }
}
