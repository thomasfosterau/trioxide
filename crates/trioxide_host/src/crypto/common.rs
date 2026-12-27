//! What the parts of `node:crypto` share: its arguments, encodings and errors.

use trioxide_ecma::{self as js, Completion, ErrorKind, JsString, Object, Throw, Value};

use crate::{
    buffer::{self, Encoding, checked_encoding, decode, encode},
    common::get,
    errors, reactor,
    util::types::is_view,
};

/// The largest integer that C's `int` has.
pub(crate) const INT32: f64 = 2_147_483_647.0;
pub(crate) const UINT32: f64 = 4_294_967_295.0;

/// Whether a value is a buffer or a view of one.
pub(crate) fn is_buffer(value: &Value) -> bool {
    js::with_bytes(value, |_| ()).is_some()
}

/// The bytes of a buffer or a view of one.
pub(crate) fn bytes_of(value: &Value) -> Option<Vec<u8>> {
    js::with_bytes(value, <[u8]>::to_vec)
}

/// `ERR_INVALID_ARG_TYPE` for something that has neither text nor bytes.
#[cold]
pub(crate) fn no_bytes(name: &str, value: &Value) -> Throw {
    let expected = "of type string or an instance of ArrayBuffer, Buffer, TypedArray, or DataView";
    errors::invalid_type(name, expected, value)
}

/// The bytes of a string in an encoding, or those that a value already is.
pub(crate) fn to_bytes(value: &Value, name: &str, encoding: &Value) -> Completion<Vec<u8>> {
    if let Value::String(text) = value {
        let encoding = match encoding {
            Value::String(name) if name.is_empty() || *name == *"buffer" => Encoding::Utf8,
            Value::String(_) => checked_encoding(encoding)?,
            _ => Encoding::Utf8,
        };
        return Ok(encode(text, encoding));
    }
    bytes_of(value).ok_or_else(|| no_bytes(name, value))
}

/// Reads the bytes of a chunk of data, whose encoding is UTF-8 if it isn't a known one.
pub(crate) fn with_chunk<T>(
    data: &Value,
    encoding: &Value,
    name: &str,
    read: impl FnOnce(&[u8]) -> T,
) -> Completion<T> {
    let Value::String(text) = data else {
        if is_view(data)
            && let Some(result) = js::with_bytes(data, read)
        {
            return Ok(result);
        }
        let expected = "of type string or an instance of Buffer, TypedArray, or DataView";
        return Err(errors::invalid_type(name, expected, data));
    };
    let known = match encoding {
        Value::String(name) => Encoding::named(name).unwrap_or(Encoding::Utf8),
        _ => Encoding::Utf8,
    };
    if known == Encoding::Hex && text.len() % 2 != 0 {
        let reason = format!("is invalid for data of length {}", text.len());
        return Err(errors::invalid_value("encoding", encoding, &reason));
    }
    Ok(match text.as_ascii() {
        Some(text) if known == Encoding::Utf8 => read(text.as_bytes()),
        _ => read(&encode(text, known)),
    })
}

/// Bytes as a `Buffer`, or as text if there is an encoding.
pub(crate) fn encoded(bytes: Vec<u8>, encoding: &Value) -> Completion {
    if !js::to_boolean(encoding) || matches!(encoding, Value::String(name) if *name == *"buffer") {
        return Ok(buffer::create(bytes));
    }
    Ok(decode(&bytes, checked_encoding(encoding)?).into())
}

/// An option that is a string, if there is one.
pub(crate) fn string_option(options: &Value, key: &str) -> Completion {
    if options.is_nullish() {
        return Ok(Value::Undefined);
    }
    let value = get(options, key)?;
    if !value.is_nullish() {
        errors::check_string(&value, &format!("options.{key}"))?;
    }
    Ok(value)
}

/// What the codes of some libraries of OpenSSL's start with.
const LIBRARIES: [(&str, &str); 6] = [
    ("Diffie-Hellman routines", "DH_"),
    ("PEM routines", "PEM_"),
    ("asn1 encoding routines", "ASN1_"),
    ("common libcrypto routines", "CRYPTO_"),
    ("digital envelope routines", "EVP_"),
    ("rsa routines", "RSA_"),
];

/// An error of OpenSSL's, which Node passes on.
#[cold]
pub(crate) fn openssl_error(number: &str, library: &str, reason: &str) -> Throw {
    let start = LIBRARIES.iter().find(|(name, _)| *name == library);
    let start = start.map_or("", |(_, start)| start);
    let code = format!(
        "ERR_OSSL_{start}{}",
        reason.replace(' ', "_").to_uppercase()
    );
    let message = format!("error:{number}:{library}::{reason}");
    let error = js::error_object(ErrorKind::Error, &message);
    for (name, value) in [("library", library), ("reason", reason), ("code", &code)] {
        error.define_value(name, value, js::Attributes::ALL);
    }
    Throw::new(error.into())
}

/// An `Error` without a code.
#[cold]
pub(crate) fn plain_error(message: &str) -> Throw {
    Throw::new(js::error_object(ErrorKind::Error, message).into())
}

/// An `Error` with a code of `node:crypto`'s.
#[cold]
pub(crate) fn crypto_error(code: &str, message: &str) -> Throw {
    js::coded_error(ErrorKind::Error, &format!("ERR_CRYPTO_{code}"), message)
}

/// `ERR_CRYPTO_INVALID_STATE`.
#[cold]
pub(crate) fn invalid_state(name: Option<&str>) -> Throw {
    let message = match name {
        Some(name) => format!("Invalid state for operation {name}"),
        None => "Invalid state".to_owned(),
    };
    crypto_error("INVALID_STATE", &message)
}

/// `ERR_CRYPTO_INVALID_DIGEST`.
#[cold]
pub(crate) fn unsupported_digest(name: &JsString) -> Throw {
    let message = format!("Invalid digest: {name}");
    js::coded_error(ErrorKind::Type, "ERR_CRYPTO_INVALID_DIGEST", &message)
}

/// Fills bytes with random ones from the system.
pub(crate) fn fill(bytes: &mut [u8]) {
    getrandom::fill(bytes).expect("the system has random numbers");
}

/// New random bytes.
pub(crate) fn random(length: usize) -> Vec<u8> {
    let mut bytes = vec![0; length];
    fill(&mut bytes);
    bytes
}

/// A list of strings.
pub(crate) fn names<T: AsRef<str>>(names: impl IntoIterator<Item = T>) -> Value {
    let names = names.into_iter().map(|name| Value::from(name.as_ref()));
    js::create_array_from_list(names).into()
}

/// Calls back with `null` and values, or with an error.
pub(crate) fn call_back(callback: &Value, outcome: Completion<Vec<Value>>) -> Completion {
    let arguments = match outcome {
        Ok(mut values) => {
            values.insert(0, Value::Null);
            values
        }
        Err(error) => vec![error.into_value()],
    };
    js::call(callback, &Value::Undefined, &arguments)
}

/// Calls back later with what is known already.
pub(crate) fn call_back_later(kind: &str, callback: &Value, outcome: Completion<Vec<Value>>) {
    let callback = callback.clone();
    js::queue_event(js::bind_task(kind, move || call_back(&callback, outcome)));
}

/// Does what takes long and returns what `finish` makes of it, or does it on another thread and
/// calls back if there is a function for that. `kind` is what `async_hooks` calls it.
pub(crate) fn work<T: Send + 'static>(
    kind: &str,
    callback: Option<&Value>,
    work: impl FnOnce() -> T + Send + 'static,
    finish: impl FnOnce(T) -> Completion + 'static,
) -> Completion {
    let Some(callback) = callback else {
        return finish(work());
    };
    let callback = callback.clone();
    reactor::perform(kind, work, move |outcome| {
        call_back(&callback, finish(outcome).map(|value| vec![value]))
    });
    Ok(Value::Undefined)
}

/// A class whose objects are streams if the program uses streams, and its prototype.
pub(crate) fn stream_class(
    name: &str,
    length: u32,
    parent: &str,
    code: js::Code,
) -> Completion<(Object, Object)> {
    let parent = crate::optional::part(&parent.into());
    js::native_class(name, length, parent.as_object(), code)
}

/// Does what the constructor of a [`stream_class`]'s parent does.
pub(crate) fn start_stream(object: &Object, parent: &str, options: &Value) -> Completion<()> {
    let parent = crate::optional::part(&parent.into());
    if !parent.is_undefined() {
        js::call(&parent, &object.into(), std::slice::from_ref(options))?;
    }
    Ok(())
}

/// `this.push(value)`.
pub(crate) fn push(stream: &Value, value: Value) -> Completion {
    js::Method::member(stream, js::site!("push"))?.call(&[value], "this.push")
}
