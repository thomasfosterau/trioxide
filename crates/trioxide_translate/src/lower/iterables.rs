//! Calls that the source only implies: of `[Symbol.iterator]()`, `toString()` and `valueOf()`.

use std::fmt::Write as _;

use oxc_ast::ast::{BinaryExpression, Expression};
use oxc_syntax::node::NodeId;

use super::{Ex, Kind, Lowerer, quote};
use crate::{
    analysis::Type,
    structs::{implied_call, symbol_name},
};

impl<'a> Lowerer<'_, 'a> {
    /// Lowers an expression whose value something iterates over, once and right away, and does
    /// nothing else with. For a struct, that is something with the iterator that its method gives.
    pub(super) fn iterable(&mut self, it: &Expression<'a>, is_async: bool) -> Ex {
        let call = implied_call(it);
        let name = symbol_name(is_async);
        let direct = &self.graph.0;
        let is_generator = if let Some(targets) = self.module.analysis.dispatches.get(&call) {
            targets
                .iter()
                .all(|(_, it)| direct[it.module].analysis.direct[&it.function].is_generator())
        } else if let Some((_, function)) = self.called(call) {
            function.is_generator()
        } else {
            return self.expression(it);
        };
        let object = self.expression(it);
        let Some(Implied { instance, value }) = self.implied(it, &object, name) else {
            return object;
        };
        let iterator = if is_generator {
            // One is its own iterator.
            value
        } else {
            let make = if is_async {
                "async_iterable_of"
            } else {
                "iterable_of"
            };
            Ex::value(format!("js::{make}({})?", value.handed().owned()))
        };
        match instance {
            // What goes through it says what is wrong with others.
            Some(instance) => or_nullish(&object, &instance, &iterator),
            None => iterator,
        }
    }

    /// Calls the `[Symbol.iterator]` of the struct that `it` gives, or its `[Symbol.asyncIterator]`,
    /// if it is one for sure.
    pub(super) fn implied_generator(&mut self, it: &Expression<'a>, is_async: bool) -> Option<Ex> {
        let analysis = &self.module.analysis;
        if analysis.dispatches.contains_key(&implied_call(it)) {
            return None;
        }
        let object = self.expression(it);
        if matches!(object.ty, Type::Instance(of) if of.is_nullable) {
            return None;
        }
        Some(self.implied(it, &object, symbol_name(is_async))?.value)
    }

    /// Lowers an expression that something needs the text of, or else a primitive value.
    pub(super) fn primitive(&mut self, it: &Expression<'a>) -> Ex {
        let object = self.expression(it);
        self.primitive_of(it, &object).unwrap_or(object)
    }

    /// The primitive value of `object`, which is that of `it`, if that is a struct.
    pub(super) fn primitive_of(&mut self, it: &Expression<'a>, object: &Ex) -> Option<Ex> {
        let Implied { instance, value } = self.implied(it, object, "")?;
        Some(match instance {
            Some(instance) => or_nullish(object, &instance, &value),
            None => value,
        })
    }

    /// Lowers a binary operator that gets primitive values of its operands, if some are structs.
    pub(super) fn binary_with_instances(&mut self, it: &BinaryExpression<'a>) -> Option<Ex> {
        let analysis = &self.module.analysis;
        let is_implied = |it: &Expression<'a>| {
            let call = implied_call(it);
            analysis.dispatches.contains_key(&call) || analysis.called(self.place, call).is_some()
        };
        if !is_implied(&it.left) && !is_implied(&it.right) {
            return None;
        }
        let left = self.expression(&it.left);
        let right = self.expression(&it.right);
        if it.right.is_literal() {
            let left = self.primitive_of(&it.left, &left).unwrap_or(left);
            return Some(self.binary_operator(it.operator, &left, &right));
        }
        // Both are evaluated before either is converted.
        let mut code = "{ ".to_owned();
        let mut hold = |this: &mut Self, name: &str, value: &Ex| {
            let name = this.temporary(name);
            let _ = write!(code, "let {name} = {}; ", value.represented_as(value.ty));
            Ex {
                ty: value.ty,
                kind: Kind::Variable(None),
                ..Ex::value(name)
            }
        };
        let left = hold(self, "left", &left);
        let right = hold(self, "right", &right);
        let left = self.primitive_of(&it.left, &left).unwrap_or(left);
        let right = self.primitive_of(&it.right, &right).unwrap_or(right);
        let result = self.binary_operator(it.operator, &left, &right);
        let _ = write!(code, "{} }}", result.represented_as(result.ty));
        Some(Ex {
            ty: result.ty,
            ..Ex::value(code)
        })
    }

    /// Calls the method that using the value of `it`, which is `object`, implies, if there is one.
    fn implied(&mut self, it: &Expression<'a>, object: &Ex, name: &str) -> Option<Implied> {
        self.implied_at(implied_call(it), object, name)
    }

    /// The text of `object`, which the call for that at `call` gives, as an `Option` in a
    /// completion. There is none for `null` and `undefined`.
    pub(super) fn text_at(&mut self, call: NodeId, object: &Ex) -> Option<String> {
        let Implied { instance, value } = self.implied_at(call, object, "")?;
        let text = Ex::concatenation(value.string_parts("to_string")).string_owned();
        Some(match instance {
            Some(instance) => format!(
                "match {} {{ {instance} => Ok(if {instance}.is_nullish() {{ None }} else {{ Some({text}) }}) }}",
                object.by_ref()
            ),
            None => format!("Ok(Some({text}))"),
        })
    }

    fn implied_at(&mut self, call: NodeId, object: &Ex, name: &str) -> Option<Implied> {
        let Type::Instance(of) = object.ty else {
            return None;
        };
        let instance = of.is_nullable.then(|| self.temporary("instance"));
        let receiver = match &instance {
            Some(instance) => format!("{instance}.reading({})?", quote(name)),
            None => object.by_ref(),
        };
        let value = if let Some(value) = self.dispatch(call, of.of, &receiver, &[], "") {
            value
        } else {
            let (place, function) = self.called(call)?;
            let path = self.item(place.0, &self.names.direct[place.0][&place.1]);
            self.called_result(call, place, function, &path, &[receiver])
        };
        Some(Implied { instance, value })
    }
}

/// The result of a call that the source only implies.
struct Implied {
    /// What the code calls the object, if that can be `null` or `undefined`.
    instance: Option<String>,
    value: Ex,
}

/// `value`, which uses `object` by the name `instance`, or `null` or `undefined` if it is that.
fn or_nullish(object: &Ex, instance: &str, value: &Ex) -> Ex {
    Ex::value(format!(
        "match {} {{ {instance} => if {instance}.is_nullish() {{ {instance}.nullish() }} else {{ {} }} }}",
        object.by_ref(),
        value.owned()
    ))
}
