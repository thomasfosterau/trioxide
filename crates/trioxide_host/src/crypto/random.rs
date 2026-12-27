//! Random bytes and numbers, for `node:crypto` and the global `crypto`.

use std::cell::RefCell;

use subtle::ConstantTimeEq;
use trioxide_ecma::{self as js, Call, Completion, ErrorKind, Object, Value};

use super::common::{INT32, call_back_later, fill, is_buffer, random};
use crate::{
    buffer,
    common::get,
    errors::{
        MAX_SAFE_INTEGER, check_boolean, check_function, check_object, invalid_type, out_of_range,
    },
    util::types::TYPED_ARRAYS,
};

pub(super) fn define(exports: &Object) {
    exports.define_functions(&[
        ("randomBytes", 2, random_bytes),
        ("randomFill", 4, random_fill),
        ("randomFillSync", 1, |call| {
            let [view, offset, size] = [0, 1, 2].map(|index| call.borrowed(index));
            check_filled(view)?;
            fill_view(view, offset, size)?;
            Ok(view.clone())
        }),
        ("randomInt", 3, random_int),
        ("randomUUID", 1, random_uuid),
        ("getRandomValues", 1, get_random_values),
        ("timingSafeEqual", 2, timing_safe_equal),
    ]);
}

thread_local! {
    /// Random bytes for small values, and how many of them are used.
    static KEPT: RefCell<([u8; 4096], usize)> = const { RefCell::new(([0; 4096], 4096)) };
}

/// A few random bytes, which the system gives many at a time.
fn some<const SIZE: usize>() -> [u8; SIZE] {
    KEPT.with_borrow_mut(|(bytes, used)| {
        if *used + SIZE > bytes.len() {
            fill(bytes);
            *used = 0;
        }
        let mut taken = [0; SIZE];
        let place = &mut bytes[*used..*used + SIZE];
        taken.copy_from_slice(place);
        place.fill(0);
        *used += SIZE;
        taken
    })
}

/// A length times the size of an element.
fn scaled(value: &Value, name: &str, element: f64) -> Completion<f64> {
    match value {
        Value::Number(number) => Ok(number.get() * element),
        value => Err(invalid_type(name, "of type number", value)),
    }
}

fn shown(number: f64) -> js::JsString {
    js::number_to_string(number)
}

/// The start in bytes.
fn offset_of(offset: &Value, element: f64, length: f64) -> Completion<f64> {
    let own = scaled(offset, "offset", element)?;
    let most = length.min(INT32);
    if own >= 0.0 && own <= most {
        return Ok(own.trunc());
    }
    let range = format!(">= 0 && <= {}", shown(most));
    Err(out_of_range("offset", &range, &own.into()))
}

/// The length in bytes.
fn size_of(size: &Value, element: f64, offset: f64, length: f64) -> Completion<f64> {
    let own = scaled(size, "size", element)?;
    if !(0.0..=INT32).contains(&own) {
        let range = format!(">= 0 && <= {}", shown(INT32));
        return Err(out_of_range("size", &range, &own.into()));
    }
    if own + offset > length {
        let range = format!("<= {}", shown(length));
        let end = (own + offset).into();
        return Err(out_of_range("size + offset", &range, &end));
    }
    Ok(own.trunc())
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "saturates"
)]
fn index(number: f64) -> usize {
    number as usize
}

fn random_bytes(call: &Call<'_>) -> Completion {
    let length = size_of(call.borrowed(0), 1.0, 0.0, f64::INFINITY)?;
    let callback = call.borrowed(1);
    if !callback.is_undefined() {
        check_function(callback, "callback")?;
    }
    let bytes = buffer::create(random(index(length)));
    if callback.is_undefined() {
        return Ok(bytes);
    }
    call_back_later("RANDOMBYTESREQUEST", callback, Ok(vec![bytes]));
    Ok(Value::Undefined)
}

fn check_filled(view: &Value) -> Completion<()> {
    if is_buffer(view) {
        return Ok(());
    }
    let expected = "an instance of ArrayBuffer or ArrayBufferView";
    Err(invalid_type("buf", expected, view))
}

/// Fills a part of a view, all of it if there is no offset and no size.
#[expect(clippy::cast_precision_loss, reason = "no buffer is that long")]
fn fill_view(view: &Value, offset: &Value, size: &Value) -> Completion<()> {
    let element = match get(view, "BYTES_PER_ELEMENT")? {
        Value::Number(size) => size.get(),
        _ => 1.0,
    };
    let length = js::with_bytes(view, <[u8]>::len).unwrap_or_default() as f64;
    let start = match offset {
        Value::Undefined => 0.0,
        offset => offset_of(offset, element, length)?,
    };
    let count = match size {
        Value::Undefined => length - start,
        size => size_of(size, element, start, length)?,
    };
    js::with_bytes_mut(view, |bytes| {
        fill(&mut bytes[index(start)..index(start + count)]);
    });
    Ok(())
}

fn random_fill(call: &Call<'_>) -> Completion {
    let [view, mut offset, mut size, mut callback] = [0, 1, 2, 3].map(|index| call.borrowed(index));
    check_filled(view)?;
    if offset.as_callable().is_some() {
        (callback, offset, size) = (offset, &Value::Undefined, &Value::Undefined);
    } else if size.as_callable().is_some() {
        (callback, size) = (size, &Value::Undefined);
    } else {
        check_function(callback, "callback")?;
    }
    fill_view(view, offset, size)?;
    call_back_later("RANDOMBYTESREQUEST", callback, Ok(vec![view.clone()]));
    Ok(Value::Undefined)
}

fn safe_integer(value: &Value, name: &str) -> Completion<f64> {
    if let Value::Number(number) = value
        && js::is_integer(number.get())
        && number.get().abs() <= MAX_SAFE_INTEGER
    {
        return Ok(number.get());
    }
    Err(invalid_type(name, "a safe integer", value))
}

/// `randomInt(min, max, callback)`, whose minimum is 0 if it is left out.
fn random_int(call: &Call<'_>) -> Completion {
    const INTS: u64 = (1 << 48) - 1;
    let [mut least, mut most, mut callback] = [0, 1, 2].map(|index| call.borrowed(index));
    let zero = Value::from(0);
    let is_only_most = most.is_undefined() || most.as_callable().is_some();
    if is_only_most {
        (callback, most, least) = (most, least, &zero);
    }
    if !callback.is_undefined() {
        check_function(callback, "callback")?;
    }
    let start = safe_integer(least, "min")?;
    let end = safe_integer(most, "max")?;
    if end <= start {
        let range = format!("greater than the value of \"min\" ({})", shown(start));
        return Err(out_of_range("max", &range, most));
    }
    let range = end - start;
    #[expect(clippy::cast_precision_loss, reason = "it has 48 bits")]
    if range > INTS as f64 {
        let name = if is_only_most { "max" } else { "max - min" };
        return Err(out_of_range(name, &format!("<= {INTS}"), &range.into()));
    }
    let count = index(range) as u64;
    // Above this, some numbers would come up more often than others.
    let limit = INTS - INTS % count;
    let value = loop {
        let mut bytes = [0; 8];
        bytes[2..].copy_from_slice(&some::<6>());
        let value = u64::from_be_bytes(bytes);
        if value < limit {
            break value % count;
        }
    };
    #[expect(clippy::cast_precision_loss, reason = "it has 48 bits")]
    let value = Value::from(value as f64 + start);
    if callback.is_undefined() {
        return Ok(value);
    }
    let callback = callback.clone();
    js::next_tick(move || js::call(&callback, &Value::Undefined, &[Value::Undefined, value]));
    Ok(Value::Undefined)
}

/// `randomUUID(options)`.
pub(crate) fn random_uuid(call: &Call<'_>) -> Completion {
    let options = call.borrowed(0);
    if !options.is_undefined() {
        check_object(options, "options")?;
        let own = get(options, "disableEntropyCache")?;
        if !own.is_undefined() && check_boolean(&own, "options.disableEntropyCache")? {
            KEPT.with_borrow_mut(|(bytes, used)| *used = bytes.len());
        }
    }
    Ok(uuid().into())
}

/// A random UUID.
pub(crate) fn uuid() -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut bytes = some::<16>();
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let mut text = String::with_capacity(36);
    for (index, byte) in bytes.into_iter().enumerate() {
        if matches!(index, 4 | 6 | 8 | 10) {
            text.push('-');
        }
        text.push(char::from(HEX[usize::from(byte >> 4)]));
        text.push(char::from(HEX[usize::from(byte & 15)]));
    }
    text
}

/// `getRandomValues(array)`.
pub(crate) fn get_random_values(call: &Call<'_>) -> Completion {
    let array = call.borrowed(0);
    let kind = js::object_kind(array);
    let is_right =
        kind.is_some_and(|kind| TYPED_ARRAYS.contains(&kind) && !kind.starts_with("Float"));
    if !is_right {
        return Err(js::dom_exception(
            "TypeMismatchError",
            "The data argument must be an integer-type TypedArray",
        ));
    }
    if js::with_bytes(array, <[u8]>::len).unwrap_or(0) > 65536 {
        return Err(js::dom_exception(
            "QuotaExceededError",
            "The requested length exceeds 65,536 bytes",
        ));
    }
    js::with_bytes_mut(array, fill);
    Ok(array.clone())
}

fn timing_safe_equal(call: &Call<'_>) -> Completion {
    for (index, name) in ["buf1", "buf2"].into_iter().enumerate() {
        if !is_buffer(call.borrowed(index)) {
            let message = format!(
                "The \"{name}\" argument must be an instance of ArrayBuffer, Buffer, TypedArray, \
                 or DataView."
            );
            return Err(js::coded_error(
                ErrorKind::Type,
                "ERR_INVALID_ARG_TYPE",
                &message,
            ));
        }
    }
    let equal = js::with_bytes(call.borrowed(0), |first| {
        js::with_bytes(call.borrowed(1), |second| {
            (first.len() == second.len()).then(|| bool::from(first.ct_eq(second)))
        })
    });
    match equal.flatten().flatten() {
        Some(is_equal) => Ok(is_equal.into()),
        None => Err(js::coded_error(
            ErrorKind::Range,
            "ERR_CRYPTO_TIMING_SAFE_EQUAL_LENGTH",
            "Input buffers must have the same byte length",
        )),
    }
}
