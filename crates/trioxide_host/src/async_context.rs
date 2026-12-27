//! `native:async_context`: the context that `node:async_hooks` keeps its stores in.

use trioxide_ecma::{self as js, Call, Completion, Value};

/// `current()`: the context, or `undefined`.
pub fn current(_: &Call<'_>) -> Completion {
    Ok(js::async_context())
}

/// `run(store, callback, ...arguments)` of an `AsyncLocalStorage`: calls the callback in a context
/// where the storage has that store. A context is a map from each storage to its store.
pub fn run(call: &Call<'_>) -> Completion {
    let context = js::async_context();
    let own = js::map_with(&context, call.this.clone(), call.argument(0))
        .expect("the library only makes maps");
    let before = js::set_async_context(own.into());
    let arguments = call.arguments.get(2..).unwrap_or_default();
    let result = js::call_function(call.borrowed(1), arguments, "callback");
    js::set_async_context(before);
    result
}

/// `set_hook(hook)`: has asynchronous operations told of.
pub fn set_hook(call: &Call<'_>) -> Completion {
    js::set_async_hook(call.argument(0));
    Ok(Value::Undefined)
}

/// `hear_promises(hears)`: whether the hook gets the events of promises.
pub fn hear_promises(call: &Call<'_>) -> Completion {
    js::set_hears_promises(js::to_boolean(&call.argument(0)));
    Ok(Value::Undefined)
}

/// `begin_with_ticks()`: has the callbacks of `process.nextTick` run before jobs at the start.
pub fn begin_with_ticks(_: &Call<'_>) -> Completion {
    js::begin_with_ticks();
    Ok(Value::Undefined)
}

/// `end(operation)`: tells the hook of its end later.
pub fn end(call: &Call<'_>) -> Completion {
    js::end_operation(call.argument(0));
    Ok(Value::Undefined)
}

/// `enter(context)`: makes it the current one, and returns the one before.
pub fn enter(call: &Call<'_>) -> Completion {
    Ok(js::enter_async_context(call.argument(0)))
}
