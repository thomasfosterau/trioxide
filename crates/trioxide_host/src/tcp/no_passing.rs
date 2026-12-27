//! The functions for sockets of other processes, on systems where sockets can't go to one.

use std::io::ErrorKind;

use trioxide_ecma::Value;

use crate::failure::failure;

fn unsupported() -> Value {
    failure(&ErrorKind::Unsupported.into())
}

#[cfg(feature = "ipc")]
pub(crate) fn expect_descriptors(_: u32) {}

#[cfg(feature = "ipc")]
#[expect(clippy::unnecessary_wraps, reason = "as where sockets can go")]
pub(crate) fn send_with(
    stream: u32,
    bytes: Vec<u8>,
    _: &Value,
    written: impl FnOnce() -> Value,
) -> trioxide_ecma::Completion<bool> {
    Ok(super::send(stream, bytes, written))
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
