//! The errors of undici's client, which are the causes of those of `fetch`.

use trioxide_ecma::{self as js, Attributes, ErrorKind, Object, Value};

use crate::{errors::failed_call, http::Problem};

fn error(message: &str) -> Object {
    js::error_object(ErrorKind::Error, message)
}

/// An error with the name of a class of undici's.
fn named(name: &str, message: &str, code: Option<&str>) -> Value {
    let own = error(message);
    let code = code.map_or(Value::Undefined, Value::from);
    own.define_value("name", name, Attributes::ALL);
    own.define_value("code", code, Attributes::ALL);
    let object = Value::from(&own);
    if let Ok(Value::String(stack)) = js::get_v_at(&object, js::site!("stack")) {
        let stack = stack.to_string();
        if let Some(rest) = stack.strip_prefix("Error") {
            own.define_value("stack", format!("{name}{rest}"), Attributes::HIDDEN);
        }
    }
    object
}

/// An error of the class `Error` with a code.
pub(super) fn coded(message: &str, code: &str) -> Value {
    let own = error(message);
    own.define_value("code", code, Attributes::ALL);
    own.into()
}

pub(super) fn plain(message: &str) -> Value {
    error(message).into()
}

/// `attempted` is the address, or addresses.
pub(super) fn connect_timeout(attempted: &str, limit: u64) -> Value {
    let message = format!("Connect Timeout Error (attempted {attempted}, timeout: {limit}ms)");
    named(
        "ConnectTimeoutError",
        &message,
        Some("UND_ERR_CONNECT_TIMEOUT"),
    )
}

pub(super) fn headers_timeout() -> Value {
    let code = "UND_ERR_HEADERS_TIMEOUT";
    named("HeadersTimeoutError", "Headers Timeout Error", Some(code))
}

pub(super) fn body_timeout() -> Value {
    let code = "UND_ERR_BODY_TIMEOUT";
    named("BodyTimeoutError", "Body Timeout Error", Some(code))
}

pub(super) fn invalid_argument(message: &str) -> Value {
    named("InvalidArgumentError", message, Some("UND_ERR_INVALID_ARG"))
}

pub(super) fn not_supported(message: &str) -> Value {
    named("NotSupportedError", message, Some("UND_ERR_NOT_SUPPORTED"))
}

/// The body of a request isn't as long as its header says.
pub(super) fn wrong_length() -> Value {
    named(
        "RequestContentLengthMismatchError",
        "Request body length does not match content-length header",
        Some("UND_ERR_REQ_CONTENT_LENGTH_MISMATCH"),
    )
}

pub(super) fn socket(message: &str, socket: Object) -> Value {
    let error = named("SocketError", message, Some("UND_ERR_SOCKET"));
    if let Value::Object(error) = &error {
        error.define_value("socket", socket, Attributes::ALL);
    }
    error
}

/// What a parser says is wrong with a response.
pub(super) fn parser((code, message): Problem) -> Value {
    if code == "HPE_HEADER_OVERFLOW" {
        let code = "UND_ERR_HEADERS_OVERFLOW";
        return named("HeadersOverflowError", "Headers Overflow Error", Some(code));
    }
    if !code.starts_with("HPE_") {
        return named("ResponseContentLengthMismatchError", message, Some(code));
    }
    let message = format!("Response does not match the HTTP/1.1 protocol ({message})");
    named("HTTPParserError", &message, Some(code))
}

pub(super) fn tls(code: &str, message: &str) -> Value {
    let own = error(message);
    own.define_value("code", code, Attributes::ALL);
    if code.starts_with("ERR_SSL_") {
        own.define_value("library", "SSL routines", Attributes::ALL);
        own.define_value("reason", message, Attributes::ALL);
    }
    own.into()
}

pub(super) fn decoding(message: &str) -> Value {
    let (errno, code) = if message == "Decompression failed" {
        (-2, "ERR__ERROR_FORMAT_PADDING_1")
    } else {
        (-3, "Z_DATA_ERROR")
    };
    let own = error(message);
    own.define_value("errno", errno, Attributes::ALL);
    own.define_value("code", code, Attributes::ALL);
    own.into()
}

/// The error of a system call, for the code and number of `failure`.
pub(super) fn system(failure: &Value, syscall: &str, at: Option<(&str, u16)>) -> Value {
    let (address, port) = match at {
        Some((address, port)) => (address.into(), u32::from(port).into()),
        None => Default::default(),
    };
    failed_call(failure, syscall, address, port).unwrap_or_else(js::Throw::into_value)
}

/// The error for a code and number that this module has itself.
pub(super) fn failure(code: &str, number: i32) -> Value {
    js::create_array_from_list([code.into(), number.into()]).into()
}

/// A type error with a cause.
pub(super) fn caused(message: &str, cause: Value) -> Value {
    let error = js::type_error(message).into_value();
    if let Value::Object(error) = &error {
        error.define_value("cause", cause, Attributes::HIDDEN);
    }
    error
}
