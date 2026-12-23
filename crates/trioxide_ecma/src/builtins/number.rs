//! `Number` (ECMA-262 §21.1).

use crate::{
    Attributes, Completion, JsString, Value,
    builtins::{Slots, create_from_constructor},
    error, is_integral_number, number_to_string,
    realm::{Intrinsics, intrinsics},
    to_integer_or_infinity, to_numeric,
};

const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

pub(super) fn set_up(realm: &Intrinsics) {
    let prototype = &realm.number_prototype;
    let constructor = realm.constructor("Number", 1, prototype, |call| {
        let value = match call.arguments.first() {
            None => 0.0,
            Some(value) => match to_numeric(value)? {
                Value::BigInt(value) => crate::bigint_to_number(&value),
                value => crate::to_number(&value)?,
            },
        };
        if call.new_target.is_none() {
            return Ok(value.into());
        }
        let slots = Slots::Number(value);
        Ok(create_from_constructor(call, "Number", &intrinsics().number_prototype, slots)?.into())
    });
    for (name, value) in [
        ("EPSILON", f64::EPSILON),
        ("MAX_SAFE_INTEGER", MAX_SAFE_INTEGER),
        ("MAX_VALUE", f64::MAX),
        ("MIN_SAFE_INTEGER", -MAX_SAFE_INTEGER),
        ("MIN_VALUE", 5e-324),
        ("NaN", f64::NAN),
        ("NEGATIVE_INFINITY", f64::NEG_INFINITY),
        ("POSITIVE_INFINITY", f64::INFINITY),
    ] {
        constructor.define(name, value.into(), Attributes::NONE);
    }
    constructor.methods(&[
        ("isFinite", 1, |call| {
            Ok(matches!(call.argument(0), Value::Number(x) if x.is_finite()).into())
        }),
        ("isInteger", 1, |call| {
            Ok(is_integral_number(&call.argument(0)).into())
        }),
        ("isNaN", 1, |call| {
            Ok(matches!(call.argument(0), Value::Number(x) if x.is_nan()).into())
        }),
        ("isSafeInteger", 1, |call| {
            let value = call.argument(0);
            Ok((is_integral_number(&value)
                && matches!(value, Value::Number(x) if x.abs() <= MAX_SAFE_INTEGER))
            .into())
        }),
    ]);
    // The same functions as the globals (§21.1.2.12-13).
    for name in ["parseFloat", "parseInt"] {
        let (length, code) = super::global::number_parser(name);
        let function = crate::function::builtin(name, length, code);
        constructor.define(name, (&function).into(), Attributes::HIDDEN);
        realm.define_global(name, function.into());
    }
    prototype.methods(&[
        ("toExponential", 1, |call| {
            let x = this_number(call.this)?;
            let digits = to_integer_or_infinity(&call.argument(0))?;
            if !x.is_finite() {
                return Ok(number_to_string(x).into());
            }
            if !(0.0..=100.0).contains(&digits) {
                return Err(error::range_error(
                    "toExponential() argument must be between 0 and 100",
                ));
            }
            let text = if call.argument(0).is_undefined() {
                format!("{:e}", x.abs())
            } else {
                let digits = crate::number_to_index(digits);
                let (text, exponent) = significant_digits(x.abs(), digits + 1);
                format!("{}e{exponent}", with_point(&text, 1))
            };
            Ok(signed(x, &with_exponent_sign(&text)).into())
        }),
        ("toFixed", 1, |call| {
            let x = this_number(call.this)?;
            let digits = to_integer_or_infinity(&call.argument(0))?;
            if !(0.0..=100.0).contains(&digits) {
                return Err(error::range_error(
                    "toFixed() digits argument must be between 0 and 100",
                ));
            }
            if !x.is_finite() || x.abs() >= 1e21 {
                return Ok(number_to_string(x).into());
            }
            let text = fixed(x.abs(), crate::number_to_index(digits));
            // -0 has no sign, but numbers that round to it do.
            Ok(if x < 0.0 { format!("-{text}") } else { text }.into())
        }),
        ("toLocaleString", 0, |call| {
            Ok(to_locale_string(this_number(call.this)?, &call.argument(1))?.into())
        }),
        ("toPrecision", 1, |call| {
            let x = this_number(call.this)?;
            if call.argument(0).is_undefined() {
                return Ok(number_to_string(x).into());
            }
            let precision = to_integer_or_infinity(&call.argument(0))?;
            if !x.is_finite() {
                return Ok(number_to_string(x).into());
            }
            if !(1.0..=100.0).contains(&precision) {
                return Err(error::range_error(
                    "toPrecision() argument must be between 1 and 100",
                ));
            }
            let precision = crate::number_to_index(precision);
            let (digits, exponent) = significant_digits(x.abs(), precision);
            let count = i32::try_from(precision).unwrap_or(i32::MAX);
            let text = if exponent < -6 || exponent >= count {
                with_exponent_sign(&format!("{}e{exponent}", with_point(&digits, 1)))
            } else if exponent < 0 {
                format!(
                    "0.{}{digits}",
                    "0".repeat(exponent.unsigned_abs() as usize - 1)
                )
            } else {
                with_point(&digits, exponent.unsigned_abs() as usize + 1)
            };
            Ok(signed(x, &text).into())
        }),
        ("toString", 1, |call| {
            let x = this_number(call.this)?;
            let radix = radix_argument(&call.argument(0))?;
            Ok(if radix == 10 || !x.is_finite() {
                number_to_string(x)
            } else {
                to_radix(x, radix).into()
            }
            .into())
        }),
        ("valueOf", 0, |call| Ok(this_number(call.this)?.into())),
    ]);
}

/// The radix `toString` takes.
pub(super) fn radix_argument(value: &Value) -> Completion<u32> {
    if value.is_undefined() {
        return Ok(10);
    }
    let radix = to_integer_or_infinity(value)?;
    if !(2.0..=36.0).contains(&radix) {
        return Err(error::range_error(
            "toString() radix must be between 2 and 36",
        ));
    }
    Ok(crate::number_to_uint32(radix))
}

fn this_number(this: &Value) -> Completion<f64> {
    match this {
        Value::Number(value) => Ok(*value),
        Value::Object(object) if let Slots::Number(value) = object.slots() => Ok(*value),
        _ => Err(super::incompatible_receiver(
            "Number.prototype.valueOf",
            this,
        )),
    }
}

fn signed(x: f64, text: &str) -> String {
    if x < 0.0 {
        format!("-{text}")
    } else {
        text.into()
    }
}

/// Puts a decimal point after `position` digits, if any follow.
fn with_point(digits: &str, position: usize) -> String {
    let (whole, fraction) = digits.split_at(position);
    if fraction.is_empty() {
        whole.into()
    } else {
        format!("{whole}.{fraction}")
    }
}

/// JavaScript writes `e+5` where Rust writes `e5`.
fn with_exponent_sign(text: &str) -> String {
    if text.contains("e-") {
        text.into()
    } else {
        text.replace('e', "e+")
    }
}

/// Adds one to a decimal numeral, which may contain a point.
fn increment_digits(text: &str) -> String {
    let mut digits: Vec<u8> = text.bytes().collect();
    for digit in digits.iter_mut().rev() {
        match digit {
            b'9' => *digit = b'0',
            b'.' => {}
            _ => {
                *digit += 1;
                return String::from_utf8_lossy(&digits).into_owned();
            }
        }
    }
    format!("1{}", String::from_utf8_lossy(&digits))
}

/// `x` with exactly `digits` decimals; ties round up, where Rust rounds them to even.
fn fixed(x: f64, digits: usize) -> String {
    let more = format!("{x:.*}", digits + 1);
    // The decimals of a binary fraction end where doubling makes it whole.
    let exact = (x * 2_f64.powi(i32::try_from(digits).unwrap_or(0) + 1)).fract() == 0.0;
    if let Some(shorter) = more.strip_suffix('5')
        && exact
    {
        return increment_digits(shorter.strip_suffix('.').unwrap_or(shorter));
    }
    format!("{x:.digits$}")
}

/// The first `count` significant digits of `x`, and the exponent of the first.
fn significant_digits(x: f64, count: usize) -> (String, i32) {
    let parse = |text: &str| {
        let (digits, exponent) = text.split_once('e').unwrap_or((text, "0"));
        (digits.replace('.', ""), exponent.parse().unwrap_or(0))
    };
    let (more, exponent) = parse(&format!("{x:.count$e}"));
    if let Some(shorter) = more.strip_suffix('5')
        && format!("{x:.*e}", count + 40)
            .split_once('e')
            .is_some_and(|(digits, _)| {
                digits.replace('.', "")[count + 1..]
                    .bytes()
                    .all(|b| b == b'0')
            })
        && x.to_bits().trailing_zeros() > 0
    {
        let up = increment_digits(shorter);
        if up.len() > shorter.len() {
            return (up[..count].into(), exponent + 1);
        }
        return (up, exponent);
    }
    parse(&format!("{x:.*e}", count - 1))
}

/// `Number::toString` for radixes other than 10, with as many digits as V8 gives.
fn to_radix(x: f64, radix: u32) -> String {
    let digit = |value: f64| char::from_digit(crate::number_to_uint32(value), radix).unwrap_or('0');
    let base = f64::from(radix);
    let magnitude = x.abs();
    let mut whole = magnitude.trunc();
    let mut fraction = magnitude - whole;
    // Half the distance to the next number: digits past it don't identify the number.
    let mut delta = (0.5 * (magnitude.next_up() - magnitude)).max(f64::from_bits(1));
    let mut decimals = Vec::new();
    if fraction >= delta {
        #[expect(clippy::float_cmp, reason = "exactly half is a tie")]
        loop {
            fraction *= base;
            delta *= base;
            let next = fraction.trunc();
            decimals.push(next);
            fraction -= next;
            if (fraction > 0.5 || fraction == 0.5 && next % 2.0 != 0.0) && fraction + delta > 1.0 {
                // Round up, carrying into the whole part if need be.
                loop {
                    let Some(last) = decimals.pop() else {
                        whole += 1.0;
                        break;
                    };
                    if last + 1.0 < base {
                        decimals.push(last + 1.0);
                        break;
                    }
                }
                break;
            }
            if fraction < delta {
                break;
            }
        }
    }
    let mut digits = Vec::new();
    // Digits a double has no precision for are zeros.
    while whole >= 9_007_199_254_740_992.0 * base {
        whole /= base;
        digits.push('0');
    }
    loop {
        digits.push(digit(whole % base));
        whole = (whole / base).trunc();
        if whole <= 0.0 {
            break;
        }
    }
    let mut text = String::new();
    if x < 0.0 {
        text.push('-');
    }
    text.extend(digits.iter().rev());
    if !decimals.is_empty() {
        text.push('.');
        text.extend(decimals.into_iter().map(digit));
    }
    text
}

/// `Number.prototype.toLocaleString` in the `en-US` locale.
pub(super) fn to_locale_string(x: f64, options: &Value) -> Completion<JsString> {
    let digits = |key: crate::PropertyKey| -> Completion<Option<usize>> {
        if options.is_undefined() {
            return Ok(None);
        }
        match crate::get_v(options, &key)? {
            Value::Undefined => Ok(None),
            value => Ok(Some(crate::to_index(&value)?.min(100))),
        }
    };
    let minimum = digits(crate::key!("minimumFractionDigits"))?;
    let maximum = digits(crate::key!("maximumFractionDigits"))?;
    if x.is_nan() {
        return Ok("NaN".into());
    }
    let sign = if x.is_sign_negative() { "-" } else { "" };
    if x.is_infinite() {
        return Ok(format!("{sign}∞").into());
    }
    let minimum_digits = minimum.unwrap_or(0).min(maximum.unwrap_or(100));
    let maximum_digits = maximum.unwrap_or(minimum_digits.max(3));
    // Locale formatting rounds the shortest decimal form, half away from zero.
    let text = fixed_decimal(&format!("{}", x.abs()), maximum_digits);
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let kept = fraction.trim_end_matches('0').len().max(minimum_digits);
    let mut out = format!("{sign}{}", group_digits(whole));
    if kept > 0 {
        out.push('.');
        out.push_str(&format!("{fraction:0<kept$}")[..kept]);
    }
    Ok(out.into())
}

fn fixed_decimal(text: &str, digits: usize) -> String {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if fraction.len() <= digits {
        return text.into();
    }
    let kept = with_point(&format!("{whole}{}", &fraction[..digits]), whole.len());
    if fraction.as_bytes()[digits] >= b'5' {
        increment_digits(&kept)
    } else {
        kept
    }
}

/// Separates thousands.
pub(super) fn group_digits(digits: &str) -> String {
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}
