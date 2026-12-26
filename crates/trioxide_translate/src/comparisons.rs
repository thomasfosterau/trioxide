//! Comparisons with a constant, as `x == constant`.
//!
//! Minifiers write `null == x` and `"string" == typeof x`. Nothing else has to look for that order.

use oxc_ast::ast::{BinaryExpression, Expression, Program};
use oxc_ast_visit::{VisitMut, walk_mut};

use crate::structs::is_void;

/// Puts the constants of a program's equality comparisons last.
pub fn turn(program: &mut Program<'_>) {
    Turn.visit_program(program);
}

struct Turn;

fn is_constant(it: &Expression<'_>) -> bool {
    it.is_literal() && !matches!(it, Expression::RegExpLiteral(_)) || is_void(it)
}

impl<'a> VisitMut<'a> for Turn {
    fn visit_binary_expression(&mut self, it: &mut BinaryExpression<'a>) {
        walk_mut::walk_binary_expression(self, it);
        if it.operator.is_equality() && is_constant(&it.left) && !is_constant(&it.right) {
            std::mem::swap(&mut it.left, &mut it.right);
        }
    }
}
