//! Assignments in a row to properties of `this`, which constructors start with.
//!
//! The values are evaluated before the first assignment instead of one by one, so that a new
//! object can get all its properties at once. That makes no difference if nothing that an
//! assignment can run, a setter, can change them.

use std::fmt::Write as _;

use oxc_ast::{
    AstKind,
    ast::{
        ArrayExpressionElement, AssignmentExpression, AssignmentOperator, Expression,
        ObjectPropertyKind, SimpleAssignmentTarget, Statement, StaticMemberExpression,
    },
};
use oxc_semantic::AstNode;
use oxc_syntax::{
    operator::{BinaryOperator, UnaryOperator},
    symbol::SymbolId,
};

use super::{Lowerer, assign::Place, quote};
use crate::analysis::Storage;

impl<'a> Lowerer<'_, 'a> {
    /// Lowers the assignments at the start of `statements` as one, if there are several.
    /// Returns how many there are.
    pub(super) fn assign_together(
        &mut self,
        statements: &[Statement<'a>],
        out: &mut String,
    ) -> usize {
        let mut names: Vec<&str> = Vec::new();
        let mut values = Vec::new();
        for statement in statements {
            let Some((target, it)) = assigned_property(statement) else {
                break;
            };
            let name = target.property.name.as_str();
            if names.contains(&name) || !self.is_settled(&it.right) {
                break;
            }
            names.push(name);
            values.push(it);
        }
        if values.len() < 2 || !self.is_in_constructor(values[0]) {
            return 0;
        }
        let mut code = String::new();
        let mut object = None;
        for (index, it) in values.iter().enumerate() {
            let Some(target) = it.left.as_simple_assignment_target() else {
                return 0;
            };
            let mut before = String::new();
            let place = self.place(it.node_id.get(), target, &[&it.right], false, &mut before);
            // Properties of instances of a struct are fields, for example.
            let Place::Property(this, _) = place else {
                return 0;
            };
            if index == 0 {
                code = before;
                object = Some(this);
            }
        }
        let Some(object) = object else {
            return 0;
        };
        let count = values.len();
        let names: Vec<String> = names.into_iter().map(quote).collect();
        let values: Vec<String> = values
            .into_iter()
            .map(|it| self.expression(&it.right).owned())
            .collect();
        let js = if self.is_sloppy() { "js::sloppy" } else { "js" };
        let put = format!(
            "{js}::put_values_at({object}, js::run!({}), [{}])?;",
            names.join(", "),
            values.join(", ")
        );
        let _ = if code.is_empty() {
            writeln!(out, "{put}")
        } else {
            writeln!(out, "{{ {code} {put} }}")
        };
        count
    }

    /// Whether an assignment is a statement of a function that `new` can call, directly in it.
    fn is_in_constructor(&self, it: &AssignmentExpression<'a>) -> bool {
        let nodes = &self.module.nodes;
        let mut above = nodes
            .ancestors(it.node_id.get())
            .map(AstNode::kind)
            .skip_while(|kind| matches!(kind, AstKind::ExpressionStatement(_)));
        if !matches!(above.next(), Some(AstKind::FunctionBody(_)))
            || !matches!(above.next(), Some(AstKind::Function(function))
                if !function.generator && !function.r#async)
        {
            return false;
        }
        match above.next() {
            Some(AstKind::MethodDefinition(method)) => method.kind.is_constructor(),
            Some(AstKind::ObjectMethodProperty(_)) => false,
            _ => true,
        }
    }

    /// Whether a variable has its value for good wherever it is used.
    fn is_constant_now(&self, symbol: SymbolId) -> bool {
        let scoping = &self.module.scoping;
        !scoping.symbol_is_mutated(symbol)
            && !scoping.symbol_flags(symbol).is_import()
            && !self.is_hoisted(symbol)
            && self.variable(symbol).is_some_and(|it| !it.is_checked)
    }

    /// Whether an expression has the same value whenever it is evaluated, or makes a new object
    /// that nothing else knows, and evaluating it can't be noticed.
    fn is_settled(&self, it: &Expression<'a>) -> bool {
        match it.without_parentheses() {
            Expression::NumericLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::ArrowFunctionExpression(_)
            | Expression::FunctionExpression(_) => true,
            Expression::Identifier(id) => match self.symbol(id) {
                Some(symbol) => self.is_constant_now(symbol),
                None => id.name == "undefined",
            },
            Expression::UnaryExpression(it) => match it.operator {
                UnaryOperator::Void | UnaryOperator::LogicalNot => self.is_settled(&it.argument),
                UnaryOperator::UnaryNegation => {
                    matches!(it.argument, Expression::NumericLiteral(_))
                }
                _ => false,
            },
            Expression::BinaryExpression(it) => {
                matches!(
                    it.operator,
                    BinaryOperator::StrictEquality | BinaryOperator::StrictInequality
                ) && self.is_settled(&it.left)
                    && self.is_settled(&it.right)
            }
            Expression::LogicalExpression(it) => {
                self.is_settled(&it.left) && self.is_settled(&it.right)
            }
            Expression::ConditionalExpression(it) => {
                self.is_settled(&it.test)
                    && self.is_settled(&it.consequent)
                    && self.is_settled(&it.alternate)
            }
            Expression::ArrayExpression(it) => it.elements.iter().all(|element| match element {
                ArrayExpressionElement::Elision(_) => true,
                ArrayExpressionElement::SpreadElement(_) => false,
                element => element
                    .as_expression()
                    .is_some_and(|element| self.is_settled(element)),
            }),
            Expression::ObjectExpression(it) => it.properties.iter().all(|property| {
                matches!(property, ObjectPropertyKind::ObjectProperty(it)
                    if it.key.as_expression().is_none() && self.is_settled(&it.value))
            }),
            _ => false,
        }
    }

    /// Whether other code of the program, such as a getter, can't change what an expression gives
    /// if it runs before it.
    pub(super) fn is_out_of_reach(&self, it: &Expression<'a>) -> bool {
        let it = it.without_parentheses();
        match it {
            Expression::Identifier(id) => {
                self.is_settled(it)
                    || self
                        .symbol(id)
                        .and_then(|symbol| self.variable(symbol))
                        .is_some_and(|it| it.storage == Storage::Local && it.frame == self.frame)
            }
            Expression::UnaryExpression(it) => self.is_out_of_reach(&it.argument),
            Expression::BinaryExpression(it) => {
                self.is_out_of_reach(&it.left) && self.is_out_of_reach(&it.right)
            }
            Expression::LogicalExpression(it) => {
                self.is_out_of_reach(&it.left) && self.is_out_of_reach(&it.right)
            }
            Expression::ConditionalExpression(it) => [&it.test, &it.consequent, &it.alternate]
                .into_iter()
                .all(|it| self.is_out_of_reach(it)),
            Expression::TemplateLiteral(it) => {
                it.expressions.iter().all(|it| self.is_out_of_reach(it))
            }
            Expression::ArrayExpression(it) => it.elements.iter().all(|it| {
                it.is_elision()
                    || it
                        .as_expression()
                        .is_some_and(|it| self.is_out_of_reach(it))
            }),
            Expression::ObjectExpression(it) => it.properties.iter().all(|property| {
                matches!(property, ObjectPropertyKind::ObjectProperty(it)
                    if it.key.as_expression().is_none() && self.is_out_of_reach(&it.value))
            }),
            it => {
                it.is_literal() || it.is_function() || matches!(it, Expression::ThisExpression(_))
            }
        }
    }
}

/// The property that a statement assigns to, if it is one of `this`, and the assignment.
fn assigned_property<'s, 'a>(
    statement: &'s Statement<'a>,
) -> Option<(&'s StaticMemberExpression<'a>, &'s AssignmentExpression<'a>)> {
    let Statement::ExpressionStatement(statement) = statement else {
        return None;
    };
    let Expression::AssignmentExpression(it) = &statement.expression else {
        return None;
    };
    let Some(SimpleAssignmentTarget::StaticMemberExpression(target)) =
        it.left.as_simple_assignment_target()
    else {
        return None;
    };
    let is_this = matches!(target.object, Expression::ThisExpression(_));
    (it.operator == AssignmentOperator::Assign && is_this).then_some((target, it))
}
