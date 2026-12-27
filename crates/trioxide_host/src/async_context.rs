//! `native:async_context`: the context that `node:async_hooks` keeps its stores in.

use trioxide_ecma::{self as js, Call, Completion, Value};

/// `current()`: the context, or `undefined`.
pub fn current(_: &Call<'_>) -> Completion {
    Ok(js::async_context())
}

/// `begin_with_ticks()`: has the callbacks of `process.nextTick` run before jobs at the start.
pub fn begin_with_ticks(_: &Call<'_>) -> Completion {
    js::begin_with_ticks();
    Ok(Value::Undefined)
}

/// `enter(context)`: makes it the current one, and returns the one before.
pub fn enter(call: &Call<'_>) -> Completion {
    Ok(js::enter_async_context(call.argument(0)))
}
