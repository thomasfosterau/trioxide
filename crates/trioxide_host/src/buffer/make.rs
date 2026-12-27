//! The functions of `Buffer` itself, most of which make buffers.

use std::cmp::Ordering;

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, Symbol, Value};

use super::{
    BYTES, Encoding, MOST, check_bytes, checked_encoding, create, create_view, encode, encoding,
    index, methods, number, out_of_bounds, zeros,
};
use crate::errors;

pub(super) fn define(buffer: &Object) {
    buffer.define_value("poolSize", 8192, Attributes::ALL);
    buffer.define_accessor(
        Symbol::species(),
        |_| Ok(super::classes(|it| it.fast.clone()).into()),
        None,
        Attributes::HIDDEN,
    );
    buffer.define_functions(&[
        ("from", 3, from),
        ("copyBytesFrom", 3, copy_bytes_from),
        ("of", 0, of),
        ("alloc", 3, alloc),
        ("allocUnsafe", 1, alloc_unsafe),
        ("allocUnsafeSlow", 1, alloc_unsafe),
        ("isBuffer", 1, |call| {
            Ok(super::is_buffer(call.borrowed(0))?.into())
        }),
        ("compare", 2, compare),
        ("isEncoding", 1, is_encoding),
        ("concat", 2, concat),
        ("byteLength", 2, byte_length),
    ]);
}

const SOURCES: &str =
    "of type string or an instance of Buffer, ArrayBuffer, or Array or an Array-like Object";

/// `Buffer.from(value, encodingOrOffset, length)`.
pub(super) fn from(call: &Call<'_>) -> Completion {
    from_value(call.borrowed(0), call.borrowed(1), call.borrowed(2))
}

fn from_value(value: &Value, encoding_or_offset: &Value, length: &Value) -> Completion {
    let object = match value {
        Value::String(text) => return from_text(text, encoding_or_offset),
        Value::Object(object) if !object.is_callable() => object,
        value => return Err(errors::invalid_type("first argument", SOURCES, value)),
    };
    if js::is_uint8_array(value) {
        return Ok(create(
            js::with_bytes(value, <[u8]>::to_vec).unwrap_or_default(),
        ));
    }
    if is_array_buffer(value) {
        return from_array_buffer(object, encoding_or_offset, length);
    }
    let value_of = js::get_v_at(value, js::site!("valueOf"))?;
    if js::to_boolean(&value_of) {
        let own = js::call(&value_of, value, &[])?;
        let is_source = match &own {
            Value::String(_) => true,
            Value::Object(own) => own != object && !own.is_callable(),
            _ => false,
        };
        if is_source {
            return from_value(&own, encoding_or_offset, length);
        }
    }
    if let Some(bytes) = bytes_of_object(value)? {
        return Ok(create(bytes));
    }
    let to_primitive = js::get_v(value, &Symbol::to_primitive().into())?;
    if to_primitive.as_object().is_some_and(Object::is_callable)
        && let Value::String(text) = js::call(&to_primitive, value, &["string".into()])?
    {
        return from_text(&text, encoding_or_offset);
    }
    Err(errors::invalid_type("first argument", SOURCES, value))
}

/// Whether it's an `ArrayBuffer` or a `SharedArrayBuffer`.
fn is_array_buffer(value: &Value) -> bool {
    matches!(
        js::object_kind(value),
        Some("ArrayBuffer" | "SharedArrayBuffer")
    )
}

fn from_text(text: &js::JsString, encoding: &Value) -> Completion {
    let encoding = match encoding {
        Value::String(name) if !name.is_empty() => checked_encoding(encoding)?,
        _ => Encoding::Utf8,
    };
    Ok(create(encode(text, encoding)))
}

fn from_array_buffer(object: &Object, offset: &Value, length: &Value) -> Completion {
    let offset = match offset {
        Value::Undefined => 0.0,
        offset => match js::to_number(offset)? {
            offset if offset.is_nan() => 0.0,
            offset => offset,
        },
    };
    let size = js::with_bytes(&object.into(), <[u8]>::len).unwrap_or(0);
    let most = number(size) - offset;
    if most < 0.0 {
        return Err(out_of_bounds(Some("offset")));
    }
    let length = match length {
        Value::Undefined => most,
        length => js::to_number(length)?.max(0.0),
    };
    if length > most {
        return Err(out_of_bounds(Some("length")));
    }
    if offset < 0.0 {
        return Err(js::range_error(&format!(
            "Start offset {} is outside the bounds of the buffer",
            js::number_to_string(offset)
        )));
    }
    Ok(create_view(object.clone(), index(offset), index(length)))
}

/// The bytes of an object like an array, or like what `toJSON` returns. `None` if it is neither.
fn bytes_of_object(value: &Value) -> Completion<Option<Vec<u8>>> {
    let length = js::get_v_at(value, js::site!("length"))?;
    let is_view = || Ok(is_array_buffer(&js::get_v_at(value, js::site!("buffer"))?));
    if !length.is_undefined() || is_view()? {
        return match length {
            Value::Number(_) => bytes_of_list(value).map(Some),
            _ => Ok(Some(Vec::new())),
        };
    }
    let kind = js::get_v_at(value, js::site!("type"))?;
    if matches!(&kind, Value::String(kind) if *kind == *"Buffer") {
        let data = js::get_v_at(value, js::site!("data"))?;
        if js::is_array(&data)? {
            return bytes_of_list(&data).map(Some);
        }
    }
    Ok(None)
}

fn bytes_of_list(list: &Value) -> Completion<Vec<u8>> {
    let elements = js::create_list_from_array_like(list)?;
    elements.iter().map(to_byte).collect()
}

/// `ToUint8`.
pub(super) fn to_byte(value: &Value) -> Completion<u8> {
    Ok(js::to_uint32(value)?.to_le_bytes()[0])
}

/// `Buffer.copyBytesFrom(view, offset, length)`, which count elements.
fn copy_bytes_from(call: &Call<'_>) -> Completion {
    let view = call.borrowed(0);
    let kind = js::object_kind(view);
    let is_typed = matches!(kind, Some(kind) if kind.ends_with("Array") && kind != "Array");
    let range = js::viewed_part(view).filter(|_| is_typed);
    let Some((_, _, size)) = range else {
        return Err(errors::invalid_type(
            "view",
            "an instance of TypedArray",
            view,
        ));
    };
    let count = js::to_number(&js::get_v_at(view, js::site!("length"))?)?;
    if size == 0 || count == 0.0 {
        return zeros(0.0);
    }
    let argument = |at: usize, name| match call.borrowed(at) {
        Value::Undefined => Ok(None),
        value => errors::check_integer(value, name, 0.0, MOST).map(Some),
    };
    let start = argument(1, "offset")?.unwrap_or(0.0);
    if start >= count {
        return zeros(0.0);
    }
    let end = argument(2, "length")?.map_or(count, |length| (start + length).min(count));
    let element = number(size) / count;
    let part = index(start * element)..index(end * element);
    let bytes = js::with_bytes(view, |bytes| bytes.get(part).map(<[u8]>::to_vec));
    Ok(create(bytes.flatten().unwrap_or_default()))
}

/// `Buffer.of(...items)`.
fn of(call: &Call<'_>) -> Completion {
    let bytes = call.arguments.iter().map(to_byte);
    Ok(create(bytes.collect::<Completion<_>>()?))
}

/// `Buffer.alloc(size, fill, encoding)`.
pub(super) fn alloc(call: &Call<'_>) -> Completion {
    let size = errors::check_number(call.borrowed(0), "size", 0.0, MOST)?;
    let buffer = zeros(size)?;
    let fill = call.borrowed(1);
    let is_zero =
        fill.is_undefined() || matches!(fill, Value::Number(number) if number.get() == 0.0);
    if !is_zero && size > 0.0 {
        methods::fill_all(&buffer, fill, call.borrowed(2))?;
    }
    Ok(buffer)
}

/// `Buffer.allocUnsafe(size)`, which is as safe here.
fn alloc_unsafe(call: &Call<'_>) -> Completion {
    zeros(errors::check_number(call.borrowed(0), "size", 0.0, MOST)?)
}

/// Which of two views comes first.
pub(super) fn order(a: &Value, b: &Value) -> Ordering {
    let order = js::with_bytes(a, |a| js::with_bytes(b, |b| a.cmp(b)));
    order.flatten().unwrap_or(Ordering::Equal)
}

fn compare(call: &Call<'_>) -> Completion {
    let (a, b) = (call.borrowed(0), call.borrowed(1));
    check_bytes(a, "buf1")?;
    check_bytes(b, "buf2")?;
    Ok((order(a, b) as i32).into())
}

#[expect(clippy::unnecessary_wraps, reason = "called from JavaScript")]
fn is_encoding(call: &Call<'_>) -> Completion {
    let is_known =
        matches!(call.borrowed(0), Value::String(name) if Encoding::named(name).is_some());
    Ok(is_known.into())
}

/// `Buffer.concat(list, length)`: cut off or filled with zeros to `length`.
fn concat(call: &Call<'_>) -> Completion {
    let list = call.borrowed(0);
    if !js::is_array(list)? {
        return Err(errors::invalid_type("list", "an instance of Array", list));
    }
    let parts = js::create_list_from_array_like(list)?;
    let most = match call.borrowed(1) {
        _ if parts.is_empty() => return zeros(0.0),
        Value::Undefined => None,
        length => Some(index(errors::check_integer(length, "length", 0.0, MOST)?)),
    };
    for (at, part) in parts.iter().enumerate() {
        if !js::is_uint8_array(part) {
            // Node adds up the lengths first.
            js::get_v_at(part, js::site!("length"))?;
            return Err(errors::invalid_type(&format!("list[{at}]"), BYTES, part));
        }
    }
    let size = |part| js::with_bytes(part, <[u8]>::len).unwrap_or(0);
    let length = most.unwrap_or_else(|| parts.iter().map(size).sum());
    let mut out = Vec::new();
    if out.try_reserve_exact(length).is_err() {
        return Err(js::range_error("Array buffer allocation failed"));
    }
    for part in &parts {
        js::with_bytes(part, |bytes| {
            let room = length - out.len();
            out.extend_from_slice(&bytes[..bytes.len().min(room)]);
        });
    }
    out.resize(length, 0);
    Ok(create(out))
}

/// `Buffer.byteLength(value, encoding)`.
fn byte_length(call: &Call<'_>) -> Completion {
    let value = call.borrowed(0);
    if let Value::String(text) = value {
        let encoding = call.borrowed(1);
        let encoding = match encoding {
            Value::String(_) => Encoding::of(call, 1),
            encoding if js::to_boolean(encoding) => {
                Encoding::named(&js::to_string(encoding)?).unwrap_or(Encoding::Utf8)
            }
            _ => Encoding::Utf8,
        };
        return Ok(encoding::byte_length(text, encoding).into());
    }
    match js::with_bytes(value, <[u8]>::len) {
        Some(length) => Ok(length.into()),
        None => Err(errors::invalid_type(
            "string",
            "of type string or an instance of Buffer or ArrayBuffer",
            value,
        )),
    }
}
