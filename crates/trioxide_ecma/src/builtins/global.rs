//! The global object's own functions and values (ECMA-262 §19).

use crate::{
    Attributes, Call, Code, Completion, JsString, Object, PropertyKey, StringBuilder, Value,
    builtins::{Slots, callback},
    digits_to_number, error, is_whitespace,
    promise::enqueue_job,
    realm::Intrinsics,
    to_int32, to_number, to_string,
};

pub(super) fn set_up(realm: &Intrinsics) {
    let global = &realm.global;
    realm.define_global("globalThis", global.into());
    global.define("undefined", Value::Undefined, Attributes::NONE);
    global.define("NaN", f64::NAN.into(), Attributes::NONE);
    global.define("Infinity", f64::INFINITY.into(), Attributes::NONE);
    global.methods(&[
        ("isFinite", 1, |call| {
            Ok(to_number(&call.argument(0))?.is_finite().into())
        }),
        ("isNaN", 1, |call| {
            Ok(to_number(&call.argument(0))?.is_nan().into())
        }),
        ("decodeURI", 1, |call| decode(call, b";/?:@&=+$,#")),
        ("decodeURIComponent", 1, |call| decode(call, b"")),
        ("encodeURI", 1, |call| encode(call, b";/?:@&=+$,#-_.!~*'()")),
        ("encodeURIComponent", 1, |call| encode(call, b"-_.!~*'()")),
        ("escape", 1, |call| {
            let mut text = StringBuilder::default();
            for unit in to_string(&call.argument(0))?.to_units() {
                match u8::try_from(unit) {
                    Ok(byte) if byte.is_ascii_alphanumeric() || b"@*_+-./".contains(&byte) => {
                        text.push_unit(unit);
                    }
                    Ok(byte) => text.push_str(&format!("%{byte:02X}")),
                    Err(_) => text.push_str(&format!("%u{unit:04X}")),
                }
            }
            Ok(text.finish().into())
        }),
        ("unescape", 1, |call| {
            let units = to_string(&call.argument(0))?.to_units();
            let mut text = StringBuilder::default();
            let mut index = 0;
            while index < units.len() {
                let escaped = (units[index] == 0x25)
                    .then(|| match units.get(index + 1) {
                        Some(0x75) => hex(&units, index + 2, 4).map(|unit| (unit, 6)),
                        _ => hex(&units, index + 1, 2).map(|unit| (unit, 3)),
                    })
                    .flatten();
                let (unit, length) = escaped.unwrap_or((units[index], 1));
                text.push_unit(unit);
                index += length;
            }
            Ok(text.finish().into())
        }),
        ("queueMicrotask", 1, |call| {
            let callback = callback(call, 0)?;
            enqueue_job(move || {
                if let Err(throw) = crate::call(&callback, &Value::Undefined, &[]) {
                    crate::host::report_uncaught(&throw);
                }
            });
            Ok(Value::Undefined)
        }),
        ("structuredClone", 1, |call| {
            let mut copies = Vec::new();
            let options = call.argument(1);
            if !options.is_nullish() {
                let transfer = crate::get_v(&options, &crate::key!("transfer"))?;
                if !transfer.is_undefined() {
                    for value in crate::iterable_to_list(&transfer, "")? {
                        match (
                            crate::builtins::typed_array::transfer_buffer(&value),
                            &value,
                        ) {
                            (Some(moved), Value::Object(object)) => {
                                copies.push((object.clone(), moved));
                            }
                            _ => return Err(cannot_clone("Value")),
                        }
                    }
                }
            }
            structured_clone(&call.argument(0), &mut copies)
        }),
    ]);
}

/// `parseFloat` or `parseInt`, with its length.
pub(super) fn number_parser(name: &str) -> (u32, Code) {
    if name == "parseFloat" {
        return (1, |call| {
            let text = to_string(&call.argument(0))?;
            Ok(parse_float(&text).into())
        });
    }
    (2, |call| {
        let text = to_string(&call.argument(0))?;
        Ok(parse_int(&text, to_int32(&call.argument(1))?).into())
    })
}

/// A string's code units without leading white space, as bytes: 0xff for all but ASCII.
fn trimmed_bytes(text: &JsString) -> Vec<u8> {
    text.to_units()
        .into_iter()
        .skip_while(|&unit| is_whitespace(unit))
        .map(|unit| u8::try_from(unit).ok().filter(u8::is_ascii).unwrap_or(0xff))
        .collect()
}

fn parse_float(text: &JsString) -> f64 {
    let bytes = trimmed_bytes(text);
    let digits = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count()
    };
    let start = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    if bytes[start..].starts_with(b"Infinity") {
        return if bytes[0] == b'-' {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
    }
    let whole = digits(start);
    let mut end = start + whole;
    let mut fraction = 0;
    if bytes.get(end) == Some(&b'.') {
        fraction = digits(end + 1);
        if whole + fraction > 0 {
            end += 1 + fraction;
        }
    }
    if whole + fraction == 0 {
        return f64::NAN;
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        let exponent = digits(end + 1 + sign);
        if exponent > 0 {
            end += 1 + sign + exponent;
        }
    }
    std::str::from_utf8(&bytes[..end])
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(f64::NAN)
}

fn parse_int(text: &JsString, radix: i32) -> f64 {
    let bytes = trimmed_bytes(text);
    let mut digits = &bytes[..];
    let negative = digits.first() == Some(&b'-');
    if let Some(b'+' | b'-') = digits.first() {
        digits = &digits[1..];
    }
    let strip_prefix = matches!(radix, 0 | 16);
    let mut radix = match radix {
        0 => 10,
        2..=36 => radix.unsigned_abs(),
        _ => return f64::NAN,
    };
    if let [b'0', b'x' | b'X', rest @ ..] = digits
        && strip_prefix
    {
        digits = rest;
        radix = 16;
    }
    let count = digits
        .iter()
        .take_while(|&&byte| char::from(byte).is_digit(radix))
        .count();
    let Ok(digits) = std::str::from_utf8(&digits[..count]) else {
        return f64::NAN;
    };
    if digits.is_empty() {
        return f64::NAN;
    }
    let value = digits_to_number(digits, radix);
    if negative { -value } else { value }
}

/// The byte or code unit written in hexadecimal at `start`.
fn hex(units: &[u16], start: usize, count: usize) -> Option<u16> {
    units
        .get(start..start + count)?
        .iter()
        .try_fold(0, |value, &unit| {
            let digit = char::from(u8::try_from(unit).ok()?).to_digit(16)?;
            Some(value * 16 + u16::try_from(digit).ok()?)
        })
}

/// `Encode`.
fn encode(call: &Call<'_>, unescaped: &[u8]) -> Completion {
    let text = to_string(&call.argument(0))?;
    let mut encoded = String::new();
    for c in char::decode_utf16(text.to_units()) {
        let Ok(c) = c else {
            return Err(uri_error());
        };
        if c.is_ascii_alphanumeric() || c.is_ascii() && unescaped.contains(&(c as u8)) {
            encoded.push(c);
        } else {
            for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                encoded += &format!("%{byte:02X}");
            }
        }
    }
    Ok(encoded.into())
}

/// `Decode`.
fn decode(call: &Call<'_>, preserved: &[u8]) -> Completion {
    let units = to_string(&call.argument(0))?.to_units();
    let mut text = StringBuilder::default();
    let mut index = 0;
    while index < units.len() {
        if units[index] != 0x25 {
            text.push_unit(units[index]);
            index += 1;
            continue;
        }
        let start = index;
        let mut byte = || {
            if units.get(index) != Some(&0x25) {
                return Err(uri_error());
            }
            let byte = hex(&units, index + 1, 2).ok_or_else(uri_error)?;
            index += 3;
            u8::try_from(byte).map_err(|_| uri_error())
        };
        let mut bytes = vec![byte()?];
        let count = match bytes[0] {
            0..0x80 => 1,
            0xc0..0xe0 => 2,
            0xe0..0xf0 => 3,
            0xf0..0xf8 => 4,
            _ => return Err(uri_error()),
        };
        for _ in 1..count {
            bytes.push(byte()?);
        }
        let decoded = std::str::from_utf8(&bytes).map_err(|_| uri_error())?;
        if count == 1 && preserved.contains(&bytes[0]) {
            for &unit in &units[start..index] {
                text.push_unit(unit);
            }
        } else {
            text.push_str(decoded);
        }
    }
    Ok(text.finish().into())
}

fn uri_error() -> crate::Throw {
    let prototype = &crate::realm::intrinsics().uri_error_prototype;
    crate::Throw(error::create(prototype, "URI malformed").into())
}

/// `structuredClone` of the HTML specification, for the built-in objects there are.
fn structured_clone(value: &Value, copies: &mut Vec<(Object, Object)>) -> Completion {
    let Value::Object(object) = value else {
        if let Value::Symbol(symbol) = value {
            return Err(cannot_clone(&symbol.descriptive_string()));
        }
        return Ok(value.clone());
    };
    if let Some((_, copy)) = copies.iter().find(|(own, _)| own == object) {
        return Ok(copy.into());
    }
    let intrinsics = crate::realm::intrinsics();
    let with = |prototype: &Object, slots| Object::with_slots(Some(prototype.clone()), slots);
    let copy = match object.slots() {
        Slots::Array(_) => crate::array::array_create(
            crate::value::length_to_number(crate::length_of_array_like(object)?),
            None,
        )?,
        Slots::Map(_) => with(
            &intrinsics.map_prototype,
            Slots::Map(super::collections::Table::default()),
        ),
        Slots::Set(_) => with(
            &intrinsics.set_prototype,
            Slots::Set(super::collections::Table::default()),
        ),
        Slots::Boolean(own) => with(&intrinsics.boolean_prototype, Slots::Boolean(*own)),
        Slots::Number(own) => with(&intrinsics.number_prototype, Slots::Number(*own)),
        Slots::String(own) => with(&intrinsics.string_prototype, Slots::String(own.clone())),
        Slots::BigInt(own) => with(&intrinsics.bigint_prototype, Slots::BigInt(own.clone())),
        Slots::Date(time) => crate::builtins::date::create(time.get()),
        Slots::RegExp(regexp) => {
            let copy = crate::builtins::regexp::regexp_create(&regexp.borrow());
            return Ok(copy);
        }
        Slots::Error => {
            let name = crate::get_v(value, &crate::key!("name"))?;
            let message = to_string(&crate::get_v(value, &crate::key!("message"))?)?;
            let prototype = match to_string(&name)?.to_string().as_str() {
                "EvalError" => &intrinsics.eval_error_prototype,
                "RangeError" => &intrinsics.range_error_prototype,
                "ReferenceError" => &intrinsics.reference_error_prototype,
                "SyntaxError" => &intrinsics.syntax_error_prototype,
                "TypeError" => &intrinsics.type_error_prototype,
                "URIError" => &intrinsics.uri_error_prototype,
                _ => &intrinsics.error_prototype,
            };
            let copy = error::create(prototype, &message.to_string());
            copies.push((object.clone(), copy.clone()));
            if object.get_own_property(&crate::key!("cause"))?.is_some() {
                let cause = crate::get_v(value, &crate::key!("cause"))?;
                let cause = structured_clone(&cause, copies)?;
                copy.define("cause", cause, Attributes::HIDDEN);
            }
            return Ok(copy.into());
        }
        // Shared memory stays shared. Structured cloning gives a new object for it, which only a
        // comparison of the two could tell.
        Slots::ArrayBuffer(buffer) if buffer.is_shared => return Ok(value.clone()),
        Slots::TypedArray(array) if array.is_shared() => {
            return crate::invoke(value, &crate::key!("subarray"), &[]);
        }
        Slots::ArrayBuffer(_) | Slots::TypedArray(_) => {
            let copy = crate::invoke(value, &crate::key!("slice"), &[])?;
            return Ok(copy);
        }
        Slots::Ordinary | Slots::Arguments => Object::new(),
        _ => return Err(cannot_clone(&error::describe(value))),
    };
    copies.push((object.clone(), copy.clone()));
    match (object.slots(), copy.slots()) {
        (Slots::Map(table), Slots::Map(target)) => {
            for (key, value) in table.entries() {
                let key = structured_clone(&key, copies)?;
                target.set(key, structured_clone(&value, copies)?);
            }
        }
        (Slots::Set(table), Slots::Set(target)) => {
            for (key, _) in table.entries() {
                target.set(structured_clone(&key, copies)?, Value::Undefined);
            }
        }
        (Slots::Ordinary | Slots::Arguments | Slots::Array(_), _) => {
            for key in object.own_property_keys()? {
                let enumerable = matches!(
                    object.get_own_property(&key)?, Some(own) if own.attributes.enumerable
                );
                if matches!(key, PropertyKey::Symbol(_)) || !enumerable {
                    continue;
                }
                let value = object.get(&key, value)?;
                let value = structured_clone(&value, copies)?;
                crate::create_data_property_or_throw(&copy, &key, value)?;
            }
        }
        _ => {}
    }
    Ok(copy.into())
}

/// A `DataCloneError`, which is a `DOMException`.
fn cannot_clone(what: &str) -> crate::Throw {
    let prototype = &crate::realm::intrinsics().error_prototype;
    let error = error::create(prototype, &format!("{what} could not be cloned."));
    error.define("name", "DataCloneError".into(), Attributes::HIDDEN);
    error::install_stack(
        &error,
        &format!("DataCloneError: {what} could not be cloned."),
    );
    crate::Throw(error.into())
}
