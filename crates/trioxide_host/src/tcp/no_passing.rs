//! The functions for sockets of other processes, on systems where sockets can't go to one.

use std::io::ErrorKind;

use trioxide_ecma::{Call, Completion, Value};

use crate::failure::failure;

fn unsupported() -> Value {
    failure(&ErrorKind::Unsupported.into())
}

/// Returns an error.
pub fn take_descriptors(_: &Call<'_>) -> Completion {
    Ok(unsupported())
}

/// Returns an error.
pub fn write_with(_: &Call<'_>) -> Completion {
    Ok(unsupported())
}

pub(crate) fn hold(_: u32) -> Value {
    Value::Undefined
}

pub(crate) fn hold_bound(_: &str, _: u16, _: bool) -> Result<Value, Value> {
    Err(unsupported())
}

pub(crate) fn hold_path(_: &str, _: u32) -> Result<Value, Value> {
    Err(unsupported())
}

pub(crate) fn open_held(_: &Value) -> Result<u32, Value> {
    Err(unsupported())
}

pub(crate) fn listen_held(_: &Value, _: u32, _: Value) -> Result<u32, Value> {
    Err(unsupported())
}
