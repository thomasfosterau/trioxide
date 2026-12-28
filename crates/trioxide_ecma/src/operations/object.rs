//! Operations on objects (ECMA-262 §7.3).

use std::{any::Any, mem::ManuallyDrop, ops::Deref};

use super::{Operand, assign_script_variable, read_script_variable};
use crate::{
    Attributes, Completion, Object, OptionalNumber, Property, PropertyDescriptor, PropertyKey,
    PropertyValue, Site, Value, array::Elements, builtins::Slots, error, get_v_at,
    key::array_index, name, object_for, put_value_at, realm::intrinsics, site, site::symbol_site,
    to_length, to_property_key,
};

/// The object a property of a primitive is looked up on.
pub(crate) fn prototype_of_primitive(value: &Value) -> Option<&'static Object> {
    let intrinsics = intrinsics();
    Some(match value {
        Value::Boolean(_) => &intrinsics.boolean_prototype,
        Value::Number(_) => &intrinsics.number_prototype,
        Value::String(_) => &intrinsics.string_prototype,
        Value::Symbol(_) => &intrinsics.symbol_prototype,
        Value::BigInt(_) => &intrinsics.bigint_prototype,
        Value::Undefined | Value::Null | Value::Object(_) => return None,
    })
}

/// `GetV`: `value.key`.
#[inline]
pub fn get_v(value: &Value, key: &PropertyKey) -> Completion {
    match value {
        Value::Object(object) => object.get(key, value),
        _ => get_v_primitive(value, key),
    }
}

fn get_v_primitive(value: &Value, key: &PropertyKey) -> Completion {
    if let Value::String(text) = value {
        match key {
            PropertyKey::Index(index) => {
                if let Some(unit) = text.code_unit_at(*index as usize) {
                    return Ok(crate::JsString::from_unit(unit).into());
                }
            }
            _ if key.is_length() => return Ok(text.len().into()),
            _ => {}
        }
    }
    let Some(prototype) = prototype_of_primitive(value) else {
        return Err(error::type_error(&format!(
            "Cannot read properties of {} (reading '{}')",
            crate::to_string(value)?,
            key.to_js_string()
        )));
    };
    prototype.get(key, value)
}

/// `value[property]`.
#[inline]
pub fn get_element(value: &Value, property: impl Operand) -> Completion {
    match peek_element(value, property) {
        Some(element) => Ok(element.clone()),
        None => get_other_element(value, property),
    }
}

/// The same for what isn't an element of an array, or whose index is a String.
#[inline(never)]
fn get_other_element(value: &Value, property: impl Operand) -> Completion {
    if let Value::Object(object) = value
        && let Some(array) = object.as_array()
        && let Some(index) = property.number().and_then(exact_index)
        && array.lacks(index)
        && object.inherits_no_elements()
    {
        return Ok(Value::Undefined);
    }
    if let Value::String(text) = value
        && let Some(index) = property.number().and_then(exact_index)
        && let Some(unit) = text.code_unit_at(index as usize)
    {
        return Ok(crate::JsString::from_unit(unit).into());
    }
    if let Value::Object(object) = value
        && let Some(text) = property.text()
        && let Some(array) = object.as_array()
        && let Some(index) = array_index(text)
        && let Some(element) = array.peek(index)
    {
        return Ok(element.clone());
    }
    if let Value::Object(_) = value
        && let Some(sites) = name::sites_of(property)
    {
        return get_v_at(value, &sites.get);
    }
    if let Value::Object(object) = value
        && let Slots::TypedArray(array) = object.slots()
        && let Some(index) = property.number().and_then(exact_index)
        && let Some(number) = array.number(index)
    {
        return Ok(Value::number(number));
    }
    if value.is_nullish() {
        return property.with(|property| get_element_of_nothing(value, property));
    }
    property.with_key(|key| get_v(value, key))
}

/// The error for reading a property of `undefined` or `null`.
#[cold]
fn get_element_of_nothing(value: &Value, property: &Value) -> Completion {
    let name = match property {
        // The value comes first (`GetValue`), so nothing turns the object into a key.
        Value::Object(_) => {
            return Err(error::type_error(&format!(
                "Cannot read properties of {}",
                error::describe(value)
            )));
        }
        Value::Symbol(symbol) => symbol.descriptive_string(),
        _ => crate::to_string(property)?.to_string(),
    };
    get_v(value, &PropertyKey::from(name.as_str()))
}

/// The same for an index that is an integer.
#[inline]
pub fn get_element_at(value: &Value, index: i64) -> Completion {
    match peek_element_at(value, index) {
        Some(element) => Ok(element.clone()),
        None => get_other_element_at(value, index),
    }
}

#[inline(never)]
#[expect(
    clippy::cast_precision_loss,
    reason = "the compiler only has integers that Numbers can be"
)]
fn get_other_element_at(value: &Value, index: i64) -> Completion {
    if let Value::String(text) = value
        && let Ok(index) = usize::try_from(index)
        && let Some(unit) = text.code_unit_at(index)
    {
        return Ok(crate::JsString::from_unit(unit).into());
    }
    get_other_element(value, index as f64)
}

/// [`peek_element`] for an index that is an integer.
#[inline]
pub(crate) fn peek_element_at(value: &Value, index: i64) -> Option<&Value> {
    let index = u32::try_from(index).ok()?;
    value.as_object()?.as_array()?.peek(index)
}

/// An element of an array where it is stored, if it has it. Nothing may change the array while
/// the reference is used.
#[inline]
pub(crate) fn peek_element(value: &Value, property: impl Operand) -> Option<&Value> {
    let index = property.number()?;
    value.as_object()?.as_array()?.peek(exact_index(index)?)
}

/// [`get_element`] with a Number, of a value whose elements the program declares to be Numbers.
#[inline]
pub fn get_number_element(value: &Value, index: f64) -> Completion<OptionalNumber> {
    if let Value::Object(object) = value
        && let Slots::TypedArray(array) = object.slots()
        && let Some(index) = exact_index(index)
        && let Some(number) = array.number(index)
    {
        return Ok(number.into());
    }
    get_other_number_element(value, index)
}

#[inline(never)]
fn get_other_number_element(value: &Value, index: f64) -> Completion<OptionalNumber> {
    OptionalNumber::declared(&get_element(value, index)?)
}

/// [`put_element`] with Numbers.
#[inline]
pub fn put_number_element(value: &Value, index: f64, new: f64) -> Completion<()> {
    if set_number_element(value, index, new) {
        return Ok(());
    }
    put_element(value, index, Value::number(new))
}

/// Sets an element of a typed array, if it has it and it is a Number.
#[inline]
pub(super) fn set_number_element(value: &Value, index: f64, new: f64) -> bool {
    if let Value::Object(object) = value
        && let Slots::TypedArray(array) = object.slots()
        && let Some(index) = exact_index(index)
    {
        return array.set_number(index, new);
    }
    false
}

/// A Number that is an array index.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::float_cmp,
    reason = "checks that the cast is exact"
)]
#[inline]
pub(crate) fn exact_index(number: f64) -> Option<u32> {
    let index = number as u32;
    (f64::from(index) == number && index != u32::MAX).then_some(index)
}

/// `PutValue` with a property reference: `value.key = new` in strict code.
#[inline]
pub fn put_value(value: &Value, key: &PropertyKey, new: Value) -> Completion<()> {
    match value {
        Value::Object(object) => set_with_receiver(object, key, new, value),
        Value::Undefined | Value::Null => Err(error::type_error(&format!(
            "Cannot set properties of {} (setting '{}')",
            crate::to_string(value)?,
            key.to_js_string()
        ))),
        _ => {
            let prototype = prototype_of_primitive(value).expect("not nullish or an object");
            if prototype.set(key, new, value)? {
                return Ok(());
            }
            Err(error::type_error(&format!(
                "Cannot create property '{}' on {} '{}'",
                key.to_js_string(),
                match super::typeof_operator(value) {
                    Value::String(name) => name,
                    _ => crate::JsString::empty(),
                },
                error::describe(value).trim_matches('"')
            )))
        }
    }
}

/// Replaces an element of an array or a typed array, or gives the new one back if it hasn't it.
#[inline]
pub(super) fn replace_element(
    value: &Value,
    property: impl Operand,
    new: Value,
) -> Result<(), Value> {
    if let Value::Object(object) = value
        && let Some(index) = property.number().and_then(exact_index)
    {
        return match (object.slots(), &new) {
            (Slots::Array(array), _) => {
                object.will_hold(&new);
                array.replace(index, new)
            }
            (Slots::TypedArray(array), Value::Number(number))
                if array.set_number(index, number.get()) =>
            {
                Ok(())
            }
            _ => Err(new),
        };
    }
    Err(new)
}

/// `value[property] = new` in strict code.
#[inline]
pub fn put_element(value: &Value, property: impl Operand, new: Value) -> Completion<()> {
    match replace_element(value, property, new) {
        Ok(()) => Ok(()),
        Err(new) => put_other_element(value, property, new),
    }
}

/// Gives an array an element that it hasn't, if that comes down to storing it, or else gives the
/// value back.
#[inline(never)]
pub(super) fn add_element(value: &Value, property: impl Operand, new: Value) -> Result<(), Value> {
    if let Value::Object(object) = value
        && object.as_array().is_some()
        && let Some(index) = property.number().and_then(exact_index)
        && object.inherits_no_elements()
    {
        return object.store_element(index, new);
    }
    Err(new)
}

/// The same for what isn't an element of an array.
#[inline(never)]
pub(super) fn put_other_element(
    value: &Value,
    property: impl Operand,
    new: Value,
) -> Completion<()> {
    let new = match add_element(value, property, new) {
        Ok(()) => return Ok(()),
        Err(new) => new,
    };
    if let Value::Object(object) = value
        && object.has_shape()
        && let Some(sites) = name::sites_of(property)
    {
        return put_value_at(value, &sites.set, new);
    }
    if value.is_nullish() {
        let name = property.with(|property| match property {
            Value::Symbol(symbol) => Ok(symbol.clone().into()),
            Value::Object(_) => Err(error::type_error(&format!(
                "Cannot set properties of {}",
                error::describe(value)
            ))),
            _ => Ok((&crate::to_string(property)?).into()),
        })?;
        return put_value(value, &name, new);
    }
    property.with_key(|key| put_value(value, key, new))
}

fn set_with_receiver(
    object: &Object,
    key: &PropertyKey,
    value: Value,
    receiver: &Value,
) -> Completion<()> {
    if object.set(key, value, receiver)? {
        return Ok(());
    }
    Err(cannot_set(object, key)?)
}

/// Why `object.key = value` failed, as V8 words it.
fn cannot_set(object: &Object, key: &PropertyKey) -> Completion<crate::Throw> {
    let name = key.to_js_string();
    let on = error::describe_object(object);
    if let Slots::Proxy(_) = object.slots() {
        return Ok(error::type_error(&format!(
            "'set' on proxy: trap returned falsish for property '{name}'"
        )));
    }
    if let Slots::Namespace(namespace) = object.slots()
        && namespace.exports.contains_key(key)
    {
        // Looking at the property would run a deferred module.
        return Ok(error::type_error(&format!(
            "Cannot assign to read only property '{name}' of object '{on}'"
        )));
    }
    let mut holder = Some(object.clone());
    while let Some(current) = holder {
        if matches!(current.slots(), Slots::Namespace(_)) {
            break;
        }
        if let Some(property) = current.get_own_property(key)? {
            // One that can be assigned is only in the way of adding another one.
            if matches!(property.value, PropertyValue::Data(_))
                && property.attributes.writable
                && current != *object
            {
                break;
            }
            return Ok(error::type_error(&match property.value {
                PropertyValue::Accessor(..) => {
                    format!("Cannot set property {name} of {on} which has only a getter")
                }
                PropertyValue::Data(_) => {
                    format!("Cannot assign to read only property '{name}' of object '{on}'")
                }
            }));
        }
        holder = current.get_prototype_of()?;
    }
    if object.is_extensible()?
        && let Some(array) = object.as_array()
        && !array.length_writable.get()
    {
        return Ok(error::type_error(&format!(
            "Cannot assign to read only property 'length' of object '{on}'"
        )));
    }
    Ok(error::type_error(&format!(
        "Cannot add property {name}, object is not extensible"
    )))
}

/// `super.key`: a property of `base`, looked up for `this`.
pub fn get_super(base: &Value, key: &PropertyKey, this: &Value) -> Completion {
    match base {
        Value::Object(object) => object.get(key, this),
        _ => get_v(base, key),
    }
}

/// `super.key = value`.
pub fn put_super(base: &Value, key: &PropertyKey, value: Value, this: &Value) -> Completion<()> {
    match base {
        Value::Object(object) => set_with_receiver(object, key, value, this),
        _ => put_value(base, key, value),
    }
}

/// `Set` with `throw` true.
pub(crate) fn set(object: &Object, key: &PropertyKey, value: Value) -> Completion<()> {
    set_with_receiver(object, key, value, &object.into())
}

/// `delete value.key` in strict code.
pub fn delete_property(value: &Value, key: &PropertyKey) -> Completion<bool> {
    if value.is_nullish() {
        return Err(error::type_error(
            "Cannot convert undefined or null to object",
        ));
    }
    delete_property_or_throw(&*object_for(value)?, key)?;
    Ok(true)
}

/// `DeletePropertyOrThrow`.
pub(crate) fn delete_property_or_throw(object: &Object, key: &PropertyKey) -> Completion<()> {
    if object.delete(key)? {
        return Ok(());
    }
    Err(error::type_error(&format!(
        "Cannot delete property '{}' of {}",
        key.to_js_string(),
        error::describe_object(object)
    )))
}

/// `CreateDataPropertyOrThrow`.
pub fn create_data_property_or_throw(
    object: &Object,
    key: &PropertyKey,
    mut value: Value,
) -> Completion<()> {
    if object.is_ordinary_without(key) {
        object.store(key, Property::data(value, Attributes::ALL));
        return Ok(());
    }
    if let PropertyKey::Index(index) = key {
        match object.store_element(*index, value) {
            Ok(()) => return Ok(()),
            Err(unstored) => value = unstored,
        }
    }
    define_property_or_throw(
        object,
        key,
        PropertyDescriptor::data(value, Attributes::ALL),
    )
}

/// `DefinePropertyOrThrow`.
pub fn define_property_or_throw(
    object: &Object,
    key: &PropertyKey,
    descriptor: PropertyDescriptor,
) -> Completion<()> {
    if object.define_own_property(key, descriptor)? {
        return Ok(());
    }
    let name = key.to_js_string();
    Err(error::type_error(
        &if object.is_extensible()? || object.get_own_property(key)?.is_some() {
            format!("Cannot redefine property: {name}")
        } else {
            format!("Cannot define property {name}, object is not extensible")
        },
    ))
}

/// `GetMethod`.
pub(crate) fn get_method(value: &Value, key: &PropertyKey) -> Completion {
    check_method(get_v(value, key)?)
}

/// [`get_method`] of a property with a fixed name.
pub(crate) fn get_method_at(value: &Value, site: &'static Site) -> Completion {
    check_method(get_v_at(value, site)?)
}

/// What `GetMethod` makes of a property's value.
fn check_method(method: Value) -> Completion {
    if method.is_nullish() {
        return Ok(Value::Undefined);
    }
    if method.as_callable().is_none() {
        return Err(error::type_error(&format!(
            "{} is not a function",
            error::describe(&method)
        )));
    }
    Ok(method)
}

/// `IsCallable`.
#[inline]
pub fn is_callable(value: &Value) -> bool {
    value.as_callable().is_some()
}

/// `Call`.
#[inline]
pub fn call(function: &Value, this: &Value, arguments: &[Value]) -> Completion {
    match function {
        Value::Object(object) if object.is_callable() => object.call(this, arguments),
        _ => Err(error::type_error(&format!(
            "{} is not a function",
            error::describe(function)
        ))),
    }
}

/// `Invoke`.
pub(crate) fn invoke(value: &Value, key: &PropertyKey, arguments: &[Value]) -> Completion {
    let method = get_v(value, key)?;
    if method.as_callable().is_none() {
        return Err(error::type_error(&format!(
            "{}.{} is not a function",
            error::describe(value),
            key.to_js_string()
        )));
    }
    call(&method, value, arguments)
}

/// A call's function and `this` value: what evaluating the callee gives.
#[derive(Debug)]
pub struct Callee {
    /// The value to call.
    pub function: Value,
    /// Its `this` value.
    pub this: Value,
}

impl Callee {
    /// `value.key` as a callee: `value` is its `this`.
    #[inline]
    pub fn member(value: Value, site: &'static Site) -> Completion<Self> {
        Ok(Self {
            function: get_v_at(&value, site)?,
            this: value,
        })
    }

    /// `value[property]` as a callee.
    pub fn element(value: Value, property: impl Operand) -> Completion<Self> {
        Ok(Self {
            function: get_element(&value, property)?,
            this: value,
        })
    }
}

/// The function of a method call whose object stays where it is.
#[derive(Debug)]
pub struct Method<'v> {
    function: Called,
    this: &'v Value,
}

/// A value that is called, so nearly always an object: dropping one of those calls nothing unless
/// this is the last reference to it.
#[derive(Debug)]
struct Called(ManuallyDrop<Value>);

impl Called {
    #[inline]
    fn new(function: Value) -> Self {
        Self(ManuallyDrop::new(function))
    }
}

impl Deref for Called {
    type Target = Value;

    #[inline]
    fn deref(&self) -> &Value {
        &self.0
    }
}

impl Drop for Called {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: nothing uses the value after this.
        match unsafe { ManuallyDrop::take(&mut self.0) } {
            Value::Object(object) => drop(object),
            other => drop(crate::passing(other)),
        }
    }
}

impl<'v> Method<'v> {
    /// One that was found already.
    #[inline]
    pub fn of(function: Value, this: &'v Value) -> Self {
        Self {
            function: Called::new(function),
            this,
        }
    }

    /// The `this` value.
    #[inline]
    pub(crate) fn this(&self) -> &'v Value {
        self.this
    }

    /// `value.key`.
    #[inline]
    pub fn member(value: &'v Value, site: &'static Site) -> Completion<Self> {
        Ok(Self {
            function: Called::new(site::get_called_at(value, site)?),
            this: value,
        })
    }

    /// `value[property]`.
    #[inline]
    pub fn element(value: &'v Value, property: impl Operand) -> Completion<Self> {
        Ok(Self {
            function: Called::new(get_element(value, property)?),
            this: value,
        })
    }

    /// `EvaluateCall`, as [`evaluate_call`].
    #[inline]
    pub fn call(&self, arguments: &[Value], source: &str) -> Completion {
        match &*self.function {
            Value::Object(object) => object.evaluate_call(self.this, arguments, source),
            _ => Err(not_a_function(source)),
        }
    }

    /// The same for a method named `call`: the language's own only passes its arguments on.
    pub fn call_as(&self, arguments: &[Value], source: &str) -> Completion {
        if !crate::builtins::is_call(&self.function) {
            return self.call(arguments, source);
        }
        let Some(function) = self.this.as_callable() else {
            return Err(not_a_function(source));
        };
        match arguments {
            [this, arguments @ ..] => function.call(this, arguments),
            [] => function.call(&Value::Undefined, arguments),
        }
    }

    /// Calls it as `apply` with `arguments`, for which `object` makes the object if anything
    /// but the language's own `apply` needs it.
    pub fn apply(
        &self,
        this: &Value,
        arguments: &[Value],
        object: impl FnOnce() -> Object,
        source: &str,
    ) -> Completion {
        if let Value::Object(function) = self.this
            && crate::builtins::is_apply(&self.function)
            && function.is_callable()
        {
            return function.call(this, arguments);
        }
        self.call(&[this.clone(), object().into()], source)
    }
}

/// `value.key(…)`, where nothing could notice that the arguments are there before the method is
/// looked up: [`Method::member`] and [`Method::call`] in one. `source` is the callee's source text,
/// in one pointer because a call can pass no more in registers.
#[inline(never)]
pub fn call_method(
    value: &Value,
    site: &'static Site,
    arguments: &[Value],
    source: &&str,
) -> Completion {
    match value {
        Value::Object(object) => {
            if let Some(method) = object
                .known_method(site)
                .or_else(|| object.own_method(site))
            {
                // The call may replace the method.
                let method = method.clone();
                return method.evaluate_call(value, arguments, source);
            }
        }
        Value::String(_) if !site.is_length => {
            if let Some(method) = intrinsics().string_prototype.own_method_or_inherited(site) {
                let method = method.clone();
                return method.evaluate_call(value, arguments, source);
            }
        }
        _ => {}
    }
    call_other_method(value, site, arguments, source)
}

/// The same for objects of another kind than the access expects first.
#[inline(never)]
fn call_other_method(
    value: &Value,
    site: &'static Site,
    arguments: &[Value],
    source: &&str,
) -> Completion {
    if let Value::Object(object) = value
        && let Some(method) = object.known_method_of_class(site)
    {
        let method = method.clone();
        return method.evaluate_call(value, arguments, source);
    }
    if !site.is_length
        && let Some(prototype) = prototype_of_primitive(value)
        && let Some(method) = prototype.own_method_or_inherited(site)
    {
        let method = method.clone();
        return method.evaluate_call(value, arguments, source);
    }
    Method::of(site::get_v_elsewhere(value, site)?, value).call(arguments, source)
}

/// The function of a `value.push(…)`.
#[derive(Debug)]
pub enum Push<'v> {
    /// An array whose `push` is the language's own.
    Array(&'v Object),
    /// Any other value.
    Method(Method<'v>),
}

impl<'v> Push<'v> {
    /// `value.push`, where `site` is that access.
    pub fn of(value: &'v Value, site: &'static Site) -> Completion<Self> {
        if let Value::Object(object) = value
            && object.as_array().is_some()
            && object.has_only_inherited(&intrinsics().array_prototype)
        {
            return Ok(Self::Array(object));
        }
        Method::member(value, site).map(Self::Method)
    }

    /// Calls it with one value.
    pub fn call(&self, value: Value, source: &str) -> Completion {
        match self {
            Self::Array(object) => push_value(object, value),
            Self::Method(method) => method.call(&[value], source),
        }
    }
}

/// `value.push(argument)`, where nothing could notice that the argument is there before the method
/// is looked up: [`Push::of`] and [`Push::call`] in one. `source` is as for [`call_method`].
#[inline(never)]
pub fn push(value: &Value, site: &'static Site, argument: Value, source: &&str) -> Completion {
    if let Value::Object(object) = value
        && object.as_array().is_some()
        && object.has_only_inherited(&intrinsics().array_prototype)
    {
        return push_value(object, argument);
    }
    call_method(value, site, only(&argument), source)
}

/// `value.pop()`, where `site` is the access to the method.
pub fn pop(value: &Value, site: &'static Site, source: &str) -> Completion {
    if let Value::Object(object) = value
        && let Some(array) = object.as_array()
        && object.has_only_inherited(&intrinsics().array_prototype)
        && let Some(last) = array.pop()
    {
        return Ok(last);
    }
    Method::member(value, site)?.call(&[], source)
}

#[inline]
fn push_value(object: &Object, value: Value) -> Completion {
    if let Some(array) = object.as_array()
        && array.length_writable.get()
        && let Elements::Dense(elements) = &mut *array.elements.borrow_mut()
        && let Ok(length) = u32::try_from(elements.len() + 1)
    {
        object.will_hold(&value);
        elements.push(Some(value));
        return Ok(f64::from(length).into());
    }
    crate::builtins::push(object, &[value])
}

/// `arguments[index]` in a function that has no object for `arguments`. `object` makes one, for
/// what the object would inherit.
#[inline]
pub fn argument_at(arguments: &[Value], index: f64, object: impl FnOnce() -> Object) -> Completion {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "what doesn't fit is another number then"
    )]
    let place = index as usize;
    #[expect(
        clippy::cast_precision_loss,
        clippy::float_cmp,
        reason = "only whole numbers are places, and arguments are few"
    )]
    let is_place = place as f64 == index;
    match arguments.get(place) {
        Some(argument) if is_place => Ok(argument.clone()),
        None if is_place && !has_inherited(place)? => Ok(Value::Undefined),
        _ => get_element(&object().into(), index),
    }
}

/// Whether a program gave `Object.prototype` such a property.
fn has_inherited(index: usize) -> Completion<bool> {
    let prototype = &intrinsics().object_prototype;
    let property = prototype.get_own_property(&PropertyKey::from_index(index))?;
    Ok(property.is_some())
}

/// The same for any value as the index.
#[inline]
pub fn argument_element(
    arguments: &[Value],
    index: &Value,
    object: impl FnOnce() -> Object,
) -> Completion {
    match index {
        Value::Number(index) => argument_at(arguments, index.get(), object),
        _ => get_element(&object().into(), index),
    }
}

#[cold]
pub(crate) fn not_a_function(source: &str) -> crate::Throw {
    error::type_error(&format!("{source} is not a function"))
}

/// The only argument of a call, which needn't be copied.
#[inline]
pub fn only(argument: &Value) -> &[Value] {
    std::slice::from_ref(argument)
}

/// The object of a method call whose function is known: checks that it can have properties, as
/// reading the method would. `site` is that access.
#[inline]
pub fn receiver<'v>(value: &'v Value, site: &'static Site) -> Completion<&'v Value> {
    if value.is_nullish() {
        get_v_at(value, site)?;
    }
    Ok(value)
}

/// `EvaluateCall`. `source` is the callee's source text, for the error if it isn't callable.
pub fn evaluate_call(callee: &Callee, arguments: &[Value], source: &str) -> Completion {
    match &callee.function {
        Value::Object(object) => object.evaluate_call(&callee.this, arguments, source),
        _ => Err(not_a_function(source)),
    }
}

/// `EvaluateCall` of a function that isn't a property, so its `this` is `undefined`.
pub fn call_function(function: &Value, arguments: &[Value], source: &str) -> Completion {
    match function {
        Value::Object(object) => object.evaluate_call(&Value::Undefined, arguments, source),
        _ => Err(not_a_function(source)),
    }
}

/// `EvaluateNew`.
pub fn evaluate_new(constructor: &Value, arguments: &[Value], source: &str) -> Completion {
    if let Some(made) = crate::function::make(constructor, arguments) {
        return made;
    }
    match constructor.as_constructor() {
        Some(constructor) => Ok(constructor.construct(arguments, constructor)?.into()),
        None => Err(error::type_error(&format!("{source} is not a constructor"))),
    }
}

/// `LengthOfArrayLike`.
pub(crate) fn length_of_array_like(object: &Object) -> Completion<usize> {
    if let Some(array) = object.as_array() {
        return Ok(array.length() as usize);
    }
    to_length(&object.read(site!("length"))?)
}

/// `CreateListFromArrayLike`.
pub fn create_list_from_array_like(value: &Value) -> Completion<Vec<Value>> {
    let Value::Object(object) = value else {
        return Err(error::type_error(
            "CreateListFromArrayLike called on non-object",
        ));
    };
    if let Some(elements) = object.dense_elements() {
        return Ok(elements);
    }
    (0..length_of_array_like(object)?)
        .map(|index| object.get(&PropertyKey::from_index(index), value))
        .collect()
}

/// The elements of an array that iterating it with `iterator`, its `Symbol.iterator`, gives, if
/// that runs no code of the program.
pub fn plain_elements(value: &Value, iterator: &Value) -> Option<Vec<Value>> {
    let (Value::Object(object), Value::Object(iterator)) = (value, iterator) else {
        return None;
    };
    let intrinsics = intrinsics();
    let is_plain = object.has_only_inherited(&intrinsics.array_prototype)
        && intrinsics.is_unpatched_array_iteration(iterator);
    is_plain.then(|| object.dense_elements()).flatten()
}

/// The own properties of an ordinary object, in the order of `Reflect.ownKeys`, if none is an
/// accessor.
pub fn plain_entries(value: &Value) -> Option<Vec<(PropertyKey, Value)>> {
    let Value::Object(object) = value else {
        return None;
    };
    if !object.is_ordinary() {
        return None;
    }
    let keys = object.own_property_keys().ok()?;
    keys.into_iter()
        .map(|key| match object.get_own_property(&key).ok()??.value {
            PropertyValue::Data(value) => Some((key, value)),
            PropertyValue::Accessor(..) => None,
        })
        .collect()
}

/// An object that a library made of Rust keeps `data` in, which must not refer to objects.
/// `prototype` is an object or `null`.
pub fn host_object(prototype: &Value, data: Box<dyn Any>) -> Object {
    Object::with_slots(prototype.as_object().cloned(), Slots::Host(data))
}

/// What [`host_object`] was given.
pub fn host_data<T: Any>(value: &Value) -> Option<&T> {
    match value.as_object()?.slots() {
        Slots::Host(data) => data.downcast_ref(),
        _ => None,
    }
}

/// `SpeciesConstructor`. `default` is a constructor.
pub(crate) fn species_constructor(object: &Object, default: &Object) -> Completion<Object> {
    let constructor = object.read(site!("constructor"))?;
    if constructor.is_undefined() {
        return Ok(default.clone());
    }
    if !matches!(constructor, Value::Object(_)) {
        return Err(error::type_error(
            "The .constructor property is not an object",
        ));
    }
    let species = get_v_at(&constructor, symbol_site!(species))?;
    if species.is_nullish() {
        return Ok(default.clone());
    }
    species
        .as_constructor()
        .cloned()
        .ok_or_else(|| error::type_error("object.constructor[Symbol.species] is not a constructor"))
}

/// `SetIntegrityLevel`: `frozen`, or else sealed.
pub(crate) fn set_integrity_level(object: &Object, frozen: bool) -> Completion<bool> {
    if object.restrict(frozen) {
        return Ok(true);
    }
    if !object.prevent_extensions()? {
        return Ok(false);
    }
    for key in object.own_property_keys()? {
        let Some(property) = object.get_own_property(&key)? else {
            continue;
        };
        let is_data = matches!(property.value, PropertyValue::Data(_));
        define_property_or_throw(
            object,
            &key,
            PropertyDescriptor {
                configurable: Some(false),
                writable: (frozen && is_data).then_some(false),
                ..PropertyDescriptor::default()
            },
        )?;
    }
    Ok(true)
}

/// `TestIntegrityLevel`: `frozen`, or else sealed.
pub(crate) fn test_integrity_level(object: &Object, frozen: bool) -> Completion<bool> {
    if object.is_extensible()? {
        return Ok(false);
    }
    if let Some(is_restricted) = object.is_restricted(frozen) {
        return Ok(is_restricted);
    }
    for key in object.own_property_keys()? {
        if let Some(property) = object.get_own_property(&key)?
            && (property.attributes.configurable || frozen && property.attributes.writable)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `CopyDataProperties`: spread and rest in object literals and patterns.
pub fn copy_data_properties(
    target: &Object,
    source: &Value,
    excluded: &[PropertyKey],
) -> Completion<()> {
    if source.is_nullish() {
        return Ok(());
    }
    let from = object_for(source)?;
    if target.copy_plain(&from, excluded) {
        return Ok(());
    }
    for key in from.own_property_keys()? {
        if excluded.contains(&key) {
            continue;
        }
        if let Some(Property { attributes, .. }) = from.get_own_property(&key)?
            && attributes.enumerable
        {
            let value = from.get(&key, &(&*from).into())?;
            create_data_property_or_throw(target, &key, value)?;
        }
    }
    Ok(())
}

/// The rest of an object pattern: an object with the properties of `source` not in `excluded`.
pub fn rest_object(source: &Value, excluded: &[PropertyKey]) -> Completion {
    let rest = Object::new();
    copy_data_properties(&rest, source, excluded)?;
    Ok(rest.into())
}

/// `RequireObjectCoercible`, before destructuring.
/// `name` is how the source refers to the value and `property` the first property taken, for
/// the error.
pub fn require_object_coercible(value: &Value, name: &str, property: &str) -> Completion<()> {
    if value.is_nullish() {
        let kind = crate::to_string(value)?;
        let property = if property.is_empty() {
            String::new()
        } else {
            format!("property '{property}' of ")
        };
        let name = match value {
            _ if !name.is_empty() => name,
            Value::Null => "object null",
            _ => "undefined",
        };
        return Err(error::type_error(&format!(
            "Cannot destructure {property}'{name}' as it is {kind}."
        )));
    }
    Ok(())
}

/// `key in value`.
pub fn has_property(value: &Value, key: impl Operand) -> Completion<bool> {
    let Value::Object(object) = value else {
        return Err(error::type_error(&format!(
            "Cannot use 'in' operator to search for '{}' in {}",
            key.with(|key| match key {
                Value::Symbol(symbol) => Ok(symbol.descriptive_string()),
                _ => Ok(crate::to_string(key)?.to_string()),
            })?,
            error::describe(value).trim_matches('"')
        )));
    };
    if let Some(sites) = name::sites_of(key)
        && let Some(found) = object.has_at(&sites.get)
    {
        return Ok(found);
    }
    key.with_key(|key| object.has_property(key))
}

/// Appends to an array without holes or changed attributes, as `push` would.
pub(crate) fn push_dense(object: &Object, values: &[Value]) -> bool {
    let Some(array) = object.as_array() else {
        return false;
    };
    if !array.length_writable.get() || !object.inherits_no_elements() {
        return false;
    }
    for value in values {
        object.will_hold(value);
    }
    match &mut *array.elements.borrow_mut() {
        Elements::Dense(elements) if u32::try_from(elements.len() + values.len()).is_ok() => {
            elements.extend(values.iter().cloned().map(Some));
            true
        }
        _ => false,
    }
}

/// A global variable the program doesn't declare.
pub fn get_global(key: &PropertyKey) -> Completion {
    if let Some(value) = read_script_variable(key) {
        return value;
    }
    get_global_of(&intrinsics().global, key)
}

/// [`get_global`] where the property of the global object is usually in the same place.
#[inline]
pub fn global_at(site: &'static Site) -> Completion {
    if let Some(value) = read_script_variable(&site.key) {
        return value;
    }
    let global = &intrinsics().global;
    match global.own_at(site) {
        Some(value) => Ok(value),
        None => find_global_at(global, site),
    }
}

/// As [`global_at`], for a global variable that a module of the library uses.
#[inline]
pub fn host_global_at(site: &'static Site) -> Completion {
    let global = intrinsics().host_global();
    match global.own_at(site) {
        Some(value) => Ok(value),
        None => find_global_at(global, site),
    }
}

/// Lets `site` find a global variable, and reads it.
fn find_global_at(global: &Object, site: &'static Site) -> Completion {
    global.share_keys(site);
    let Some(value) = global.get_at(site, &global.into()) else {
        return get_global_of(global, &site.key);
    };
    let value = value?;
    if value.is_undefined() && !global.has_property(&site.key)? {
        return Err(not_defined(&site.key));
    }
    Ok(value)
}

pub(super) fn not_defined(key: &PropertyKey) -> crate::Throw {
    error::reference_error(&format!("{} is not defined", key.to_js_string()))
}

fn get_global_of(global: &Object, key: &PropertyKey) -> Completion {
    if let Some(value) = global.own_value(key)? {
        return Ok(value);
    }
    if global.has_property(key)? {
        return global.get(key, &global.into());
    }
    Err(not_defined(key))
}

/// `typeof` of a global variable, which may not exist.
pub fn typeof_global(key: &PropertyKey) -> Completion {
    if let Some(value) = read_script_variable(key) {
        return Ok(super::typeof_operator(&value?));
    }
    let global = &intrinsics().global;
    Ok(super::typeof_operator(&global.get(key, &global.into())?))
}

/// Whether there is a global variable the program doesn't declare.
pub fn has_global(key: &PropertyKey) -> Completion<bool> {
    intrinsics().global.has_property(key)
}

/// Assigns a global variable the program doesn't declare. `is_found` is whether there was one
/// before its value was evaluated.
pub fn put_global(key: &PropertyKey, is_found: bool, value: Value) -> Completion<()> {
    let value = match assign_script_variable(key, value) {
        Ok(done) => return done,
        Err(value) => value,
    };
    let global = &intrinsics().global;
    if is_found && global.has_property(key)? {
        return set(global, key, value);
    }
    Err(not_defined(key))
}

/// The property key of `value[property]` where it is both read and assigned: `ToPropertyKey`
/// runs once.
pub fn element_key(value: &Value, property: Value) -> Completion {
    if matches!(property, Value::Object(_)) && !value.is_nullish() {
        return Ok(to_property_key(&property)?.to_value());
    }
    Ok(property)
}
