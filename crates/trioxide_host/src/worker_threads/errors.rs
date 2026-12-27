//! How an error that nothing caught in a worker gets to its parent: as one of the language's own
//! classes, with all of its properties that can be cloned.

use trioxide_ecma::{self as js, Attributes, Completion, Object, PropertyKey, Value};

use crate::{
    access::get,
    common::{get as get_by_name, object},
};

const CLASSES: [&str; 7] = [
    "Error",
    "EvalError",
    "RangeError",
    "ReferenceError",
    "SyntaxError",
    "TypeError",
    "URIError",
];

/// The class of the language that an error is of.
fn class_of(error: &Object) -> Completion<Option<&'static str>> {
    let global = js::host_global();
    let mut prototypes = Vec::new();
    for name in CLASSES {
        prototypes.push(get!(&get_by_name(&global, name)?, "prototype"));
    }
    let mut object = Some(error.clone());
    while let Some(own) = object {
        let own = Value::from(own);
        let found = prototypes.iter();
        if let Some(index) = found.clone().position(|it| js::is_strictly_equal(it, &own)) {
            return Ok(Some(CLASSES[index]));
        }
        object = own.as_object().map_or(Ok(None), Object::get_prototype_of)?;
    }
    Ok(None)
}

fn clone(value: &Value) -> Option<Value> {
    js::structured_clone(value, &[], None).ok().map(|it| it.0)
}

/// Lists of its own properties, and of those of its prototypes up to the language's: a name, a
/// value and whether it is enumerable.
fn properties_of(error: &Object) -> Completion<Vec<Value>> {
    let own_value = Value::from(error);
    let last = get!(&js::host_global_at(js::site!("Object"))?, "prototype");
    let mut names: Vec<PropertyKey> = vec!["constructor".into()];
    let mut found = Vec::new();
    let mut next = Some(error.clone());
    while let Some(object) = next {
        if js::is_strictly_equal(&Value::from(&object), &last) {
            break;
        }
        for key in object.own_property_keys()? {
            if key.is_symbol() || names.contains(&key) {
                continue;
            }
            let name = key.to_value();
            let property = object.get_own_property(&key)?;
            let (Some(property), Ok(value)) = (property, js::get_v(&own_value, &key)) else {
                continue;
            };
            if value.as_callable().is_some() || matches!(value, Value::Symbol(_)) {
                continue;
            }
            let copy = if js::is_text(&name, "cause") {
                pack(&value)?
            } else {
                match clone(&value) {
                    Some(copy) => copy,
                    None => continue,
                }
            };
            let entry = [name, copy, property.attributes.enumerable.into()];
            found.push(js::create_array_from_list(entry).into());
            names.push(key);
        }
        next = object.get_prototype_of()?;
    }
    Ok(found)
}

/// What says all about an error, and can be sent.
pub(super) fn pack(error: &Value) -> Completion {
    if let Some(error) = error.as_object()
        && let Some(name) = class_of(error)?
    {
        let properties = js::create_array_from_list(properties_of(error)?);
        return Ok(object([("name", name.into()), ("properties", properties.into())]).into());
    }
    let value = match clone(error) {
        Some(value) => value,
        None => js::inspect(error).into(),
    };
    Ok(object([("value", value)]).into())
}

/// The error that [`pack`] was given.
pub(super) fn unpack(packed: &Value) -> Completion {
    if packed.is_undefined() {
        return Ok(Value::Undefined);
    }
    let name = get!(packed, "name");
    if name.is_undefined() {
        return Ok(get!(packed, "value"));
    }
    let class = js::get_v(&js::host_global(), &js::to_property_key(&name)?)?;
    let error = js::evaluate_new(&class, &[], "Error")?;
    let Some(own) = error.as_object() else {
        return Ok(error);
    };
    for entry in js::create_list_from_array_like(&get!(packed, "properties"))? {
        let [key, value, is_enumerable] = [0, 1, 2].map(|index| js::get_element_at(&entry, index));
        let (key, mut value) = (key?, value?);
        if js::is_text(&key, "cause") {
            value = unpack(&value)?;
        }
        let attributes = if js::to_boolean(&is_enumerable?) {
            Attributes::ALL
        } else {
            Attributes::HIDDEN
        };
        own.define_value(js::to_property_key(&key)?, value, attributes);
    }
    Ok(error)
}
