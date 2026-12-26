//! `eval("require")`: bundlers' way to name a variable that no other bundler then sees.
//!
//! Such code is the name itself, so programs that are compiled whole get that. No other `eval` can
//! be compiled ahead of time.

use std::borrow::Cow;

use oxc_allocator::Allocator;
use oxc_ast::ast::{Argument, CallExpression, Expression, ExpressionStatement};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::{GetSpan as _, SourceType, Span};
use oxc_syntax::{identifier::is_identifier_name, reference::ReferenceId};
use rustc_hash::FxHashSet;

/// The source with every direct `eval` of a constant name as that name in parentheses. Nothing
/// moves, so positions stay right.
pub(crate) fn name_evals(source: &str, source_type: SourceType) -> Cow<'_, str> {
    if !source.contains("eval(") {
        return Cow::Borrowed(source);
    }
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type).parse();
    let semantic = SemanticBuilder::new().build(&parsed.program).semantic;
    let Some(evals) = semantic.scoping().root_unresolved_references().get("eval") else {
        return Cow::Borrowed(source);
    };
    let mut finder = Finder {
        evals: evals.iter().copied().collect(),
        found: Vec::new(),
        starts: Vec::new(),
    };
    finder.visit_program(&parsed.program);
    let mut out = source.to_owned();
    for (span, name) in finder.found {
        let width = span.size() as usize;
        out.replace_range(
            span.start as usize..span.end as usize,
            &format!("{:>width$}", format!("({name})")),
        );
    }
    Cow::Owned(out)
}

/// Whether a word means something else than a variable, at least in some code.
fn is_reserved(name: &str) -> bool {
    matches!(name, "arguments" | "async" | "yield")
        || oxc_syntax::keyword::is_reserved_keyword(name)
}

struct Finder {
    /// The uses of the global `eval`.
    evals: FxHashSet<ReferenceId>,
    found: Vec<(Span, String)>,
    /// Where statements start whose first token a parenthesis would join to the line before.
    starts: Vec<u32>,
}

impl<'a> Visit<'a> for Finder {
    fn visit_expression_statement(&mut self, it: &ExpressionStatement<'a>) {
        self.starts.push(it.span.start);
        walk::walk_expression_statement(self, it);
        self.starts.pop();
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        walk::walk_call_expression(self, it);
        let Expression::Identifier(callee) = &it.callee else {
            return;
        };
        let [Argument::StringLiteral(code)] = &it.arguments[..] else {
            return;
        };
        let Some(name) = code.value.as_str() else {
            return;
        };
        let is_name = is_identifier_name(name) && !is_reserved(name);
        let is_eval = callee.reference_id.get();
        if is_eval.is_some_and(|id| self.evals.contains(&id))
            && !it.optional
            && is_name
            && !self.starts.contains(&it.span().start)
        {
            self.found.push((it.span, name.to_owned()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(source: &str) -> Cow<'_, str> {
        name_evals(source, SourceType::cjs())
    }

    #[test]
    fn only_names_are_replaced_and_nothing_moves() {
        assert_eq!(
            named(r#"x = eval("require")("a"); y"#),
            r#"x =       (require)("a"); y"#
        );
        for source in [
            r#"x = eval("a + b")"#,
            r#"x = eval("this")"#,
            r#"x = (0, eval)("a")"#,
            r#"x = eval?.("a")"#,
            "a\neval(\"b\")",
            r#"function f(eval) { return eval("a") } eval;"#,
        ] {
            assert_eq!(named(source), source);
        }
    }
}
