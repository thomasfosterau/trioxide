//! Calls that the source only implies: what goes through an instance of a class with a
//! `[Symbol.iterator]()` calls that method, and what makes text of one calls its `toString()`.
//! The methods and getters of other well-known symbols are only for objects of instances, and for
//! calls in the source.

use oxc_ast::ast::{Argument, CallExpression, Expression, NewExpression, PropertyKey};
use oxc_ast_visit::Visit as _;
use oxc_semantic::Scoping;
use oxc_syntax::node::NodeId;

use super::{Key, Primitive, Property, Slot, Target, Ty, Walker};
use crate::{
    analysis::{Direct, Type},
    strings::StringMethod,
};

/// The method that `for`-`of` and the like call.
const ITERATOR: &str = "Symbol(Symbol.iterator)";
const ASYNC_ITERATOR: &str = "Symbol(Symbol.asyncIterator)";
/// The method that converting an object calls before any other.
const TO_PRIMITIVE: &str = "Symbol(Symbol.toPrimitive)";
/// What `Object.prototype.toString` reads.
const TO_STRING_TAG: &str = "Symbol(Symbol.toStringTag)";

/// The well-known symbol that `Symbol.name` is, as the source and as errors show it.
pub fn symbol(it: &Expression<'_>, scoping: &Scoping) -> Option<(&'static str, &'static str)> {
    let Expression::StaticMemberExpression(member) = it else {
        return None;
    };
    let Expression::Identifier(object) = &member.object else {
        return None;
    };
    let reference = scoping.get_reference(object.reference_id.get()?);
    if object.name != "Symbol" || reference.symbol_id().is_some() {
        return None;
    }
    match member.property.name.as_str() {
        "iterator" => Some(("[Symbol.iterator]", ITERATOR)),
        "asyncIterator" => Some(("[Symbol.asyncIterator]", ASYNC_ITERATOR)),
        "toPrimitive" => Some(("[Symbol.toPrimitive]", TO_PRIMITIVE)),
        "toStringTag" => Some(("[Symbol.toStringTag]", TO_STRING_TAG)),
        "dispose" => Some(("[Symbol.dispose]", "Symbol(Symbol.dispose)")),
        "asyncDispose" => Some(("[Symbol.asyncDispose]", "Symbol(Symbol.asyncDispose)")),
        _ => None,
    }
}

/// The function of the runtime that gives the symbol of a method, by its name in the source.
pub fn symbol_function(name: &str) -> &'static str {
    match name {
        "[Symbol.asyncIterator]" => "async_iterator",
        "[Symbol.toPrimitive]" => "to_primitive",
        "[Symbol.toStringTag]" => "to_string_tag",
        "[Symbol.dispose]" => "dispose",
        "[Symbol.asyncDispose]" => "async_dispose",
        _ => "iterator",
    }
}

/// The symbol of a method by its name in the source, as errors show it.
pub fn symbol_in_errors(name: &str) -> &'static str {
    match name {
        "[Symbol.asyncIterator]" => ASYNC_ITERATOR,
        "[Symbol.toPrimitive]" => TO_PRIMITIVE,
        "[Symbol.dispose]" => "Symbol(Symbol.dispose)",
        "[Symbol.asyncDispose]" => "Symbol(Symbol.asyncDispose)",
        _ => ITERATOR,
    }
}

/// The same for the key of a class's element.
pub fn symbol_key(
    key: &PropertyKey<'_>,
    scoping: &Scoping,
) -> Option<(&'static str, &'static str)> {
    symbol(key.as_expression()?, scoping)
}

/// As what errors show the method that goes through a value.
pub fn symbol_name(is_async: bool) -> &'static str {
    if is_async { ASYNC_ITERATOR } else { ITERATOR }
}

/// What stands for the call of a method that using the value of `expression` implies. No node of
/// the source has it.
pub fn implied_call(expression: &Expression<'_>) -> NodeId {
    implied_call_at(expression.node_id())
}

/// The same for the node of the expression.
pub fn implied_call_at(expression: NodeId) -> NodeId {
    NodeId::from_usize(u32::MAX as usize - 1 - expression.index())
}

/// Whether `name(iterable)` or `object.name(iterable)` only goes through its first argument.
fn takes_iterable(object: Option<&str>, name: &str) -> bool {
    match object {
        None => matches!(name, "Map" | "Set"),
        Some("Array") => name == "from",
        Some("Object") => name == "fromEntries",
        Some("Promise") => matches!(name, "all" | "allSettled" | "any" | "race"),
        _ => false,
    }
}

impl<'a> Walker<'_, '_, 'a> {
    /// The methods of candidates that going through the value of `it` can call.
    pub(super) fn iterator_methods<'e>(
        &self,
        it: &'e Expression<'a>,
        is_async: bool,
    ) -> Option<(Property<'e, 'a>, Vec<Target<'a>>)> {
        let name = symbol_name(is_async);
        let property = Property {
            object: it,
            key: Key::Public(name),
        };
        let targets = self.targets(property, &[])?;
        let has_parameters = targets.iter().any(|target| {
            let direct = self.direct(self.place(target.owner, target.function));
            direct.map_or(0, Direct::count) > 0
        });
        (!has_parameters).then_some((property, targets))
    }

    /// Goes through an expression whose value something iterates over, and nothing else.
    pub(super) fn visit_iterable(&mut self, it: &Expression<'a>, is_async: bool) {
        let Some((property, targets)) = self.iterator_methods(it, is_async) else {
            self.visit_expression(it);
            return;
        };
        self.walk_method_call((implied_call(it), false), property, &[], &targets);
        if self.is_checking {
            // The iterator is used as an object.
            for target in &targets {
                let result = Slot::Result(self.place(target.owner, target.function));
                self.hand_out(self.slot(result));
            }
        }
    }

    /// The methods of candidates that converting the value of `it` to a primitive one can call.
    /// `is_text` is whether that prefers `toString()`.
    fn primitive_methods<'e>(
        &self,
        it: &'e Expression<'a>,
        is_text: bool,
    ) -> Option<(Property<'e, 'a>, Vec<Target<'a>>)> {
        let (key, targets) = self.primitive_methods_in(self.ty(it).only()?, is_text)?;
        Some((Property { object: it, key }, targets))
    }

    /// The same for instances of `class`.
    fn primitive_methods_in(
        &self,
        class: usize,
        is_text: bool,
    ) -> Option<(Key<'static>, Vec<Target<'a>>)> {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        candidates.get(class)?;
        let has = |name| {
            let mut below = families.below(class);
            below.any(|class| {
                let mut line = families.line(class);
                let key = Key::Public(name);
                line.any(|it| {
                    let it = &candidates[it];
                    it.has_code(key) || it.field(key).is_some()
                })
            })
        };
        // An object calls that itself.
        if has(TO_PRIMITIVE) {
            return None;
        }
        let name = if !is_text && has("valueOf") {
            "valueOf"
        } else {
            "toString"
        };
        let key = Key::Public(name);
        let targets = self.targets_in(class, key, &[])?;
        // Each class that has instances has one.
        let has_all = families.below(class).all(|it| {
            !self.constructed.contains(&it) || families.method(candidates, it, key).is_some()
        });
        let is_known = has_all
            && targets.iter().all(|target| {
                let direct = self.direct(self.place(target.owner, target.function));
                direct.map_or(0, Direct::count) == 0
            });
        is_known.then_some((key, targets))
    }

    /// The methods that `list.join()` calls for the text of its elements, if those are instances.
    pub(super) fn element_texts(&self, list: usize) -> Option<Vec<Target<'a>>> {
        let class = self.slot(Slot::Element(list)).only()?;
        let (_, targets) = self.primitive_methods_in(class, true)?;
        Some(targets)
    }

    /// Goes through these calls. `join` is the node of the call of that.
    pub(super) fn walk_texts(&mut self, join: NodeId, list: usize, targets: &[Target<'a>]) {
        let call = implied_call_at(join);
        for target in targets {
            let place = self.place(target.owner, target.function);
            self.note_called(target);
            self.note_generator(call, place);
            self.note_call(call, place);
        }
        if self.is_checking {
            if targets.len() != 1 {
                self.note_dispatch(call, targets);
            }
            self.check_primitive(self.slot(Slot::Element(list)), targets);
        }
    }

    /// Checks that methods for the primitive value of something of type `ty` give one.
    fn check_primitive(&mut self, ty: Ty, targets: &[Target<'a>]) {
        for target in targets {
            let result = self.slot(Slot::Result(self.place(target.owner, target.function)));
            // Nothing if it always throws.
            if result != Ty::default() && result.primitive().is_none() {
                // If it is an object, that isn't what the conversion gives.
                self.drop_class(ty.class);
                self.drop_class(result.class);
            }
        }
    }

    /// Goes through an expression whose value something converts to a primitive one, and nothing
    /// else.
    pub(super) fn visit_primitive(&mut self, it: &Expression<'a>, is_text: bool) {
        let Some((property, targets)) = self.primitive_methods(it, is_text) else {
            self.visit_expression(it);
            return;
        };
        self.walk_method_call((implied_call(it), false), property, &[], &targets);
        if self.is_checking {
            self.check_primitive(self.ty(it), &targets);
        }
    }

    /// The type of `String(value)` and the like.
    pub(super) fn ty_of_global_call(&self, it: &CallExpression<'a>) -> Option<Ty> {
        if self.is_bigint_call(it) {
            return Some(Ty::BIGINT);
        }
        let Expression::Identifier(callee) = &it.callee else {
            return None;
        };
        if self.context.changes.globals || it.optional || self.symbol(callee).is_some() {
            return None;
        }
        match callee.name.as_str() {
            "String" => Some(Ty::STRING),
            "Number" | "parseFloat" | "parseInt" => Some(Ty::NUMBER),
            "isNaN" | "isFinite" | "Boolean" => Some(Ty::BOOLEAN),
            _ => None,
        }
    }

    /// The type of what a method of a String returns, if the arguments are what it takes.
    pub(super) fn ty_of_text_call(&self, it: &CallExpression<'a>) -> Option<Ty> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        if self.context.changes.strings || it.optional || member.optional {
            return None;
        }
        if self.ty(&member.object).primitive() != Some(Primitive::String) {
            return None;
        }
        let pattern = it.arguments.first().and_then(Argument::as_expression);
        if matches!(member.property.name.as_str(), "replace" | "replaceAll")
            && matches!(pattern, Some(Expression::RegExpLiteral(_)))
            && !self.context.changes.patterns
        {
            return Some(Ty::STRING);
        }
        let method = StringMethod::named(&member.property.name)?;
        let is_unknown = |it: &Argument<'a>| {
            let argument = it.as_expression();
            argument.is_some_and(|it| self.ty(it) == Ty::default())
        };
        if it.arguments.iter().any(is_unknown) {
            return Some(Ty::default());
        }
        let arguments = it.arguments.iter().map(|it| {
            let ty = it.as_expression().map(|it| self.ty(it));
            match ty.filter(|it| !it.undefined)?.primitive()? {
                Primitive::Number => Some(Type::Number),
                Primitive::Boolean => Some(Type::Boolean),
                Primitive::String => Some(Type::String),
            }
        });
        let arguments: Vec<Type> = arguments.collect::<Option<_>>()?;
        if !method.accepts(&arguments) {
            return None;
        }
        match method.returns(&arguments) {
            Type::String => Some(Ty::STRING),
            Type::Number => Some(Ty::NUMBER),
            Type::Boolean => Some(Ty::BOOLEAN),
            Type::OptionalNumber => Some(Ty::NUMBER.join(Ty::UNDEFINED)),
            _ => None,
        }
    }

    /// Whether this is `BigInt(value)`, `BigInt.asIntN(bits, value)` or `BigInt.asUintN(bits, value)`.
    fn is_bigint_call(&self, it: &CallExpression<'a>) -> bool {
        let callee = match &it.callee {
            Expression::StaticMemberExpression(member)
                if matches!(member.property.name.as_str(), "asIntN" | "asUintN")
                    && !member.optional =>
            {
                &member.object
            }
            callee => callee,
        };
        !self.context.changes.bigints
            && !it.optional
            && matches!(callee, Expression::Identifier(id)
                if id.name == "BigInt" && self.symbol(id).is_none())
    }

    /// Goes through `String(value)`, `Number(value)` or `Boolean(value)`. Returns whether it is one.
    pub(super) fn walk_text_call(&mut self, it: &CallExpression<'a>) -> bool {
        let (Expression::Identifier(callee), [argument]) = (&it.callee, &it.arguments[..]) else {
            return false;
        };
        let is_known = !self.context.changes.globals
            && !it.optional
            && matches!(callee.name.as_str(), "String" | "Number" | "Boolean")
            && self.symbol(callee).is_none();
        let Some(argument) = argument.as_expression().filter(|_| is_known) else {
            return false;
        };
        if callee.name == "Boolean" {
            self.walk_negated(argument);
        } else {
            self.visit_primitive(argument, callee.name == "String");
        }
        true
    }

    /// The same for the first argument of a global function that only iterates over that.
    fn visit_iterable_argument(&mut self, arguments: &[Argument<'a>]) {
        for (index, argument) in arguments.iter().enumerate() {
            match argument.as_expression() {
                Some(argument) if index == 0 => self.visit_iterable(argument, false),
                _ => self.visit_argument(argument),
            }
        }
    }

    /// Goes through a call of such a function. Returns whether it is one.
    pub(super) fn walk_iterating_call(&mut self, it: &CallExpression<'a>) -> bool {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return false;
        };
        let Expression::Identifier(object) = &member.object else {
            return false;
        };
        let is_known = !self.context.changes.globals
            && self.symbol(object).is_none()
            && takes_iterable(Some(&object.name), &member.property.name);
        if is_known {
            self.visit_iterable_argument(&it.arguments);
        }
        is_known
    }

    /// The same for `new Map(iterable)` and `new Set(iterable)`.
    pub(super) fn walk_iterating_new(&mut self, it: &NewExpression<'a>) -> bool {
        let Expression::Identifier(callee) = &it.callee else {
            return false;
        };
        let changes = self.context.changes;
        let is_known = !changes.globals
            && !changes.collections
            && self.symbol(callee).is_none()
            && takes_iterable(None, &callee.name);
        if is_known {
            self.visit_iterable_argument(&it.arguments);
        }
        is_known
    }
}
