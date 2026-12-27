//! Assignments of properties whose names a program calculates, `object[key] = value`, and what they
//! can reach by its types.
//!
//! The translation doesn't know most dictionaries, and such an assignment could be one to any
//! property of any object then. See [`trioxide_translate::written_key`].

use oxc_ast::ast::{
    ComputedMemberExpression, Expression, Program, SimpleAssignmentTarget, UnaryExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::{GetSpan as _, Span};
use oxc_syntax::operator::UnaryOperator;

/// An `object[key]` that is assigned or deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    /// All of it.
    pub span: Span,
    pub key: Span,
    /// The names of the properties between the variable or `this` that it starts with and the key.
    /// An empty one stands for another key.
    pub path: Vec<String>,
}

/// Finds those of a program that start with `this`, or with a variable whose declared type
/// `is_trusted`. That also gets whether only the type of a property of the variable matters.
pub(crate) fn find(
    program: &Program<'_>,
    is_trusted: &dyn Fn(&Expression<'_>, bool) -> bool,
) -> Vec<Target> {
    let mut finder = Finder {
        found: Vec::new(),
        is_trusted,
    };
    finder.visit_program(program);
    finder.found
}

struct Finder<'t> {
    found: Vec<Target>,
    is_trusted: &'t dyn Fn(&Expression<'_>, bool) -> bool,
}

impl Finder<'_> {
    fn note(&mut self, it: &ComputedMemberExpression<'_>) {
        if matches!(
            it.expression,
            Expression::StringLiteral(_) | Expression::NumericLiteral(_)
        ) {
            return;
        }
        let mut path = Vec::new();
        let mut object = &it.object;
        let is_trusted = loop {
            object = match object {
                Expression::StaticMemberExpression(it) => {
                    path.push(it.property.name.to_string());
                    &it.object
                }
                Expression::ComputedMemberExpression(it) => {
                    path.push(String::new());
                    &it.object
                }
                Expression::TSNonNullExpression(it) => &it.expression,
                Expression::ParenthesizedExpression(it) => &it.expression,
                Expression::ThisExpression(_) => break true,
                it => break (self.is_trusted)(it, !path.is_empty()),
            }
        };
        if is_trusted {
            path.reverse();
            self.found.push(Target {
                span: it.span,
                key: it.expression.span(),
                path,
            });
        }
    }
}

impl<'a> Visit<'a> for Finder<'_> {
    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        if let SimpleAssignmentTarget::ComputedMemberExpression(it) = it {
            self.note(it);
        }
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        if it.operator == UnaryOperator::Delete
            && let Expression::ComputedMemberExpression(it) = &it.argument
        {
            self.note(it);
        }
        walk::walk_unary_expression(self, it);
    }
}
