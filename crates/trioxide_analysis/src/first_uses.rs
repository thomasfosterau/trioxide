//! Where a function first needs the functions declared in it.
//!
//! ```js
//! function render(rows) {
//!   const seen = new Set();
//!   function visit(row) { … seen … }
//!   rows.forEach(visit);
//! }
//! ```
//!
//! A declaration exists from the start of the function around it, before `seen` has a value. As
//! nothing mentions `visit` before the statement that calls `forEach`, nobody can tell if it is
//! only made there, where `seen` is a constant that it can keep the value of.

use oxc_ast::AstKind;
use oxc_semantic::{AstNodes, Scoping};
use oxc_syntax::{node::NodeId, symbol::SymbolId};

/// How many function declarations that mention a function, or mention others that do, this looks
/// at. More would take long in bundles that are one large function.
const MOST_FUNCTIONS: usize = 64;

/// The first statement that mentions a function, itself or through other functions declared next
/// to it. Nothing if the function isn't declared at the top level of a function that runs in one
/// go, or if nothing mentions it.
pub fn first_use(scoping: &Scoping, nodes: &AstNodes<'_>, function: NodeId) -> Option<NodeId> {
    let body = nodes.parent_id(function);
    let AstKind::FunctionBody(_) = nodes.kind(body) else {
        return None;
    };
    let is_interrupted = match nodes.kind(nodes.parent_id(body)) {
        AstKind::Function(it) => it.r#async || it.generator,
        AstKind::ArrowFunctionExpression(it) => it.r#async,
        _ => true,
    };
    if is_interrupted {
        return None;
    }
    let mut first: Option<NodeId> = None;
    let mut functions = vec![function];
    let mut at = 0;
    while let Some(function) = functions.get(at) {
        at += 1;
        let symbol = declared(nodes, *function)?;
        if scoping.symbol_is_mutated(symbol) || !scoping.symbol_redeclarations(symbol).is_empty() {
            return None;
        }
        for reference in scoping.get_resolved_references(symbol) {
            let mut statement = reference.node_id();
            for node in nodes.ancestor_ids(statement) {
                if node == body {
                    break;
                }
                statement = node;
            }
            if declared(nodes, statement).is_none() {
                // Nodes are numbered in the order of the source.
                first = Some(first.map_or(statement, |it| it.min(statement)));
            } else if !functions.contains(&statement) {
                if functions.len() == MOST_FUNCTIONS {
                    return None;
                }
                functions.push(statement);
            }
        }
    }
    first
}

/// The variable of a function declaration.
fn declared(nodes: &AstNodes<'_>, node: NodeId) -> Option<SymbolId> {
    match nodes.kind(node) {
        AstKind::Function(it) if it.is_declaration() => it.id.as_ref()?.symbol_id.get(),
        _ => None,
    }
}
