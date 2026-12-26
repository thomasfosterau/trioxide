//! Methods of object literals that don't use what they are called on.
//!
//! `{ get() { return value; } }` becomes `{ get: () => { return value; } }`. Neither function can be
//! constructed and both have the same name, so nothing sees the difference. An object literal can then
//! become a struct that holds functions, as one with functions in ordinary properties can.

use oxc_allocator::{Allocator, TakeIn as _};
use oxc_ast::{
    ast::{
        ArrowFunctionBody, Expression, Function, IdentifierReference, NewTarget, ObjectMethodKind,
        ObjectMethodProperty, ObjectPropertyKind, Program, PropertyKey, Super, ThisExpression,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk_mut};
use oxc_syntax::scope::ScopeFlags;

/// Turns such methods into arrow functions.
pub fn lower<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    let ast = AstBuilder::from_program(allocator, program);
    Lowering { ast }.visit_program(program);
}

struct Lowering<'a> {
    ast: AstBuilder<'a>,
}

impl<'a> VisitMut<'a> for Lowering<'a> {
    fn visit_object_property_kind(&mut self, it: &mut ObjectPropertyKind<'a>) {
        walk_mut::walk_object_property_kind(self, it);
        let ObjectPropertyKind::MethodProperty(method) = it else {
            return;
        };
        if !is_like_arrow(method) {
            return;
        }
        let Some(body) = method.value.body.take() else {
            return;
        };
        let ast = &self.ast;
        let function = Expression::new_arrow_function_expression(
            method.value.span,
            method.value.r#async,
            method.value.type_parameters.take(),
            method.value.params.take_in_box(ast),
            method.value.return_type.take(),
            ArrowFunctionBody::FunctionBody(body),
            ast,
        );
        let key = method.key.take_in(ast);
        *it = ObjectPropertyKind::new_object_property(method.span, key, function, false, ast);
    }
}

/// Whether a method does the same as an arrow function in its place.
fn is_like_arrow(it: &ObjectMethodProperty<'_>) -> bool {
    // `__proto__: value` isn't a property.
    let is_proto = match &it.key {
        PropertyKey::StaticIdentifier(id) => id.name == "__proto__",
        PropertyKey::StaticStringLiteral(text) => text.value.as_str() == Some("__proto__"),
        _ => false,
    };
    if it.kind != ObjectMethodKind::Method || it.value.generator || is_proto {
        return false;
    }
    let mut finder = Finder { is_found: false };
    finder.visit_formal_parameters(&it.value.params);
    if let Some(body) = &it.value.body {
        finder.visit_function_body(body);
    }
    !finder.is_found
}

/// Looks for what a function has of its own and an arrow function doesn't.
struct Finder {
    is_found: bool,
}

impl<'a> Visit<'a> for Finder {
    fn visit_function(&mut self, _it: &Function<'a>, _flags: ScopeFlags) {}

    fn visit_this_expression(&mut self, _it: &ThisExpression) {
        self.is_found = true;
    }

    fn visit_super(&mut self, _it: &Super) {
        self.is_found = true;
    }

    fn visit_new_target(&mut self, _it: &NewTarget) {
        self.is_found = true;
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.is_found |= it.name == "arguments" || it.name == "eval";
    }
}
