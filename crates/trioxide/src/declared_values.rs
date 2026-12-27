//! Values that a program keeps, or computes with, whose types only its declarations say.
//!
//! What a library returns is unknown to the translation. One such value makes a field or a list one
//! of any values, even if TypeScript knows that it is a String. See
//! [`trioxide_translate::declared_value`].

use oxc_ast::ast::{
    ArrayExpressionElement, ArrowFunctionBody, AssignmentExpression, AssignmentTarget,
    BinaryExpression, CallExpression, ChainElement, Expression, MemberExpression, ObjectProperty,
    Program, PropertyDefinition, ReturnStatement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::{GetSpan as _, Span};
use oxc_syntax::operator::{BinaryOperator, LogicalOperator};
use trioxide_types::Type;

use crate::{
    declared_names::{At, letter},
    declared_properties::{Doubts, property},
};

/// Calls `found` with each expression whose value goes to a field or an element, or is returned or
/// computed with. Those are never literals, or what an operator gives.
pub(crate) fn find<'a>(program: &Program<'a>, found: &mut dyn FnMut(&Expression<'a>)) {
    Finder { found }.visit_program(program);
}

/// An expression that [`find`] finds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Value {
    pub span: Span,
    /// What it reads and calls, from the outside, without the names of variables. A bundler can
    /// change those.
    pub path: Vec<String>,
    /// The name of the property that it reads, with the `#` of a private one. Of two values, that of
    /// the last.
    pub property: Option<String>,
    /// The name of the variable or property that it reads, if it is one.
    pub name: Option<Span>,
    /// Of two values, the last.
    pub other: Option<Span>,
    /// Whether the program checks what the variable holds.
    pub is_checked: bool,
}

impl Value {
    pub fn of(it: &Expression<'_>, is_checked: bool) -> Self {
        let mut path = Vec::new();
        let span = it.span();
        let mut next = Some(it);
        while let Some(part) = next {
            let it = part.get_inner_expression();
            let (part, inner) = match it {
                Expression::StaticMemberExpression(it) => {
                    (format!(".{}", it.property.name), Some(&it.object))
                }
                Expression::ComputedMemberExpression(it) => ("[]".to_owned(), Some(&it.object)),
                Expression::CallExpression(it) => ("()".to_owned(), Some(&it.callee)),
                Expression::AwaitExpression(it) => ("await".to_owned(), Some(&it.argument)),
                Expression::LogicalExpression(it) => {
                    (it.operator.as_str().to_owned(), Some(&it.left))
                }
                Expression::ChainExpression(it) => match &it.expression {
                    ChainElement::CallExpression(it) => ("()?".to_owned(), Some(&it.callee)),
                    ChainElement::TSNonNullExpression(it) => ("!".to_owned(), Some(&it.expression)),
                    it => {
                        let member = it.as_member_expression();
                        let name = member.and_then(MemberExpression::static_property_name);
                        let name = name.and_then(|it| it.as_str().map(str::to_owned));
                        let name = name.unwrap_or_default();
                        (format!(".{name}?"), member.map(MemberExpression::object))
                    }
                },
                Expression::Identifier(_) => ("name".to_owned(), None),
                Expression::ThisExpression(_) => ("this".to_owned(), None),
                _ => ("other".to_owned(), None),
            };
            path.push(part);
            next = inner;
        }
        Self {
            span,
            path,
            property: property(match it {
                // The left one can be nullish, or this wouldn't ask.
                Expression::LogicalExpression(it) => &it.right,
                it => it,
            }),
            name: name(it),
            other: match it {
                Expression::LogicalExpression(it) => Some(it.right.span()),
                _ => None,
            },
            is_checked,
        }
    }

    /// Whether nothing in a program says that this could be of another type than `ty`. `type_at`
    /// gives the type that a name is declared to have, or of a value. If the former has more than one kind of value,
    /// then checks only find out which it is.
    pub fn can_trust(
        &self,
        doubts: &Doubts,
        ty: &Type,
        type_at: &mut dyn FnMut(At) -> Option<Type>,
    ) -> bool {
        // `names[index] ?? index` is a String to TypeScript, which takes any element to be there.
        let other = self.other.map(|it| type_at(At::Value(it)));
        if other.is_some_and(|it| it.as_ref().and_then(letter) != letter(ty)) {
            return false;
        }
        let has_falsy = !ty.members().contains(&Type::Boolean);
        let property = self.property.as_ref();
        if !self.is_checked && property.is_none_or(|it| doubts.allow(it, has_falsy)) {
            return true;
        }
        if property.is_some_and(|it| doubts.are_guessed(it)) {
            return false;
        }
        let declared = self.name.and_then(|it| type_at(At::Name(it)));
        declared.is_some_and(|it| letter(&it).is_none())
    }
}

fn name(it: &Expression<'_>) -> Option<Span> {
    let member = match it.get_inner_expression() {
        Expression::Identifier(it) => return Some(it.span),
        Expression::ChainExpression(it) => it.expression.as_member_expression(),
        it => it.as_member_expression(),
    };
    match member? {
        MemberExpression::StaticMemberExpression(it) => Some(it.property.span),
        MemberExpression::PrivateFieldExpression(it) => Some(it.field.span),
        MemberExpression::ComputedMemberExpression(_) => None,
    }
}

struct Finder<'f, 'a> {
    found: &'f mut dyn FnMut(&Expression<'a>),
}

impl<'a> Finder<'_, 'a> {
    fn note(&mut self, it: &Expression<'a>) {
        match it {
            Expression::ParenthesizedExpression(it) => self.note(&it.expression),
            Expression::TSNonNullExpression(it) => self.note(&it.expression),
            Expression::ConditionalExpression(it) => {
                self.note(&it.consequent);
                self.note(&it.alternate);
            }
            Expression::LogicalExpression(logical) => match logical.operator {
                LogicalOperator::And => self.note(&logical.right),
                LogicalOperator::Or | LogicalOperator::Coalesce => (self.found)(it),
            },
            Expression::Identifier(_)
            | Expression::StaticMemberExpression(_)
            | Expression::ComputedMemberExpression(_)
            | Expression::CallExpression(_)
            | Expression::ChainExpression(_)
            | Expression::AwaitExpression(_) => (self.found)(it),
            _ => {}
        }
    }
}

/// Whether a method with this name keeps its arguments in a list, `Map` or `Set`.
fn keeps_arguments(name: &str) -> bool {
    matches!(name, "add" | "fill" | "push" | "set" | "unshift" | "with")
}

impl<'a> Visit<'a> for Finder<'_, 'a> {
    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        self.note(&it.value);
        walk::walk_object_property(self, it);
    }

    fn visit_property_definition(&mut self, it: &PropertyDefinition<'a>) {
        if let Some(value) = &it.value {
            self.note(value);
        }
        walk::walk_property_definition(self, it);
    }

    fn visit_array_expression_element(&mut self, it: &ArrayExpressionElement<'a>) {
        if let Some(it) = it.as_expression() {
            self.note(it);
        }
        walk::walk_array_expression_element(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(callee) = &it.callee
            && keeps_arguments(&callee.property.name)
        {
            for argument in it.arguments.iter().filter_map(|it| it.as_expression()) {
                self.note(argument);
            }
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        if !matches!(it.left, AssignmentTarget::AssignmentTargetIdentifier(_)) {
            self.note(&it.right);
        }
        walk::walk_assignment_expression(self, it);
    }

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        if let Some(it) = &it.argument {
            self.note(it);
        }
        walk::walk_return_statement(self, it);
    }

    fn visit_arrow_function_body(&mut self, it: &ArrowFunctionBody<'a>) {
        if let Some(it) = it.as_expression() {
            self.note(it);
        }
        walk::walk_arrow_function_body(self, it);
    }

    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        let is_test = matches!(it.operator, BinaryOperator::In | BinaryOperator::Instanceof);
        if !it.operator.is_equality() && !is_test {
            self.note(&it.left);
            self.note(&it.right);
        }
        walk::walk_binary_expression(self, it);
    }
}
