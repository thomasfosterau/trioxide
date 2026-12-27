//! `util.promisify`, `util.callbackify` and `util.aborted`.

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Deferred, ErrorKind, FunctionKind, Object, Symbol,
    Value,
};

use super::types::is_kind;
use crate::{
    common::{closure, process},
    errors::{self, check_function},
};

/// `util.promisify.custom`.
pub(super) fn custom() -> Symbol {
    js::shared_symbol("nodejs.util.promisify.custom")
}

/// The property with the names of the values that a function of Node's gives its callback, if they
/// are several.
pub(crate) fn names_key() -> Symbol {
    thread_local!(static KEY: Symbol = Symbol::new(Some("customPromisifyArgs".into())));
    KEY.with(Clone::clone)
}

/// Copies the own properties of a function to one that stands for it.
fn copy_properties(from: &Object, to: &Object) -> Completion<()> {
    for key in from.own_property_keys()? {
        if let Some(property) = from.get_own_property(&key)? {
            js::define_property_or_throw(to, &key, property.into())?;
        }
    }
    Ok(())
}

/// `promisify(original)`.
pub(super) fn promisify(call: &Call<'_>) -> Completion {
    let original = call.borrowed(0);
    check_function(original, "original")?;
    let Value::Object(object) = original else {
        return Ok(Value::Undefined);
    };
    let own = js::get_v(original, &custom().into())?;
    if js::to_boolean(&own) {
        check_function(&own, "util.promisify.custom")?;
        if let Value::Object(function) = &own {
            function.define_value(custom(), own.clone(), Attributes::CONFIGURABLE);
        }
        return Ok(own);
    }
    let names = js::get_v(original, &names_key().into())?;
    let captures = js::captured([], [original, &names], []);
    let function =
        js::function_create(FunctionKind::Normal, &js::key!("fn"), 0, captures, promised);
    function.set_prototype_of(object.get_prototype_of()?)?;
    function.define_value(custom(), &function, Attributes::CONFIGURABLE);
    copy_properties(object, &function)?;
    Ok(function.into())
}

/// What `promisify` returns.
fn promised(call: &Call<'_>) -> Completion {
    let [original, names] = call.values();
    let deferred = Deferred::new();
    let callback = closure("", [&deferred.promise(), names], |call| {
        let [promise, names] = call.values();
        let deferred = Deferred::of(promise);
        let error = call.borrowed(0);
        if js::to_boolean(error) {
            deferred.reject(error.clone());
        } else if names.is_undefined() || call.arguments.len() <= 2 {
            deferred.resolve(call.argument(1));
        } else {
            let all = Object::new();
            for (index, name) in js::create_list_from_array_like(names)?.iter().enumerate() {
                let key = js::to_property_key(name)?;
                all.define_value(key, call.argument(index + 1), Attributes::ALL);
            }
            deferred.resolve(all.into());
        }
        Ok(Value::Undefined)
    });
    let arguments = [call.arguments, &[callback]].concat();
    match js::call(original, call.this, &arguments) {
        Ok(result) if is_kind(&result, &["Promise"]) => crate::warning::deprecated(
            &"Calling promisify on a function that returns a Promise is likely a mistake.".into(),
            &"DEP0174".into(),
            Value::Undefined,
        )?,
        Ok(_) => {}
        Err(error) => deferred.reject(error.into_value()),
    }
    Ok(deferred.promise())
}

fn next_tick(arguments: &[Value]) -> Completion {
    js::Method::member(&process()?, js::site!("nextTick"))?.call(arguments, "process.nextTick")
}

/// `callbackify(original)`.
pub(super) fn callbackify(call: &Call<'_>) -> Completion {
    let original = call.borrowed(0);
    check_function(original, "original")?;
    let captures = js::captured([], [original], []);
    let name = js::key!("callbackified");
    let function = js::function_create(FunctionKind::Normal, &name, 0, captures, |call| {
        let [original] = call.values();
        let (callback, arguments) = match call.arguments.split_last() {
            Some((callback, arguments)) => (callback, arguments),
            None => (&Value::Undefined, call.arguments),
        };
        check_function(callback, "last argument")?;
        let result = js::call(original, call.this, arguments)?;
        let this = call.this;
        let done = closure("", [callback, this], |call| {
            let [callback, this] = call.values();
            let run = closure("", [callback, this, &call.argument(0)], |call| {
                let [callback, this, value] = call.values();
                js::call(callback, this, &[Value::Null, value.clone()])
            });
            next_tick(&[run])
        });
        let failed = closure("", [callback, this], |call| {
            let [callback, this] = call.values();
            let run = closure("", [callback, this, &call.argument(0)], |call| {
                let [callback, this, reason] = call.values();
                js::call(callback, this, &[failure(reason)?])
            });
            next_tick(&[run])
        });
        js::Method::member(&result, js::site!("then"))?.call(&[done, failed], "then")?;
        Ok(Value::Undefined)
    });
    if let Value::Object(object) = original {
        copy_properties(object, &function)?;
        let own = |key: &str| -> Completion<Option<Value>> {
            Ok(
                match object.get_own_property(&key.into())?.map(|it| it.value) {
                    Some(js::PropertyValue::Data(value)) => Some(value),
                    _ => None,
                },
            )
        };
        if let Some(Value::Number(length)) = own("length")? {
            let length = length.get() + 1.0;
            function.define_value("length", length, Attributes::CONFIGURABLE);
        }
        if let Some(Value::String(name)) = own("name")? {
            let name = name.concat(&"Callbackified".into());
            function.define_value("name", name, Attributes::CONFIGURABLE);
        }
    }
    Ok(function.into())
}

/// What a callback gets for a reason, which it couldn't tell from success if it's falsy.
fn failure(reason: &Value) -> Completion {
    if js::to_boolean(reason) {
        return Ok(reason.clone());
    }
    let error = js::error_object(ErrorKind::Error, "Promise was rejected with falsy value");
    js::set_error_code(&error, "ERR_FALSY_VALUE_REJECTION")?;
    error.define_value("reason", reason.clone(), Attributes::ALL);
    Ok(error.into())
}

/// `aborted(signal, resource)`: a promise for when a signal aborts.
pub(super) fn aborted(call: &Call<'_>) -> Completion {
    let (signal, resource) = (call.borrowed(0), call.borrowed(1));
    let deferred = Deferred::new();
    let check = || -> Completion<bool> {
        let is_signal =
            signal.as_object().is_some() && js::has_property(signal, &Value::from("aborted"))?;
        if !is_signal {
            let expected = "an instance of AbortSignal";
            return Err(errors::invalid_type("signal", expected, signal));
        }
        if resource.as_object().is_none() {
            return Err(errors::invalid_type("resource", "of type object", resource));
        }
        Ok(js::to_boolean(&js::get_v_at(signal, js::site!("aborted"))?))
    };
    match check() {
        Err(error) => deferred.reject(error.into_value()),
        Ok(true) => deferred.resolve(Value::Undefined),
        Ok(false) => {
            let listener = closure("", [&deferred.promise()], |call| {
                let [promise] = call.values();
                Deferred::of(promise).resolve(call.argument(0));
                Ok(Value::Undefined)
            });
            let options = crate::common::object([("once", true.into())]);
            js::Method::member(signal, js::site!("addEventListener"))?.call(
                &["abort".into(), listener, options.into()],
                "signal.addEventListener",
            )?;
        }
    }
    Ok(deferred.promise())
}
