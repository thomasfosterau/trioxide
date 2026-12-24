//! `native:messaging`: what message ports and `navigator` need of the runtime.

pub use js::events::{
    add_value_listener, dispatch_value, event_handler, listener_count, listener_types, needs_event,
    observe_listeners, remove_listeners, set_event_handler,
};
use trioxide_ecma::{self as js, Call, Completion, Value};

/// `clone_message(value, transfer, source)`: a copy of a value for a message from the port
/// `source`, and a list of what became of the objects in the list `transfer`.
pub fn clone_message(call: &Call<'_>) -> Completion {
    let transfer = match call.argument(1) {
        Value::Undefined => Vec::new(),
        list => js::iterable_to_list(&list, "")?,
    };
    let source = call.argument(2);
    let (copy, moved) = js::structured_clone(&call.argument(0), &transfer, Some(&source))?;
    let moved = js::create_array_from_list(moved).into();
    Ok(js::create_array_from_list([copy, moved]).into())
}

/// `keep_running(isRunning)`: holds the program up, or lets go of it once.
pub fn keep_running(call: &Call<'_>) -> Completion {
    js::keep_running(js::to_boolean(&call.argument(0)));
    Ok(Value::Undefined)
}

/// `queue_message(callback)`: calls back in the next turn of the event loop, if there is one.
pub fn queue_message(call: &Call<'_>) -> Completion {
    let callback = call.argument(0);
    js::queue_background_event(move || js::call(&callback, &Value::Undefined, &[]));
    Ok(Value::Undefined)
}

/// `queue_closing(callback)`: calls back at the end of this turn of the event loop.
pub fn queue_closing(call: &Call<'_>) -> Completion {
    let callback = call.argument(0);
    js::queue_closing(move || js::call(&callback, &Value::Undefined, &[]));
    Ok(Value::Undefined)
}

/// `available_parallelism()`: how many threads the program can run at once.
pub fn available_parallelism(_: &Call<'_>) -> Completion {
    let count = std::thread::available_parallelism().map_or(1, usize::from);
    Ok(count.into())
}

/// `architecture()`: the processor's, by Node's name.
pub fn architecture(_: &Call<'_>) -> Completion {
    let name = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "x86" => "ia32",
        "aarch64" => "arm64",
        "powerpc64" => "ppc64",
        name => name,
    };
    Ok(name.into())
}

/// `default_language()`: the language of the environment, as ICU reads it.
pub fn default_language(_: &Call<'_>) -> Completion {
    let name = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
        .unwrap_or_default();
    let name = name.split(['.', '@']).next().unwrap_or_default();
    let is_language = name
        .split('_')
        .all(|part| matches!(part.len(), 2..=4) && part.chars().all(|c| c.is_ascii_alphanumeric()));
    if !is_language {
        return Ok("en-US".into());
    }
    Ok(name.replace('_', "-").into())
}
