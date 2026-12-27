//! `native:events`: what an `EventEmitter` does most, for the common cases.
//!
//! A server adds, calls and removes several listeners for each request. Each of these functions does
//! what the one in `events.js` with its name does, and leaves what is rare to that one: errors,
//! rejections, listeners for listeners, and warnings.

pub use js::events::{follow_signal, observe_listeners, target_listeners};
use trioxide_ecma::{self as js, Binding, Call, Completion, FunctionKind, Object, Value};

/// `methods(slow, captures, most, caught)`: `emit`, `addListener`, `prependListener`,
/// `removeListener`, `once` and `prependOnceListener`.
/// `slow` has them in JavaScript, `captures` is the key of whether an emitter captures rejections,
/// `most()` is how many listeners an emitter that doesn't say can have without a warning, and
/// `caught(emitter, promise, type, args)` handles the rejection of what a listener returned.
pub fn methods(call: &Call<'_>) -> Completion {
    let slow = call.argument(0);
    let emit_slowly = js::get_v_at(&slow, js::site!("emit"))?;
    let on_slowly = js::get_v_at(&slow, js::site!("addListener"))?;
    let prepend_slowly = js::get_v_at(&slow, js::site!("prependListener"))?;
    let remove_slowly = js::get_v_at(&slow, js::site!("removeListener"))?;
    let once_slowly = js::get_v_at(&slow, js::site!("once"))?;
    let prepend_once_slowly = js::get_v_at(&slow, js::site!("prependOnceListener"))?;
    let captures = call.argument(1);
    let most = call.argument(2);
    let most_first = most.clone();
    let caught = call.argument(3);
    let again = |slow: &Value, call: &Call<'_>| js::call(slow, call.this, call.arguments);

    let emit = js::native_closure("emit", move |call| {
        emit(call, &captures, &caught)?
            .map_or_else(|| again(&emit_slowly, call), |any| Ok(any.into()))
    });
    let on = js::native_closure("addListener", move |call| {
        if add(call, &most, false)? {
            return Ok(call.this.clone());
        }
        again(&on_slowly, call)
    });
    let prepend = js::native_closure("prependListener", move |call| {
        if add(call, &most_first, true)? {
            return Ok(call.this.clone());
        }
        again(&prepend_slowly, call)
    });
    let remove = js::native_closure("removeListener", move |call| {
        if remove(call)? {
            return Ok(call.this.clone());
        }
        again(&remove_slowly, call)
    });
    let once = js::native_closure("once", move |call| {
        if !is_function(call.borrowed(1)) {
            return again(&once_slowly, call);
        }
        let given = once_given(call)?;
        js::Method::member(call.this, js::site!("on"))?.call(&given, "this.on")
    });
    let prepend_once = js::native_closure("prependOnceListener", move |call| {
        if !is_function(call.borrowed(1)) {
            return again(&prepend_once_slowly, call);
        }
        let given = once_given(call)?;
        let method = js::Method::member(call.this, js::site!("prependListener"))?;
        method.call(&given, "this.prependListener")
    });
    let all = [emit, on, prepend, remove, once, prepend_once];
    Ok(js::create_array_from_list(all).into())
}

/// Calls the listeners of an event. Returns whether there are any, or nothing if this isn't for it.
fn emit(call: &Call<'_>, captures: &Value, caught: &Value) -> Completion<Option<bool>> {
    let kind = call.borrowed(0);
    if matches!(kind, Value::Object(_)) || js::is_strictly_equal(kind, &js::string!("error")) {
        return Ok(None);
    }
    let events = js::get_v_at(call.this, js::site!("_events"))?;
    if events.is_undefined() {
        return Ok(Some(false));
    }
    let list = js::get_element(&events, kind)?;
    let arguments = call.arguments.get(1..).unwrap_or_default();
    if list.is_undefined() {
        return Ok(Some(false));
    }
    let run = |listener: &Value| {
        let result = js::call(listener, call.this, arguments)?;
        // Only an object can be a promise.
        if result.as_object().is_some() && js::to_boolean(&js::get_element(call.this, captures)?) {
            let arguments = js::create_array_from_list(arguments.iter().cloned());
            let given = [
                call.this.clone(),
                result,
                call.argument(0),
                arguments.into(),
            ];
            js::call(caught, &Value::Undefined, &given)?;
        }
        Ok(())
    };
    if is_function(&list) {
        run(&list)?;
        return Ok(Some(true));
    }
    // They can change it while they run.
    for listener in js::create_list_from_array_like(&list)? {
        run(&listener)?;
    }
    Ok(Some(true))
}

/// Adds a listener. Returns whether it did, which leaves the emitter as it was if not.
fn add(call: &Call<'_>, most: &Value, is_first: bool) -> Completion<bool> {
    let [emitter, listener] = [call.this, call.borrowed(1)];
    let kind = call.borrowed(0);
    if !is_function(listener) || matches!(kind, Value::Object(_)) {
        return Ok(false);
    }
    let events = js::get_v_at(emitter, js::site!("_events"))?;
    if events.is_undefined() || !js::get_v_at(&events, js::site!("newListener"))?.is_undefined() {
        return Ok(false);
    }
    let existing = js::get_element(&events, kind)?;
    if existing.is_undefined() {
        js::put_element(&events, kind, listener.clone())?;
        let count = js::get_v_at(emitter, js::site!("_eventsCount"))?;
        js::put_value_at(emitter, js::site!("_eventsCount"), js::increment(&count)?)?;
        return Ok(true);
    }
    if !is_function(&existing) {
        return Ok(false);
    }
    let mut limit = js::get_v_at(emitter, js::site!("_maxListeners"))?;
    if limit.is_undefined() {
        limit = js::call(most, &Value::Undefined, &[])?;
    }
    if js::to_number(&limit)? < 2.0 {
        return Ok(false);
    }
    let both = if is_first {
        [listener.clone(), existing]
    } else {
        [existing, listener.clone()]
    };
    js::put_element(&events, kind, js::create_array_from_list(both).into())?;
    Ok(true)
}

/// Removes a listener that is one of at most two of its event. Returns whether it did, or there is
/// nothing to do.
fn remove(call: &Call<'_>) -> Completion<bool> {
    let [emitter, listener] = [call.this, call.borrowed(1)];
    let kind = call.borrowed(0);
    if !is_function(listener) || matches!(kind, Value::Object(_)) {
        return Ok(false);
    }
    let events = js::get_v_at(emitter, js::site!("_events"))?;
    if events.is_undefined() {
        return Ok(true);
    }
    let list = js::get_element(&events, kind)?;
    if list.is_undefined() {
        return Ok(true);
    }
    if !js::get_v_at(&events, js::site!("removeListener"))?.is_undefined() {
        return Ok(false);
    }
    let is_it = |own: &Value| -> Completion<bool> {
        Ok(js::is_strictly_equal(own, listener)
            || js::is_strictly_equal(&js::get_v_at(own, js::site!("listener"))?, listener))
    };
    if !is_function(&list) {
        let own = js::create_list_from_array_like(&list)?;
        let [first, last] = &own[..] else {
            return Ok(false);
        };
        let left = if is_it(last)? {
            first
        } else if is_it(first)? {
            last
        } else {
            return Ok(true);
        };
        js::put_element(&events, kind, left.clone())?;
        return Ok(true);
    }
    if !is_it(&list)? {
        return Ok(true);
    }
    let count = js::decrement(&js::get_v_at(emitter, js::site!("_eventsCount"))?)?;
    let is_last = js::is_strictly_equal(&count, 0.0);
    js::put_value_at(emitter, js::site!("_eventsCount"), count)?;
    if is_last {
        let empty = Object::new();
        js::set_literal_prototype(&empty, &Value::Null)?;
        js::put_value_at(emitter, js::site!("_events"), empty.into())?;
    } else {
        js::delete_property(&events, &js::to_property_key(kind)?)?;
    }
    Ok(true)
}

/// What `once(type, listener)` gives `on`.
fn once_given(call: &Call<'_>) -> Completion<[Value; 2]> {
    let kind = call.argument(0);
    let wrapped = wrapper(call.this, &kind, call.borrowed(1))?;
    Ok([kind, wrapped])
}

/// `once_wrapper(emitter, type, listener)`: a listener that removes itself and then calls the other.
pub fn once_wrapper(call: &Call<'_>) -> Completion {
    wrapper(call.borrowed(0), call.borrowed(1), call.borrowed(2))
}

fn wrapper(emitter: &Value, kind: &Value, listener: &Value) -> Completion {
    let is_fired = Binding::new(false.into());
    let wrapped = js::function_create(
        FunctionKind::Method,
        &js::key!("wrapped"),
        0,
        js::captured([&is_fired], [emitter, kind, listener], []),
        |call| {
            let [is_fired] = call.captures();
            let [emitter, kind, listener] = call.values();
            if js::to_boolean(&is_fired.value()) {
                return Ok(Value::Undefined);
            }
            js::Method::member(emitter, js::site!("removeListener"))?.call(
                &[kind.clone(), call.function.into()],
                "emitter.removeListener",
            )?;
            is_fired.initialize(true.into());
            js::call(listener, emitter, call.arguments)
        },
    )
    .into();
    js::put_value_at(&wrapped, js::site!("listener"), listener.clone())?;
    Ok(wrapped)
}

fn is_function(value: &Value) -> bool {
    value.as_object().is_some_and(Object::is_callable)
}
