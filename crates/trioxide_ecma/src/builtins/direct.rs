//! Built-in functions that Rust code calls itself, where the program can't have changed them.

use super::object::{
    Tag, own_enumerable, own_keys, prototype_argument, to_string_method, with_tag,
};
pub use super::object::{count_object_names, object_from_pairs, object_names, object_pairs};
use crate::{
    Completion, JsString, Object, Operand, Site, Value, create_array_from_list, key, name,
    operations::{exact_index, object_for},
    realm::intrinsics,
    same_value, text, to_object, to_string,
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

/// `Object.is(left, right)`.
#[expect(clippy::unnecessary_wraps, reason = "called like the others")]
pub fn object_is(left: &Value, right: &Value) -> Completion<bool> {
    Ok(same_value(left, right))
}

/// `Object.hasOwn(value, key)`.
pub fn object_has_own(value: &Value, key: impl Operand) -> Completion<bool> {
    match value {
        Value::Object(object) => has_own(object, key),
        value => has_own(&*object_for(value)?, key),
    }
}

fn has_own(object: &Object, key: impl Operand) -> Completion<bool> {
    if let Some(index) = key.number()
        && let Some(index) = exact_index(index)
        && object
            .as_array()
            .is_some_and(|array| array.peek(index).is_some())
    {
        return Ok(true);
    }
    if let Some(sites) = name::sites_of(key)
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

/// `value.hasOwnProperty(key)`, where `site` is the access to the method.
pub fn call_has_own_property(
    value: &Value,
    site: &'static Site,
    key: impl Operand,
    source: &&str,
) -> Completion {
    let realm = intrinsics();
    let (prototype, arrays) = (&realm.object_prototype, &realm.array_prototype);
    if let Value::Object(object) = value
        && prototype.is_as_set_up()
        && (*object == *prototype
            || object.inherits_from(prototype) && object.has_own_at(site) == Some(false)
            || object.has_only_inherited(arrays) && arrays.inherits_from(prototype))
    {
        return Ok(has_own(object, key)?.into());
    }
    crate::call_method(value, site, &[key.with(Value::clone)], source)
}

/// `Object.prototype.toString.call(value).slice(8, -1)`, which is how programs ask what kind of
/// object they have.
pub fn object_tag(value: &Value) -> Completion<JsString> {
    if let Some(is_array) = is_plain(value) {
        return Ok(if is_array {
            text!("Array")
        } else {
            text!("Object")
        });
    }
    Ok(object_to_string(value)?.slice(Some(8.0), Some(-1.0)))
}

/// `Object.prototype.toString.call(value) === text`, where `text` is one like `[object Date]`.
pub fn is_object_of(value: &Value, text: &'static str) -> Completion<bool> {
    let name = &text["[object ".len()..text.len() - 1];
    if let Some(is_array) = is_plain(value) {
        return Ok(name == if is_array { "Array" } else { "Object" });
    }
    if intrinsics().function_prototype.is_as_set_up() {
        return with_tag(value, |tag| match tag {
            Tag::Known(known) => known == name,
            Tag::Own(tag) => tag.is(name),
        });
    }
    Ok(object_to_string(value)?.is(text))
}

/// Whether `Object.prototype.toString` finds an array rather than an ordinary object, if it is
/// one of the two and nothing changed what those inherit, so that no `Symbol.toStringTag` can say
/// something else.
fn is_plain(value: &Value) -> Option<bool> {
    let realm = intrinsics();
    let object = value.as_object()?;
    let is_array = object.as_array().is_some();
    let inherits = if is_array {
        object.inherits_from(&realm.array_prototype)
            && realm.array_prototype.is_as_set_up()
            && realm.array_prototype.inherits_from(&realm.object_prototype)
    } else {
        object.inherits_from(&realm.object_prototype) || *object == realm.object_prototype
    };
    let is_plain = inherits
        && realm.object_prototype.is_as_set_up()
        && realm.function_prototype.is_as_set_up()
        && object.is_without_symbols();
    is_plain.then_some(is_array)
}

/// `Object.prototype.toString.call(value)`.
pub fn object_to_string(value: &Value) -> Completion<JsString> {
    if let Some(is_array) = is_plain(value) {
        return Ok(if is_array {
            text!("[object Array]")
        } else {
            text!("[object Object]")
        });
    }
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
