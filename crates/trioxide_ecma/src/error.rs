//! Throwing the built-in errors.

use crate::{Attributes, Object, Throw, Value, builtins::Slots, key, realm::intrinsics};

/// A new error object with a message.
pub(crate) fn create(prototype: &Object, message: &str) -> Object {
    let error = Object::with_slots(Some(prototype.clone()), Slots::Error);
    install_stack(&error, &header(prototype, message));
    error.define(key!("message"), message.into(), Attributes::HIDDEN);
    error
}

fn header(prototype: &Object, message: &str) -> String {
    let name = prototype
        .get(&key!("name"), &prototype.into())
        .and_then(|name| crate::to_string(&name))
        .map(|name| name.to_string())
        .unwrap_or_default();
    join(&name, message)
}

/// Defines the non-standard `stack`. There are no positions to report.
pub(crate) fn install_stack(error: &Object, header: &str) {
    error.define(
        key!("stack"),
        stack(header).into(),
        Attributes::HIDDEN,
    );
}

fn stack(header: &str) -> String {
    format!("{header}\n    at <anonymous>")
}

/// The `stack` of an error with this name and message.
pub(crate) fn error_stack(name: &str, message: &str) -> String {
    stack(&join(name, message))
}

fn join(name: &str, message: &str) -> String {
    match (name.is_empty(), message.is_empty()) {
        (_, true) => name.into(),
        (true, false) => message.into(),
        (false, false) => format!("{name}: {message}"),
    }
}

pub(crate) fn header_of(error: &Object, message: &str) -> String {
    header(error, message)
}

/// Throws an `Error`.
#[cold]
pub(crate) fn error(message: &str) -> Throw {
    Throw::new(create(&intrinsics().error_prototype, message).into())
}

/// Gives an error the `code` that Node's have.
pub(crate) fn with_code(error: Throw, code: &str) -> Throw {
    if let Value::Object(object) = error.value() {
        object.define("code", code.into(), Attributes::ALL);
    }
    error
}

/// Throws a `TypeError`.
#[cold]
pub fn type_error(message: &str) -> Throw {
    Throw::new(create(&intrinsics().type_error_prototype, message).into())
}

/// Throws a `RangeError`.
#[cold]
pub fn range_error(message: &str) -> Throw {
    Throw::new(create(&intrinsics().range_error_prototype, message).into())
}

/// Throws a `ReferenceError`.
#[cold]
pub fn reference_error(message: &str) -> Throw {
    Throw::new(create(&intrinsics().reference_error_prototype, message).into())
}

/// Throws a `SyntaxError`.
#[cold]
pub fn syntax_error(message: &str) -> Throw {
    Throw::new(create(&intrinsics().syntax_error_prototype, message).into())
}

/// A value as error messages show it.
pub(crate) fn describe(value: &Value) -> String {
    match value {
        Value::String(text) => format!("\"{text}\""),
        Value::Object(object) if object.is_callable() => {
            crate::function::function_to_string(object).to_string()
        }
        Value::Object(object) => describe_object(object),
        Value::Symbol(symbol) => symbol.descriptive_string(),
        Value::BigInt(value) => value.to_string(),
        _ => crate::to_string(value)
            .map(|text| text.to_string())
            .unwrap_or_default(),
    }
}

/// An object as `#<Constructor>`.
pub(crate) fn describe_object(object: &Object) -> String {
    if object.as_array().is_some() {
        return "[object Array]".into();
    }
    let name = crate::inspect::constructor_name(object).unwrap_or_else(|| "Object".into());
    format!("#<{name}>")
}
