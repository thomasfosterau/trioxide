//! The global object's own functions and values (ECMA-262 §19).

use crate::{
    Attributes, Code, Completion, JsString, StringBuilder, Value,
    builtins::callback,
    digits_to_number, error,
    function::builtin,
    is_whitespace,
    operations::short_decimal,
    promise::enqueue_job,
    realm::{IntrinsicFunction, Intrinsics},
    string::Units,
    to_int32, to_number, to_string,
};

pub(super) fn set_up(realm: &Intrinsics) {
    let global = &realm.global;
    realm.define_global("globalThis", global.into());
    // Node's name for it.
    global.define("global", global.into(), Attributes::ALL);
    global.define("undefined", Value::Undefined, Attributes::NONE);
    global.define("NaN", f64::NAN.into(), Attributes::NONE);
    global.define("Infinity", f64::INFINITY.into(), Attributes::NONE);
    let eval = builtin("eval", 1, evaluate);
    global.define("eval", (&eval).into(), Attributes::HIDDEN);
    realm.set_function(IntrinsicFunction::eval, eval);
    global.methods(&[
        ("isFinite", 1, |call| {
            Ok(to_number(call.borrowed(0))?.is_finite().into())
        }),
        ("isNaN", 1, |call| {
            Ok(to_number(call.borrowed(0))?.is_nan().into())
        }),
        ("decodeURI", 1, |call| {
            Ok(decode(&to_string(call.borrowed(0))?, b";/?:@&=+$,#")?.into())
        }),
        ("decodeURIComponent", 1, |call| {
            Ok(decode(&to_string(call.borrowed(0))?, b"")?.into())
        }),
        ("encodeURI", 1, |call| {
            Ok(encode(&to_string(call.borrowed(0))?, b";/?:@&=+$,#-_.!~*'()")?.into())
        }),
        ("encodeURIComponent", 1, |call| {
            Ok(encode(&to_string(call.borrowed(0))?, b"-_.!~*'()")?.into())
        }),
        ("escape", 1, |call| {
            let mut text = StringBuilder::default();
            for unit in to_string(call.borrowed(0))?.to_units() {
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
            let units = to_string(call.borrowed(0))?.to_units();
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
            let callback = crate::bind_async_operation(callback(call, 0)?, "Microtask", true);
            enqueue_job(move || {
                if let Err(throw) = crate::call(&callback, &Value::Undefined, &[]) {
                    crate::host::report_uncaught(&throw);
                }
            });
            Ok(Value::Undefined)
        }),
    ]);
}

#[cfg(feature = "interpret")]
use crate::interpret::evaluate_indirectly as evaluate;

/// `eval`, for programs that seemed not to use it: they have no parser.
#[cfg(not(feature = "interpret"))]
fn evaluate(call: &crate::Call<'_>) -> Completion {
    match call.borrowed(0) {
        Value::String(_) => Err(error::type_error(
            "this program was compiled without support for eval",
        )),
        value => Ok(value.clone()),
    }
}

/// `parseFloat` or `parseInt`, with its length.
pub(super) fn number_parser(name: &str) -> (u32, Code) {
    if name == "parseFloat" {
        return (1, |call| {
            let text = to_string(call.borrowed(0))?;
            Ok(parse_float(&text).into())
        });
    }
    (2, |call| {
        let text = to_string(call.borrowed(0))?;
        Ok(parse_int(&text, to_int32(call.borrowed(1))?).into())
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

/// `parseFloat` of a String.
pub fn parse_float(text: &JsString) -> f64 {
    if let Units::Latin1(units) = text.units()
        && let Some(number) = short_decimal(units)
    {
        return number;
    }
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

/// `parseInt` of a String. No radix is 0.
pub fn parse_int(text: &JsString, radix: i32) -> f64 {
    // Digits up to the end or something else, without white space, a sign or a prefix.
    if let Units::Latin1(units @ [b'1'..=b'9', ..]) = text.units()
        && matches!(radix, 0 | 10)
    {
        let count = units.iter().take_while(|it| it.is_ascii_digit()).count();
        if count <= 15 {
            let digits = units[..count].iter();
            let value = digits.fold(0_u64, |value, it| value * 10 + u64::from(it - b'0'));
            #[expect(clippy::cast_precision_loss, reason = "it is less than 2^53")]
            return value as f64;
        }
    }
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

/// `encodeURIComponent(text)`.
pub fn encode_uri_component(text: &JsString) -> Completion<JsString> {
    encode(text, b"-_.!~*'()")
}

/// `decodeURIComponent(text)`.
pub fn decode_uri_component(text: &JsString) -> Completion<JsString> {
    decode(text, b"")
}

/// `Encode`.
fn encode(text: &JsString, unescaped: &[u8]) -> Completion<JsString> {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let is_kept = |unit: u8| unit.is_ascii_alphanumeric() || unescaped.contains(&unit);
    if let Units::Latin1(units) = text.units()
        && units.iter().all(|unit| is_kept(*unit))
    {
        return Ok(text.clone());
    }
    let mut encoded = Vec::with_capacity(text.len() + text.len() / 2);
    let mut push = |c: char| {
        if let Ok(unit) = u8::try_from(c)
            && is_kept(unit)
        {
            encoded.push(unit);
            return;
        }
        for byte in c.encode_utf8(&mut [0; 4]).bytes() {
            let digit = |digit: u8| DIGITS[usize::from(digit)];
            encoded.extend([b'%', digit(byte >> 4), digit(byte & 0xf)]);
        }
    };
    match text.units() {
        Units::Latin1(units) => units.iter().for_each(|unit| push(char::from(*unit))),
        Units::Utf16(units) => {
            for c in char::decode_utf16(units.iter().copied()) {
                push(c.map_err(|_| uri_error())?);
            }
        }
    }
    Ok(JsString::from_latin1(&[&encoded]))
}

/// `Decode`.
fn decode(text: &JsString, preserved: &[u8]) -> Completion<JsString> {
    match text.units() {
        Units::Latin1(units) if !units.contains(&b'%') => Ok(text.clone()),
        Units::Latin1(units) => decode_units(text, units, preserved),
        Units::Utf16(units) => decode_units(text, units, preserved),
    }
}

fn decode_units<U: Copy + Into<u16>>(
    text: &JsString,
    units: &[U],
    preserved: &[u8],
) -> Completion<JsString> {
    let mut decoded = StringBuilder::default();
    let mut index = 0;
    while let Some(count) = units[index..].iter().position(|it| (*it).into() == 0x25) {
        decoded.push_range(text, index, index + count);
        index += count;
        let start = index;
        let mut byte = || {
            let [percent, high, low] = units.get(index..index + 3)? else {
                return None;
            };
            index += 3;
            let digit = |unit: U| char::from_u32(unit.into().into())?.to_digit(16);
            let byte = digit(*high)? << 4 | digit(*low)?;
            u8::try_from(byte)
                .ok()
                .filter(|_| (*percent).into() == 0x25)
        };
        let mut bytes = [byte().ok_or_else(uri_error)?, 0, 0, 0];
        let count = match bytes[0] {
            0..0x80 => 1,
            0xc0..0xe0 => 2,
            0xe0..0xf0 => 3,
            0xf0..0xf8 => 4,
            _ => return Err(uri_error()),
        };
        for place in &mut bytes[1..count] {
            *place = byte().ok_or_else(uri_error)?;
        }
        let character = std::str::from_utf8(&bytes[..count]).map_err(|_| uri_error())?;
        if count == 1 && preserved.contains(&bytes[0]) {
            decoded.push_range(text, start, index);
        } else {
            decoded.push_str(character);
        }
    }
    decoded.push_range(text, index, units.len());
    Ok(decoded.finish())
}

fn uri_error() -> crate::Throw {
    let prototype = &crate::realm::intrinsics().uri_error_prototype;
    crate::Throw::new(error::create(prototype, "URI malformed").into())
}
