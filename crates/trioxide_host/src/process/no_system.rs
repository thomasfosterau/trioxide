//! What `node:process` says where there are no processes.

use trioxide_ecma::{self as js, Completion, Value};

pub(super) const fn architecture() -> &'static str {
    "x64"
}

pub(super) const fn executable() -> &'static str {
    ""
}

pub(super) const fn parent() -> u32 {
    0
}

pub(super) const fn change_directory(_: &str) -> bool {
    false
}

/// The number of `ESRCH`, as there is no process to send it to.
pub(super) const fn kill(_: i32, _: i32) -> i32 {
    3
}

pub(super) fn abort() -> Completion {
    let message = "process.abort is not available in a Worker";
    let error = js::error_object(js::ErrorKind::Error, message);
    Err(js::Throw::new(error.into()))
}

/// Signals never come, but listening for them is fine.
pub(super) fn watch(_: &str, _: &Value) -> bool {
    true
}

pub(super) const fn unwatch(_: &str) {}
