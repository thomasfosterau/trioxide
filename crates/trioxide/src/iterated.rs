//! What programs go through that isn't one kind of thing until this rewrites it.
//!
//! ```ts
//! for (const next of edges.get(node) ?? []) visit(next);
//! ```
//!
//! `edges` has `Set`s, and an array is something else, so each value of the `Map` would be any
//! object. The array only stands for nothing to do: `const all = edges.get(node); if (all !==
//! undefined && all !== null) for (const next of all) visit(next);` does the same.
//!
//! `[...Array(count).keys()]` goes through an array without elements by an iterator. That makes
//! the list that `new Array(count).fill(0).map((_, index) => index)` does too.

use oxc_ast::{
    AstKind,
    ast::{Argument, ArrayExpression, ArrayExpressionElement, Expression, ForOfStatement},
};
use oxc_semantic::Semantic;
use oxc_span::{GetSpan as _, Span};
use oxc_syntax::operator::LogicalOperator;
use trioxide_project::Module;

use crate::text_edits::{Edit, apply, read};

/// The sources of the modules that change, by their places.
pub(crate) fn declare(modules: &[Module]) -> Vec<(usize, String)> {
    let mut changed = Vec::new();
    for (place, module) in modules.iter().enumerate() {
        let source = &*module.source;
        if !module.source_type.is_typescript()
            || !(source.contains(" of ") || source.contains(".keys()"))
        {
            continue;
        }
        let edits: Vec<Edit> = read(module, |semantic, _| {
            let nodes = semantic.nodes();
            let mut edits = Vec::new();
            for node in nodes.iter() {
                match node.kind() {
                    AstKind::ForOfStatement(it) if !it.r#await => {
                        // Its labels stay with it, as a `continue` can name one.
                        let labels = nodes.ancestor_kinds(node.id());
                        let labels = labels.map_while(|it| match it {
                            AstKind::LabeledStatement(it) => Some(it.span.start),
                            _ => None,
                        });
                        let start = labels.last().unwrap_or(it.span.start);
                        edits.extend(guarded(source, start, it).into_iter().flatten());
                    }
                    AstKind::ArrayExpression(it) => edits.extend(indexes(semantic, source, it)),
                    _ => {}
                }
            }
            edits
        });
        if !edits.is_empty() {
            let whole = Span::new(0, u32::try_from(source.len()).unwrap_or(u32::MAX));
            changed.push((place, apply(source, whole, edits)));
        }
    }
    changed
}

/// The edits for a loop through something or else an empty array, whose labels are from `start`.
fn guarded(source: &str, start: u32, it: &ForOfStatement<'_>) -> Option<[Edit; 2]> {
    let Expression::LogicalExpression(either) = it.right.get_inner_expression() else {
        return None;
    };
    let Expression::ArrayExpression(other) = either.right.get_inner_expression() else {
        return None;
    };
    if !other.elements.is_empty() {
        return None;
    }
    let name = format!("iterated${start}");
    let test = match either.operator {
        LogicalOperator::Coalesce => format!("{name} !== undefined && {name} !== null"),
        LogicalOperator::Or => name.clone(),
        LogicalOperator::And => return None,
    };
    let from = either.left.span().source_text(source);
    let head = Span::new(start, it.right.span().start).source_text(source);
    Some([
        Edit {
            span: Span::new(start, it.right.span().end),
            text: format!("{{ const {name} = {from}; if ({test}) {head}{name}"),
        },
        Edit::insert(it.span.end, " }".to_owned()),
    ])
}

/// The edit for an array of the indexes that `Array(count)` has.
fn indexes(semantic: &Semantic<'_>, source: &str, it: &ArrayExpression<'_>) -> Option<Edit> {
    let [ArrayExpressionElement::SpreadElement(spread)] = it.elements.as_slice() else {
        return None;
    };
    let Expression::CallExpression(keys) = &spread.argument else {
        return None;
    };
    let Expression::StaticMemberExpression(member) = &keys.callee else {
        return None;
    };
    if member.property.name != "keys" || member.optional || keys.optional {
        return None;
    }
    let (callee, arguments) = match &member.object {
        Expression::CallExpression(it) if !it.optional => (&it.callee, &it.arguments),
        Expression::NewExpression(it) => (&it.callee, &it.arguments),
        _ => return None,
    };
    let Expression::Identifier(array) = callee else {
        return None;
    };
    let reference = array.reference_id.get()?;
    let is_global = array.name == "Array"
        && semantic
            .scoping()
            .get_reference(reference)
            .symbol_id()
            .is_none();
    let [count] = arguments.as_slice() else {
        return None;
    };
    if !is_global || matches!(count, Argument::SpreadElement(_)) {
        return None;
    }
    let count = count.span().source_text(source);
    Some(Edit {
        span: it.span,
        text: format!("new Array<number>({count}).fill(0).map((_, index) => index)"),
    })
}
