//! The errors of `node:http2`.

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Throw, Value};

use super::protocol::frame::Fault;
use crate::{common::is_object, errors::invalid_type};

/// Errors that need nothing said about them.
macro_rules! plain {
    ($($name:ident = $kind:ident, $code:literal, $message:literal;)*) => {$(
        #[cold]
        pub(crate) fn $name() -> Throw {
            ::trioxide_ecma::coded_error(
                ::trioxide_ecma::ErrorKind::$kind,
                concat!("ERR_HTTP2_", $code),
                $message,
            )
        }
    )*};
}
pub(crate) use plain;

/// Errors that say something about a value.
macro_rules! told {
    ($($name:ident = $kind:ident, $code:literal, $message:literal;)*) => {$(
        #[cold]
        pub(crate) fn $name(value: &str) -> Throw {
            js::coded_error(ErrorKind::$kind, concat!("ERR_HTTP2_", $code), &format!($message, value))
        }
    )*};
}

plain! {
    alternative_origin = Type, "ALTSVC_INVALID_ORIGIN", "HTTP/2 ALTSVC frames require a valid origin";
    alternative_length = Type, "ALTSVC_LENGTH", "HTTP/2 ALTSVC frames are limited to 16382 bytes";
    headers_after_respond = Error, "HEADERS_AFTER_RESPOND", "Cannot specify additional headers after response initiated";
    headers_sent = Error, "HEADERS_SENT", "Response has already been initiated.";
    info_status = Range, "INFO_STATUS_NOT_ALLOWED", "Informational status codes cannot be used";
    invalid_origin = Type, "INVALID_ORIGIN", "HTTP/2 ORIGIN frames require a valid origin";
    packed_length = Range, "INVALID_PACKED_SETTINGS_LENGTH", "Packed settings length must be a multiple of six";
    invalid_session = Error, "INVALID_SESSION", "The session has been destroyed";
    invalid_stream = Error, "INVALID_STREAM", "The stream has been destroyed";
    too_many_settings = Error, "MAX_PENDING_SETTINGS_ACK", "Maximum number of pending settings acknowledgements";
    nested_push = Error, "NESTED_PUSH", "A push stream cannot initiate another push stream.";
    socket_manipulation = Error, "NO_SOCKET_MANIPULATION", "HTTP/2 sockets should not be directly manipulated (e.g. read and written)";
    origin_length = Type, "ORIGIN_LENGTH", "HTTP/2 ORIGIN frames are limited to 16382 bytes";
    out_of_streams = Error, "OUT_OF_STREAMS", "No stream ID is available because maximum stream ID has been reached";
    ping_cancelled = Error, "PING_CANCEL", "HTTP2 ping cancelled";
    ping_length = Range, "PING_LENGTH", "HTTP2 ping payload must be 8 bytes";
    no_pseudo_headers = Type, "PSEUDOHEADER_NOT_ALLOWED", "Cannot set HTTP/2 pseudo-headers";
    push_disabled = Error, "PUSH_DISABLED", "HTTP/2 client has disabled push streams";
    socket_bound = Error, "SOCKET_BOUND", "The socket is already bound to an Http2Session";
    socket_unbound = Error, "SOCKET_UNBOUND", "The socket has been disconnected from the Http2Session";
    switching_protocols = Error, "STATUS_101", "HTTP status code 101 (Switching Protocols) is forbidden in HTTP/2";
    too_many_custom_settings = Error, "TOO_MANY_CUSTOM_SETTINGS", "Number of custom settings exceeds MAX_ADDITIONAL_SETTINGS";
    trailers_sent = Error, "TRAILERS_ALREADY_SENT", "Trailing headers have already been sent";
    trailers_not_ready = Error, "TRAILERS_NOT_READY", "Trailing headers cannot be sent until after the wantTrailers event is emitted";
}

told! {
    single_value = Type, "HEADER_SINGLE_VALUE", "Header field \"{}\" must only have a single value";
    connection_header = Type, "INVALID_CONNECTION_HEADERS", "HTTP/1 Connection specific headers are forbidden: \"{}\"";
    invalid_info_status = Range, "INVALID_INFO_STATUS", "Invalid informational status code: {}";
    payload_forbidden = Error, "PAYLOAD_FORBIDDEN", "Responses with {} status must not have a payload";
    pseudo_header = Type, "INVALID_PSEUDOHEADER", "\"{}\" is an invalid pseudoheader or is used incorrectly";
    session_error = Error, "SESSION_ERROR", "Session closed with error code {}";
    invalid_status = Range, "STATUS_INVALID", "Invalid status code: {}";
    stream_error = Error, "STREAM_ERROR", "Stream closed with error code {}";
    too_many_origins = Error, "TOO_MANY_ORIGINS", "The server sent more ORIGIN frames than the allowed number of {}";
}

/// The error for a header without a value.
#[cold]
pub(super) fn invalid_header_value(value: &Value, name: &str) -> Throw {
    let value = js::inspect(value);
    let message = format!("Invalid value \"{value}\" for header \"{name}\"");
    js::coded_error(ErrorKind::Type, "ERR_HTTP2_INVALID_HEADER_VALUE", &message)
}

/// The error of a stream that never got to be, because of its session.
pub(super) fn stream_cancelled(cause: &Value) -> Completion {
    let message = "The pending stream has been canceled";
    let error = js::coded_error(ErrorKind::Error, "ERR_HTTP2_STREAM_CANCEL", message).into_value();
    if js::to_boolean(cause) {
        let reason = js::to_string(&js::get_v_at(cause, js::site!("message"))?)?;
        let message = format!("{message} (caused by: {reason})");
        js::put_value_at(&error, js::site!("message"), message.into())?;
        js::put_value_at(&error, js::site!("cause"), cause.clone())?;
    }
    Ok(error)
}

/// The error for a setting that isn't in its range, if there is one.
#[cold]
pub(super) fn invalid_setting(name: &str, actual: &Value, range: Option<(f64, f64)>) -> Throw {
    let made = || {
        let kind = if range.is_some() {
            ErrorKind::Range
        } else {
            ErrorKind::Type
        };
        let shown = js::to_string(actual)?;
        let message = format!("Invalid value for setting \"{name}\": {shown}");
        let error = js::coded_error(kind, "ERR_HTTP2_INVALID_SETTING_VALUE", &message);
        if let Value::Object(error) = error.value() {
            error.define_value("actual", actual.clone(), Attributes::ALL);
            if let Some((least, most)) = range {
                error.define_value("min", least, Attributes::ALL);
                error.define_value("max", most, Attributes::ALL);
            }
        }
        Ok(error)
    };
    made().unwrap_or_else(|error| error)
}

/// What is wrong by its number in the protocol, in nghttp2's words.
fn describe(fault: Fault) -> &'static str {
    match fault {
        Fault::Protocol => "Protocol error",
        Fault::NoStreamId => "No more Stream ID available",
        Fault::StreamClosed => "Stream was already closed or invalid",
        Fault::StreamClosing => "Stream is closing",
        Fault::StreamShut => "The transmission is not allowed for this stream",
        Fault::StartNotAllowed => "request HEADERS is not allowed",
        Fault::FrameSize => "The length of the frame is invalid",
        Fault::FlowControl => "Flow control error",
        Fault::PushDisabled => "Server push is disabled by peer",
        Fault::DataExists => "DATA or HEADERS frame has already been submitted for the stream",
        Fault::SessionClosing => "The current session is closing",
        Fault::InvalidHeader => "Invalid HTTP header field was received",
        Fault::InvalidMessage => "Violation in HTTP messaging rule",
        Fault::RefusedStream => "Stream was refused",
        Fault::CallbackFailed => "The user callback function failed",
        Fault::BadMagic => "Received bad client magic byte string",
        Fault::Flooded => "Flooding was detected in this HTTP/2 session, and it must be closed",
        Fault::TooManyContinuations => "Too many CONTINUATION frames following a HEADER frame",
    }
}

fn show(call: &Call<'_>) -> Completion {
    let part = |site| js::to_string(&js::get_v_at(call.this, site)?);
    let name = part(js::site!("name"))?;
    let (code, message) = (part(js::site!("code"))?, part(js::site!("message"))?);
    Ok(format!("{name} [{code}]: {message}").into())
}

/// The prototype of `NghttpError`, whose objects only the module makes.
fn prototype() -> Completion<Object> {
    let class = crate::exports!({
        let parent = js::host_global_at(js::site!("Error"))?;
        let (class, prototype) = js::native_class("NghttpError", 1, parent.as_object(), |_| {
            Err(js::type_error("Illegal constructor"))
        })?;
        prototype.define_methods(&[("toString", 0, show)]);
        class
    });
    let prototype = js::get_v_at(&class.into(), js::site!("prototype"))?;
    Ok(prototype.as_object().cloned().unwrap_or_default())
}

/// An error of the protocol.
pub(crate) fn fault(fault: Fault) -> Completion {
    faulty(fault, describe(fault), "ERR_HTTP2_ERROR")
}

/// The error of a session that had more frames which aren't valid than it may.
pub(super) fn too_many_invalid_frames(fault: Fault) -> Completion {
    let message = "Too many invalid HTTP/2 frames";
    faulty(fault, message, "ERR_HTTP2_TOO_MANY_INVALID_FRAMES")
}

fn faulty(fault: Fault, message: &str, code: &str) -> Completion {
    let error = js::error_object(ErrorKind::Error, message);
    error.set_prototype_of(Some(prototype()?))?;
    error.define_value("code", code, Attributes::ALL);
    error.define_value("errno", fault as i32, Attributes::ALL);
    Ok(error.into())
}

/// Checks an object that may be left out.
pub(crate) fn check_optional_object(value: &Value, name: &str) -> Completion<()> {
    check_optional(value, name, "of type object")
}

/// The same with what the error says that it must be.
pub(crate) fn check_optional(value: &Value, name: &str, expected: &str) -> Completion<()> {
    if value.is_undefined() || is_object(value) && !js::is_array(value)? {
        return Ok(());
    }
    // `typeof` of a function isn't `"object"`.
    Err(invalid_type(name, expected, value))
}

/// Checks an array that may be left out.
pub(crate) fn check_optional_array(value: &Value, name: &str) -> Completion<()> {
    if value.is_undefined() || js::is_array(value)? {
        return Ok(());
    }
    Err(invalid_type(name, "an instance of Array", value))
}
