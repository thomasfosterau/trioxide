//! The errors of `node:stream`.

use trioxide_ecma::{self as js, ErrorKind, Throw, Value};

use crate::errors::{self, invalid_type, out_of_range};

fn coded(code: &str, message: &str) -> Throw {
    js::coded_error(ErrorKind::Error, code, message)
}

/// What a signal aborted, if there is one.
pub(super) fn aborted(signal: &Value) -> Throw {
    let made = || {
        if signal.is_nullish() {
            return errors::abort_error(None);
        }
        errors::abort_error(Some(&js::get_v_at(signal, js::site!("reason"))?))
    };
    made().map_or_else(|error| error, Throw::new)
}

pub(super) fn already_finished() -> Throw {
    let message = "Cannot call end after a stream was finished";
    coded("ERR_STREAM_ALREADY_FINISHED", message)
}

pub(super) fn called_twice() -> Throw {
    coded("ERR_MULTIPLE_CALLBACK", "Callback called multiple times")
}

pub(super) fn cannot_pipe() -> Throw {
    coded("ERR_STREAM_CANNOT_PIPE", "Cannot pipe, not readable")
}

/// `name` is the method that was called.
pub(super) fn destroyed(name: &str) -> Throw {
    let message = format!("Cannot call {name} after a stream was destroyed");
    coded("ERR_STREAM_DESTROYED", &message)
}

pub(super) fn missing_streams() -> Throw {
    let message = "The \"streams\" argument must be specified";
    js::coded_error(ErrorKind::Type, "ERR_MISSING_ARGS", message)
}

pub(super) fn not_a_stream(value: &Value) -> Throw {
    let expected = "an instance of ReadableStream, WritableStream, or Stream";
    invalid_type("stream", expected, value)
}

pub(super) fn not_implemented(method: &str) -> Throw {
    let message = format!("The {method} method is not implemented");
    coded("ERR_METHOD_NOT_IMPLEMENTED", &message)
}

pub(super) fn not_iterable(value: &Value) -> Throw {
    invalid_type("iterable", "an instance of Iterable", value)
}

pub(super) fn nothing_to_reduce() -> Throw {
    let message = "Reduce of an empty stream requires an initial value";
    js::coded_error(ErrorKind::Type, "ERR_MISSING_ARGS", message)
}

pub(super) fn null_chunk() -> Throw {
    let message = "May not write null values to stream";
    js::coded_error(ErrorKind::Type, "ERR_STREAM_NULL_VALUES", message)
}

pub(super) fn premature_close() -> Throw {
    coded("ERR_STREAM_PREMATURE_CLOSE", "Premature close")
}

pub(super) fn push_after_end() -> Throw {
    coded("ERR_STREAM_PUSH_AFTER_EOF", "stream.push() after EOF")
}

pub(super) fn unknown_encoding(name: &Value) -> Throw {
    let name = match js::to_string(name) {
        Ok(name) => name,
        Err(error) => return error,
    };
    let message = format!("Unknown encoding: {name}");
    js::coded_error(ErrorKind::Type, "ERR_UNKNOWN_ENCODING", &message)
}

pub(super) fn unshift_after_end() -> Throw {
    let message = "stream.unshift() after end event";
    coded("ERR_STREAM_UNSHIFT_AFTER_END_EVENT", message)
}

pub(super) fn write_after_end() -> Throw {
    coded("ERR_STREAM_WRITE_AFTER_END", "write after end")
}

pub(super) fn wrong_chunk(chunk: &Value) -> Throw {
    let expected = "of type string or an instance of Buffer, TypedArray, or DataView";
    invalid_type("chunk", expected, chunk)
}

pub(super) fn wrong_concurrency(value: &Value) -> Throw {
    let range = ">= 1 && <= 9007199254740991";
    out_of_range("options.concurrency", range, value)
}

pub(super) fn wrong_count(value: &Value) -> Throw {
    out_of_range("number", ">= 0", value)
}

pub(super) fn wrong_mark(name: &str, value: &Value) -> Throw {
    let message = format!(
        "The property '{name}' is invalid. Received {}",
        js::inspect(value)
    );
    js::coded_error(ErrorKind::Type, "ERR_INVALID_ARG_VALUE", &message)
}

pub(super) fn wrong_options(value: &Value) -> Throw {
    invalid_type("options", "of type object", value)
}

pub(super) fn wrong_part(value: &Value) -> Throw {
    let expected = "of type function or an instance of Blob, ReadableStream, WritableStream, \
                    Stream, Iterable, AsyncIterable, or Promise or { readable, writable } pair";
    invalid_type("body", expected, value)
}
