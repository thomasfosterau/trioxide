//! The built-in objects (ECMA-262 §19-28), one module per section.

pub(crate) mod array;
pub(crate) mod async_iterator;
mod bigint;
mod boolean;
mod errors;
mod function;
mod global;
pub(crate) mod iterator;
mod math;
mod number;
mod object;
mod promise;
mod reflect;
pub(crate) mod string;
mod symbol;

pub(crate) use self::symbol::symbol_for;

use std::rc::Rc;

use rustc_hash::FxHashMap;

use crate::{
    BigInt, Binding, Call, Completion, JsString, Object, PropertyKey, Symbol, Value,
    array::Array,
    coroutine::{AsyncGenerator, Suspended},
    error,
    function::{BoundFunction, Function, get_prototype_from_constructor},
    promise::Promise,
    proxy::Proxy,
    realm::Intrinsics,
};

/// An object's internal slots, which also say what kind of object it is.
#[derive(Debug)]
pub(crate) enum Slots {
    Ordinary,
    Arguments,
    Array(Array),
    AsyncGenerator(AsyncGenerator),
    BigInt(Rc<BigInt>),
    Boolean(bool),
    BoundFunction(BoundFunction),
    Error,
    Function(Function),
    Generator(Suspended),
    Iterator(iterator::BuiltinIterator),
    /// A module namespace's exports.
    Namespace(FxHashMap<PropertyKey, Binding>),
    Number(f64),
    Promise(Promise),
    Proxy(Proxy),
    String(JsString),
    Symbol(Symbol),
}

/// Sets up every built-in object of a realm.
pub(crate) fn set_up(realm: &Intrinsics) {
    object::set_up(realm);
    function::set_up(realm);
    errors::set_up(realm);
    symbol::set_up(realm);
    boolean::set_up(realm);
    number::set_up(realm);
    bigint::set_up(realm);
    math::set_up(realm);
    string::set_up(realm);
    iterator::set_up(realm);
    async_iterator::set_up(realm);
    array::set_up(realm);
    promise::set_up(realm);
    reflect::set_up(realm);
    global::set_up(realm);
    crate::host::set_up(realm);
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
