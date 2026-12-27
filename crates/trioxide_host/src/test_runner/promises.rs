//! What the tests need of promises.

use trioxide_ecma::{self as js, Completion, Value};

/// `Promise[method](argument)`.
fn call_static(method: &'static str, argument: Value) -> Completion {
    let class = js::host_global_at(js::site!("Promise"))?;
    let method = js::get_v(&class, &method.into())?;
    js::call(&method, &class, &[argument])
}

/// `Promise.resolve(value)`.
pub(super) fn resolved(value: Value) -> Completion {
    call_static("resolve", value)
}

/// `Promise.all(promises)`.
pub(super) fn all(promises: impl IntoIterator<Item = Value>) -> Completion {
    call_static("all", js::create_array_from_list(promises).into())
}

/// `Promise.race([a, b])`.
pub(super) fn race(a: Value, b: Value) -> Completion {
    call_static("race", js::create_array_from_list([a, b]).into())
}
