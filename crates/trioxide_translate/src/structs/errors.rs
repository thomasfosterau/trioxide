//! Classes that extend `Error`.
//!
//! Their instances have the `message` in a field, like those of the class. What else `Error` gives
//! them is in a part of the struct that only the runtime looks at, for the object that shows the
//! instance to other code.

use oxc_ast::ast::{Argument, CallExpression, Expression, IdentifierReference, Statement};
use oxc_semantic::Scoping;
use oxc_syntax::{
    operator::{BinaryOperator, UnaryOperator},
    symbol::SymbolId,
};

use super::{Candidate, Families, FieldSource, Key, Primitive, Slot, Ty, Walker, super_call};
use crate::globals::is_unresolved;

/// The property that is a field of all of them.
pub const MESSAGE: &str = "message";

/// What a constructor often does with the error itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorStatement {
    /// `Error.captureStackTrace(this, …)`, if there is such a function.
    Capture,
    /// `Object.setPrototypeOf(this, Failure.prototype)`, which has no effect unless another class extends this one.
    Prototype(SymbolId),
    /// `Object.setPrototypeOf(this, new.target.prototype)`, which it already is.
    OwnPrototype,
}

impl ErrorStatement {
    pub fn of(scoping: &Scoping, statement: &Statement<'_>) -> Option<Self> {
        match statement {
            Statement::ExpressionStatement(it) => Self::of_expression(scoping, &it.expression),
            Statement::IfStatement(it)
                if it.alternate.is_none() && is_capture_test(scoping, &it.test) =>
            {
                let statement = match &it.consequent {
                    Statement::BlockStatement(block) => match &block.body[..] {
                        [statement] => statement,
                        _ => return None,
                    },
                    statement => statement,
                };
                Self::of(scoping, statement).filter(|it| *it == Self::Capture)
            }
            _ => None,
        }
    }

    fn of_expression(scoping: &Scoping, it: &Expression<'_>) -> Option<Self> {
        match it.without_parentheses() {
            Expression::LogicalExpression(it)
                if it.operator.is_and() && is_capture_test(scoping, &it.left) =>
            {
                Self::of_expression(scoping, &it.right).filter(|it| *it == Self::Capture)
            }
            Expression::ChainExpression(it) => match &it.expression {
                oxc_ast::ast::ChainElement::CallExpression(it) => Self::of_call(scoping, it),
                _ => None,
            },
            Expression::CallExpression(it) => Self::of_call(scoping, it),
            _ => None,
        }
    }

    fn of_call(scoping: &Scoping, it: &CallExpression<'_>) -> Option<Self> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let (Expression::Identifier(object), [Argument::ThisExpression(_), rest @ ..]) =
            (&member.object, &it.arguments[..])
        else {
            return None;
        };
        if !is_unresolved(scoping, object) {
            return None;
        }
        match (object.name.as_str(), member.property.name.as_str(), rest) {
            (
                "Error",
                "captureStackTrace",
                [] | [Argument::Identifier(_) | Argument::NewTarget(_)],
            ) => Some(Self::Capture),
            ("Error", "captureStackTrace", [Argument::StaticMemberExpression(it)])
                if matches!(it.object, Expression::ThisExpression(_))
                    && it.property.name == "constructor" =>
            {
                Some(Self::Capture)
            }
            ("Object", "setPrototypeOf", [Argument::StaticMemberExpression(it)])
                if it.property.name == "prototype" =>
            {
                match &it.object {
                    Expression::Identifier(class) => symbol(scoping, class).map(Self::Prototype),
                    Expression::NewTarget(_) => Some(Self::OwnPrototype),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

fn symbol(scoping: &Scoping, id: &IdentifierReference<'_>) -> Option<SymbolId> {
    scoping.get_reference(id.reference_id.get()?).symbol_id()
}

/// Whether this looks for `Error.captureStackTrace`.
fn is_capture_test(scoping: &Scoping, it: &Expression<'_>) -> bool {
    match it.without_parentheses() {
        Expression::StaticMemberExpression(it) => {
            it.property.name == "captureStackTrace"
                && matches!(&it.object, Expression::Identifier(id)
                    if id.name == "Error" && is_unresolved(scoping, id))
        }
        Expression::BinaryExpression(it) => {
            matches!(
                it.operator,
                BinaryOperator::StrictEquality | BinaryOperator::Equality
            ) && matches!(&it.right, Expression::StringLiteral(it) if it.value == "function")
                && matches!(&it.left, Expression::UnaryExpression(it)
                    if it.operator == UnaryOperator::Typeof
                        && is_capture_test(scoping, &it.argument))
        }
        _ => false,
    }
}

impl<'a> Candidate<'a> {
    /// The field for the message of a class that extends one of the language's.
    pub(super) fn message() -> FieldSource<'a> {
        FieldSource {
            key: Key::Public(MESSAGE),
            name: MESSAGE,
            is_declared: false,
            initializer: None,
            is_definite: true,
            is_present: false,
        }
    }

    /// Whether `Error` may get options with a `cause`.
    fn gives_options(&self) -> bool {
        self.native.is_some()
            && self
                .constructor
                .and_then(super_call)
                .is_none_or(|(_, _, arguments)| arguments.len() > 1)
    }

    /// Whether the instances can be a struct with what `Error` gives them, for a class that is
    /// one of errors. `line` has those that it extends.
    pub(super) fn fits_errors(&self, line: &[&Self]) -> bool {
        let cause = Key::Public("cause");
        let all = || line.iter().copied().chain([self]);
        if all().any(Self::gives_options) && all().any(|it| it.field(cause).is_some()) {
            return false;
        }
        let mut fields = self.fields.iter();
        let is_special = |name: &str| {
            matches!(
                name,
                MESSAGE | "name" | "stack" | "cause" | "toString" | "constructor"
            )
        };
        fields.all(|field| {
            field.key != Key::Public("stack")
                && (!field.is_declared || field.key != Key::Public(MESSAGE))
        }) && self
            .methods
            .iter()
            .all(|(key, _)| !matches!(key.property(), Key::Public(name) if is_special(name)))
    }
}

impl<'a> Families<'a> {
    /// The class of a line that extends one of the language's, if `class` is one of errors.
    pub(super) fn native(&self, all: &[Candidate<'a>], class: usize) -> Option<usize> {
        self.line(class).find(|it| all[*it].native.is_some())
    }
}

/// Whether these can be passed to one of the language's classes of errors.
pub(super) fn can_give_error(arguments: &[Argument<'_>]) -> bool {
    arguments.len() <= 2 && arguments.iter().all(|it| it.as_expression().is_some())
}

impl<'a> Walker<'_, '_, 'a> {
    /// Goes through a statement that is an [`ErrorStatement`], if it is one.
    pub(super) fn walk_error_statement(&mut self, it: &Statement<'a>) -> bool {
        let candidates = &self.context.candidates;
        let Some(class) = self.constructor else {
            return false;
        };
        if self.context.families.native(candidates, class).is_none() {
            return false;
        }
        match ErrorStatement::of(self.here().scoping, it) {
            None => false,
            Some(ErrorStatement::Prototype(_)) => candidates[class].sets_prototype,
            // The runtime only makes the `stack` once something reads it.
            Some(ErrorStatement::Capture | ErrorStatement::OwnPrototype) => true,
        }
    }

    /// Whether the constructor of a class that this one extends leaves the instance with the
    /// prototype of that class.
    pub(super) fn has_other_prototype(&self, class: usize) -> bool {
        let candidates = &self.context.candidates;
        let mut above = self.context.families.line(class).skip(1);
        !candidates[class].sets_prototype && above.any(|it| candidates[it].sets_prototype)
    }

    /// Drops the classes of errors whose instances can't be shown as such.
    pub(super) fn check_errors(&mut self) {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        let made = self.constructed.iter().copied();
        let errors = made.filter(|it| families.native(candidates, *it).is_some());
        let mut bad = Vec::new();
        for class in errors {
            let root = families.root(class);
            let message = families.slot(root, Key::Public(MESSAGE));
            let message = message.map(|it| self.slot(Slot::Field(root, it)));
            // `JSON.stringify` only writes a message that is assigned, instead of given.
            let is_written = self.written.contains(&root) && self.boxes.messages.contains(&root);
            if !self.boxable.contains(&root)
                || is_written
                || !message.is_some_and(is_optional_string)
            {
                bad.push(class);
            }
        }
        for class in bad {
            self.drop_class(Some(class));
        }
    }
}

fn is_optional_string(ty: Ty) -> bool {
    ty.primitive() == Some(Primitive::String)
}
