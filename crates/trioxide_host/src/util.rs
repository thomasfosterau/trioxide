//! `native:util`.

use trioxide_ecma::{self as js, Call, Completion};

/// `util.inspect(value, options)`.
pub fn inspect(call: &Call<'_>) -> Completion {
    Ok(js::inspect_with_options(&call.argument(0), &call.argument(1))?.into())
}

/// `util.format(…)`.
pub fn format(call: &Call<'_>) -> Completion {
    Ok(js::format(call.arguments)?.into())
}
