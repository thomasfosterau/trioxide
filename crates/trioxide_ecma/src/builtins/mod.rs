//! The built-in objects (ECMA-262 §19-28), one module per section.

pub(crate) mod iterator;
mod symbol;

pub(crate) use self::symbol::symbol_for;

use std::rc::Rc;

use rustc_hash::FxHashMap;

use crate::{
    BigInt, Binding, Call, Completion, JsString, Object, PropertyKey, Symbol, Value,
    array::Array,
    error,
    function::{BoundFunction, Function, get_prototype_from_constructor},
    proxy::Proxy,
    realm::Intrinsics,
};

/// An object's internal slots, which also say what kind of object it is.
#[derive(Debug)]
pub(crate) enum Slots {
    Ordinary,
    Arguments,
    Array(Array),
    BigInt(Rc<BigInt>),
    Boolean(bool),
    BoundFunction(BoundFunction),
    Error,
    Function(Function),
    Iterator(iterator::BuiltinIterator),
    /// A module namespace's exports.
    Namespace(FxHashMap<PropertyKey, Binding>),
    Number(f64),
    Proxy(Proxy),
    String(JsString),
    Symbol(Symbol),
}

/// Sets up every built-in object of a realm.
pub(crate) fn set_up(realm: &Intrinsics) {
    symbol::set_up(realm);
    iterator::set_up(realm);
}

/// `OrdinaryCreateFromConstructor`, for a constructor that needs `new`.
fn create_from_constructor(
    call: &Call<'_>,
    name: &str,
    default: &Object,
    slots: Slots,
) -> Completion<Object> {
    let Some(new_target) = call.new_target else {
        return Err(error::type_error(&format!(
            "Constructor {name} requires 'new'"
        )));
    };
    let prototype = get_prototype_from_constructor(new_target, default)?;
    Ok(Object::with_slots(Some(prototype), slots))
}

/// The error for a method called on something else.
fn incompatible_receiver(method: &str, value: &Value) -> crate::Throw {
    error::type_error(&format!(
        "Method {method} called on incompatible receiver {}",
        error::describe(value)
    ))
}

/// The callback argument of an iteration method.
fn callback(call: &Call<'_>, index: usize) -> Completion {
    let callback = call.argument(index);
    if callback.as_callable().is_none() {
        return Err(error::type_error(&format!(
            "{} is not a function",
            error::describe(&callback)
        )));
    }
    Ok(callback)
}
