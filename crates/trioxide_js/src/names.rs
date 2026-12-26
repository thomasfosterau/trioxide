//! Functions that have no name, as the variable they are assigned to is in parentheses.

use oxc_allocator::{Allocator, TakeIn as _};
use oxc_ast::{
    ast::{AssignmentExpression, AssignmentTarget, Expression, Program},
    builder::AstBuilder,
};
use oxc_ast_visit::{VisitMut, walk_mut};
use oxc_span::GetSpan as _;

/// Turns `(name) = function () {}` into `name = (0, function () {})`, as the parser forgets the
/// parentheses, without which the function's `name` would be that of the variable.
pub fn keep_anonymous<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    let source = program.source_text;
    // Few programs have any, so this looks for the start of one first.
    let has_any = source.match_indices(')').any(|(place, _)| {
        let rest = source[place + 1..].trim_start_matches([' ', '\n']);
        ["=", "&&=", "||=", "??="]
            .iter()
            .any(|operator| rest.starts_with(operator))
            && !rest.starts_with("==")
            && !rest.starts_with("=>")
    });
    if has_any {
        let ast = AstBuilder::from_program(allocator, program);
        Names { ast, source }.visit_program(program);
    }
}

struct Names<'a> {
    ast: AstBuilder<'a>,
    source: &'a str,
}

impl<'a> VisitMut<'a> for Names<'a> {
    fn visit_assignment_expression(&mut self, it: &mut AssignmentExpression<'a>) {
        walk_mut::walk_assignment_expression(self, it);
        let AssignmentTarget::AssignmentTargetIdentifier(id) = &it.left else {
            return;
        };
        let (start, end) = (it.span.start as usize, id.span.start as usize);
        let is_parenthesized = self
            .source
            .get(start..end)
            .is_some_and(|before| before.starts_with('('));
        if is_parenthesized
            && (it.operator.is_assign() || it.operator.is_logical())
            && it.right.is_anonymous_function_definition()
        {
            let span = it.right.span();
            let ast = &self.ast;
            let zero = Expression::new_numeric_literal(span, 0.0, None, ast);
            let function = it.right.take_in(ast);
            it.right = Expression::new_sequence_expression(span, [zero, function], ast);
        }
    }
}
