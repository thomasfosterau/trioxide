//! `native:async_context`: the context that `node:async_hooks` keeps its stores in.

use trioxide_ecma::{self as js, Call, Completion, Value};

/// `current()`: the context, or `undefined`.
pub fn current(_: &Call<'_>) -> Completion {
    Ok(js::async_context())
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
    Ok(js::set_async_context(call.argument(0)))
}
