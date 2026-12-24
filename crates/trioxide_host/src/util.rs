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

/// `util.formatWithOptions(options, …)`.
pub fn format_with_options(call: &Call<'_>) -> Completion {
    let values = call.arguments.get(1..).unwrap_or_default();
    Ok(js::format_with_options(&call.argument(0), values)?.into())
}

/// `set_defaults(options)`: the options that apply where a program gives none.
pub fn set_defaults(call: &Call<'_>) -> Completion {
    if let Value::Object(options) = &call.argument(0) {
        js::set_inspect_defaults(options);
    }
    Ok(Value::Undefined)
}

/// `set_inspect(function)`: what a value's own inspecting method gets to inspect others with.
pub fn set_inspect(call: &Call<'_>) -> Completion {
    if let Value::Object(function) = &call.argument(0) {
        js::set_inspect_function(function);
    }
    Ok(Value::Undefined)
}

/// `kind(value)`: what kind of object a value is, whatever its prototype says.
pub fn kind(call: &Call<'_>) -> Completion {
    Ok(js::object_kind(&call.argument(0)).map_or(Value::Undefined, Value::from))
}

/// `set_clone_steps(prototype, steps)`: how the objects of a class of the library are cloned.
pub fn set_clone_steps(call: &Call<'_>) -> Completion {
    if let Value::Object(prototype) = &call.argument(0) {
        js::set_clone_steps(prototype, call.argument(1));
    }
    Ok(Value::Undefined)
}
