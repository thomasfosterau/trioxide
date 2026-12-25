//! Proxy exotic objects (ECMA-262 §10.5).

use std::cell::RefCell;

use crate::{
    Attributes, Completion, Object, Property, PropertyDescriptor, PropertyKey, PropertyValue,
    Throw, Value,
    builtins::Slots,
    call, create_array_from_list, create_list_from_array_like, error, get_method, get_v, key,
    object::validate_descriptor,
    same_value, to_boolean, to_property_key,
    trace::{Trace, Tracer},
};

/// A proxy's internal slots.
#[derive(Debug)]
pub(crate) struct Proxy {
    /// `[[ProxyTarget]]` and `[[ProxyHandler]]`, until it is revoked.
    state: RefCell<Option<(Object, Object)>>,
    pub(crate) callable: bool,
    pub(crate) constructor: bool,
}

impl Proxy {
    /// The target, unless the proxy is revoked.
    pub(crate) fn target(&self) -> Option<Object> {
        self.state
            .borrow()
            .as_ref()
            .map(|(target, _)| target.clone())
    }

    /// The handler, unless the proxy is revoked.
    pub(crate) fn handler(&self) -> Option<Object> {
        let state = self.state.borrow();
        state.as_ref().map(|(_, handler)| handler.clone())
    }

    pub(crate) fn revoke(&self) {
        *self.state.borrow_mut() = None;
    }

    /// The target, the handler and the handler's trap (`undefined` if it has none).
    fn trap(&self, name: &str) -> Completion<(Object, Value, Value)> {
        let Some((target, handler)) = self.state.borrow().clone() else {
            return Err(error::type_error(&format!(
                "Cannot perform '{name}' on a proxy that has been revoked"
            )));
        };
        let handler = Value::Object(handler);
        let trap = get_method(&handler, &name.into())?;
        Ok((target, handler, trap))
    }
}

impl Trace for Proxy {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        tracer.cell(&self.state);
    }
}

/// `ProxyCreate`.
pub(crate) fn proxy_create(target: &Value, handler: &Value) -> Completion<Object> {
    let (Value::Object(target), Value::Object(handler)) = (target, handler) else {
        return Err(error::type_error(
            "Cannot create proxy with a non-object as target or handler",
        ));
    };
    Ok(Object::with_slots(
        None,
        Slots::Proxy(Proxy {
            callable: target.is_callable(),
            constructor: target.is_constructor(),
            state: RefCell::new(Some((target.clone(), handler.clone()))),
        }),
    ))
}

fn invariant(trap: &str, message: &str) -> Throw {
    error::type_error(&format!("'{trap}' on proxy: {message}"))
}

pub(crate) fn get_prototype_of(proxy: &Proxy) -> Completion<Option<Object>> {
    let (target, handler, trap) = proxy.trap("getPrototypeOf")?;
    if trap.is_undefined() {
        return target.get_prototype_of();
    }
    let prototype = match call(&trap, &handler, &[(&target).into()])? {
        Value::Object(prototype) => Some(prototype),
        Value::Null => None,
        _ => {
            return Err(invariant(
                "getPrototypeOf",
                "trap returned neither object nor null",
            ));
        }
    };
    if !target.is_extensible()? && target.get_prototype_of()? != prototype {
        return Err(invariant(
            "getPrototypeOf",
            "proxy target is non-extensible but the trap did not return its actual prototype",
        ));
    }
    Ok(prototype)
}

pub(crate) fn set_prototype_of(proxy: &Proxy, prototype: Option<Object>) -> Completion<bool> {
    let (target, handler, trap) = proxy.trap("setPrototypeOf")?;
    if trap.is_undefined() {
        return target.set_prototype_of(prototype);
    }
    let value = prototype.as_ref().map_or(Value::Null, Value::from);
    if !to_boolean(&call(&trap, &handler, &[(&target).into(), value])?) {
        return Ok(false);
    }
    if !target.is_extensible()? && target.get_prototype_of()? != prototype {
        return Err(invariant(
            "setPrototypeOf",
            "trap returned truish for setting a new prototype on the non-extensible proxy target",
        ));
    }
    Ok(true)
}

pub(crate) fn is_extensible(proxy: &Proxy) -> Completion<bool> {
    let (target, handler, trap) = proxy.trap("isExtensible")?;
    if trap.is_undefined() {
        return target.is_extensible();
    }
    let result = to_boolean(&call(&trap, &handler, &[(&target).into()])?);
    if result != target.is_extensible()? {
        return Err(invariant(
            "isExtensible",
            &format!(
                "trap result does not reflect extensibility of proxy target (which is '{}')",
                !result
            ),
        ));
    }
    Ok(result)
}

pub(crate) fn prevent_extensions(proxy: &Proxy) -> Completion<bool> {
    let (target, handler, trap) = proxy.trap("preventExtensions")?;
    if trap.is_undefined() {
        return target.prevent_extensions();
    }
    let result = to_boolean(&call(&trap, &handler, &[(&target).into()])?);
    if result && target.is_extensible()? {
        return Err(invariant(
            "preventExtensions",
            "trap returned truish but the proxy target is extensible",
        ));
    }
    Ok(result)
}

pub(crate) fn get_own_property(proxy: &Proxy, key: &PropertyKey) -> Completion<Option<Property>> {
    const TRAP: &str = "getOwnPropertyDescriptor";
    let (target, handler, trap) = proxy.trap(TRAP)?;
    if trap.is_undefined() {
        return target.get_own_property(key);
    }
    let name = key.to_js_string();
    let result = call(&trap, &handler, &[(&target).into(), key.to_value()])?;
    let own = target.get_own_property(key)?;
    let result = match result {
        Value::Undefined => {
            let Some(own) = own else {
                return Ok(None);
            };
            if !own.attributes.configurable || !target.is_extensible()? {
                return Err(invariant(
                    TRAP,
                    &format!(
                        "trap returned undefined for property '{name}' which can't be missing in the proxy target"
                    ),
                ));
            }
            return Ok(None);
        }
        Value::Object(result) => result,
        _ => {
            return Err(invariant(
                TRAP,
                &format!("trap returned neither object nor undefined for property '{name}'"),
            ));
        }
    };
    let extensible = target.is_extensible()?;
    let descriptor = to_property_descriptor(&result.into())?;
    let complete = validate_descriptor(true, descriptor.clone(), None)
        .expect("a new property on an extensible object is allowed");
    let incompatible =
        validate_descriptor(extensible, (complete.clone()).into(), own.as_ref()).is_none();
    let lies = !complete.attributes.configurable
        && own.as_ref().is_none_or(|own| {
            own.attributes.configurable || !complete.attributes.writable && own.attributes.writable
        });
    if incompatible || lies {
        return Err(invariant(
            TRAP,
            &format!(
                "trap returned descriptor for property '{name}' that is incompatible with the existing property in the proxy target"
            ),
        ));
    }
    Ok(Some(complete))
}

pub(crate) fn define_own_property(
    proxy: &Proxy,
    key: &PropertyKey,
    descriptor: PropertyDescriptor,
) -> Completion<bool> {
    let (target, handler, trap) = proxy.trap("defineProperty")?;
    if trap.is_undefined() {
        return target.define_own_property(key, descriptor);
    }
    let object = from_property_descriptor(&descriptor);
    if !to_boolean(&call(
        &trap,
        &handler,
        &[(&target).into(), key.to_value(), object.into()],
    )?) {
        return Ok(false);
    }
    let own = target.get_own_property(key)?;
    let extensible = target.is_extensible()?;
    let setting_config_false = descriptor.configurable == Some(false);
    let writable = descriptor.writable;
    let allowed = match &own {
        None => extensible && !setting_config_false,
        Some(own) => {
            validate_descriptor(extensible, descriptor, Some(own)).is_some()
                && !(setting_config_false && own.attributes.configurable)
                && !(matches!(own.value, PropertyValue::Data(_))
                    && !own.attributes.configurable
                    && own.attributes.writable
                    && writable == Some(false))
        }
    };
    if !allowed {
        return Err(invariant(
            "defineProperty",
            &format!(
                "trap returned truish for adding property '{}'  that is incompatible with the existing property in the proxy target",
                key.to_js_string()
            ),
        ));
    }
    Ok(true)
}

pub(crate) fn has_property(proxy: &Proxy, key: &PropertyKey) -> Completion<bool> {
    let (target, handler, trap) = proxy.trap("has")?;
    if trap.is_undefined() {
        return target.has_property(key);
    }
    let result = to_boolean(&call(&trap, &handler, &[(&target).into(), key.to_value()])?);
    if !result
        && let Some(own) = target.get_own_property(key)?
        && (!own.attributes.configurable || !target.is_extensible()?)
    {
        return Err(invariant(
            "has",
            &format!(
                "trap returned falsish for property '{}' which exists in the proxy target as non-configurable",
                key.to_js_string()
            ),
        ));
    }
    Ok(result)
}

pub(crate) fn get(proxy: &Proxy, key: &PropertyKey, receiver: &Value) -> Completion {
    let (target, handler, trap) = proxy.trap("get")?;
    if trap.is_undefined() {
        return target.get(key, receiver);
    }
    let value = call(
        &trap,
        &handler,
        &[(&target).into(), key.to_value(), receiver.clone()],
    )?;
    if let Some(own) = target.get_own_property(key)?
        && !own.attributes.configurable
    {
        let lies = match &own.value {
            PropertyValue::Data(own_value) => {
                !own.attributes.writable && !same_value(own_value, &value)
            }
            PropertyValue::Accessor(getter, _) => getter.is_undefined() && !value.is_undefined(),
        };
        if lies {
            return Err(invariant(
                "get",
                &format!(
                    "property '{}' is a read-only and non-configurable data property on the proxy target but the proxy did not return its actual value",
                    key.to_js_string()
                ),
            ));
        }
    }
    Ok(value)
}

pub(crate) fn set(
    proxy: &Proxy,
    key: &PropertyKey,
    value: Value,
    receiver: &Value,
) -> Completion<bool> {
    let (target, handler, trap) = proxy.trap("set")?;
    if trap.is_undefined() {
        return target.set(key, value, receiver);
    }
    let arguments = [
        (&target).into(),
        key.to_value(),
        value.clone(),
        receiver.clone(),
    ];
    if !to_boolean(&call(&trap, &handler, &arguments)?) {
        return Ok(false);
    }
    if let Some(own) = target.get_own_property(key)?
        && !own.attributes.configurable
    {
        let lies = match &own.value {
            PropertyValue::Data(own_value) => {
                !own.attributes.writable && !same_value(own_value, &value)
            }
            PropertyValue::Accessor(_, setter) => setter.is_undefined(),
        };
        if lies {
            return Err(invariant(
                "set",
                &format!(
                    "trap returned truish for property '{}' which exists in the proxy target as a non-configurable and non-writable data property with a different value",
                    key.to_js_string()
                ),
            ));
        }
    }
    Ok(true)
}

pub(crate) fn delete(proxy: &Proxy, key: &PropertyKey) -> Completion<bool> {
    let (target, handler, trap) = proxy.trap("deleteProperty")?;
    if trap.is_undefined() {
        return target.delete(key);
    }
    if !to_boolean(&call(&trap, &handler, &[(&target).into(), key.to_value()])?) {
        return Ok(false);
    }
    if let Some(own) = target.get_own_property(key)?
        && (!own.attributes.configurable || !target.is_extensible()?)
    {
        return Err(invariant(
            "deleteProperty",
            &format!(
                "trap returned truish for property '{}' which is non-configurable in the proxy target",
                key.to_js_string()
            ),
        ));
    }
    Ok(true)
}

pub(crate) fn own_property_keys(proxy: &Proxy) -> Completion<Vec<PropertyKey>> {
    let (target, handler, trap) = proxy.trap("ownKeys")?;
    if trap.is_undefined() {
        return target.own_property_keys();
    }
    let result = call(&trap, &handler, &[(&target).into()])?;
    let mut keys = Vec::new();
    for key in create_list_from_array_like(&result)? {
        if !matches!(key, Value::String(_) | Value::Symbol(_)) {
            return Err(error::type_error(&format!(
                "{} is not a valid property name",
                error::describe(&key)
            )));
        }
        let key = to_property_key(&key)?;
        if keys.contains(&key) {
            return Err(invariant("ownKeys", "trap returned duplicate entries"));
        }
        keys.push(key);
    }
    let extensible = target.is_extensible()?;
    let own = target.own_property_keys()?;
    for key in &own {
        let configurable = target
            .get_own_property(key)?
            .is_none_or(|property| property.attributes.configurable);
        if (!configurable || !extensible) && !keys.contains(key) {
            return Err(invariant(
                "ownKeys",
                &format!("trap result did not include '{}'", key.to_js_string()),
            ));
        }
    }
    if !extensible && keys.len() != own.len() {
        return Err(invariant(
            "ownKeys",
            "trap returned extra keys but proxy target is non-extensible",
        ));
    }
    Ok(keys)
}

pub(crate) fn call_proxy(proxy: &Proxy, this: &Value, arguments: &[Value]) -> Completion {
    let (target, handler, trap) = proxy.trap("apply")?;
    if trap.is_undefined() {
        return target.call(this, arguments);
    }
    let list = create_array_from_list(arguments.iter().cloned());
    call(
        &trap,
        &handler,
        &[(&target).into(), this.clone(), list.into()],
    )
}

pub(crate) fn construct(
    proxy: &Proxy,
    arguments: &[Value],
    new_target: &Object,
) -> Completion<Object> {
    let (target, handler, trap) = proxy.trap("construct")?;
    if trap.is_undefined() {
        return target.construct(arguments, new_target);
    }
    let list = create_array_from_list(arguments.iter().cloned());
    match call(
        &trap,
        &handler,
        &[(&target).into(), list.into(), new_target.into()],
    )? {
        Value::Object(object) => Ok(object),
        _ => Err(error::type_error(
            "proxy [[Construct]] must return an object",
        )),
    }
}

/// `ToPropertyDescriptor`.
pub(crate) fn to_property_descriptor(value: &Value) -> Completion<PropertyDescriptor> {
    let Value::Object(object) = value else {
        return Err(error::type_error(&format!(
            "Property description must be an object: {}",
            error::describe(value)
        )));
    };
    let field = |key: PropertyKey| -> Completion<Option<Value>> {
        if object.has_property(&key)? {
            get_v(value, &key).map(Some)
        } else {
            Ok(None)
        }
    };
    let enumerable = field(key!("enumerable"))?;
    let configurable = field(key!("configurable"))?;
    let new_value = field(key!("value"))?;
    let writable = field(key!("writable"))?;
    let accessor = |value: Option<Value>, name: &str| match value {
        Some(value) if !value.is_undefined() && value.as_callable().is_none() => {
            Err(error::type_error(&format!(
                "{name} must be a function: {}",
                error::describe(&value)
            )))
        }
        value => Ok(value),
    };
    let get = accessor(field(key!("get"))?, "Getter")?;
    let set = accessor(field(key!("set"))?, "Setter")?;
    let descriptor = PropertyDescriptor {
        value: new_value,
        writable: writable.as_ref().map(to_boolean),
        get,
        set,
        enumerable: enumerable.as_ref().map(to_boolean),
        configurable: configurable.as_ref().map(to_boolean),
    };
    if descriptor.is_accessor() && descriptor.is_data() {
        return Err(error::type_error(&format!(
            "Invalid property descriptor. Cannot both specify accessors and a value or writable \
             attribute, {}",
            error::describe(value)
        )));
    }
    Ok(descriptor)
}

/// `FromPropertyDescriptor`.
pub(crate) fn from_property_descriptor(descriptor: &PropertyDescriptor) -> Object {
    let object = Object::new();
    let fields = [
        (key!("value"), descriptor.value.clone()),
        (key!("writable"), descriptor.writable.map(Value::boolean)),
        (key!("get"), descriptor.get.clone()),
        (key!("set"), descriptor.set.clone()),
        (
            key!("enumerable"),
            descriptor.enumerable.map(Value::boolean),
        ),
        (
            key!("configurable"),
            descriptor.configurable.map(Value::boolean),
        ),
    ];
    for (key, value) in fields {
        if let Some(value) = value {
            object.define(key, value, Attributes::ALL);
        }
    }
    object
}
