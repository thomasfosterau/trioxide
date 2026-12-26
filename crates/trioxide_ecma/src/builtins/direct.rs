//! Built-in functions that Rust code calls itself, where the program can't have changed them.

pub use super::object::object_names;
use super::object::{own_enumerable, own_keys, prototype_argument, to_string_method};
use crate::{
    Completion, JsString, Object, Operand, Value, create_array_from_list, key, name,
    operations::object_for, realm::intrinsics, to_object, to_string,
};

/// `Object.prototype`.
#[inline]
pub fn object_prototype() -> Value {
    intrinsics().object_prototype.clone().into()
}

/// `Object.keys(value)`.
pub fn object_keys(value: &Value) -> Completion {
    super::object::keys(value)
}

/// `Object.values(value)`.
pub fn object_values(value: &Value) -> Completion {
    own_enumerable(value, |_, value| value)
}

/// `Object.entries(value)`.
pub fn object_entries(value: &Value) -> Completion {
    own_enumerable(value, |key, value| {
        create_array_from_list([key.to_value(), value]).into()
    })
}

/// `Object.getOwnPropertyNames(value)`.
pub fn object_own_names(value: &Value) -> Completion {
    own_keys(value, false)
}

/// `Object.getOwnPropertySymbols(value)`.
pub fn object_own_symbols(value: &Value) -> Completion {
    own_keys(value, true)
}

/// `Object.getPrototypeOf(value)`.
pub fn object_prototype_of(value: &Value) -> Completion {
    let prototype = match value {
        Value::Object(object) => object.get_prototype_of()?,
        value => to_object(value)?.get_prototype_of()?,
    };
    Ok(prototype.map_or(Value::Null, Value::Object))
}

/// `Object.create(prototype)`.
pub fn object_create(prototype: &Value) -> Completion {
    Ok(Object::create(prototype_argument(prototype)?).into())
}

/// `Object.hasOwn(value, key)`.
pub fn object_has_own(value: &Value, key: impl Operand) -> Completion<bool> {
    match value {
        Value::Object(object) => has_own(object, key),
        value => has_own(&*object_for(value)?, key),
    }
}

fn has_own(object: &Object, key: impl Operand) -> Completion<bool> {
    if let Some(text) = key.text()
        && let Some(sites) = name::sites_of(text)
        && let Some(found) = object.has_own_at(&sites.get)
    {
        return Ok(found);
    }
    key.with_key(|key| object.has_own(key))
}

/// `Object.prototype.hasOwnProperty.call(value, key)`.
pub fn has_own_property(value: &Value, key: impl Operand) -> Completion<bool> {
    if !intrinsics().function_prototype.is_as_set_up() {
        let function = intrinsics()
            .object_prototype
            .read(crate::site!("hasOwnProperty"))?;
        let arguments = [value.clone(), key.with(Value::clone)];
        return Ok(crate::to_boolean(&crate::invoke(
            &function,
            &key!("call"),
            &arguments,
        )?));
    }
    if let Value::Object(object) = value {
        return has_own(object, key);
    }
    // The key comes first, as converting it can run code.
    key.with_key(|key| object_for(value)?.has_own(key))
}

/// `Object.prototype.toString.call(value)`.
pub fn object_to_string(value: &Value) -> Completion<JsString> {
    let text = if intrinsics().function_prototype.is_as_set_up() {
        to_string_method(value)?
    } else {
        let function = intrinsics()
            .object_prototype
            .read(crate::site!("toString"))?;
        crate::invoke(&function, &key!("call"), std::slice::from_ref(value))?
    };
    to_string(&text)
}
