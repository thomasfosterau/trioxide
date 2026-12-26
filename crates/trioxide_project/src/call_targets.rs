//! Calls that sloppy code assigns to, which is an error once that runs (ECMA-262 §B.3.8).
//!
//! The parser rejects `f() = 1;`, so it gets `f()[$invalidCallTarget] = 1;`. That calls `f` and
//! then throws a `ReferenceError` too, before it evaluates what it would assign.

use std::borrow::Cow;

use oxc_allocator::Allocator;
use oxc_ast::{AstKind, ast::Expression};
use oxc_parser::{ParseOptions, Parser};
use oxc_semantic::SemanticBuilder;
use oxc_span::{GetSpan as _, SourceType};
use trioxide_common::sloppy::is_script;

/// The name of the variable that no program has.
const TARGET: &str = "$invalidCallTarget";
/// As many as this are found, each of which takes parsing the file again.
const MOST: usize = 100;

/// The source with the calls that sloppy code assigns to as such properties. It stays as it is if
/// it has other errors, or strict code has such calls.
pub(crate) fn throw_later(source: &str, source_type: SourceType) -> Cow<'_, str> {
    if !(source_type.is_commonjs() || is_script(source) || source_type.is_unambiguous())
        || !source_type.is_javascript()
        || !may_have_any(source)
    {
        return Cow::Borrowed(source);
    }
    let source_type = source_type.with_commonjs(true);
    let mut changed = source.to_owned();
    for _ in 0..MOST {
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, &changed, source_type).parse();
        let errors = parsed.diagnostics.iter();
        let mut errors = errors.filter(|it| it.message == "Cannot assign to this expression");
        let Some(end) = errors.find_map(|it| {
            let label = it.labels.first()?;
            let (start, end) = (
                label.offset() as usize,
                label.offset() as usize + label.len() as usize,
            );
            is_call(changed.get(start..end)?).then_some(end)
        }) else {
            break;
        };
        changed.insert_str(end, &format!("[{TARGET}]"));
    }
    if changed == source
        || !is_script(source) && is_module(&changed)
        || has_strict_target(&changed, source_type)
    {
        return Cow::Borrowed(source);
    }
    Cow::Owned(changed)
}

/// Whether a file with such a name was made here, so that it has sloppy code.
pub(crate) fn has_target(source: &str) -> bool {
    source.contains(TARGET)
}

/// Whether something that looks like one is in the source, before parsing any.
fn may_have_any(source: &str) -> bool {
    source.match_indices(')').any(|(place, _)| {
        let rest = source[place + 1..].trim_start();
        let word = rest.split(|it: char| !it.is_alphanumeric()).next();
        rest.starts_with('=') && !rest.starts_with("==") && !rest.starts_with("=>")
            || ["++", "--"].iter().any(|it| rest.starts_with(it))
            || matches!(word, Some("of" | "in"))
            || rest.find('=').is_some_and(|it| {
                (1..=3).contains(&it) && rest[..it].chars().all(|it| "+-*/%&|^<>".contains(it))
            })
    }) || source.contains("++")
        || source.contains("--")
}

fn is_call(text: &str) -> bool {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, text, SourceType::cjs()).parse_expression();
    parsed.is_ok_and(|it| {
        matches!(it.get_inner_expression(), Expression::CallExpression(call) if !call.optional)
    })
}

fn is_module(source: &str) -> bool {
    let allocator = Allocator::default();
    let options = ParseOptions {
        build_module_record: true,
        ..ParseOptions::default()
    };
    let source_type = SourceType::unambiguous();
    let parsed = Parser::new(&allocator, source, source_type).with_options(options);
    let record = parsed.parse().module_record;
    record.is_some_and(|it| it.has_module_syntax)
}

fn has_strict_target(source: &str, source_type: SourceType) -> bool {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type).parse();
    let built = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program);
    let scoping = built.semantic.scoping();
    built.semantic.nodes().iter().any(|node| {
        matches!(node.kind(), AstKind::IdentifierReference(it)
            if it.name == TARGET && !it.span().is_empty())
            && scoping.scope_flags(node.scope_id()).is_strict_mode()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_sloppy_calls_get_a_property() {
        let later = |source| throw_later(source, SourceType::cjs()).into_owned();
        assert_eq!(
            later("f() = 1; a.b(')') += 2; ++(f()); for (f() of []);"),
            "f()[$invalidCallTarget] = 1; a.b(')')[$invalidCallTarget] += 2; \
             ++(f()[$invalidCallTarget]); for (f()[$invalidCallTarget] of []);"
        );
        for same in [
            "'use strict'; f() = 1;",
            "a + b = 1;",
            "if (a) ++b;",
            "f?.() = 1;",
        ] {
            assert_eq!(later(same), same);
        }
    }
}
