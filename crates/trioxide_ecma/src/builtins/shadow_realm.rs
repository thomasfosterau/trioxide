//! `ShadowRealm` (a proposal): code in a realm of its own, which only shares
//! primitive values and functions that are wrapped with the realm that made it.
//!
//! Its realm has the globals of the program's environment. `importValue` gives what the program's own
//! instance of a module exports, since compiled modules have only one.

use crate::{
    Attributes, Call, Completion, JsString, Object, PropertyKey, PropertyValue, Realm, Throw,
    Value, async_function_start,
    builtins::{Slots, create_from_constructor, function::length_and_name, incompatible_receiver},
    error,
    function::{closure, function_realm},
    interpret::{check_eval, evaluate_string},
    key,
    module::import_registered,
    realm::Intrinsics,
    to_property_key, to_string,
};

/// `ValidateShadowRealmObject`.
fn realm_of(call: &Call<'_>, method: &str) -> Completion<Realm> {
    let realm = match call.this.as_object().map(Object::slots) {
        Some(Slots::Host(host)) => host.downcast_ref().copied(),
        _ => None,
    };
    realm
        .ok_or_else(|| incompatible_receiver(&format!("ShadowRealm.prototype.{method}"), call.this))
}

/// `GetWrappedValue`, for code that runs in `realm`.
fn wrap(realm: Realm, value: &Value) -> Completion {
    let Value::Object(target) = value else {
        return Ok(value.clone());
    };
    if value.as_callable().is_none() {
        return Err(error::type_error(
            "Only primitive values and functions can cross the boundary of a ShadowRealm",
        ));
    }
    wrap_function(realm, target).map(Into::into)
}

/// `WrappedFunctionCreate`.
fn wrap_function(realm: Realm, target: &Object) -> Completion<Object> {
    let (length, name) = length_and_name(target, 0).map_err(|thrown| type_error_copy(&thrown))?;
    let function = target.clone();
    let wrapped = realm.run(|| closure(0, move |call| call_wrapped(&function, call)));
    wrapped.define(key!("length"), length.into(), Attributes::CONFIGURABLE);
    let name = name.unwrap_or_else(JsString::empty);
    wrapped.define(key!("name"), name.into(), Attributes::CONFIGURABLE);
    Ok(wrapped)
}

/// `OrdinaryWrappedFunctionCall`. The current realm is that of the wrapped function.
fn call_wrapped(target: &Object, call: &Call<'_>) -> Completion {
    let realm = Realm::of(function_realm(target)?);
    let arguments = call.arguments.iter().map(|value| wrap(realm, value));
    let arguments: Vec<Value> = arguments.collect::<Completion<_>>()?;
    let this = wrap(realm, call.this)?;
    match target.call(&this, &arguments) {
        Ok(value) => wrap(Realm::current(), &value),
        Err(thrown) => Err(type_error_copy(&thrown)),
    }
}

/// `CreateTypeErrorCopy`: an error of the current realm for one that code of another threw.
/// Finding out about that runs no code.
fn type_error_copy(thrown: &Throw) -> Throw {
    let message = match thrown.value() {
        Value::Object(object) if object.is_error() => {
            let message = object.get_own_property(&key!("message")).ok().flatten();
            match message.map(|it| it.value) {
                Some(PropertyValue::Data(Value::String(text))) => text.to_string(),
                _ => "an error".to_owned(),
            }
        }
        value => error::describe(value),
    };
    error::type_error(&format!("Code in another realm threw: {message}"))
}

fn evaluate(call: &Call<'_>) -> Completion {
    let realm = realm_of(call, "evaluate")?;
    let Value::String(source) = call.argument(0) else {
        return Err(error::type_error("The source text must be a string"));
    };
    // `PerformRealmEval`. Errors in the source text are the caller's.
    check_eval(&source)?;
    match realm.run(|| evaluate_string(&source)) {
        Ok(value) => wrap(Realm::current(), &value),
        Err(thrown) => Err(type_error_copy(&thrown)),
    }
}

fn import_value(call: &Call<'_>) -> Completion {
    let realm = realm_of(call, "importValue")?;
    let specifier = to_string(call.borrowed(0))?;
    if !matches!(call.borrowed(1), Value::String(_)) {
        return Err(error::type_error("The name of the export must be a string"));
    }
    let name = to_property_key(call.borrowed(1))?;
    let caller = Realm::current();
    let loading = realm.run(|| import_registered(&specifier.into(), None))?;
    async_function_start(move |coroutine| async move {
        let namespace = coroutine.await_value(loading).await;
        let value = caller.run(|| export_of(&namespace, &name))?;
        Ok(value)
    })
}

/// The export of a module that a `ShadowRealm` loaded, for code of the current realm.
fn export_of(namespace: &Completion, name: &PropertyKey) -> Completion {
    let namespace = namespace.as_ref().map_err(type_error_copy)?;
    let object = namespace
        .as_object()
        .expect("modules have namespace objects");
    let copy = |thrown| type_error_copy(&thrown);
    if object.get_own_property(name).map_err(copy)?.is_none() {
        let name = name.to_js_string();
        return Err(error::type_error(&format!(
            "The module does not provide an export named '{name}'"
        )));
    }
    let value = object.get(name, namespace).map_err(copy)?;
    wrap(Realm::current(), &value)
}

pub(super) fn set_up(realm: &Intrinsics) {
    let prototype = &realm.shadow_realm_prototype;
    realm.constructor("ShadowRealm", 0, prototype, |call| {
        let default = &crate::realm::intrinsics().shadow_realm_prototype;
        let object = create_from_constructor(call, "ShadowRealm", default, Slots::ordinary())?;
        let slots = Slots::Host(Box::new(Realm::new()));
        Ok(Object::with_slots(object.get_prototype_of()?, slots).into())
    });
    prototype.methods(&[("evaluate", 1, evaluate), ("importValue", 2, import_value)]);
    prototype.to_string_tag("ShadowRealm");
}
