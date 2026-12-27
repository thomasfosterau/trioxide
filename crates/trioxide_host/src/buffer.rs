//! `node:buffer`: `Buffer`, whose objects are `Uint8Array`s with more methods.

mod encoding;
mod make;
mod methods;
mod numbers;

use std::cell::{Cell, OnceCell};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, JsString, Object, Throw, Value,
};

use crate::errors;
#[cfg(any(feature = "tcp", feature = "udp"))]
pub(crate) use encoding::append;
#[cfg(any(feature = "child_process", feature = "http1"))]
pub(crate) use encoding::byte_length;
pub(crate) use encoding::{BASE64, Encoding, decode, encode, encode_base64, latin1};

/// The most bytes that a buffer can have according to Node.
const MOST: f64 = errors::MAX_SAFE_INTEGER;
/// The most code units that a string can have according to Node.
const MOST_UNITS: u32 = 536_870_888;

/// `Buffer`, and what buffers are made with, which has the same prototype.
struct Classes {
    buffer: Object,
    fast: Object,
    prototype: Object,
}

thread_local! {
    static CLASSES: OnceCell<Classes> = const { OnceCell::new() };
    /// `INSPECT_MAX_BYTES`.
    static MOST_SHOWN: Cell<f64> = const { Cell::new(50.0) };
}

fn classes<T>(read: impl FnOnce(&Classes) -> T) -> T {
    CLASSES.with(|classes| {
        if let Some(classes) = classes.get() {
            return read(classes);
        }
        let made = make_classes();
        read(classes.get_or_init(|| made))
    })
}

fn make_classes() -> Classes {
    let array = js::uint8_array_constructor();
    let (fast, prototype) = js::native_class("FastBuffer", 3, Some(&array), construct_fast)
        .expect("the class it extends has a prototype");
    let (buffer, _) = js::native_class("Buffer", 3, Some(&array), construct)
        .expect("the class it extends has a prototype");
    let own_prototype = Attributes {
        writable: true,
        ..Attributes::NONE
    };
    buffer.define_value("prototype", &prototype, own_prototype);
    prototype.define_value("constructor", &buffer, Attributes::HIDDEN);
    make::define(&buffer);
    methods::define(&prototype);
    numbers::define(&prototype);
    Classes {
        buffer,
        fast,
        prototype,
    }
}

/// What new buffers inherit from.
pub(crate) fn prototype() -> Object {
    classes(|it| it.prototype.clone())
}

/// `Buffer`.
pub(crate) fn constructor() -> Object {
    classes(|it| it.buffer.clone())
}

/// A new `Buffer`.
pub(crate) fn create(bytes: Vec<u8>) -> Value {
    js::uint8_array(bytes, prototype()).into()
}

/// A `Buffer` of a part of an `ArrayBuffer`, which has to be in bounds.
fn create_view(of: Object, offset: usize, length: usize) -> Value {
    js::uint8_view(of, offset, length, prototype()).into()
}

/// Whether a value is a `Buffer`, and not of a class that extends it.
#[cfg(feature = "streams")]
pub(crate) fn is_plain(value: &Value) -> Completion<bool> {
    let own = js::object_prototype_of(value)?;
    let is_buffer = own.as_object() == Some(&prototype());
    Ok(is_buffer && js::with_bytes(value, |_| ()).is_some())
}

/// Whether a value is an instance of `Buffer`.
pub(crate) fn is_buffer(value: &Value) -> Completion<bool> {
    let Value::Object(object) = value else {
        return Ok(false);
    };
    let prototype = prototype();
    let mut next = object.get_prototype_of()?;
    while let Some(own) = next {
        if own == prototype {
            return Ok(true);
        }
        next = own.get_prototype_of()?;
    }
    Ok(false)
}

fn construct_fast(call: &Call<'_>) -> Completion {
    let Some(new_target) = call.new_target else {
        let message = "Class constructor FastBuffer cannot be invoked without 'new'";
        return Err(js::type_error(message));
    };
    let made = js::uint8_array_constructor().construct(call.arguments, new_target)?;
    Ok(made.into())
}

/// `Buffer(value, encodingOrOffset, length)`, which is deprecated.
fn construct(call: &Call<'_>) -> Completion {
    if let value @ Value::Number(_) = call.borrowed(0) {
        if let Value::String(_) = call.borrowed(1) {
            return Err(errors::invalid_type("string", "of type string", value));
        }
        return make::alloc(call);
    }
    make::from(call)
}

const BYTES: &str = "an instance of Buffer or Uint8Array";

fn check_bytes(value: &Value, name: &str) -> Completion<()> {
    if js::is_uint8_array(value) {
        return Ok(());
    }
    Err(errors::invalid_type(name, BYTES, value))
}

#[cold]
fn unknown_encoding(name: &JsString) -> Throw {
    let message = format!("Unknown encoding: {name}");
    js::coded_error(ErrorKind::Type, "ERR_UNKNOWN_ENCODING", &message)
}

/// The encoding that an argument names, UTF-8 if it's `undefined`.
pub(crate) fn checked_encoding(value: &Value) -> Completion<Encoding> {
    match value {
        Value::Undefined => Ok(Encoding::Utf8),
        Value::String(name) => Encoding::named(name).ok_or_else(|| unknown_encoding(name)),
        value => {
            let name = js::to_string(value)?;
            Encoding::named(&name).ok_or_else(|| unknown_encoding(&name))
        }
    }
}

/// `ERR_BUFFER_OUT_OF_BOUNDS`, for an argument or in general.
#[cold]
fn out_of_bounds(name: Option<&str>) -> Throw {
    let message = match name {
        Some(name) => format!("\"{name}\" is outside of buffer bounds"),
        None => "Attempt to access memory outside buffer bounds".to_owned(),
    };
    js::coded_error(ErrorKind::Range, "ERR_BUFFER_OUT_OF_BOUNDS", &message)
}

/// Reads the bytes of `this`.
#[inline]
fn own_bytes<T>(call: &Call<'_>, read: impl FnOnce(&[u8]) -> T) -> Completion<T> {
    js::with_bytes(call.this, read).ok_or_else(not_a_buffer)
}

/// Changes the bytes of `this`.
#[inline]
fn change_bytes<T>(call: &Call<'_>, write: impl FnOnce(&mut [u8]) -> T) -> Completion<T> {
    js::with_bytes_mut(call.this, write).ok_or_else(not_a_buffer)
}

#[cold]
fn not_a_buffer() -> Throw {
    js::coded_error(
        ErrorKind::Type,
        "ERR_INVALID_ARG_TYPE",
        "argument must be a buffer",
    )
}

/// A Number that is no less than 0 as an index.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "saturates"
)]
fn index(number: f64) -> usize {
    number as usize
}

/// A length as a Number.
#[expect(clippy::cast_precision_loss, reason = "no buffer is that long")]
fn number(length: usize) -> f64 {
    length as f64
}

/// `new FastBuffer()`, or of `length` zeros.
fn zeros(length: f64) -> Completion {
    let length = index(length);
    let mut bytes = Vec::new();
    if bytes.try_reserve_exact(length).is_err() {
        return Err(js::range_error("Array buffer allocation failed"));
    }
    bytes.resize(length, 0);
    Ok(create(bytes))
}

/// `from_string(text, encoding)`.
pub fn from_string(call: &Call<'_>) -> Completion {
    let text = crate::text(call, 0)?;
    Ok(create(encode(&text, Encoding::of(call, 1))))
}

/// `to_string(view, encoding)`.
pub fn to_string(call: &Call<'_>) -> Completion {
    let encoding = Encoding::of(call, 1);
    let text = js::with_bytes(call.borrowed(0), |bytes| decode(bytes, encoding));
    Ok(text.unwrap_or_else(JsString::empty).into())
}

/// `SlowBuffer(size)`, which is deprecated.
fn slow_buffer(call: &Call<'_>) -> Completion {
    zeros(errors::check_number(call.borrowed(0), "size", 0.0, MOST)?)
}

/// What `isUtf8` and `isAscii` look at.
fn check_input(call: &Call<'_>, check: impl FnOnce(&[u8]) -> bool) -> Completion {
    let input = call.borrowed(0);
    let checked = match js::object_kind(input) {
        Some("DataView") => None,
        _ => js::with_bytes(input, check),
    };
    let expected = "an instance of ArrayBuffer, Buffer, or TypedArray";
    match checked {
        Some(is_so) => Ok(is_so.into()),
        None => Err(errors::invalid_type("input", expected, input)),
    }
}

fn is_utf8(call: &Call<'_>) -> Completion {
    check_input(call, |bytes| std::str::from_utf8(bytes).is_ok())
}

fn is_ascii(call: &Call<'_>) -> Completion {
    check_input(call, <[u8]>::is_ascii)
}

/// `transcode(source, fromEncoding, toEncoding)`: what an encoding can't hold becomes a `?`.
fn transcode(call: &Call<'_>) -> Completion {
    let source = call.borrowed(0);
    check_bytes(source, "source")?;
    let bytes = js::with_bytes(source, <[u8]>::to_vec).unwrap_or_default();
    if bytes.is_empty() {
        return Ok(create(bytes));
    }
    let named = |index| match call.borrowed(index) {
        Value::Undefined | Value::Null => Some(Encoding::Utf8),
        Value::String(name) if name.is_empty() => Some(Encoding::Utf8),
        Value::String(name) => Encoding::named(name),
        _ => None,
    };
    let text = match named(1) {
        // ASCII has no such characters.
        Some(Encoding::Ascii) => {
            let units = bytes.iter().map(|&byte| match byte {
                0..=0x7f => byte.into(),
                _ => 0xfffd,
            });
            JsString::from_utf16(&units.collect::<Vec<u16>>())
        }
        Some(from @ (Encoding::Utf8 | Encoding::Utf16 | Encoding::Latin1)) => decode(&bytes, from),
        _ => return Err(illegal_transcoding()),
    };
    let most = match named(2) {
        Some(to @ (Encoding::Utf8 | Encoding::Utf16)) => return Ok(create(encode(&text, to))),
        Some(Encoding::Latin1) => 0xff,
        Some(Encoding::Ascii) => 0x7f,
        _ => return Err(illegal_transcoding()),
    };
    let text = text.to_string();
    let bytes = text.chars().map(|it| match u8::try_from(it) {
        Ok(byte) if byte <= most => byte,
        _ => b'?',
    });
    Ok(create(bytes.collect()))
}

#[cold]
fn illegal_transcoding() -> Throw {
    let code = "U_ILLEGAL_ARGUMENT_ERROR";
    let message = format!("Unable to transcode Buffer [{code}]");
    let error = js::error_object(ErrorKind::Error, &message);
    error.define_value("code", code, Attributes::ALL);
    error.define_value("errno", 1, Attributes::ALL);
    Throw::new(error.into())
}

fn resolve_object_url(call: &Call<'_>) -> Completion {
    let urls = crate::optional::required_part(&"objectUrls".into(), "resolveObjectURL")?;
    js::Method::member(&urls, js::site!("resolve"))?.call(call.arguments, "resolve")
}

#[expect(clippy::unnecessary_wraps, reason = "called from JavaScript")]
fn most_shown(_: &Call<'_>) -> Completion {
    Ok(MOST_SHOWN.get().into())
}

fn set_most_shown(call: &Call<'_>) -> Completion {
    let most = errors::check_number(call.borrowed(0), "INSPECT_MAX_BYTES", 0.0, f64::INFINITY)?;
    MOST_SHOWN.set(most);
    Ok(Value::Undefined)
}

/// The exports of `node:buffer`. The global `Buffer` is there from then on.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!(make_exports()?);
    Ok(exports.into())
}

fn make_exports() -> Completion<Object> {
    let exports = Object::new();
    let buffer = Value::from(constructor());
    js::define_library_global("Buffer", &buffer, Attributes::HIDDEN);
    exports.define_value("Buffer", buffer, Attributes::ALL);
    let array = js::uint8_array_constructor();
    let (slow, _) = js::native_class("SlowBuffer", 1, Some(&array), slow_buffer)?;
    exports.define_value("SlowBuffer", slow, Attributes::ALL);
    exports.define_functions(&[
        ("transcode", 3, transcode),
        ("isUtf8", 1, is_utf8),
        ("isAscii", 1, is_ascii),
    ]);
    exports.define_value("kMaxLength", MOST, Attributes::ALL);
    exports.define_value("kStringMaxLength", MOST_UNITS, Attributes::ALL);
    for name in ["btoa", "atob"] {
        let global = js::get_v(&js::host_global(), &name.into())?;
        exports.define_value(name, global, Attributes::ALL);
    }
    let shown = Attributes {
        enumerable: true,
        ..Attributes::NONE
    };
    let constants = Object::new();
    constants.define_value("MAX_LENGTH", MOST, shown);
    constants.define_value("MAX_STRING_LENGTH", MOST_UNITS, shown);
    exports.define_value("constants", constants, shown);
    exports.define_accessor(
        "INSPECT_MAX_BYTES",
        most_shown,
        Some(set_most_shown),
        Attributes::ALL,
    );
    // `internal/blob` runs before this module if the program takes these from it.
    let global = |name: &'static str| js::get_v(&js::host_global(), &name.into());
    exports.define_value("Blob", global("Blob")?, Attributes::ALL);
    exports.define_functions(&[("resolveObjectURL", 1, resolve_object_url)]);
    exports.define_value("File", global("File")?, Attributes::ALL);
    Ok(exports)
}
