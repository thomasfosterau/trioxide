//! `await (a, b)` as `(a, await b)`.
//!
//! The passes on JavaScript leave the first where they inlined a call. Nothing else has to look for
//! a call there.

use oxc_allocator::{Allocator, TakeIn};
use oxc_ast::ast::{Expression, Program};
use oxc_ast_visit::{VisitMut, walk_mut};

/// Has a program's `await`s only wait for the last part of what they are of.
pub fn unwrap<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    Unwrap(allocator).visit_program(program);
}

struct Unwrap<'a>(&'a Allocator);

impl<'a> VisitMut<'a> for Unwrap<'a> {
    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        walk_mut::walk_expression(self, it);
        let Expression::AwaitExpression(outer) = it else {
            return;
        };
        let Expression::SequenceExpression(all) = &mut outer.argument else {
            return;
        };
        let Some(last) = all.expressions.last_mut() else {
            return;
        };
        let last = last.take_in(&self.0);
        let mut all = std::mem::replace(&mut outer.argument, last);
        let awaited = it.take_in(&self.0);
        if let Expression::SequenceExpression(all) = &mut all
            && let Some(last) = all.expressions.last_mut()
        {
            *last = awaited;
        }
        *it = all;
    }
}
