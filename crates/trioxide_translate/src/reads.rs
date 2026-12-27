//! Whether a program only reads what an expression evaluates to.
//!
//! Code that asks what an object is (`isPlainObject` in many libraries) gets hold of prototypes
//! and constructors, but does nothing that could change them or make an instance.

use std::cell::Cell;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, BindingPattern, CallExpression, Expression, IdentifierReference, ObjectPattern,
    },
};
use oxc_semantic::{AstNodes, Scoping};
use oxc_span::GetSpan as _;
use oxc_syntax::{node::NodeId, symbol::SymbolId};

/// How many uses this follows a value through.
const LIMIT: usize = 200;

/// Methods of all objects that change nothing.
fn is_harmless(method: &str) -> bool {
    matches!(
        method,
        "hasOwnProperty"
            | "isPrototypeOf"
            | "propertyIsEnumerable"
            | "toString"
            | "toLocaleString"
            | "valueOf"
    )
}

/// Methods of `Map` and `Set` that get a key first.
fn takes_key(method: &str) -> bool {
    matches!(method, "get" | "set" | "has" | "add" | "delete")
}

/// A module, in which this looks for the uses of a value.
#[derive(Clone, Copy)]
pub struct Reads<'s, 'a> {
    pub nodes: &'s AstNodes<'a>,
    pub scoping: &'s Scoping,
    /// Whether the value and what `prototype` and `constructor` of it are may be asked for any
    /// other property.
    pub can_read_members: bool,
    /// The same for its `name`.
    pub can_read_name: bool,
    /// Whether the value may be what a method such as `get` of a `Map` gets as the key. That can
    /// give it to other code, which this doesn't follow.
    pub can_be_key: bool,
}

impl<'a> Reads<'_, 'a> {
    /// Whether the program only compares or tests what `node` evaluates to, or asks it for its
    /// properties. The same has to hold for a prototype or constructor that it gets that way.
    pub fn only_reads(self, node: NodeId) -> bool {
        self.follow(node, &Cell::new(LIMIT))
    }

    fn follow(self, node: NodeId, left: &Cell<usize>) -> bool {
        let Some(rest) = left.get().checked_sub(1) else {
            return false;
        };
        left.set(rest);
        let span = self.nodes.kind(node).span();
        let parent = self.nodes.parent_id(node);
        match self.nodes.kind(parent) {
            AstKind::ParenthesizedExpression(_)
            | AstKind::ChainExpression(_)
            | AstKind::LogicalExpression(_) => self.follow(parent, left),
            AstKind::ConditionalExpression(it) => {
                it.test.span() == span || self.follow(parent, left)
            }
            AstKind::BinaryExpression(_)
            | AstKind::IfStatement(_)
            | AstKind::ExpressionStatement(_) => true,
            AstKind::UnaryExpression(it) => !it.operator.is_delete(),
            AstKind::AssignmentExpression(it) => {
                // What it had is gone, as with `ctor.prototype.constructor = ctor`.
                it.left.span() == span && !self.can_read_members
            }
            AstKind::StaticMemberExpression(it) => {
                self.member(parent, Some(it.property.name.as_str()), left)
            }
            AstKind::ComputedMemberExpression(it) if it.object.span() == span => {
                self.member(parent, None, left)
            }
            AstKind::VariableDeclarator(it) => {
                let is_exported = matches!(
                    self.nodes.parent_kind(self.nodes.parent_id(parent)),
                    AstKind::ExportDeclaration(_)
                );
                !is_exported
                    && match &it.id {
                        BindingPattern::BindingIdentifier(id) => id
                            .symbol_id
                            .get()
                            .is_some_and(|symbol| self.variable(symbol, left)),
                        BindingPattern::ObjectPattern(it) => self.pattern(it, left),
                        _ => false,
                    }
            }
            AstKind::CallExpression(it) => self.argument(it, span, left),
            _ => false,
        }
    }

    /// Whether the program only reads the properties that a pattern takes from the value.
    fn pattern(self, it: &ObjectPattern<'a>, left: &Cell<usize>) -> bool {
        it.rest.is_none()
            && it.properties.iter().all(|it| {
                let BindingPattern::BindingIdentifier(id) = &it.value else {
                    return false;
                };
                let (Some(symbol), Some(name)) = (id.symbol_id.get(), it.key.static_name()) else {
                    return false;
                };
                match name.as_str() {
                    Some("prototype" | "constructor" | "__proto__") => self.variable(symbol, left),
                    Some("getPrototypeOf") => self.getter(symbol, left),
                    Some("name") => self.can_read_name,
                    name => name.is_some() && self.can_read_members,
                }
            })
    }

    /// Whether the program does nothing with a variable that holds `Object.getPrototypeOf` but to
    /// call it and to read what that returns.
    fn getter(self, symbol: SymbolId, left: &Cell<usize>) -> bool {
        !self.scoping.symbol_is_mutated(symbol)
            && self.scoping.get_resolved_references(symbol).all(|it| {
                let span = self.nodes.kind(it.node_id()).span();
                let parent = self.nodes.parent_id(it.node_id());
                matches!(self.nodes.kind(parent), AstKind::CallExpression(call)
                    if call.callee.span() == span)
                    && self.follow(parent, left)
            })
    }

    /// Whether the program only reads a variable that nothing else is assigned to.
    fn variable(self, symbol: SymbolId, left: &Cell<usize>) -> bool {
        !self.scoping.symbol_is_mutated(symbol)
            && self
                .scoping
                .get_resolved_references(symbol)
                .all(|it| self.follow(it.node_id(), left))
    }

    /// The same for a property of the value, by its name if that is known.
    fn member(self, node: NodeId, name: Option<&str>, left: &Cell<usize>) -> bool {
        let span = self.nodes.kind(node).span();
        match self.nodes.parent_kind(node) {
            AstKind::AssignmentExpression(it) if it.left.span() == span => return false,
            AstKind::CallExpression(it) if it.callee.span() == span => {
                // The method gets the value as `this`.
                return name.is_some_and(is_harmless);
            }
            AstKind::UpdateExpression(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_)
            | AstKind::ArrayAssignmentTarget(_)
            | AstKind::ObjectAssignmentTarget(_)
            | AstKind::AssignmentTargetWithDefault(_)
            | AstKind::AssignmentTargetPropertyProperty(_)
            | AstKind::AssignmentTargetPropertyIdentifier(_)
            | AstKind::AssignmentTargetRest(_)
            | AstKind::TaggedTemplateExpression(_)
            | AstKind::NewExpression(_) => return false,
            _ => {}
        }
        match name {
            Some("name") => self.can_read_name,
            Some("prototype" | "constructor" | "__proto__") | None => self.follow(node, left),
            Some(_) => self.can_read_members,
        }
    }

    /// The same for an argument of a call, which `span` is.
    fn argument(self, it: &CallExpression<'a>, span: oxc_span::Span, left: &Cell<usize>) -> bool {
        let mut arguments = it.arguments.iter();
        let Some(index) = arguments.position(|it| it.span() == span) else {
            return false;
        };
        if it.arguments[..=index].iter().any(Argument::is_spread) {
            return false;
        }
        match &it.callee {
            Expression::StaticMemberExpression(call)
                if self.can_be_key && index == 0 && takes_key(&call.property.name) =>
            {
                true
            }
            // `Object.prototype.toString.call(value)`
            Expression::StaticMemberExpression(call) if call.property.name == "call" => {
                index == 0
                    && matches!(&call.object, Expression::StaticMemberExpression(method)
                        if is_harmless(&method.property.name)
                            && matches!(&method.object, Expression::StaticMemberExpression(of)
                                if of.property.name == "prototype"
                                    && matches!(&of.object, Expression::Identifier(id)
                                        if id.name == "Object" && self.symbol(id).is_none())))
            }
            Expression::Identifier(id) => self
                .symbol(id)
                .and_then(|symbol| self.parameter(symbol, index))
                .is_some_and(|symbol| self.variable(symbol, left)),
            _ => false,
        }
    }

    /// The parameter at `index` of a function that is declared once, if it is a plain one and
    /// the function can't see its arguments otherwise.
    fn parameter(self, function: SymbolId, index: usize) -> Option<SymbolId> {
        if self.scoping.symbol_is_mutated(function)
            || !self.scoping.symbol_redeclarations(function).is_empty()
        {
            return None;
        }
        let declaration = self.scoping.symbol_declaration(function);
        let AstKind::Function(it) = self.nodes.kind(declaration) else {
            return None;
        };
        let parameter = it.params.items.get(index)?;
        let uses_arguments = self
            .scoping
            .root_unresolved_references()
            .keys()
            .any(|name| *name == "arguments");
        let BindingPattern::BindingIdentifier(id) = &parameter.pattern else {
            return None;
        };
        (!uses_arguments && parameter.initializer.is_none())
            .then(|| id.symbol_id.get())
            .flatten()
    }

    fn symbol(self, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        self.scoping
            .get_reference(id.reference_id.get()?)
            .symbol_id()
    }
}
