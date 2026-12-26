//! Names that are looked up in the objects of `with` statements: Object Environment Records
//! (ECMA-262 §9.1.1.2).

use super::{object::not_defined, sloppy};
use crate::{
    Completion, Object, PropertyKey, Symbol, Value, is_strictly_equal, put_value,
    realm::intrinsics, to_boolean,
};

/// `ResolveBinding`: the first of `objects`, innermost first, that has a name.
pub fn find_binding(objects: &[&Value], key: &PropertyKey) -> Completion<Option<Value>> {
    for value in objects {
        if let Value::Object(object) = value
            && has_binding(object, key)?
        {
            return Ok(Some((*value).clone()));
        }
    }
    Ok(None)
}

/// `WithBaseObject`: `this` for a function found in `object`, which is one of `objects` if it is of
/// a `with`, and otherwise has what `eval` declared.
pub fn with_base_object(object: Value, objects: &[&Value]) -> Value {
    if objects.iter().any(|it| is_strictly_equal(*it, &object)) {
        object
    } else {
        Value::Undefined
    }
}

/// `HasBinding`: whether an object has a name that its `Symbol.unscopables` doesn't exclude.
fn has_binding(object: &Object, key: &PropertyKey) -> Completion<bool> {
    if !object.has_property(key)? {
        return Ok(false);
    }
    let unscopables = PropertyKey::Symbol(Symbol::unscopables());
    let Value::Object(unscopables) = object.get(&unscopables, &object.into())? else {
        return Ok(true);
    };
    Ok(!to_boolean(&unscopables.get(key, &(&unscopables).into())?))
}

/// `GetBindingValue`: the value of a name that [`find_binding`] found in `object`, which may have
/// lost it since.
pub fn get_binding_value(object: &Value, key: &PropertyKey, is_strict: bool) -> Completion {
    let Value::Object(of) = object else {
        return Ok(Value::Undefined);
    };
    if of.has_property(key)? {
        return of.get(key, object);
    }
    if is_strict {
        return Err(not_defined(key));
    }
    Ok(Value::Undefined)
}

/// `SetMutableBinding`: assigns a name that [`find_binding`] found in `object`.
pub fn set_mutable_binding(
    object: &Value,
    key: &PropertyKey,
    value: Value,
    is_strict: bool,
) -> Completion<()> {
    let Value::Object(of) = object else {
        return Ok(());
    };
    let still_exists = of.has_property(key)?;
    if !is_strict {
        return sloppy::put_value(object, key, value);
    }
    if !still_exists {
        return Err(not_defined(key));
    }
    put_value(object, key, value)
}

/// The value of a global variable, or `undefined` if there is none.
pub fn global_or_undefined(key: &PropertyKey) -> Completion {
    let global = &intrinsics().global;
    global.get(key, &global.into())
}
