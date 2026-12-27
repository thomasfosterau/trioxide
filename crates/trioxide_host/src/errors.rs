//! `native:errors`: the errors of Node's modules, which are built-in ones with a `code`, and the
//! checks of arguments that throw them.

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Throw, Value};

/// How a value is shown in an error, cut off if it is long.
fn shown(value: &Value, most: usize, kept: usize) -> String {
    let text = js::inspect(value);
    if text.encode_utf16().count() <= most {
        return text;
    }
    let units: Vec<u16> = text.encode_utf16().take(kept).collect();
    format!("{}...", String::from_utf16_lossy(&units))
}

/// What an error says that a function got instead of what it takes.
pub(crate) fn describe_received(value: &Value) -> Completion<String> {
    if value.is_nullish() {
        return Ok(format!(" Received {}", js::inspect(value)));
    }
    if let Value::Object(object) = value {
        if object.is_callable() {
            let name = js::to_string(&js::get_v_at(value, js::site!("name"))?)?;
            return Ok(format!(" Received function {name}"));
        }
        let constructor = js::get_v_at(value, js::site!("constructor"))?;
        if !constructor.is_nullish() {
            let name = js::get_v_at(&constructor, js::site!("name"))?;
            if js::to_boolean(&name) {
                let name = js::to_string(&name)?;
                return Ok(format!(" Received an instance of {name}"));
            }
        }
        let options = js::Object::new();
        options.literal_property(js::key!("depth"), (-1).into());
        let text = js::inspect_with_options(value, &options.into())?;
        return Ok(format!(" Received {text}"));
    }
    let kind = js::to_string(&js::typeof_operator(value))?;
    Ok(format!(" Received type {kind} ({})", shown(value, 28, 25)))
}

fn kind_of(name: &str) -> &'static str {
    if name.contains('.') {
        "property"
    } else {
        "argument"
    }
}

/// `ERR_INVALID_ARG_TYPE`. `expected` completes "must be".
#[cold]
pub(crate) fn invalid_type(name: &str, expected: &str, value: &Value) -> Throw {
    let received = match describe_received(value) {
        Ok(received) => received,
        Err(error) => return error,
    };
    let name = if name.ends_with(" argument") {
        name.to_owned()
    } else {
        format!("\"{name}\" {}", kind_of(name))
    };
    let message = format!("The {name} must be {expected}.{received}");
    js::coded_error(ErrorKind::Type, "ERR_INVALID_ARG_TYPE", &message)
}

/// `ERR_INVALID_ARG_VALUE`.
#[cold]
pub(crate) fn invalid_value(name: &str, value: &Value, reason: &str) -> Throw {
    let message = format!(
        "The {} '{name}' {reason}. Received {}",
        kind_of(name),
        shown(value, 128, 128)
    );
    js::coded_error(ErrorKind::Type, "ERR_INVALID_ARG_VALUE", &message)
}

/// A Number with a `_` before each third digit from the end, if it's a large integer.
fn shown_number(number: f64) -> String {
    let text = js::number_to_string(number).to_string();
    if number.fract() != 0.0 || !number.is_finite() || number.abs() <= 2_f64.powi(32) {
        return text;
    }
    with_separators(&text)
}

fn with_separators(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 4 / 3);
    for (index, digit) in text.char_indices() {
        let left = text.len() - index;
        let follows_digit = text[..index].ends_with(|it: char| it.is_ascii_digit());
        let is_rest = text[index..].bytes().all(|it| it.is_ascii_digit());
        if follows_digit && is_rest && left.is_multiple_of(3) {
            out.push('_');
        }
        out.push(digit);
    }
    out
}

/// `ERR_OUT_OF_RANGE`. `range` completes "It must be".
#[cold]
pub(crate) fn out_of_range(name: &str, range: &str, value: &Value) -> Throw {
    let shown = match value {
        Value::Number(number) => shown_number(number.get()),
        Value::BigInt(value) => {
            let text = value.to_text(10);
            let is_large = value.small().is_none_or(|it| it.unsigned_abs() > 1 << 32);
            format!(
                "{}n",
                if is_large {
                    with_separators(&text)
                } else {
                    text
                }
            )
        }
        value => js::inspect(value),
    };
    let message =
        format!("The value of \"{name}\" is out of range. It must be {range}. Received {shown}");
    js::coded_error(ErrorKind::Range, "ERR_OUT_OF_RANGE", &message)
}

/// An argument that has to be a String.
#[inline]
pub(crate) fn check_string<'v>(value: &'v Value, name: &str) -> Completion<&'v js::JsString> {
    match value {
        Value::String(text) => Ok(text),
        _ => Err(invalid_type(name, "of type string", value)),
    }
}

/// An argument that has to be a function.
#[cfg(feature = "events")]
#[inline]
pub(crate) fn check_function(value: &Value, name: &str) -> Completion<()> {
    if value.as_object().is_some_and(js::Object::is_callable) {
        return Ok(());
    }
    Err(invalid_type(name, "of type function", value))
}

/// An argument that has to be a Boolean.
#[cfg(feature = "events")]
pub(crate) fn check_boolean(value: &Value, name: &str) -> Completion<()> {
    match value {
        Value::Boolean(_) => Ok(()),
        _ => Err(invalid_type(name, "of type boolean", value)),
    }
}

/// An argument that has to be an object, and no array.
pub(crate) fn check_object(value: &Value, name: &str) -> Completion<()> {
    let is_object = value.as_object().is_some_and(|it| !it.is_callable()) && !js::is_array(value)?;
    if is_object {
        return Ok(());
    }
    Err(invalid_type(name, "of type object", value))
}

/// An argument that has to be an integer in a range.
pub(crate) fn check_integer(value: &Value, name: &str, least: f64, most: f64) -> Completion<f64> {
    let Value::Number(number) = value else {
        return Err(invalid_type(name, "of type number", value));
    };
    let number = number.get();
    if !js::is_integer(number) {
        return Err(out_of_range(name, "an integer", value));
    }
    if number < least || number > most {
        let bound = |it| js::number_to_string(it);
        let range = format!(">= {} && <= {}", bound(least), bound(most));
        return Err(out_of_range(name, &range, value));
    }
    Ok(number)
}

/// An argument that has to be a Number in a range, which `NaN` is in none of.
pub(crate) fn check_number(value: &Value, name: &str, least: f64, most: f64) -> Completion<f64> {
    let Value::Number(number) = value else {
        return Err(invalid_type(name, "of type number", value));
    };
    let number = number.get();
    if number >= least && number <= most {
        return Ok(number);
    }
    let bound = |it| js::number_to_string(it);
    let range = match (least, most) {
        (least, f64::INFINITY) => format!(">= {}", bound(least)),
        (least, most) => format!(">= {} && <= {}", bound(least), bound(most)),
    };
    Err(out_of_range(name, &range, value))
}

/// The integers that Numbers hold exactly go up to this.
pub(crate) const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// `AbortError`, the class of the errors of operations that were aborted.
fn abort_error_class() -> Completion<js::Object> {
    let class = || -> Completion<js::Object> {
        let parent = js::host_global_at(js::site!("Error"))?;
        let parent = parent.as_object().cloned().unwrap_or_default();
        let (class, _) = js::native_class("AbortError", 0, Some(&parent), |call| {
            let message = match call.borrowed(0) {
                Value::Undefined => "The operation was aborted".into(),
                message => js::to_string(message)?,
            };
            let error = js::error_object(ErrorKind::Error, &message.to_string());
            let prototype = js::get_v_at(&call.function.into(), js::site!("prototype"))?;
            let default = prototype.as_object().cloned().unwrap_or_default();
            error.set_prototype_of(Some(js::prototype_for(call, &default)?))?;
            if call.borrowed(1).as_object().is_some()
                && js::has_property_at(call.borrowed(1), js::site!("cause"))?
            {
                let cause = js::get_v_at(call.borrowed(1), js::site!("cause"))?;
                error.define_value("cause", cause, Attributes::HIDDEN);
            }
            error.define_value("code", "ABORT_ERR", Attributes::ALL);
            error.define_value("name", "AbortError", Attributes::ALL);
            Ok(error.into())
        })?;
        Ok(class)
    };
    Ok(crate::exports!(class()?))
}

/// `AbortError`.
pub fn abort_error_type(_: &Call<'_>) -> Completion {
    Ok(abort_error_class()?.into())
}

/// The error of an operation that a signal aborted, with the reason that it gave.
#[cfg(feature = "events")]
pub(crate) fn abort_error(cause: Option<&Value>) -> Completion {
    let class = abort_error_class()?.into();
    let mut given = vec![Value::Undefined];
    if let Some(cause) = cause {
        let options = js::object_literal(js::literal![js::key!("cause")], [cause.clone()]);
        given.push(options.into());
    }
    js::evaluate_new(&class, &given, "AbortError")
}

fn argument_text(call: &Call<'_>, index: usize) -> Completion<String> {
    Ok(js::to_string(call.borrowed(index))?.to_string())
}

/// `coded(Base, code, message)`: a new error of the class with a code, which its stack shows after
/// its name.
pub fn coded(call: &Call<'_>) -> Completion {
    let error = js::evaluate_new(call.borrowed(0), &[call.argument(2)], "Base")?;
    if let Value::Object(object) = &error {
        js::set_error_code(object, &argument_text(call, 1)?)?;
    }
    Ok(error)
}

/// `received(value)`.
pub fn received(call: &Call<'_>) -> Completion {
    Ok(describe_received(call.borrowed(0))?.into())
}

/// `invalid_argument_type(name, expected, value)`.
pub fn invalid_argument_type(call: &Call<'_>) -> Completion {
    let (name, expected) = (argument_text(call, 0)?, argument_text(call, 1)?);
    Ok(invalid_type(&name, &expected, call.borrowed(2)).into_value())
}

/// `invalid_argument_value(name, value, reason)`.
pub fn invalid_argument_value(call: &Call<'_>) -> Completion {
    let name = argument_text(call, 0)?;
    let reason = match call.borrowed(2) {
        Value::Undefined => "is invalid".to_owned(),
        reason => js::to_string(reason)?.to_string(),
    };
    Ok(invalid_value(&name, call.borrowed(1), &reason).into_value())
}

/// `not_in_range(name, range, value)`.
pub fn not_in_range(call: &Call<'_>) -> Completion {
    let (name, range) = (argument_text(call, 0)?, argument_text(call, 1)?);
    Ok(out_of_range(&name, &range, call.borrowed(2)).into_value())
}

/// What each of the system's errors is, in libuv's words.
const DESCRIPTIONS: &[(&str, &str)] = &[
    ("E2BIG", "argument list too long"),
    ("EACCES", "permission denied"),
    ("EADDRINUSE", "address already in use"),
    ("EADDRNOTAVAIL", "address not available"),
    ("EAFNOSUPPORT", "address family not supported"),
    ("EAGAIN", "resource temporarily unavailable"),
    ("EAI_ADDRFAMILY", "address family not supported"),
    ("EAI_AGAIN", "temporary failure"),
    ("EAI_BADFLAGS", "bad ai_flags value"),
    ("EAI_BADHINTS", "invalid value for hints"),
    ("EAI_CANCELED", "request canceled"),
    ("EAI_FAIL", "permanent failure"),
    ("EAI_FAMILY", "ai_family not supported"),
    ("EAI_MEMORY", "out of memory"),
    ("EAI_NODATA", "no address"),
    ("EAI_NONAME", "unknown node or service"),
    ("EAI_OVERFLOW", "argument buffer overflow"),
    ("EAI_PROTOCOL", "resolved protocol is unknown"),
    ("EAI_SERVICE", "service not available for socket type"),
    ("EAI_SOCKTYPE", "socket type not supported"),
    ("EALREADY", "connection already in progress"),
    ("EBADF", "bad file descriptor"),
    ("EBUSY", "resource busy or locked"),
    ("ECANCELED", "operation canceled"),
    ("ECHARSET", "invalid Unicode character"),
    ("ECONNABORTED", "software caused connection abort"),
    ("ECONNREFUSED", "connection refused"),
    ("ECONNRESET", "connection reset by peer"),
    ("EDESTADDRREQ", "destination address required"),
    ("EEXIST", "file already exists"),
    ("EFAULT", "bad address in system call argument"),
    ("EFBIG", "file too large"),
    ("EFTYPE", "inappropriate file type or format"),
    ("EHOSTDOWN", "host is down"),
    ("EHOSTUNREACH", "host is unreachable"),
    ("EILSEQ", "illegal byte sequence"),
    ("EINTR", "interrupted system call"),
    ("EINVAL", "invalid argument"),
    ("EIO", "i/o error"),
    ("EISCONN", "socket is already connected"),
    ("EISDIR", "illegal operation on a directory"),
    ("ELOOP", "too many symbolic links encountered"),
    ("EMFILE", "too many open files"),
    ("EMLINK", "too many links"),
    ("EMSGSIZE", "message too long"),
    ("ENAMETOOLONG", "name too long"),
    ("ENETDOWN", "network is down"),
    ("ENETUNREACH", "network is unreachable"),
    ("ENFILE", "file table overflow"),
    ("ENOBUFS", "no buffer space available"),
    ("ENODATA", "no data available"),
    ("ENODEV", "no such device"),
    ("ENOENT", "no such file or directory"),
    ("ENOEXEC", "exec format error"),
    ("ENOMEM", "not enough memory"),
    ("ENONET", "machine is not on the network"),
    ("ENOPROTOOPT", "protocol not available"),
    ("ENOSPC", "no space left on device"),
    ("ENOSYS", "function not implemented"),
    ("ENOTCONN", "socket is not connected"),
    ("ENOTDIR", "not a directory"),
    ("ENOTEMPTY", "directory not empty"),
    ("ENOTSOCK", "socket operation on non-socket"),
    ("ENOTSUP", "operation not supported on socket"),
    ("ENOTTY", "inappropriate ioctl for device"),
    ("ENXIO", "no such device or address"),
    ("EOF", "end of file"),
    ("EOVERFLOW", "value too large for defined data type"),
    ("EPERM", "operation not permitted"),
    ("EPIPE", "broken pipe"),
    ("EPROTO", "protocol error"),
    ("EPROTONOSUPPORT", "protocol not supported"),
    ("EPROTOTYPE", "protocol wrong type for socket"),
    ("ERANGE", "result too large"),
    ("EREMOTEIO", "remote I/O error"),
    ("EROFS", "read-only file system"),
    ("ESHUTDOWN", "cannot send after transport endpoint shutdown"),
    ("ESOCKTNOSUPPORT", "socket type not supported"),
    ("ESPIPE", "invalid seek"),
    ("ESRCH", "no such process"),
    ("ETIMEDOUT", "connection timed out"),
    ("ETXTBSY", "text file is busy"),
    ("EUNATCH", "protocol driver not attached"),
    ("EXDEV", "cross-device link not permitted"),
    ("UNKNOWN", "unknown error"),
];

/// `descriptions()`: an object with what each of the system's errors is.
pub fn descriptions(_: &Call<'_>) -> Completion {
    let object = js::Object::create(None);
    for (code, description) in DESCRIPTIONS {
        object.literal_property((*code).into(), (*description).into());
    }
    Ok(object.into())
}

fn describe(code: &str) -> &'static str {
    let found = DESCRIPTIONS.iter().find(|(own, _)| *own == code);
    found.map_or("unknown error", |(_, description)| description)
}

/// `describe_system_error(code)`.
pub fn describe_system_error(call: &Call<'_>) -> Completion {
    Ok(describe(&argument_text(call, 0)?).into())
}

/// An error with these properties after its message, where `undefined` is none.
fn system<const N: usize>(message: &str, properties: [(&str, Value); N]) -> Value {
    let error = js::error_object(ErrorKind::Error, message);
    for (name, value) in properties {
        if !value.is_undefined() {
            error.define_value(name, value, Attributes::ALL);
        }
    }
    error.into()
}

/// `system_error([code, errno], syscall, address, port)`: the error of a system call.
pub fn system_error(call: &Call<'_>) -> Completion {
    let syscall = argument_text(call, 1)?;
    failed_call(
        call.borrowed(0),
        &syscall,
        call.argument(2),
        call.argument(3),
    )
}

/// The same for the code of a module. `address` and `port` can be `undefined`.
pub(crate) fn failed_call(
    failure: &Value,
    syscall: &str,
    address: Value,
    port: Value,
) -> Completion {
    let code = js::get_element_at(failure, 0)?;
    let errno = js::get_element_at(failure, 1)?;
    let name = js::to_string(&code)?.to_string();
    let mut message = format!("{syscall} {name}");
    let port = if address.is_undefined() {
        Value::Undefined
    } else {
        // These report only the code.
        if !matches!(syscall, "bind" | "connect" | "send") {
            message = format!("{message}: {}", describe(&name));
        }
        message = format!("{message} {}", js::to_string(&address)?);
        // Sockets with a path have no port, or -1 if a server fails.
        if !port.is_undefined() && js::to_number(&port)? >= 0.0 {
            message = format!("{message}:{}", js::to_string(&port)?);
        }
        port
    };
    let properties = [
        ("errno", errno),
        ("code", code),
        ("syscall", syscall.into()),
        ("address", address),
        ("port", port),
    ];
    Ok(system(&message, properties))
}

/// `file_error([code, errno, syscall], path, dest)`: the error of an operation on a file, given
/// what `native:fs` says went wrong.
pub fn file_error(call: &Call<'_>) -> Completion {
    let part = |index| js::get_element_at(call.borrowed(0), index);
    let (code, errno, syscall) = (part(0)?, part(1)?, part(2)?);
    let (path, dest) = (call.argument(1), call.argument(2));
    let name = js::to_string(&code)?.to_string();
    let mut message = format!("{name}: {}, {}", describe(&name), js::to_string(&syscall)?);
    if !path.is_undefined() {
        message = format!("{message} '{}'", js::to_string(&path)?);
    }
    if !dest.is_undefined() {
        message = format!("{message} -> '{}'", js::to_string(&dest)?);
    }
    let properties = [
        ("errno", errno),
        ("code", code),
        ("syscall", syscall),
        ("path", path),
        ("dest", dest),
    ];
    Ok(system(&message, properties))
}

#[cfg(test)]
mod tests {
    use super::shown_number;

    #[test]
    fn large_integers_have_separators() {
        let shown = [1e10, -5e9, 4_294_967_296.0, 1e21, 5e9 + 0.5].map(shown_number);
        let expected = [
            "10_000_000_000",
            "-5_000_000_000",
            "4294967296",
            "1e+21",
            "5000000000.5",
        ];
        assert_eq!(shown, expected);
    }
}
