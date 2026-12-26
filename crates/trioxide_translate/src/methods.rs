//! Methods of object literals that don't use what they are called on.
//!
//! `{ get() { return value; } }` becomes `{ get: () => { return value; } }`. Neither function can be
//! constructed and both have the same name, so nothing sees the difference. An object literal can then
//! become a struct that holds functions, as one with functions in ordinary properties can.
//!
//! One that uses `this` becomes a function in an ordinary property, with a mark that it is a
//! method: without the mark `new` could construct it, and it would have a `prototype`.

use oxc_allocator::{Allocator, TakeIn as _};
use oxc_ast::{
    ast::{
        ArrowFunctionBody, Expression, FormalParameters, Function, FunctionBody, FunctionType,
        IdentifierReference, NewTarget, ObjectMethodKind, ObjectMethodProperty, ObjectPropertyKind,
        Program, PropertyKey, Super, ThisExpression,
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
        let Some(uses_this) = uses_this(method) else {
            return;
        };
        if uses_this {
            let mut function = method.value.take_in_box(&self.ast);
            mark(&mut function);
            let key = method.key.take_in(&self.ast);
            let value = Expression::FunctionExpression(function);
            *it =
                ObjectPropertyKind::new_object_property(method.span, key, value, false, &self.ast);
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

/// Marks a function expression as a method. `declare` means nothing in an expression.
fn mark(it: &mut Function<'_>) {
    it.r#type = FunctionType::FunctionExpression;
    it.declare = true;
}

/// Whether a function expression was a method of an object literal.
pub fn is_method(it: &Function<'_>) -> bool {
    it.declare
}

/// Whether a method uses `this`, if it is one that can be an ordinary property. If it doesn't use
/// that, it does the same as an arrow function.
fn uses_this(it: &ObjectMethodProperty<'_>) -> Option<bool> {
    // `__proto__: value` isn't a property.
    let is_proto = match &it.key {
        PropertyKey::StaticIdentifier(id) => id.name == "__proto__",
        PropertyKey::StaticStringLiteral(text) => text.value.as_str() == Some("__proto__"),
        _ => false,
    };
    if it.kind != ObjectMethodKind::Method || it.value.generator || is_proto {
        return None;
    }
    let mut finder = Finder::default();
    finder.visit_formal_parameters(&it.value.params);
    if let Some(body) = &it.value.body {
        finder.visit_function_body(body);
    }
    (!finder.uses_other).then_some(finder.uses_this)
}

/// Whether the code of a function uses `this`, `arguments` or anything else that a call gives it
/// besides its parameters.
pub fn uses_call(params: &FormalParameters<'_>, body: &FunctionBody<'_>) -> bool {
    let mut finder = Finder::default();
    finder.visit_formal_parameters(params);
    finder.visit_function_body(body);
    finder.uses_this || finder.uses_other
}

/// The same for an arrow function without a block.
pub fn value_uses_call(value: &Expression<'_>) -> bool {
    let mut finder = Finder::default();
    finder.visit_expression(value);
    finder.uses_this || finder.uses_other
}

/// Looks for what a function has of its own and an arrow function doesn't.
#[derive(Default)]
struct Finder {
    uses_this: bool,
    /// Something besides `this`.
    uses_other: bool,
}

impl<'a> Visit<'a> for Finder {
    fn visit_function(&mut self, _it: &Function<'a>, _flags: ScopeFlags) {}

    fn visit_this_expression(&mut self, _it: &ThisExpression) {
        self.uses_this = true;
    }

    fn visit_super(&mut self, _it: &Super) {
        self.uses_other = true;
    }

    fn visit_new_target(&mut self, _it: &NewTarget) {
        self.uses_other = true;
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.uses_other |= it.name == "arguments" || it.name == "eval";
    }
}
