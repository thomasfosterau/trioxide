//! Whether a program can change what arrays and other objects inherit.

use oxc_ast::ast::BinaryExpression;
use oxc_ast::ast::{
    CallExpression, Expression, IdentifierReference, NewExpression, Program,
    StaticMemberExpression, StringLiteral, UnaryExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Scoping;
use oxc_syntax::operator::{BinaryOperator, UnaryOperator};

/// Whether a module can get hold of `Array.prototype` or `Object.prototype`, other than to read
/// a property of theirs. Without them nothing can change how elements are read or iterated, or
/// what `push` does.
pub fn can_change_prototypes(program: &Program<'_>, scoping: &Scoping) -> bool {
    let mut finder = Finder {
        scoping,
        found: false,
    };
    finder.visit_program(program);
    finder.found
}

struct Finder<'s> {
    scoping: &'s Scoping,
    found: bool,
}

impl Finder<'_> {
    /// `Array`, `Object` or one that leads to them, if this is a global.
    fn global<'e>(&self, expression: &'e Expression<'_>) -> Option<&'e str> {
        let Expression::Identifier(id) = expression else {
            return None;
        };
        let reference = self.scoping.get_reference(id.reference_id.get()?);
        (reference.symbol_id().is_none() && is_global(&id.name)).then_some(id.name.as_str())
    }

    /// `Array.prototype` or `Object.prototype`.
    fn is_prototype(&self, expression: &Expression<'_>) -> bool {
        matches!(expression, Expression::StaticMemberExpression(it)
            if it.property.name == "prototype" && self.global(&it.object).is_some())
    }
}

fn is_global(name: &str) -> bool {
    matches!(
        name,
        "Array" | "Object" | "Reflect" | "globalThis" | "global"
    )
}

/// Whether a property with this name can lead to a prototype, or is one of the globals.
fn is_way(name: &str) -> bool {
    matches!(
        name,
        "__proto__" | "constructor" | "getPrototypeOf" | "Array" | "Object" | "Reflect"
    )
}

impl<'a> Visit<'a> for Finder<'_> {
    fn visit_expression(&mut self, it: &Expression<'a>) {
        // `Array.prototype.slice` and `Object.prototype.hasOwnProperty` are only read.
        if let Expression::StaticMemberExpression(member) = it
            && self.is_prototype(&member.object)
            && !is_way(&member.property.name)
        {
            return;
        }
        walk::walk_expression(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        if it.operator == UnaryOperator::Delete {
            walk::walk_expression(self, &it.argument);
        } else {
            walk::walk_unary_expression(self, it);
        }
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        let name = it.property.name.as_str();
        self.found |= is_way(name);
        if self.global(&it.object).is_some() {
            self.found |= name == "prototype";
        } else {
            self.visit_expression(&it.object);
        }
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if self.global(&it.callee).is_none() {
            self.visit_expression(&it.callee);
        }
        self.visit_arguments(&it.arguments);
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        if self.global(&it.callee).is_none() {
            self.visit_expression(&it.callee);
        }
        self.visit_arguments(&it.arguments);
    }

    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        self.visit_expression(&it.left);
        if it.operator != BinaryOperator::Instanceof || self.global(&it.right).is_none() {
            self.visit_expression(&it.right);
        }
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        let symbol = it.reference_id.get().and_then(|reference| {
            let reference = self.scoping.get_reference(reference);
            reference.symbol_id()
        });
        self.found |= symbol.is_none() && is_global(&it.name);
    }

    fn visit_string_literal(&mut self, it: &StringLiteral<'a>) {
        let text = it.value.as_str();
        self.found |= text.is_some_and(|text| is_way(text) || text == "prototype");
    }
}
