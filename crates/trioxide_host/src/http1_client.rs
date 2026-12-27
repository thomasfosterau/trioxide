//! The client of `node:http`, which only programs have that name a part of it.

mod agent;
mod client;

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object};

/// `internal/http/agent`.
pub fn agent_exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        exports.define_value("Agent", &agent::class()?.constructor, Attributes::ALL);
        exports
    });
    Ok(exports.into())
}

/// `internal/http/client`.
pub fn exports(call: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = client::make_exports(call)?;
        crate::optional::provide_part(js::text!("httpClient"), exports.clone().into());
        exports
    });
    Ok(exports.into())
}
