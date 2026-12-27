//! The client of `node:http`, which only programs have that name a part of it.

mod agent;
mod client;

#[cfg(feature = "https")]
pub(crate) use self::{
    agent::{
        add_with as add_request, keep_socket_alive, name_from as agent_name, start as start_agent,
    },
    client::{agents, new_request, normalize},
};
use trioxide_ecma::{self as js, Attributes, Call, Completion, Object};

/// `Agent`, for the agent of `node:https`.
#[cfg(feature = "https")]
pub(crate) fn parent_agent() -> Completion<Object> {
    Ok(agent::class()?.constructor.clone())
}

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
