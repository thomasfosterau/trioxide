//! Which properties can hold something else than what the program declares, by their names.
//!
//! Something that a program checks itself, or that it gives a type with `as`, can come from a place
//! that TypeScript knows nothing of.

use oxc_ast::ast::{
    AssignmentExpression, BinaryExpression, CallExpression, Expression, LogicalExpression,
    MemberExpression, PropertyDefinition, PropertyKey, UnaryExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::operator::{AssignmentOperator, LogicalOperator, UnaryOperator};
use rustc_hash::FxHashSet;

#[derive(Debug, Default)]
pub(crate) struct Doubts {
    /// Those that get a value whose type is a guess.
    guessed: FxHashSet<String>,
    /// Those whose type the program checks, or that it compares with `null`.
    checked: FxHashSet<String>,
    /// Those that it tests for a falsy value, which is how many look for `null` too.
    tested: FxHashSet<String>,
}

impl Doubts {
    /// Whether a property with this name gets a value whose type is a guess.
    pub(crate) fn are_guessed(&self, name: &str) -> bool {
        self.guessed.contains(name)
    }

    /// Whether its declared type can be trusted. `has_falsy` says whether a test can mean something
    /// else than `null`.
    pub(crate) fn allow(&self, name: &str, has_falsy: bool) -> bool {
        let is_doubted = self.guessed.contains(name)
            || self.checked.contains(name)
            || has_falsy && self.tested.contains(name);
        !is_doubted
    }

    fn assigned(&mut self, name: &str, value: &Expression<'_>) {
        if is_guess(value) {
            self.guessed.insert(name.to_owned());
        }
    }
}

/// The name of the property that this reads, with the `#` of a private one.
pub(crate) fn property(it: &Expression<'_>) -> Option<String> {
    let member = match it.get_inner_expression() {
        Expression::ChainExpression(it) => it.expression.as_member_expression(),
        it => it.as_member_expression(),
    };
    name(member?)
}

fn name(it: &MemberExpression<'_>) -> Option<String> {
    match it {
        MemberExpression::PrivateFieldExpression(it) => Some(format!("#{}", it.field.name)),
        it => Some(it.static_property_name()?.as_str()?.to_owned()),
    }
}

/// Whether the type of this is only a guess, or differs between Node and browsers, as that of a
/// timer does.
fn is_guess(it: &Expression<'_>) -> bool {
    match it {
        Expression::TSAsExpression(_)
        | Expression::TSTypeAssertion(_)
        | Expression::NullLiteral(_) => true,
        Expression::ParenthesizedExpression(it) => is_guess(&it.expression),
        Expression::TSNonNullExpression(it) => is_guess(&it.expression),
        Expression::TSSatisfiesExpression(it) => is_guess(&it.expression),
        Expression::ConditionalExpression(it) => {
            is_guess(&it.consequent) || is_guess(&it.alternate)
        }
        Expression::LogicalExpression(it) => is_guess(&it.left) || is_guess(&it.right),
        Expression::AssignmentExpression(it) => is_guess(&it.right),
        Expression::ChainExpression(it) => {
            let member = it.expression.as_member_expression();
            member.is_some_and(|it| is_guess(it.object()))
        }
        Expression::CallExpression(it) => {
            let name = match it.callee.get_inner_expression() {
                Expression::Identifier(it) => Some(it.name.to_string()),
                it => property(it),
            };
            matches!(name.as_deref(), Some("setTimeout" | "setInterval"))
        }
        it => {
            let member = it.as_member_expression();
            member.is_some_and(|it| is_guess(it.object()))
        }
    }
}

impl<'a> Visit<'a> for Doubts {
    fn visit_property_definition(&mut self, it: &PropertyDefinition<'a>) {
        if let Some(value) = &it.value {
            match &it.key {
                PropertyKey::StaticIdentifier(name) => self.assigned(&name.name, value),
                PropertyKey::PrivateIdentifier(name) => {
                    self.assigned(&format!("#{}", name.name), value);
                }
                _ => {}
            }
        }
        walk::walk_property_definition(self, it);
    }

    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        let member = it.left.as_member_expression();
        if let Some(name) = member.and_then(name) {
            self.assigned(&name, &it.right);
            match it.operator {
                AssignmentOperator::LogicalNullish => {
                    self.checked.insert(name);
                }
                AssignmentOperator::LogicalOr | AssignmentOperator::LogicalAnd => {
                    self.tested.insert(name);
                }
                _ => {}
            }
        }
        walk::walk_assignment_expression(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        let names = match it.operator {
            UnaryOperator::Typeof => Some(&mut self.checked),
            UnaryOperator::LogicalNot => Some(&mut self.tested),
            _ => None,
        };
        if let Some((names, name)) = names.zip(property(&it.argument)) {
            names.insert(name);
        }
        walk::walk_unary_expression(self, it);
    }

    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        if it.operator.is_equality() {
            let compared = match (&it.left, &it.right) {
                (other, Expression::NullLiteral(_)) | (Expression::NullLiteral(_), other) => {
                    property(other)
                }
                _ => None,
            };
            self.checked.extend(compared);
        }
        walk::walk_binary_expression(self, it);
    }

    fn visit_logical_expression(&mut self, it: &LogicalExpression<'a>) {
        let names = if it.operator == LogicalOperator::Coalesce {
            &mut self.checked
        } else {
            &mut self.tested
        };
        names.extend(property(&it.left));
        walk::walk_logical_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::Identifier(callee) = it.callee.get_inner_expression()
            && matches!(
                &*callee.name,
                "Number" | "String" | "Boolean" | "clearTimeout" | "clearInterval"
            )
            && let [argument] = &it.arguments[..]
            && let Some(name) = argument.as_expression().and_then(property)
        {
            self.checked.insert(name);
        }
        walk::walk_call_expression(self, it);
    }
}
