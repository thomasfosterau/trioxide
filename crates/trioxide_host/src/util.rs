//! `native:util`.

use trioxide_ecma::{self as js, Call, Completion, Value};

/// `util.inspect(value, options)`.
pub fn inspect(call: &Call<'_>) -> Completion {
    Ok(js::inspect_with_options(&call.argument(0), &call.argument(1))?.into())
}

/// `util.format(…)`.
pub fn format(call: &Call<'_>) -> Completion {
    Ok(js::format(call.arguments)?.into())
}

/// `set_clone_steps(prototype, steps)`: how the objects of a class of the library are cloned.
pub fn set_clone_steps(call: &Call<'_>) -> Completion {
    if let Value::Object(prototype) = &call.argument(0) {
        js::set_clone_steps(prototype, call.argument(1));
    }
    Ok(Value::Undefined)
}
