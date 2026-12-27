//! Type conversion (ECMA-262 §7.1).

use std::borrow::Cow;

use num_bigint::BigInt as Large;
use num_traits::Num as _;

use super::Operand;
use crate::{
    BigInt, Boolean, Completion, JsString, Object, PropertyKey, Value, builtins::Slots,
    builtins::known_date::Date, error, html_dda::emulates_undefined, key,
    operations::get_method_at, realm::intrinsics, site::symbol_site, string::Units,
};

/// The type `ToPrimitive` should prefer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hint {
    /// No preference.
    Default,
    /// Number.
    Number,
    /// String.
    String,
}

/// `ToPrimitive`.
pub fn to_primitive(value: &Value, hint: Hint) -> Completion {
    let Value::Object(object) = value else {
        return Ok(value.clone());
    };
    if hint == Hint::Number
        && let Some(time) = Date::of(value).time()
    {
        return Ok(time.into());
    }
    let exotic = get_method_at(value, symbol_site!(to_primitive))?;
    if !exotic.is_undefined() {
        let hint = match hint {
            Hint::Default => "default",
            Hint::Number => "number",
            Hint::String => "string",
        };
        let result = crate::call(&exotic, value, &[hint.into()])?;
        if matches!(result, Value::Object(_)) {
            return Err(error::type_error(
                "Cannot convert object to primitive value",
            ));
        }
        return Ok(result);
    }
    ordinary_to_primitive(object, hint)
}

/// `OrdinaryToPrimitive`.
pub(crate) fn ordinary_to_primitive(object: &Object, hint: Hint) -> Completion {
    let value: Value = object.into();
    let names = if hint == Hint::String {
        [key!("toString"), key!("valueOf")]
    } else {
        [key!("valueOf"), key!("toString")]
    };
    for name in names {
        let method = object.get(&name, &value)?;
        if method.as_callable().is_some() {
            let result = crate::call(&method, &value, &[])?;
            if !matches!(result, Value::Object(_)) {
                return Ok(result);
            }
        }
    }
    Err(error::type_error(
        "Cannot convert object to primitive value",
    ))
}

/// `ToBoolean`.
#[inline]
pub fn to_boolean(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => false,
        Value::Boolean(value) => value.get(),
        Value::Number(value) => number_to_boolean(value.get()),
        Value::String(value) => !value.is_empty(),
        Value::BigInt(value) => !value.is_zero(),
        Value::Symbol(_) => true,
        Value::Object(object) => !emulates_undefined(object),
    }
}

/// `ToBoolean` of a Number.
pub fn number_to_boolean(value: f64) -> bool {
    value != 0.0 && !value.is_nan()
}

/// `ToNumeric`.
pub fn to_numeric(value: &Value) -> Completion {
    match value {
        Value::Number(_) | Value::BigInt(_) => Ok(value.clone()),
        Value::Object(_) => to_numeric(&to_primitive(value, Hint::Number)?),
        _ => to_number(value).map(Value::number),
    }
}

/// `ToNumber`.
#[inline]
pub fn to_number(value: &Value) -> Completion<f64> {
    match value {
        Value::Number(value) => Ok(value.get()),
        value => other_to_number(value),
    }
}

fn other_to_number(value: &Value) -> Completion<f64> {
    match value {
        Value::Undefined => Ok(f64::NAN),
        Value::Null => Ok(0.0),
        Value::Boolean(value) => Ok(f64::from(u8::from(value.get()))),
        Value::Number(value) => Ok(value.get()),
        Value::String(text) => Ok(string_to_number(text)),
        Value::Symbol(_) => Err(error::type_error(
            "Cannot convert a Symbol value to a number",
        )),
        Value::BigInt(_) => Err(error::type_error(
            "Cannot convert a BigInt value to a number",
        )),
        Value::Object(_) => to_number(&to_primitive(value, Hint::Number)?),
    }
}

/// Whether a code unit is `WhiteSpace` or a `LineTerminator`.
pub(crate) fn is_whitespace(unit: u16) -> bool {
    matches!(
        unit,
        0x09..=0x0D | 0x20 | 0xA0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F
            | 0x3000 | 0xFEFF
    )
}

/// `TrimString`.
pub(crate) fn trim_string(text: &JsString, start: bool, end: bool) -> JsString {
    let (from, to) = trimmed(text, start, end);
    text.substring(from, to)
}

/// Where what `TrimString` leaves starts and ends.
pub(crate) fn trimmed(text: &JsString, start: bool, end: bool) -> (usize, usize) {
    fn range<U: Copy + Into<u16>>(units: &[U], start: bool, end: bool) -> (usize, usize) {
        let is_other = |unit: &U| !is_whitespace((*unit).into());
        let from = if start {
            units.iter().position(is_other).unwrap_or(units.len())
        } else {
            0
        };
        let to = if end {
            units[from..]
                .iter()
                .rposition(is_other)
                .map_or(from, |at| from + at + 1)
        } else {
            units.len()
        };
        (from, to)
    }
    match text.units() {
        Units::Latin1(units) => range(units, start, end),
        Units::Utf16(units) => range(units, start, end),
    }
}

/// The Number of `digits` or `digits.digits`, perhaps after a `-`, if that is quick to tell.
#[inline]
pub(crate) fn short_decimal(text: &[u8]) -> Option<f64> {
    /// These are exact, and so is an integer of as many digits as [`MOST_DIGITS`]. So dividing
    /// one by the other rounds only once.
    const POWERS: [f64; MOST_DIGITS + 1] = [
        1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15,
    ];
    const MOST_DIGITS: usize = 15;
    let (is_negative, digits) = match text {
        [b'-', digits @ ..] => (true, digits),
        digits => (false, digits),
    };
    if !digits.first().is_some_and(u8::is_ascii_digit) || digits.len() > MOST_DIGITS {
        return None;
    }
    let mut value = 0_u64;
    let mut point = None;
    for (index, byte) in digits.iter().enumerate() {
        match byte {
            b'0'..=b'9' => value = value * 10 + u64::from(byte - b'0'),
            b'.' if point.is_none() => point = Some(index),
            _ => return None,
        }
    }
    let places = point.map_or(0, |point| digits.len() - point - 1);
    #[expect(clippy::cast_precision_loss, reason = "it is less than 2^53")]
    let value = value as f64 / POWERS[places];
    Some(if is_negative { -value } else { value })
}

/// `StringToNumber`.
pub fn string_to_number(text: &JsString) -> f64 {
    if let Units::Latin1(units) = text.units()
        && let Some(number) = short_decimal(units)
    {
        return number;
    }
    let trimmed = trim_string(text, true, true);
    let Some(text) = trimmed.as_ascii() else {
        return f64::NAN;
    };
    if text.is_empty() {
        return 0.0;
    }
    if let Some((radix, digits)) = radix_prefix(text) {
        return digits_to_number(digits, radix);
    }
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    // Rust also accepts `inf`, `infinity` and `nan`.
    let numeric = unsigned == "Infinity"
        || unsigned.starts_with(|c: char| c.is_ascii_digit() || c == '.')
            && unsigned
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-'));
    if numeric {
        text.parse().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    }
}

fn radix_prefix(text: &str) -> Option<(u32, &str)> {
    let (prefix, digits) = text.split_at_checked(2)?;
    let radix = match prefix {
        "0x" | "0X" => 16,
        "0o" | "0O" => 8,
        "0b" | "0B" => 2,
        _ => return None,
    };
    Some((radix, digits))
}

/// The Number for digits in `radix`, rounded as V8 does: after every part that fits in 32 bits.
fn parts_to_number(digits: &str, radix: u32) -> f64 {
    let mut value = 0.0;
    let (mut part, mut multiplier) = (0, 1);
    for digit in digits.chars().filter_map(|digit| digit.to_digit(radix)) {
        if multiplier * radix > u32::MAX / 36 {
            value = value * f64::from(multiplier) + f64::from(part);
            (part, multiplier) = (0, 1);
        }
        part = part * radix + digit;
        multiplier *= radix;
    }
    value * f64::from(multiplier) + f64::from(part)
}

/// The Number for digits in `radix`, rounded correctly for 10 and powers of 2.
pub(crate) fn digits_to_number(digits: &str, radix: u32) -> f64 {
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return f64::NAN;
    }
    if let Ok(value) = u64::from_str_radix(digits, radix)
        && value <= 1 << 53
    {
        #[expect(clippy::cast_precision_loss, reason = "it is exact")]
        return value as f64;
    }
    if radix != 10 && !radix.is_power_of_two() {
        return parts_to_number(digits, radix);
    }
    Large::from_str_radix(digits, radix).map_or(f64::NAN, |value| bigint_to_number(&value.into()))
}

/// The Number nearest to a `BigInt`, ties to even.
pub fn bigint_to_number(value: &BigInt) -> f64 {
    // num-bigint's own conversion truncates; the shortest exact way to round is through decimal digits.
    if let Some(value) = value.small() {
        #[expect(clippy::cast_precision_loss, reason = "it rounds to even")]
        return value as f64;
    }
    value.to_string().parse().unwrap_or(f64::NAN)
}

/// `ToIntegerOrInfinity`.
pub fn to_integer_or_infinity(value: &Value) -> Completion<f64> {
    let number = to_number(value)?;
    // Adding zero turns -0 into +0.
    Ok(if number.is_nan() {
        0.0
    } else {
        number.trunc() + 0.0
    })
}

/// `ToInt32` of a Number.
#[inline]
pub fn number_to_int32(value: f64) -> i32 {
    number_to_uint32(value).cast_signed()
}

/// `Math.imul` of two Numbers.
#[inline]
pub fn number_imul(a: f64, b: f64) -> f64 {
    f64::from(number_to_int32(a).wrapping_mul(number_to_int32(b)))
}

/// `ToUint32` of a Number.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "modulo 2^32"
)]
#[inline]
pub fn number_to_uint32(value: f64) -> u32 {
    // Two comparisons rather than one of the absolute value: the optimizer sees that both hold
    // for what was an integer, and then drops the conversions to a Number and back.
    if value > -EXACT_INT64 && value < EXACT_INT64 {
        // SAFETY: `i64` holds every number between the two, once truncated.
        let integer = unsafe { value.to_int_unchecked::<i64>() };
        integer as u32
    } else {
        large_to_uint32(value)
    }
}

/// 2^63: Numbers closer to zero are in the range of `i64` once truncated.
const EXACT_INT64: f64 = 9_223_372_036_854_775_808.0;

/// `ToUint32` of a Number that isn't less than 2^63 from zero, perhaps because it is `NaN`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "each cast is exact"
)]
#[cold]
fn large_to_uint32(value: f64) -> u32 {
    if !value.is_finite() {
        return 0;
    }
    let modulus = 4_294_967_296.0;
    let wrapped = value % modulus;
    if wrapped < 0.0 {
        (wrapped + modulus) as u32
    } else {
        wrapped as u32
    }
}

/// `ToInt32`.
pub fn to_int32(value: &Value) -> Completion<i32> {
    to_number(value).map(number_to_int32)
}

/// `ToUint32`.
pub fn to_uint32(value: &Value) -> Completion<u32> {
    to_number(value).map(number_to_uint32)
}

/// `ToLength`.
pub(crate) fn to_length(value: &Value) -> Completion<usize> {
    let length = to_integer_or_infinity(value)?;
    Ok(number_to_index(length.clamp(0.0, 9_007_199_254_740_991.0)))
}

/// A non-negative integral Number as an index.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "callers pass integers from 0 to 2^53 - 1; larger ones saturate"
)]
pub(crate) fn number_to_index(value: f64) -> usize {
    value as usize
}

/// `ToIndex`.
pub(crate) fn to_index(value: &Value) -> Completion<usize> {
    let index = to_integer_or_infinity(value)?;
    if (0.0..=9_007_199_254_740_991.0).contains(&index) {
        Ok(number_to_index(index))
    } else {
        Err(error::range_error("Invalid index"))
    }
}

/// `ToIndex`, which throws `outside` for a number that is no index.
pub(crate) fn index_or(value: &Value, outside: impl FnOnce() -> crate::Throw) -> Completion<usize> {
    let integer = to_integer_or_infinity(value)?;
    to_index(&integer.into()).map_err(|_| outside())
}

/// A relative index argument (as in `slice(-1)`), clamped to `0..=length`.
pub(crate) fn relative_index(value: &Value, length: usize, default: usize) -> Completion<usize> {
    if value.is_undefined() {
        return Ok(default);
    }
    let relative = to_integer_or_infinity(value)?;
    let length = crate::value::length_to_number(length);
    Ok(number_to_index(if relative < 0.0 {
        (length + relative).max(0.0)
    } else {
        relative.min(length)
    }))
}

/// `Number::toString` with radix 10.
pub fn number_to_string(value: f64) -> JsString {
    match NumberText::new(value).as_bytes() {
        [digit] => JsString::from_unit((*digit).into()),
        text => JsString::from_latin1(&[text]),
    }
}

/// The two digits of each number below 100.
static PAIRS: [u8; 200] = {
    let mut pairs = [0; 200];
    let mut index = 0;
    while index < 100 {
        #[expect(clippy::cast_possible_truncation, reason = "it is less than 100")]
        let number = index as u8;
        pairs[2 * index] = b'0' + number / 10;
        pairs[2 * index + 1] = b'0' + number % 10;
        index += 1;
    }
    pairs
};

/// What `Number::toString` with radix 10 makes.
pub(crate) enum NumberText {
    /// The digits of a small integer that isn't negative, at the end.
    Small([u8; 10], usize),
    Other(String),
}

impl NumberText {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::float_cmp,
        reason = "checks whether it is a small integer"
    )]
    pub fn new(value: f64) -> Self {
        let mut rest = value as u32;
        if f64::from(rest) != value {
            return Self::Other(ryu_js::Buffer::new().format(value).to_owned());
        }
        let mut digits = [b'0'; 10];
        let mut start = digits.len();
        let mut put = |pair: u32| {
            let pair = 2 * pair as usize;
            start -= 2;
            digits[start..start + 2].copy_from_slice(&PAIRS[pair..pair + 2]);
        };
        while rest >= 100 {
            put(rest % 100);
            rest /= 100;
        }
        put(rest);
        // The first pair can start with a zero.
        Self::Small(digits, start + usize::from(rest < 10))
    }

    /// The text, which is ASCII.
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Small(digits, start) => &digits[*start..],
            Self::Other(text) => text.as_bytes(),
        }
    }
}

/// `ToString`.
pub fn to_string(value: &Value) -> Completion<JsString> {
    Ok(match value {
        Value::Undefined => crate::text!("undefined"),
        Value::Null => crate::text!("null"),
        Value::Boolean(Boolean::True) => crate::text!("true"),
        Value::Boolean(Boolean::False) => crate::text!("false"),
        Value::Number(value) => number_to_string(value.get()),
        Value::String(text) => text.clone(),
        Value::Symbol(_) => {
            return Err(error::type_error(
                "Cannot convert a Symbol value to a string",
            ));
        }
        Value::BigInt(value) => value.to_string().into(),
        Value::Object(_) => return to_string(&to_primitive(value, Hint::String)?),
    })
}

/// `ToPropertyKey`.
#[inline]
pub fn to_property_key(value: impl Operand) -> Completion<PropertyKey> {
    value.to_key()
}

/// The same for any value.
pub(super) fn value_to_key(value: &Value) -> Completion<PropertyKey> {
    match value {
        Value::String(text) => Ok(text.into()),
        Value::Symbol(symbol) => Ok(symbol.clone().into()),
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::float_cmp,
            reason = "checks whether it is an array index"
        )]
        Value::Number(number)
            if f64::from(number.get() as u32) == number.get()
                && number.get() < f64::from(u32::MAX) =>
        {
            Ok(PropertyKey::Index(number.get() as u32))
        }
        Value::Object(_) => value_to_key(&to_primitive(value, Hint::String)?),
        _ => Ok((&to_string(value)?).into()),
    }
}

/// `ToObject`.
pub fn to_object(value: &Value) -> Completion<Object> {
    object_for(value).map(Cow::into_owned)
}

/// [`to_object`], without counting another reference to a value that is an object.
pub(crate) fn object_for(value: &Value) -> Completion<Cow<'_, Object>> {
    let intrinsics = intrinsics();
    let (prototype, slots) = match value {
        Value::Undefined | Value::Null => {
            return Err(error::type_error(
                "Cannot convert undefined or null to object",
            ));
        }
        Value::Object(object) => return Ok(Cow::Borrowed(object)),
        Value::Boolean(value) => (&intrinsics.boolean_prototype, Slots::Boolean(value.get())),
        Value::Number(value) => (&intrinsics.number_prototype, Slots::Number(value.get())),
        Value::String(value) => (&intrinsics.string_prototype, Slots::String(value.clone())),
        Value::Symbol(value) => (&intrinsics.symbol_prototype, Slots::Symbol(value.clone())),
        Value::BigInt(value) => (&intrinsics.bigint_prototype, Slots::BigInt(value.clone())),
    };
    let object = Object::with_slots(Some(prototype.clone()), slots);
    Ok(Cow::Owned(object))
}

/// `StringToBigInt`.
pub(crate) fn string_to_bigint(text: &JsString) -> Option<BigInt> {
    let trimmed = trim_string(text, true, true);
    let text = trimmed.as_ascii()?;
    if text.is_empty() {
        return Some(0_i64.into());
    }
    let (radix, digits) = radix_prefix(text).unwrap_or((10, text));
    let unsigned = if radix == 10 {
        digits.strip_prefix(['+', '-']).unwrap_or(digits)
    } else {
        digits
    };
    if unsigned.is_empty() || !unsigned.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    let value = Large::from_str_radix(unsigned, radix).ok()?;
    Some(if digits.starts_with('-') {
        (-value).into()
    } else {
        value.into()
    })
}

/// `ToBigInt`.
pub fn to_bigint(value: &Value) -> Completion<BigInt> {
    let primitive = to_primitive(value, Hint::Number)?;
    match &primitive {
        Value::BigInt(value) => Ok(value.clone()),
        Value::Boolean(value) => Ok(BigInt::from(u8::from(value.get()))),
        Value::String(text) => string_to_bigint(text)
            .ok_or_else(|| error::syntax_error(&format!("Cannot convert {text} to a BigInt"))),
        _ => Err(error::type_error(&format!(
            "Cannot convert {} to a BigInt",
            error::describe(&primitive)
        ))),
    }
}

/// `NumberToBigInt`.
pub(crate) fn number_to_bigint(value: f64) -> Completion<BigInt> {
    if value.fract() != 0.0 || !value.is_finite() {
        return Err(error::range_error(&format!(
            "The number {} cannot be converted to a BigInt because it is not an integer",
            number_to_string(value)
        )));
    }
    if value.abs() < 9.0e18 {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "it is an integer that fits"
        )]
        return Ok((value as i64).into());
    }
    let bits = value.to_bits() & !(1 << 63);
    let exponent = i64::try_from(bits >> 52).unwrap_or(0) - 1075;
    let mantissa = Large::from(bits & ((1 << 52) - 1) | 1 << 52);
    let magnitude = mantissa << exponent;
    Ok(if value < 0.0 { -magnitude } else { magnitude }.into())
}
