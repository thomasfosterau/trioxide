//! `native:async_context`: the context that `node:async_hooks` keeps its stores in.

use trioxide_ecma::{self as js, Call, Completion};

/// `current()`: the context, or `undefined`.
pub fn current(_: &Call<'_>) -> Completion {
    Ok(js::async_context())
}

/// `enter(context)`: makes it the current one, and returns the one before.
pub fn enter(call: &Call<'_>) -> Completion {
    Ok(js::set_async_context(call.argument(0)))
}
