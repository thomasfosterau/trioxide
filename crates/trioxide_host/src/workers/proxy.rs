//! What stands for the engine's objects that aren't copied.

use std::{cell::RefCell, collections::HashMap};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, FunctionKind, Object, PropertyValue, Value,
    WeakReference, WeakValues,
};
use worker::{
    js_sys::{self, Array, Reflect},
    wasm_bindgen::{JsCast as _, JsValue},
};

use super::{
    engine::{self, apply, checked, construct, invoke},
    to_engine::to_engine,
    to_program::{invoke_keys, to_header_list, to_program},
};
use crate::fetch::headers::Headers;

/// The program's objects for those of the engine's that aren't copied, each as long as the program
/// has it.
#[derive(Default)]
struct Known {
    /// A `WeakMap` of the engine's, with the key of each in `own`.
    keys: Option<JsValue>,
    own: HashMap<u32, WeakReference>,
    last: u32,
    /// How many of them there may be before those that are gone are taken out.
    limit: usize,
}

thread_local! {
    static KNOWN: RefCell<Known> = RefCell::default();
    /// The engine's objects for proxies, for streams that nothing has read from yet, and for
    /// functions.
    static HANDLES: WeakValues = WeakValues::default();
    /// The prototype of the handlers of all proxies. Each has its object of the engine's.
    static TRAPS: Value = traps();
}

/// The engine's object that one of the program's stands for.
pub(super) fn handle_of(value: &Value) -> Option<JsValue> {
    let handle = HANDLES.with(|handles| handles.get(value.as_object()?))?;
    js::host_data(&handle).cloned()
}

pub(super) fn keep_handle(own: &Object, object: &JsValue) {
    let handle = js::host_object(&Value::Null, Box::new(object.clone()));
    HANDLES.with(|handles| handles.set(own, handle.into()));
}

/// What `create` returns for one of the engine's objects, the same one as long as the program has
/// it, so that it can be compared or a key.
pub(super) fn remember(
    object: &JsValue,
    create: impl FnOnce() -> Completion<Object>,
) -> Completion {
    let keys = KNOWN.with_borrow(|known| known.keys.clone());
    let keys = match keys {
        Some(keys) => keys,
        None => engine::make("WeakMap", &[])?,
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "keys are such integers"
    )]
    let key = invoke(&keys, "get", std::slice::from_ref(object))?
        .as_f64()
        .map(|key| key as u32);
    let known = key.and_then(|key| KNOWN.with_borrow(|known| known.own.get(&key)?.get()));
    if let Some(known) = known {
        return Ok(known.into());
    }
    let own = create()?;
    let key = KNOWN.with_borrow_mut(|known| {
        if known.own.len() >= known.limit {
            known.own.retain(|_, own| own.get().is_some());
            known.limit = known.own.len() * 2 + 64;
        }
        known.last += 1;
        known.own.insert(known.last, WeakReference::new(&own));
        known.keys = Some(keys.clone());
        known.last
    });
    invoke(&keys, "set", &[object.clone(), key.into()])?;
    Ok(own.into())
}

/// A proxy for an object of the engine's.
pub(super) fn create(object: &JsValue, is_callable: bool) -> Completion {
    remember(object, || {
        // A proxy can be called if its target can.
        let target = if is_callable {
            let kind = FunctionKind::Normal;
            let captured = js::captured([], [], []);
            js::function_create(kind, &"".into(), 0, captured, |_| Ok(Value::Undefined))
        } else {
            Object::new()
        };
        let handler = TRAPS.with(|traps| js::host_object(traps, Box::new(object.clone())));
        let proxy = js::create_proxy(&target, &handler);
        keep_handle(&proxy, object);
        Ok(proxy)
    })
}

/// The engine's object that the handler of a proxy has.
fn object_of<'c>(call: &'c Call<'_>) -> Completion<&'c JsValue> {
    js::host_data(call.this).ok_or_else(|| js::type_error("Illegal invocation"))
}

/// The engine's key for the second argument of a trap.
fn key_of(call: &Call<'_>) -> Completion<JsValue> {
    to_engine(call.borrowed(1))
}

fn traps() -> Value {
    let traps = Object::new();
    traps.define_functions(&[
        ("apply", 3, |call| {
            let object = object_of(call)?;
            let this = to_engine(call.borrowed(1))?;
            pass(call.borrowed(2), |own| apply(object, &this, own))
        }),
        ("construct", 2, |call| {
            let object = object_of(call)?;
            pass(call.borrowed(1), |own| construct(object, own))
        }),
        ("get", 3, |call| {
            let key = key_of(call)?;
            // A symbol of the program's own.
            if key.is_undefined() {
                return Ok(Value::Undefined);
            }
            to_program(checked(Reflect::get(object_of(call)?, &key))?)
        }),
        ("set", 4, |call| {
            let value = to_engine(call.borrowed(2))?;
            let done = Reflect::set(object_of(call)?, &key_of(call)?, &value);
            Ok(checked(done)?.into())
        }),
        ("has", 2, |call| {
            let key = key_of(call)?;
            let has = !key.is_undefined() && checked(Reflect::has(object_of(call)?, &key))?;
            Ok(has.into())
        }),
        ("deleteProperty", 2, |call| {
            let object: &js_sys::Object = object_of(call)?.unchecked_ref();
            let done = Reflect::delete_property(object, &key_of(call)?);
            Ok(checked(done)?.into())
        }),
        ("ownKeys", 1, own_keys),
        ("getOwnPropertyDescriptor", 2, describe),
    ]);
    traps.into()
}

/// `ownKeys(target)`: also those of the target, as a function's `prototype` has to be there.
fn own_keys(call: &Call<'_>) -> Completion {
    let mut keys = Vec::new();
    for key in invoke_keys(object_of(call)?)? {
        keys.push(js::to_property_key(&to_program(key)?)?);
    }
    if let Value::Object(target) = call.borrowed(0) {
        for key in target.own_property_keys()? {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    Ok(js::create_array_from_list(keys.iter().map(js::PropertyKey::to_value)).into())
}

/// `getOwnPropertyDescriptor(target, key)`.
fn describe(call: &Call<'_>) -> Completion {
    let Value::Object(target) = call.borrowed(0) else {
        return Ok(Value::Undefined);
    };
    let own = target.get_own_property(&js::to_property_key(call.borrowed(1))?)?;
    let (value, attributes) = if let Some(own) = own {
        let value = match own.value {
            PropertyValue::Data(value) => value,
            PropertyValue::Accessor(..) => Value::Undefined,
        };
        (value, own.attributes)
    } else {
        let (object, key) = (object_of(call)?, key_of(call)?);
        let arguments = [object.clone(), key.clone()];
        if key.is_undefined()
            || !invoke(&engine::global("Object")?, "hasOwn", &arguments)?.is_truthy()
        {
            return Ok(Value::Undefined);
        }
        let value = to_program(checked(Reflect::get(object, &key))?)?;
        (value, Attributes::ALL)
    };
    Ok(crate::common::object([
        ("value", value),
        ("configurable", attributes.configurable.into()),
        ("enumerable", attributes.enumerable.into()),
        ("writable", attributes.writable.into()),
    ])
    .into())
}

/// Calls `action` with the engine's values for a list of the program's. What it did to headers shows
/// in the program's.
fn pass(arguments: &Value, action: impl FnOnce(&Array) -> Completion<JsValue>) -> Completion {
    let arguments = js::create_list_from_array_like(arguments)?;
    let own: Array = arguments
        .iter()
        .map(to_engine)
        .collect::<Completion<Vec<_>>>()?
        .into_iter()
        .collect();
    let result = action(&own)?;
    for (index, argument) in (0..).zip(&arguments) {
        if let Some(headers) = js::instance_behind::<Headers>(argument)
            && !headers.is_immutable
        {
            let after = to_header_list(&own.get(index))?;
            headers.list.replace(after);
        }
    }
    to_program(result)
}
