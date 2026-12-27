//! What needs neither the heap nor a check of the stack.

use oxc_ast::{
    AstKind,
    ast::{Argument, Expression},
};
use oxc_semantic::AstNodes;
use oxc_span::GetSpan as _;
use oxc_syntax::{node::NodeId, symbol::SymbolId};
use rustc_hash::FxHashSet;

use crate::analysis::Collector;

/// The variables that always hold an array literal of which the program only reads the length and
/// elements, so nothing can change it or keep it. That's what `for (const x of [a, b])` becomes.
pub(crate) fn arrays(collector: &Collector<'_, '_>) -> FxHashSet<SymbolId> {
    own_arrays(collector, |node| is_read(collector.nodes, node))
}

/// The variables that always hold the array of a literal which the program only reads and changes
/// through them, without giving it to anything. `const stack = []` in a function often is one.
pub(crate) fn lists(collector: &Collector<'_, '_>) -> FxHashSet<SymbolId> {
    let nodes = collector.nodes;
    let mut lists = own_arrays(collector, |node| {
        is_read(nodes, node) || is_change(nodes, node)
    });
    // The collector asks what the variables of a body that waits refer to.
    lists.retain(|symbol| {
        let declaration = collector.scoping.symbol_declaration(*symbol);
        code_of(nodes, declaration).is_none_or(|code| match nodes.kind(code) {
            AstKind::Function(it) => !it.r#async && !it.generator,
            AstKind::ArrowFunctionExpression(it) => !it.r#async,
            _ => true,
        })
    });
    lists
}

/// The variables that always hold the array of one literal, with only such uses, all in the
/// function that made it.
fn own_arrays(
    collector: &Collector<'_, '_>,
    is_allowed: impl Fn(NodeId) -> bool,
) -> FxHashSet<SymbolId> {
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
            references.all(|it| is_allowed(it.node_id()) && code_of(nodes, it.node_id()) == own)
        })
        .collect()
}

/// Whether a use of a variable assigns an element of the array that it holds, or calls a method
/// that a list on the stack has.
fn is_change(nodes: &AstNodes<'_>, node: NodeId) -> bool {
    let id = nodes.kind(node).span();
    let member = nodes.parent_node(node);
    let parent = nodes.parent_kind(member.id());
    match (member.kind(), parent) {
        (AstKind::ComputedMemberExpression(it), AstKind::AssignmentExpression(to)) => {
            !it.optional && it.object.span() == id && to.left.span() == it.span
        }
        (AstKind::StaticMemberExpression(it), AstKind::CallExpression(call)) => {
            !it.optional
                && !call.optional
                && call.callee.span() == it.span
                && !call.arguments.iter().any(Argument::is_spread)
                && match it.property.name.as_str() {
                    "push" => !call.arguments.is_empty(),
                    "pop" | "shift" => call.arguments.is_empty(),
                    "join" => call.arguments.len() < 2,
                    _ => false,
                }
        }
        _ => false,
    }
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
const QUIET: &[&str] = &[
    "Completion",
    "Elements",
    "Header",
    "IndexKey",
    "Instance",
    "JsString",
    "Link",
    "List",
    "Mixed",
    "Nullable",
    "NullableSmall",
    "OptionalBigInt",
    "OptionalBoolean",
    "OptionalInteger",
    "OptionalNumber",
    "OptionalString",
    "Primitives",
    "Small",
    "Tag",
    "Value",
    "Viewed",
    "empties",
    "get_typed_element",
    "get_typed_word",
    "integer_remainder",
    "is_at_least",
    "is_at_most",
    "is_greater",
    "is_less",
    "known_integer",
    "known_number",
    "limit_below",
    "limit_up_to",
    "math",
    "number_exponentiate",
    "number_remainder",
    "number_to_boolean",
    "put_typed_element",
    "rounded_integer",
    "string",
    "text",
];

/// Whether what the runtime has under this name runs no function of the program.
pub fn is_quiet(name: &str) -> bool {
    QUIET.contains(&name)
}

/// Whether generated code runs functions of the program by the runtime's methods with this name.
pub fn runs_functions(method: &str) -> bool {
    matches!(method, "call" | "concat" | "join" | "sort")
}
