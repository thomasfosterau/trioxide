//! Throwing the built-in errors.

use std::cell::RefCell;

use crate::{
    Attributes, Completion, JsString, Object, PropertyValue, Throw, Value, builtins::Slots, key,
    realm::intrinsics,
};

/// A new error object with a message.
pub(crate) fn create(prototype: &Object, message: &str) -> Object {
    let error = without_message(prototype.clone());
    error.define(key!("message"), message.into(), Attributes::HIDDEN);
    error
}

/// A new error object without a message of its own.
pub(crate) fn without_message(prototype: Object) -> Object {
    Object::with_slots(Some(prototype), Slots::Error(RefCell::default()))
}

/// Has `Error.prototype.stack` give this for an error, and others get such a property.
pub(crate) fn set_stack(error: &Object, text: JsString) {
    match error.slots() {
        Slots::Error(own) => {
            own.replace(Some(text));
        }
        _ => error.define(key!("stack"), text.into(), Attributes::HIDDEN),
    }
}

/// What `Error.captureStackTrace` does. An error has the name and message in its `stack` that it
/// has when something first reads that.
pub(crate) fn capture_stack(object: &Object) -> Completion<()> {
    match object.slots() {
        Slots::Error(own) if object.get_own_property(&key!("stack"))?.is_none() => {
            own.replace(None);
        }
        _ => {
            let stack = current_stack(object);
            object.define(key!("stack"), stack.into(), Attributes::HIDDEN);
        }
    }
    Ok(())
}

/// What `Error.prototype.stack` gives for an object, if that is an error.
pub(crate) fn stack_of(object: &Object) -> Option<JsString> {
    match object.slots() {
        Slots::Error(own) => {
            if let Some(stack) = &*own.borrow() {
                return Some(stack.clone());
            }
            let stack = JsString::from(current_stack(object));
            own.replace(Some(stack.clone()));
            Some(stack)
        }
        Slots::Boxed(boxed) => boxed.stack(object),
        _ => None,
    }
}

/// A `stack` that starts with `header`. There are no positions to report.
pub(crate) fn stack(header: &str) -> String {
    format!("{header}\n    at <anonymous>")
}

/// The `stack` of an error with the name and message that this has now.
pub(crate) fn current_stack(error: &Object) -> String {
    stack(&header(error))
}

/// What the `stack` of an error starts with.
pub(crate) fn header(error: &Object) -> String {
    let part = |key, default: &str| match error.get(&key, &error.into()) {
        Ok(Value::Undefined) | Err(_) => default.to_owned(),
        Ok(value) => crate::to_string(&value)
            .map(|text| text.to_string())
            .unwrap_or_default(),
    };
    let (name, message) = (part(key!("name"), "Error"), part(key!("message"), ""));
    match (name.is_empty(), message.is_empty()) {
        (_, true) => name,
        (true, false) => message,
        (false, false) => format!("{name}: {message}"),
    }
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
    if matches!(object.slots(), Slots::Namespace(_)) {
        return "[object Module]".into();
    }
    // Looking for its constructor would call its traps.
    if let Slots::Proxy(proxy) = object.slots() {
        let target = proxy.target();
        return target.map_or_else(|| "[object Object]".into(), |it| describe_object(&it));
    }
    if let Slots::TypedArray(array) = object.slots() {
        return format!("[object {}]", array.element.name());
    }
    if matches!(object.slots(), Slots::Symbol(_)) {
        return "[object Symbol]".into();
    }
    if crate::builtins::regexp::literal(object).is_some() {
        return "[object RegExp]".into();
    }
    let mut current = Some(object.clone());
    while let Some(own) = current {
        if let Ok(Some(property)) = own.get_own_property(&key!("constructor")) {
            // One without a name isn't like the one that it extends.
            return match property.value {
                PropertyValue::Data(Value::Object(function)) if function.is_callable() => {
                    Some(crate::function::function_name(&function))
                }
                _ => None,
            }
            .filter(|name| !name.is_empty())
            .map_or_else(|| "[object Object]".into(), |name| format!("#<{name}>"));
        }
        current = own.get_prototype_of().ok().flatten();
    }
    "[object Object]".into()
}
