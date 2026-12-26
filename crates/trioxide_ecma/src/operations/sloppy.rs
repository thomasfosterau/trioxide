//! What sloppy mode does otherwise than strict code: what fails there doesn't throw.

use super::{
    Operand, assign_script_variable, is_script_variable, object::put_value as put_strictly,
};
use crate::{
    Attributes, Completion, Object, Property, PropertyKey, PropertyValue, Run, Site, Value,
    environment::Binding, name, object::create_arguments_object, realm::intrinsics, site::put_all,
    to_object,
};

/// The `this` of a sloppy function (`OrdinaryCallBindThis`): always an object.
pub fn this_value(this: &Value) -> Value {
    match this {
        Value::Object(_) => this.clone(),
        Value::Undefined | Value::Null => (&intrinsics().global).into(),
        primitive => to_object(primitive).map_or(Value::Undefined, Value::Object),
    }
}

/// `value.key = new`.
pub fn put_value(value: &Value, key: &PropertyKey, new: Value) -> Completion<()> {
    match value {
        Value::Object(object) => object.set(key, new, value).map(drop),
        Value::Undefined | Value::Null => put_strictly(value, key, new),
        primitive => to_object(primitive)?.set(key, new, value).map(drop),
    }
}

/// [`put_value`] of a property with a fixed name.
pub fn put_value_at(value: &Value, site: &'static Site, new: Value) -> Completion<()> {
    let new = match value {
        Value::Object(object) => match object.set_at(site, new, value) {
            Ok(result) => return result,
            Err(new) => new,
        },
        _ => new,
    };
    put_value(value, &site.key, new)
}

/// [`put_value_at`] of several properties in a row.
pub fn put_values_at<const N: usize>(
    value: &Value,
    run: &'static Run<N>,
    new: [Value; N],
) -> Completion<()> {
    put_all(value, run, new, put_value_at)
}

/// [`put_value_at`] of a Number.
pub fn put_number_at(value: &Value, site: &'static Site, new: f64) -> Completion<()> {
    if let Value::Object(object) = value
        && object.set_number_at(site, new)
    {
        return Ok(());
    }
    put_value_at(value, site, new.into())
}

/// `value[property] = new`.
pub fn put_element(value: &Value, property: impl Operand, new: Value) -> Completion<()> {
    if value.is_nullish() {
        return super::put_element(value, property, new);
    }
    match super::object::replace_element(value, property, new) {
        Ok(()) => Ok(()),
        Err(new) => {
            if let (Value::Object(object), Some(text)) = (value, property.text())
                && object.has_shape()
                && let Some(sites) = name::sites_of(text)
            {
                return put_value_at(value, &sites.set, new);
            }
            property.with_key(|key| put_value(value, key, new))
        }
    }
}

/// [`put_element`] with Numbers.
#[inline]
pub fn put_number_element(value: &Value, index: f64, new: f64) -> Completion<()> {
    if super::object::set_number_element(value, index, new) {
        return Ok(());
    }
    put_element(value, index, Value::number(new))
}

/// `super.key = value`.
pub fn put_super(base: &Value, key: &PropertyKey, value: Value, this: &Value) -> Completion<()> {
    match base {
        Value::Object(object) => object.set(key, value, this).map(drop),
        _ => put_value(base, key, value),
    }
}

/// Assigns a global variable the program doesn't declare, which makes one if there is none.
pub fn put_global(key: &PropertyKey, value: Value) -> Completion<()> {
    let value = match assign_script_variable(key, value) {
        Ok(done) => return done,
        Err(value) => value,
    };
    let global = &intrinsics().global;
    global.set(key, value, &global.into()).map(drop)
}

/// `delete value.key`.
pub fn delete_property(value: &Value, key: &PropertyKey) -> Completion<bool> {
    if value.is_nullish() {
        return super::delete_property(value, key);
    }
    to_object(value)?.delete(key)
}

/// `delete name`, where the program doesn't declare `name`.
pub fn delete_global(key: &PropertyKey) -> Completion<bool> {
    if is_script_variable(key) {
        return Ok(false);
    }
    intrinsics().global.delete(key)
}

/// `CreateMappedArgumentsObject`: `arguments` in sloppy code. `parameters` are the bindings that
/// change with it. Those that nothing changes may be left out.
pub fn create_mapped_arguments_object(
    function: &Object,
    arguments: &[Value],
    parameters: &[Option<&Binding>],
) -> Object {
    let mapped = parameters.iter().take(arguments.len());
    let mapped: Vec<_> = mapped.map(|it| it.cloned()).collect();
    let object = create_arguments_object(arguments, mapped);
    object.store(
        &crate::key!("callee"),
        Property {
            value: PropertyValue::Data(function.into()),
            attributes: Attributes::HIDDEN,
        },
    );
    object
}
