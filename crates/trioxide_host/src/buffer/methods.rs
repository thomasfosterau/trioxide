//! The methods of buffers, but for those that read and write numbers.

use std::{cmp::Ordering, fmt::Write as _};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, JsString, Object, Throw, Value,
};

use super::{
    Encoding, MOST, MOST_SHOWN, change_bytes, check_bytes, checked_encoding, create_view, decode,
    encode, encoding, index, make, number, out_of_bounds, own_bytes,
};
use crate::errors;

pub(super) fn define(prototype: &Object) {
    let shown = Attributes {
        enumerable: true,
        ..Attributes::NONE
    };
    prototype.define_accessor("parent", parent, None, shown);
    prototype.define_accessor("offset", offset, None, shown);
    macro_rules! encodings {
        ($($slice:literal $write:literal $encoding:ident)*) => {
            prototype.define_functions(&[$(
                ($slice, 0, |call| slice_as(call, Encoding::$encoding)),
                ($write, 0, |call| write_as(call, Encoding::$encoding)),
            )*]);
        };
    }
    encodings! {
        "asciiSlice" "asciiWrite" Ascii
        "base64Slice" "base64Write" Base64
        "base64urlSlice" "base64urlWrite" Base64Url
        "latin1Slice" "latin1Write" Latin1
        "hexSlice" "hexWrite" Hex
        "ucs2Slice" "ucs2Write" Utf16
        "utf8Slice" "utf8Write" Utf8
    }
    prototype.define_functions(&[
        ("copy", 4, copy),
        ("toString", 3, to_string),
        ("equals", 1, equals),
        ("inspect", 2, inspect),
        ("compare", 5, compare),
        ("indexOf", 3, |call| Ok(find(call, true)?.into())),
        ("lastIndexOf", 3, |call| Ok(find(call, false)?.into())),
        ("includes", 3, includes),
        ("fill", 4, fill),
        ("write", 4, write),
        ("toJSON", 0, to_json),
        ("subarray", 2, subarray),
        ("slice", 2, slice),
        ("swap16", 0, |call| swap(call, 2)),
        ("swap32", 0, |call| swap(call, 4)),
        ("swap64", 0, |call| swap(call, 8)),
    ]);
    let same = [
        (
            "inspect",
            js::shared_symbol("nodejs.util.inspect.custom").into(),
        ),
        ("toString", js::key!("toLocaleString")),
    ];
    for (name, other) in same {
        if let Ok(method) = js::get_v(&prototype.into(), &name.into()) {
            prototype.define_value(other, method, Attributes::ALL);
        }
    }
}

fn parent(call: &Call<'_>) -> Completion {
    if !super::is_buffer(call.this)? {
        return Ok(Value::Undefined);
    }
    js::get_v_at(call.this, js::site!("buffer"))
}

fn offset(call: &Call<'_>) -> Completion {
    if !super::is_buffer(call.this)? {
        return Ok(Value::Undefined);
    }
    js::get_v_at(call.this, js::site!("byteOffset"))
}

fn length(call: &Call<'_>) -> Completion<usize> {
    own_bytes(call, <[u8]>::len)
}

#[cold]
fn index_out_of_range() -> Throw {
    js::coded_error(ErrorKind::Range, "ERR_OUT_OF_RANGE", "Index out of range")
}

/// An index as the methods take it that are native in Node.
fn native_index(value: &Value, otherwise: usize) -> Completion<usize> {
    let number = match value {
        Value::Undefined => return Ok(otherwise),
        value => js::to_number(value)?.trunc(),
    };
    if number < 0.0 {
        return Err(index_out_of_range());
    }
    Ok(index(number))
}

/// `utf8Slice(start, end)` and so on.
fn slice_as(call: &Call<'_>, encoding: Encoding) -> Completion {
    let length = length(call)?;
    if length == 0 {
        return Ok(JsString::empty().into());
    }
    let start = native_index(call.borrowed(0), 0)?;
    let end = native_index(call.borrowed(1), length)?.max(start);
    if end > length {
        return Err(index_out_of_range());
    }
    text_of(call, encoding, start, end)
}

fn text_of(call: &Call<'_>, encoding: Encoding, start: usize, end: usize) -> Completion {
    let text = own_bytes(call, |bytes| {
        decode(bytes.get(start..end).unwrap_or(&[]), encoding)
    })?;
    Ok(text.into())
}

/// `utf8Write(text, offset, length)` and so on.
fn write_as(call: &Call<'_>, encoding: Encoding) -> Completion {
    let size = length(call)?;
    // These check their arguments first, in Node's JavaScript.
    if encoding.keeps_ascii() {
        for (at, name) in [(1, "offset"), (2, "length")] {
            let value = match call.borrowed(at) {
                Value::Undefined => continue,
                value => js::to_number(value)?,
            };
            if value < 0.0 || (at == 1 && value > number(size)) {
                return Err(out_of_bounds(Some(name)));
            }
        }
    }
    let Value::String(text) = call.borrowed(0) else {
        return Err(not_a_string());
    };
    let start = native_index(call.borrowed(1), 0)?;
    if start > size {
        return Err(out_of_bounds(Some("offset")));
    }
    let count = native_index(call.borrowed(2), size - start)?.min(size - start);
    write_text(call, text, encoding, start, count)
}

#[cold]
fn not_a_string() -> Throw {
    js::coded_error(
        ErrorKind::Type,
        "ERR_INVALID_ARG_TYPE",
        "argument must be a string",
    )
}

fn write_text(
    call: &Call<'_>,
    text: &JsString,
    encoding: Encoding,
    start: usize,
    count: usize,
) -> Completion {
    let written = change_bytes(call, |bytes| {
        let end = bytes.len().min(start + count);
        let target = bytes.get_mut(start..end).unwrap_or(&mut []);
        encoding::write(target, text, encoding)
    })?;
    Ok(written.into())
}

/// `write(text, offset, length, encoding)`.
fn write(call: &Call<'_>) -> Completion {
    let size = length(call)?;
    let (mut start, mut count) = (0, size);
    let mut encoding = call.borrowed(3);
    match (call.borrowed(1), call.borrowed(2)) {
        (Value::Undefined, _) => encoding = &Value::Undefined,
        (name @ Value::String(_), Value::Undefined) => encoding = name,
        (offset, length) => {
            let most = number(size);
            start = index(errors::check_integer(offset, "offset", 0.0, most)?);
            count = size - start;
            match length {
                Value::Undefined => {}
                Value::String(_) => encoding = length,
                length => {
                    let length = errors::check_integer(length, "length", 0.0, most)?;
                    count = count.min(index(length));
                }
            }
        }
    }
    let encoding = if js::to_boolean(encoding) {
        checked_encoding(encoding)?
    } else {
        Encoding::Utf8
    };
    match call.borrowed(0) {
        Value::String(text) => write_text(call, text, encoding, start, count),
        _ => Err(not_a_string()),
    }
}

/// `toString(encoding, start, end)`.
fn to_string(call: &Call<'_>) -> Completion {
    let size = length(call)?;
    if call.arguments.is_empty() {
        return text_of(call, Encoding::Utf8, 0, size);
    }
    let start = match call.borrowed(1) {
        Value::Undefined => 0,
        start => index(js::to_number(start)?),
    };
    if start > 0 && start >= size {
        return Ok(JsString::empty().into());
    }
    let end = match call.borrowed(2) {
        Value::Undefined => size,
        end => index(js::to_number(end)?).min(size),
    };
    if end <= start {
        return Ok(JsString::empty().into());
    }
    text_of(call, checked_encoding(call.borrowed(0))?, start, end)
}

/// An argument of `copy`: an integer, or `otherwise` if it's left out.
fn position(value: &Value, otherwise: usize) -> Completion<f64> {
    if value.is_undefined() {
        return Ok(number(otherwise));
    }
    let position = js::to_number(value)?;
    let is_known = position.abs() <= MOST || js::is_integer(position);
    Ok(if is_known { position.floor() } else { 0.0 })
}

/// `copy(target, targetStart, sourceStart, sourceEnd)`: how many bytes it copied.
fn copy(call: &Call<'_>) -> Completion {
    let target = call.borrowed(0);
    let not_a_view = |name, value| Err(errors::invalid_type(name, super::BYTES, value));
    if js::viewed_part(call.this).is_none() {
        return not_a_view("source", call.this);
    }
    let Some((_, _, room)) = js::viewed_part(target) else {
        return not_a_view("target", target);
    };
    let size = length(call)?;
    let to = position(call.borrowed(1), 0)?;
    if to < 0.0 {
        return Err(errors::out_of_range("targetStart", ">= 0", &to.into()));
    }
    let start = position(call.borrowed(2), 0)?;
    if start < 0.0 || start > number(size) {
        let range = format!(">= 0 && <= {size}");
        return Err(errors::out_of_range("sourceStart", &range, &start.into()));
    }
    let end = position(call.borrowed(3), size)?;
    if end < 0.0 {
        return Err(errors::out_of_range("sourceEnd", ">= 0", &end.into()));
    }
    let (to, start, end) = (index(to), index(start), index(end).min(size));
    if to >= room || start >= end {
        return Ok(0.into());
    }
    let count = (end - start).min(room - to);
    let source = start..start + count;
    // They can be the same bytes, or shared memory.
    let is_apart =
        js::viewed_part(call.this).map(|it| it.0) != js::viewed_part(target).map(|it| it.0);
    let copied = if is_apart {
        own_bytes(call, |bytes| {
            js::with_bytes_mut(target, |own| {
                own[to..to + count].copy_from_slice(&bytes[source]);
            })
        })?
    } else {
        let bytes = own_bytes(call, |bytes| bytes[source].to_vec())?;
        js::with_bytes_mut(target, |own| own[to..to + count].copy_from_slice(&bytes))
    };
    Ok(copied.map_or(0, |()| count).into())
}

fn equals(call: &Call<'_>) -> Completion {
    let other = call.borrowed(0);
    check_bytes(other, "otherBuffer")?;
    let is_equal = own_bytes(call, |own| js::with_bytes(other, |other| own == other))?;
    Ok(is_equal.unwrap_or(false).into())
}

/// `compare(target, targetStart, targetEnd, sourceStart, sourceEnd)`.
fn compare(call: &Call<'_>) -> Completion {
    let target = call.borrowed(0);
    check_bytes(target, "target")?;
    if call.arguments.len() == 1 {
        return Ok((make::order(call.this, target) as i32).into());
    }
    let size = length(call)?;
    let target_size = js::with_bytes(target, <[u8]>::len).unwrap_or(0);
    let argument = |at, name, most, otherwise| match call.borrowed(at) {
        Value::Undefined => Ok(otherwise),
        value => errors::check_integer(value, name, 0.0, most).map(index),
    };
    let target_start = argument(1, "targetStart", MOST, 0)?;
    let target_end = argument(2, "targetEnd", number(target_size), target_size)?;
    let start = argument(3, "sourceStart", MOST, 0)?;
    let end = argument(4, "sourceEnd", number(size), size)?;
    let order = match (start >= end, target_start >= target_end) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => own_bytes(call, |own| {
            js::with_bytes(target, |target| {
                own[start..end].cmp(&target[target_start..target_end])
            })
        })?
        .unwrap_or(Ordering::Equal),
    };
    Ok((order as i32).into())
}

fn includes(call: &Call<'_>) -> Completion {
    let found = js::Method::member(call.this, js::site!("indexOf"))?
        .call(call.arguments.get(..3).unwrap_or(call.arguments), "indexOf")?;
    Ok((js::to_number(&found)? >= 0.0).into())
}

/// Where searching starts in `size` bytes. `Err` has the result if that is known already.
fn search_start(size: usize, offset: f64, needle: usize, is_first: bool) -> Result<usize, f64> {
    let length = number(size);
    let start = if offset < 0.0 {
        if offset + length >= 0.0 {
            offset + length
        } else if is_first || needle == 0 {
            0.0
        } else {
            return Err(-1.0);
        }
    } else if offset + number(needle) <= length {
        offset
    } else if needle == 0 {
        length
    } else if is_first {
        return Err(-1.0);
    } else {
        length - 1.0
    };
    if needle == 0 {
        Err(start)
    } else {
        Ok(index(start))
    }
}

/// Where `needle` is in `bytes`, at an index that is a multiple of `step`.
fn search(bytes: &[u8], needle: &[u8], start: usize, step: usize, is_first: bool) -> Option<usize> {
    let last = bytes.len().checked_sub(needle.len())?;
    let (&head, _) = needle.split_first()?;
    if is_first && start > last {
        return None;
    }
    let is_match = |at: usize| bytes[at..].starts_with(needle);
    if step == 1 && is_first {
        let mut from = start;
        while from <= last {
            from += bytes[from..=last].iter().position(|byte| *byte == head)?;
            if is_match(from) {
                return Some(from);
            }
            from += 1;
        }
        return None;
    }
    let at = |unit: usize| unit * step;
    if is_first {
        (start / step..=last / step)
            .map(at)
            .find(|&it| is_match(it))
    } else {
        (0..=last.min(start) / step)
            .rev()
            .map(at)
            .find(|&it| is_match(it))
    }
}

/// `indexOf(value, byteOffset, encoding)` and `lastIndexOf`.
fn find(call: &Call<'_>, is_first: bool) -> Completion<f64> {
    if js::viewed_part(call.this).is_none() {
        let expected = "an instance of Buffer, TypedArray, or DataView";
        return Err(errors::invalid_type("buffer", expected, call.this));
    }
    let size = length(call)?;
    let (mut offset, mut encoding) = (call.borrowed(1), call.borrowed(2));
    if let Value::String(_) = offset {
        (offset, encoding) = (&Value::Undefined, offset);
    }
    let offset = match js::to_number(offset)? {
        offset if offset.is_nan() && is_first => 0.0,
        offset if offset.is_nan() => number(size),
        offset => offset
            .clamp(f64::from(i32::MIN), f64::from(i32::MAX))
            .trunc(),
    };
    let value = call.borrowed(0);
    let find_bytes = |needle: &[u8], step| {
        let start = match search_start(size, offset, needle.len(), is_first) {
            Ok(start) => start,
            Err(known) => return Ok(known),
        };
        let found = own_bytes(call, |bytes| search(bytes, needle, start, step, is_first))?;
        Ok(found.map_or(-1.0, number))
    };
    let step = |encoding| if encoding == Encoding::Utf16 { 2 } else { 1 };
    match value {
        Value::Number(_) => find_bytes(&[make::to_byte(value)?], 1),
        Value::String(text) => {
            let encoding = checked_encoding(encoding)?;
            find_bytes(&encode(text, encoding), step(encoding))
        }
        value if js::is_uint8_array(value) => {
            let encoding = match encoding {
                Value::Undefined => Encoding::Utf8,
                name => Encoding::named(&js::to_string(name)?).unwrap_or(Encoding::Utf8),
            };
            let needle = js::with_bytes(value, <[u8]>::to_vec).unwrap_or_default();
            find_bytes(&needle, step(encoding))
        }
        value => Err(errors::invalid_type(
            "value",
            "one of type number or string or an instance of Buffer or Uint8Array",
            value,
        )),
    }
}

/// What `fill` repeats.
fn pattern(value: &Value, encoding: &Value) -> Completion<Vec<u8>> {
    let pattern = match value {
        Value::String(text) => {
            let encoding = match encoding {
                Value::Undefined | Value::Null => Encoding::Utf8,
                Value::String(name) if name.is_empty() => Encoding::Utf8,
                Value::String(_) => checked_encoding(encoding)?,
                other => return Err(errors::invalid_type("encoding", "of type string", other)),
            };
            if text.is_empty() {
                vec![0]
            } else {
                encode(text, encoding)
            }
        }
        value => match js::viewed_part(value) {
            Some(_) => js::with_bytes(value, <[u8]>::to_vec).unwrap_or_default(),
            None => vec![make::to_byte(value)?],
        },
    };
    Ok(pattern)
}

/// `fill(value, offset, end, encoding)`.
fn fill(call: &Call<'_>) -> Completion {
    let size = length(call)?;
    let value = call.borrowed(0);
    let (mut offset, mut end) = (call.borrowed(1), call.borrowed(2));
    let mut encoding = call.borrowed(3);
    if let Value::String(_) = value {
        if let Value::Undefined | Value::String(_) = offset {
            (offset, end, encoding) = (&Value::Undefined, &Value::Undefined, offset);
        } else if let Value::String(_) = end {
            (end, encoding) = (&Value::Undefined, end);
        }
    }
    let pattern = match value {
        // Checks the encoding, which comes first.
        Value::String(_) => Some(pattern(value, encoding)?),
        _ => None,
    };
    let (mut from, mut to) = (0, size);
    if !offset.is_undefined() {
        from = index(errors::check_integer(offset, "offset", 0.0, MOST)?);
        if !end.is_undefined() {
            to = index(errors::check_integer(end, "end", 0.0, number(size))?);
        }
        if from >= to {
            return Ok(call.this.clone());
        }
    }
    let pattern = pattern.map_or_else(|| self::pattern(value, encoding), Ok)?;
    fill_with(call.this, value, &pattern, from..to)?;
    Ok(call.this.clone())
}

/// Fills a new buffer.
pub(super) fn fill_all(buffer: &Value, value: &Value, encoding: &Value) -> Completion<()> {
    fill_with(buffer, value, &pattern(value, encoding)?, 0..usize::MAX)
}

fn fill_with(
    buffer: &Value,
    value: &Value,
    pattern: &[u8],
    range: std::ops::Range<usize>,
) -> Completion<()> {
    if pattern.is_empty() {
        return Err(errors::invalid_value("value", value, "is invalid"));
    }
    js::with_bytes_mut(buffer, |bytes| {
        let end = range.end.min(bytes.len());
        let target = bytes.get_mut(range.start..end).unwrap_or(&mut []);
        if let [byte] = pattern {
            target.fill(*byte);
            return;
        }
        for part in target.chunks_mut(pattern.len()) {
            part.copy_from_slice(&pattern[..part.len()]);
        }
    });
    Ok(())
}

fn to_json(call: &Call<'_>) -> Completion {
    let data = own_bytes(call, |bytes| {
        js::create_array_from_list(bytes.iter().map(|&byte| u32::from(byte).into()))
    })?;
    let object = Object::new();
    object.literal_property(js::key!("type"), "Buffer".into());
    object.literal_property(js::key!("data"), data.into());
    Ok(object.into())
}

/// `slice(start, end)`: what a `subarray` of the program's own makes of them.
fn slice(call: &Call<'_>) -> Completion {
    let arguments = [call.argument(0), call.argument(1)];
    js::Method::member(call.this, js::site!("subarray"))?.call(&arguments, "this.subarray")
}

/// `subarray(start, end)`.
fn subarray(call: &Call<'_>) -> Completion {
    let Some((buffer, start, size)) = js::viewed_part(call.this) else {
        return Err(super::not_a_buffer());
    };
    let place = |value: &Value, otherwise| {
        let offset = match value {
            Value::Undefined => return Ok(otherwise),
            value => js::to_number(value)?.trunc(),
        };
        let offset = if offset < 0.0 {
            offset + number(size)
        } else {
            offset
        };
        Ok(index(offset).min(size))
    };
    let from = place(call.borrowed(0), 0)?;
    let to = place(call.borrowed(1), size)?;
    Ok(create_view(buffer, start + from, to.saturating_sub(from)))
}

/// `swap16()` and so on: turns around each `size` bytes.
fn swap(call: &Call<'_>, size: usize) -> Completion {
    let is_whole = change_bytes(call, |bytes| {
        let is_whole = bytes.len().is_multiple_of(size);
        if is_whole {
            for part in bytes.chunks_exact_mut(size) {
                part.reverse();
            }
        }
        is_whole
    })?;
    if is_whole {
        return Ok(call.this.clone());
    }
    let message = format!("Buffer size must be a multiple of {}-bits", size * 8);
    Err(js::coded_error(
        ErrorKind::Range,
        "ERR_INVALID_BUFFER_SIZE",
        &message,
    ))
}

/// `inspect(depth, options)`, which `util.inspect` calls.
fn inspect(call: &Call<'_>) -> Completion {
    let most = MOST_SHOWN.get();
    let mut text = own_bytes(call, |bytes| {
        let shown = &bytes[..bytes.len().min(index(most))];
        let mut text = String::with_capacity(shown.len() * 3 + 32);
        for byte in shown {
            if !text.is_empty() {
                text.push(' ');
            }
            for digit in [byte >> 4, byte & 15] {
                text.push(char::from_digit(digit.into(), 16).unwrap_or_default());
            }
        }
        let rest = number(bytes.len()) - most;
        if rest > 0.0 {
            let plural = if rest > 1.0 { "s" } else { "" };
            let _ = write!(text, " ... {rest} more byte{plural}");
        }
        text
    })?;
    let options = call.borrowed(1);
    if js::to_boolean(options)
        && let Some(extras) = own_properties(call.this, options)?
    {
        if length(call)? != 0 {
            text.push_str(", ");
        }
        text.push_str(&extras);
    }
    Ok(format!("<{} {text}>", class_name(call.this)).into())
}

/// The properties of a buffer that aren't its bytes, as `util.inspect` shows them.
fn own_properties(buffer: &Value, options: &Value) -> Completion<Option<String>> {
    let Some(object) = buffer.as_object() else {
        return Ok(None);
    };
    let shows_hidden = js::to_boolean(&js::get_v(options, &js::key!("showHidden"))?);
    let extras = Object::create(None);
    let mut has_extras = false;
    for key in object.own_property_keys()? {
        if let js::PropertyKey::Index(_) = key {
            continue;
        }
        let property = object.get_own_property(&key)?;
        if property.is_some_and(|it| it.attributes.enumerable || shows_hidden) {
            has_extras = true;
            extras.define_value(key.clone(), js::get_v(buffer, &key)?, Attributes::ALL);
        }
    }
    if !has_extras {
        return Ok(None);
    }
    let own = Object::new();
    js::copy_data_properties(&own, options, &[])?;
    own.define_value("breakLength", f64::INFINITY, Attributes::ALL);
    own.define_value("compact", true, Attributes::ALL);
    let text = js::inspect_with_options(&extras.into(), &own.into())?;
    // Without "[Object: null prototype] {" and "}".
    let inner = text.get(27..text.len().saturating_sub(2));
    Ok(Some(inner.unwrap_or_default().to_owned()))
}

/// The name of the class that a buffer says it is of.
fn class_name(buffer: &Value) -> String {
    let name = || {
        let constructor = js::get_v_at(buffer, js::site!("constructor"))?;
        let own = constructor.as_object().filter(|it| it.is_callable());
        match own.map(|it| it.get_own_property(&js::key!("name"))) {
            Some(Ok(Some(_))) => {
                let name = js::get_v_at(&constructor, js::site!("name"))?;
                Ok(js::to_string(&name)?.to_string())
            }
            _ => Ok("Buffer".to_owned()),
        }
    };
    let name: Completion<String> = name();
    name.unwrap_or_else(|_| "Buffer".to_owned())
}
