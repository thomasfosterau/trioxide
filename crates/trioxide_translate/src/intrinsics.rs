//! Whether a program can change what arrays and other objects inherit.

use oxc_ast::ast::BinaryExpression;
use oxc_ast::ast::{
    CallExpression, Expression, IdentifierReference, NewExpression, Program, PropertyKey,
    SimpleAssignmentTarget, StaticMemberExpression, StringLiteral, UnaryExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Scoping;
use oxc_syntax::operator::{BinaryOperator, UnaryOperator};

/// Which prototypes a program can change.
#[derive(Debug, Clone, Copy, Default)]
pub struct Changes {
    /// Whether a module can get hold of `Array.prototype` or `Object.prototype`, other than to
    /// read a property of theirs. Without them nothing can change how elements are read or
    /// iterated, or what `push` does.
    pub arrays: bool,
    /// The same of `String.prototype`, which says what iterating over a String gives.
    pub strings: bool,
    /// The same of `Map.prototype` and `Set.prototype`.
    pub collections: bool,
    /// Whether a module can change `JSON`.
    pub json: bool,
}

impl Changes {
    /// What a module can change.
    pub fn of(program: &Program<'_>, scoping: &Scoping) -> Self {
        let mut finder = Finder {
            scoping,
            found: false,
            string: false,
            prototype: false,
            string_prototype: false,
            collection: false,
            collection_prototype: false,
            json: false,
        };
        finder.visit_program(program);
        let strings = finder.string_prototype || finder.string && finder.prototype;
        let collections = finder.collection_prototype || finder.collection && finder.prototype;
        Self {
            arrays: finder.found,
            strings: finder.found || strings,
            collections: finder.found || collections,
            json: finder.found || finder.json,
        }
    }

    /// What either of two modules can change.
    pub fn join(self, other: Self) -> Self {
        Self {
            arrays: self.arrays || other.arrays,
            strings: self.strings || other.strings,
            collections: self.collections || other.collections,
            json: self.json || other.json,
        }
    }
}

struct Finder<'s> {
    scoping: &'s Scoping,
    /// Whether it gets hold of `Array.prototype` or `Object.prototype`.
    found: bool,
    /// Whether it uses `String` as a value.
    string: bool,
    /// Whether it reads the `prototype` of something else than a global.
    prototype: bool,
    /// Whether it gets hold of `String.prototype` by that name.
    string_prototype: bool,
    /// The same for `Map` and `Set`.
    collection: bool,
    collection_prototype: bool,
    /// Whether it does something else with `JSON` than to read its properties.
    json: bool,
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

    /// Whether this is the global `String`.
    fn is_string(&self, expression: &Expression<'_>) -> bool {
        matches!(expression, Expression::Identifier(id)
            if id.name == "String" && self.is_unresolved(id))
    }

    /// Whether this is the global `Map` or `Set`.
    fn is_collection(&self, expression: &Expression<'_>) -> bool {
        matches!(expression, Expression::Identifier(id)
            if matches!(id.name.as_str(), "Map" | "Set") && self.is_unresolved(id))
    }

    fn is_json(&self, expression: &Expression<'_>) -> bool {
        matches!(expression, Expression::Identifier(id)
            if id.name == "JSON" && self.is_unresolved(id))
    }

    fn is_unresolved(&self, id: &IdentifierReference<'_>) -> bool {
        let reference = id.reference_id.get();
        reference.is_none_or(|it| self.scoping.get_reference(it).symbol_id().is_none())
    }

    /// `Array.prototype`, `Object.prototype` or `String.prototype`.
    fn is_prototype(&self, expression: &Expression<'_>) -> bool {
        matches!(expression, Expression::StaticMemberExpression(it)
            if it.property.name == "prototype"
                && (self.global(&it.object).is_some() || self.is_string(&it.object)))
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
        } else if self.is_string(&it.object) {
            self.string_prototype |= name == "prototype";
        } else if self.is_collection(&it.object) {
            self.collection_prototype |= name == "prototype";
        } else if !self.is_json(&it.object) {
            self.prototype |= name == "prototype";
            self.visit_expression(&it.object);
        }
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if self.global(&it.callee).is_none() && !self.is_string(&it.callee) {
            self.visit_expression(&it.callee);
        }
        self.visit_arguments(&it.arguments);
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        if self.global(&it.callee).is_none() && !self.is_collection(&it.callee) {
            self.visit_expression(&it.callee);
        }
        self.visit_arguments(&it.arguments);
    }

    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        self.json |= matches!(it, SimpleAssignmentTarget::StaticMemberExpression(it)
            if self.is_json(&it.object));
        // `Array.from = …`.
        self.found |= matches!(it, SimpleAssignmentTarget::StaticMemberExpression(it)
            if self.global(&it.object).is_some());
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        self.visit_expression(&it.left);
        let is_test = it.operator == BinaryOperator::Instanceof;
        if !is_test || self.global(&it.right).is_none() && !self.is_collection(&it.right) {
            self.visit_expression(&it.right);
        }
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if self.is_unresolved(it) {
            self.found |= is_global(&it.name);
            self.string |= it.name == "String";
            self.collection |= matches!(it.name.as_str(), "Map" | "Set");
            self.json |= it.name == "JSON";
        }
    }

    fn visit_property_key(&mut self, it: &PropertyKey<'a>) {
        // `const { prototype } = String`.
        self.prototype |= it.is_specific_static_name("prototype");
        walk::walk_property_key(self, it);
    }

    fn visit_string_literal(&mut self, it: &StringLiteral<'a>) {
        let text = it.value.as_str();
        self.found |= text.is_some_and(|text| is_way(text) || text == "prototype");
    }
}
