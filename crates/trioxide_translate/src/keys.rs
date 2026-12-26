//! Property names in quotes, as identifiers.
//!
//! `object["name"]`, `{ "name": 1 }` and `class { ["name"] = 1; }` become `object.name`,
//! `{ name: 1 }` and `class { name = 1; }`, so that nothing else has to look for both.

use oxc_allocator::{Allocator, TakeIn as _};
use oxc_ast::{
    ast::{
        AssignmentTarget, ChainElement, ComputedMemberExpression, Expression, IdentifierName,
        MethodDefinition, ObjectProperty, Program, PropertyDefinition, PropertyKey,
        SimpleAssignmentTarget, StaticMemberExpression, StringLiteral,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{VisitMut, walk_mut};
use oxc_syntax::identifier::is_identifier_name;

/// Changes the names in a program.
pub fn unquote<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    let ast = AstBuilder::from_program(allocator, program);
    Unquote { ast }.visit_program(program);
}

struct Unquote<'a> {
    ast: AstBuilder<'a>,
}

/// The name that a String literal is, if an identifier can be that.
fn name<'a>(it: &StringLiteral<'a>) -> Option<&'a str> {
    let name = it.value.as_str()?;
    is_identifier_name(name).then_some(name)
}

impl<'a> Unquote<'a> {
    fn member(
        &self,
        it: &mut ComputedMemberExpression<'a>,
    ) -> Option<oxc_allocator::Box<'a, StaticMemberExpression<'a>>> {
        let Expression::StringLiteral(literal) = &it.expression else {
            return None;
        };
        let property = IdentifierName::new(literal.span, name(literal)?, &self.ast);
        let object = it.object.take_in(&self.ast);
        Some(StaticMemberExpression::boxed(
            it.span,
            object,
            property,
            it.optional,
            &self.ast,
        ))
    }

    fn key(&self, key: &mut PropertyKey<'a>, is_special: impl Fn(&str) -> bool) {
        // The second one is in brackets.
        let (PropertyKey::StaticStringLiteral(literal) | PropertyKey::StringLiteral(literal)) = key
        else {
            return;
        };
        if let Some(name) = name(literal).filter(|name| !is_special(name)) {
            *key = PropertyKey::new_static_identifier(literal.span, name, &self.ast);
        }
    }
}

impl<'a> VisitMut<'a> for Unquote<'a> {
    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        walk_mut::walk_expression(self, it);
        if let Expression::ComputedMemberExpression(member) = it
            && let Some(member) = self.member(member)
        {
            *it = Expression::StaticMemberExpression(member);
        }
    }

    fn visit_chain_element(&mut self, it: &mut ChainElement<'a>) {
        walk_mut::walk_chain_element(self, it);
        if let ChainElement::ComputedMemberExpression(member) = it
            && let Some(member) = self.member(member)
        {
            *it = ChainElement::StaticMemberExpression(member);
        }
    }

    fn visit_assignment_target(&mut self, it: &mut AssignmentTarget<'a>) {
        walk_mut::walk_assignment_target(self, it);
        if let AssignmentTarget::ComputedMemberExpression(member) = it
            && let Some(member) = self.member(member)
        {
            *it = AssignmentTarget::StaticMemberExpression(member);
        }
    }

    fn visit_simple_assignment_target(&mut self, it: &mut SimpleAssignmentTarget<'a>) {
        walk_mut::walk_simple_assignment_target(self, it);
        if let SimpleAssignmentTarget::ComputedMemberExpression(member) = it
            && let Some(member) = self.member(member)
        {
            *it = SimpleAssignmentTarget::StaticMemberExpression(member);
        }
    }

    fn visit_object_property(&mut self, it: &mut ObjectProperty<'a>) {
        walk_mut::walk_object_property(self, it);
        // `__proto__: value` sets the prototype.
        self.key(&mut it.key, |name| name == "__proto__");
    }

    fn visit_method_definition(&mut self, it: &mut MethodDefinition<'a>) {
        walk_mut::walk_method_definition(self, it);
        let is_special = |name: &str| matches!(name, "constructor" | "prototype");
        self.key(&mut it.key, is_special);
    }

    fn visit_property_definition(&mut self, it: &mut PropertyDefinition<'a>) {
        walk_mut::walk_property_definition(self, it);
        let is_special = |name: &str| matches!(name, "constructor" | "prototype");
        self.key(&mut it.key, is_special);
    }
}
