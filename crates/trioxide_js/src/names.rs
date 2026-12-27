//! Functions that have no name, as the variable they are assigned to is in parentheses, and
//! properties with the name `__proto__`.

use oxc_allocator::{Allocator, TakeIn as _};
use oxc_ast::{
    ast::{
        AssignmentExpression, AssignmentTarget, Expression, ObjectProperty, Program, PropertyKey,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{VisitMut, walk_mut};
use oxc_span::GetSpan as _;
use oxc_str::Str;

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
    if source.contains("__proto__") {
        let ast = AstBuilder::from_program(allocator, program);
        Prototypes { ast }.visit_program(program);
    }
    if has_any {
        let ast = AstBuilder::from_program(allocator, program);
        Names { ast, source }.visit_program(program);
    }
}

/// Turns `{ __proto__ }` into `{ ["__proto__"]: __proto__ }`. It makes a property like any other, but with
/// another value it would become `{ __proto__: value }`, which sets the prototype.
struct Prototypes<'a> {
    ast: AstBuilder<'a>,
}

impl<'a> VisitMut<'a> for Prototypes<'a> {
    fn visit_object_property(&mut self, it: &mut ObjectProperty<'a>) {
        walk_mut::walk_object_property(self, it);
        // A pass may have given it another value already.
        if let PropertyKey::StaticIdentifier(key) = &it.key
            && key.name == "__proto__"
            && key.span == it.span
            && !it.span.is_unspanned()
        {
            let name = Str::from("__proto__");
            it.key = PropertyKey::from(Expression::new_string_literal(
                key.span, name, None, &self.ast,
            ));
            it.shorthand = false;
        }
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
