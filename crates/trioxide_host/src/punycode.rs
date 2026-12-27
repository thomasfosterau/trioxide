//! `node:punycode` (RFC 3492), which Node keeps for old programs.

use trioxide_ecma::{self as js, Attributes, Call, Completion, JsString, Object, Throw, Value};

const LARGEST: u32 = i32::MAX.cast_unsigned();
const BASE: u32 = 36;
const LEAST: u32 = 1;
const MOST: u32 = 26;
const INITIAL_BIAS: u32 = 72;
const INITIAL_CODE: u32 = 0x80;
const DIGITS: &[u8; 36] = b"abcdefghijklmnopqrstuvwxyz0123456789";

#[cold]
fn overflow() -> Throw {
    js::range_error("Overflow: input needs wider integers to process")
}

#[cold]
fn invalid() -> Throw {
    js::range_error("Invalid input")
}

fn adapt(delta: u32, count: u32, is_first: bool) -> u32 {
    let mut rest = delta / if is_first { 700 } else { 2 };
    rest += rest / count;
    let mut bias = 0;
    while rest > (BASE - LEAST) * MOST / 2 {
        rest /= BASE - LEAST;
        bias += BASE;
    }
    bias + (BASE - LEAST + 1) * rest / (rest + 38)
}

fn threshold(position: u32, bias: u32) -> u32 {
    position.saturating_sub(bias).clamp(LEAST, MOST)
}

/// The code points of a string, among which half of a surrogate pair can be.
fn points(text: &JsString) -> Vec<u32> {
    char::decode_utf16(text.to_units())
        .map(|it| it.map_or_else(|error| error.unpaired_surrogate().into(), u32::from))
        .collect()
}

/// `String.fromCodePoint(...points)`.
fn text_of(points: &[u32]) -> Completion<JsString> {
    let mut units = Vec::with_capacity(points.len());
    for &point in points {
        match (u16::try_from(point), char::from_u32(point)) {
            (Ok(unit), _) => units.push(unit),
            (_, Some(character)) => units.extend_from_slice(character.encode_utf16(&mut [0; 2])),
            _ => return Err(js::range_error(&format!("Invalid code point {point}"))),
        }
    }
    Ok(JsString::from_utf16(&units))
}

fn decoded(input: &[u16]) -> Completion<JsString> {
    let end = input.iter().rposition(|&unit| unit == u16::from(b'-'));
    let end = end.unwrap_or(0);
    if input[..end].iter().any(|&unit| unit >= 0x80) {
        return Err(js::range_error(
            "Illegal input >= 0x80 (not a basic code point)",
        ));
    }
    let mut output: Vec<u32> = input[..end].iter().map(|&unit| unit.into()).collect();
    let (mut code, mut bias, mut index) = (INITIAL_CODE, INITIAL_BIAS, 0_u32);
    let mut rest = input[if end > 0 { end + 1 } else { 0 }..].iter();
    while rest.len() > 0 {
        let before = index;
        let (mut weight, mut position) = (1, BASE);
        loop {
            let unit = rest.next().and_then(|&unit| u8::try_from(unit).ok());
            let digit = match unit.ok_or_else(invalid)? {
                digit @ b'0'..=b'9' => digit - b'0' + 26,
                letter if letter.is_ascii_alphabetic() => letter.to_ascii_lowercase() - b'a',
                _ => return Err(invalid()),
            };
            let digit = u32::from(digit);
            if digit > (LARGEST - index) / weight {
                return Err(overflow());
            }
            index += digit * weight;
            let least = threshold(position, bias);
            if digit < least {
                break;
            }
            if weight > LARGEST / (BASE - least) {
                return Err(overflow());
            }
            weight *= BASE - least;
            position += BASE;
        }
        let count = u32::try_from(output.len() + 1).map_err(|_| overflow())?;
        bias = adapt(index - before, count, before == 0);
        if index / count > LARGEST - code {
            return Err(overflow());
        }
        code += index / count;
        index %= count;
        output.insert(index as usize, code);
        index += 1;
    }
    text_of(&output)
}

fn encoded(text: &JsString) -> Completion<String> {
    let points = points(text);
    let basic = points.iter().filter_map(|&point| char::from_u32(point));
    let mut output: String = basic.filter(char::is_ascii).collect();
    let basic = u32::try_from(output.len()).map_err(|_| overflow())?;
    if basic > 0 {
        output.push('-');
    }
    let (mut code, mut delta, mut bias, mut handled) = (INITIAL_CODE, 0_u32, INITIAL_BIAS, basic);
    while let Some(&next) = points.iter().filter(|&&point| point >= code).min() {
        if next - code > (LARGEST - delta) / (handled + 1) {
            return Err(overflow());
        }
        delta += (next - code) * (handled + 1);
        code = next;
        for &point in &points {
            if point < code {
                delta += 1;
                if delta > LARGEST {
                    return Err(overflow());
                }
            }
            if point != code {
                continue;
            }
            let (mut rest, mut position) = (delta, BASE);
            loop {
                let least = threshold(position, bias);
                if rest < least {
                    break;
                }
                let digit = least + (rest - least) % (BASE - least);
                output.push(DIGITS[digit as usize].into());
                rest = (rest - least) / (BASE - least);
                position += BASE;
            }
            output.push(DIGITS[rest as usize].into());
            bias = adapt(delta, handled + 1, handled == basic);
            delta = 0;
            handled += 1;
        }
        delta += 1;
        code += 1;
    }
    Ok(output)
}

/// Converts each label of a domain, and leaves what is before the `@` of an address alone.
fn map_domain(
    text: &JsString,
    convert: impl Fn(&[u16]) -> Completion<Option<JsString>>,
) -> Completion<JsString> {
    let units = text.to_units();
    let mut parts = units.split(|&unit| unit == u16::from(b'@'));
    let first = parts.next().unwrap_or(&[]);
    let mut out = Vec::with_capacity(units.len());
    let domain = match parts.next() {
        Some(domain) => {
            out.extend_from_slice(first);
            out.push(b'@'.into());
            domain
        }
        None => first,
    };
    let is_dot = |unit: &u16| matches!(unit, 0x2e | 0x3002 | 0xff0e | 0xff61);
    for (at, label) in domain.split(is_dot).enumerate() {
        if at > 0 {
            out.push(b'.'.into());
        }
        match convert(label)? {
            Some(label) => out.extend(label.to_units()),
            None => out.extend_from_slice(label),
        }
    }
    Ok(JsString::from_utf16(&out))
}

/// `toUnicode(domain)`.
pub(crate) fn domain_to_unicode(domain: &JsString) -> Completion<JsString> {
    let prefix: Vec<u16> = "xn--".encode_utf16().collect();
    map_domain(domain, |label| {
        let label = label.strip_prefix(&*prefix);
        label.map(decoded).transpose()
    })
}

fn to_ascii(call: &Call<'_>) -> Completion {
    let domain = js::to_string(call.borrowed(0))?;
    let domain = map_domain(&domain, |label| {
        if label.iter().all(|&unit| unit < 0x80) {
            return Ok(None);
        }
        let label = encoded(&JsString::from_utf16(label))?;
        Ok(Some(format!("xn--{label}").into()))
    })?;
    Ok(domain.into())
}

fn encode_points(call: &Call<'_>) -> Completion {
    let mut points = Vec::new();
    for value in js::iterable_to_list(call.borrowed(0), "codePoints")? {
        let point = js::to_number(&value)?;
        let is_point = js::is_integer(point) && (0.0..=1_114_111.0).contains(&point);
        if !is_point {
            let shown = js::to_string(&value)?;
            return Err(js::range_error(&format!("Invalid code point {shown}")));
        }
        points.push(js::number_to_uint32(point));
    }
    Ok(text_of(&points)?.into())
}

/// The exports of `node:punycode`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let ucs2 = Object::new();
        ucs2.define_functions(&[
            ("decode", 1, |call| {
                let points = points(&js::to_string(call.borrowed(0))?);
                Ok(js::create_array_from_list(points.into_iter().map(Value::from)).into())
            }),
            ("encode", 1, encode_points),
        ]);
        let exports = Object::new();
        exports.define_value("version", "2.1.0", Attributes::ALL);
        exports.define_value("ucs2", ucs2, Attributes::ALL);
        exports.define_functions(&[
            ("decode", 1, |call| {
                Ok(decoded(&js::to_string(call.borrowed(0))?.to_units())?.into())
            }),
            ("encode", 1, |call| {
                Ok(encoded(&js::to_string(call.borrowed(0))?)?.into())
            }),
            ("toASCII", 1, to_ascii),
            ("toUnicode", 1, |call| {
                Ok(domain_to_unicode(&js::to_string(call.borrowed(0))?)?.into())
            }),
        ]);
        exports
    });
    Ok(exports.into())
}
