//! `native:global`.

use trioxide_ecma::{self as js, Attributes, Call, Completion, Value};

/// `define_global(name, value, isEnumerable)`: defines a global of the library's, which the
/// program sees if its environment has it.
pub fn define_global(call: &Call<'_>) -> Completion {
    let attributes = if js::to_boolean(&call.argument(2)) {
        Attributes::ALL
    } else {
        Attributes::HIDDEN
    };
    let name = js::to_string(&call.argument(0))?.to_string();
    js::define_library_global(&name, &call.argument(1), attributes);
    Ok(Value::Undefined)
}
