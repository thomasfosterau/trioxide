//! Operators (ECMA-262 §13.5-13.15): `ApplyStringOrNumericBinaryOperator` for each operator,
//! with Numbers handled first.

use super::{
    Hint, Operand, convert::NumberText, get_element, number_to_int32, number_to_uint32,
    operand::with_both, put_element, to_bigint, to_numeric, to_primitive, to_string,
};
use crate::{
    BigInt, Completion, Part, Value, append, error,
    html_dda::emulates_undefined,
    name,
    site::{Site, get_v_at, put_value_at},
};

/// `x + y`.
#[inline]
pub fn add<X: Operand, Y: Operand>(x: X, y: Y) -> Completion {
    match (x.number(), y.number()) {
        (Some(x), Some(y)) => Ok(Value::number(x + y)),
        _ => add_others(x, y),
    }
}

#[inline(never)]
fn add_others<X: Operand, Y: Operand>(x: X, y: Y) -> Completion {
    match (x.text(), y.text(), y.number()) {
        (Some(x), Some(y), _) => {
            check_length(x.len() + y.len())?;
            Ok(Value::String(x.concat(y)))
        }
        (Some(x), _, Some(y)) => {
            let y = NumberText::new(y);
            check_length(x.len() + y.as_bytes().len())?;
            Ok(Value::String(x.concat_ascii(y.as_bytes())))
        }
        _ => with_both(x, y, add_slow),
    }
}

/// The longest string V8 makes.
pub(crate) const MAX_LENGTH: usize = (1 << 29) - 24;

pub(crate) fn check_length(length: usize) -> Completion<()> {
    if length > MAX_LENGTH {
        return Err(error::range_error("Invalid string length"));
    }
    Ok(())
}

/// `value.key += added`, where both sites are that key's.
pub fn add_to_property(
    value: &Value,
    get: &'static Site,
    set: &'static Site,
    added: impl Operand,
) -> Completion<()> {
    if add_in_place(value, set, added) {
        return Ok(());
    }
    let sum = add(&get_v_at(value, get)?, added)?;
    put_value_at(value, set, sum)
}

/// `value[property] += added`, where `property` is no object.
#[inline(never)]
pub fn add_to_element(
    value: &Value,
    property: impl Operand,
    added: impl Operand,
) -> Completion<()> {
    if let Some(sites) = name::sites_of(property)
        && add_in_place(value, &sites.set, added)
    {
        return Ok(());
    }
    let sum = add(&get_element(value, property)?, added)?;
    put_element(value, property, sum)
}

/// Adds to a property that holds a String or a Number where it is, so that a String that nothing
/// else has can grow.
fn add_in_place(value: &Value, site: &Site, added: impl Operand) -> bool {
    let Value::Object(object) = value else {
        return false;
    };
    if let Some(added) = added.number() {
        return object.change_at(site, |held| {
            let Value::Number(number) = held else {
                return false;
            };
            *held = Value::number(number.get() + added);
            true
        });
    }
    let Some(added) = added.text() else {
        return false;
    };
    // It may be what the property holds.
    let added = added.clone();
    object.change_at(site, |held| match held {
        Value::String(text) if text.len() + added.len() <= MAX_LENGTH => {
            append(text, &[Part::text(&added)]).is_ok()
        }
        _ => false,
    })
}

#[inline(never)]
fn add_slow(x: &Value, y: &Value) -> Completion {
    if let (Value::BigInt(x), Value::BigInt(y)) = (x, y) {
        return Ok(Value::BigInt(x + y));
    }
    let x = to_primitive(x, Hint::Default)?;
    let y = to_primitive(y, Hint::Default)?;
    if matches!(x, Value::String(_)) || matches!(y, Value::String(_)) {
        let (x, y) = (to_string(&x)?, to_string(&y)?);
        check_length(x.len() + y.len())?;
        return Ok(Value::String(x.concat(&y)));
    }
    numeric(&x, &y, |x, y| x + y, |x, y| Ok(x + y))
}

/// Applies an operator to two operands of the same numeric type.
#[inline(never)]
fn numeric(
    x: &Value,
    y: &Value,
    number: impl Fn(f64, f64) -> f64,
    bigint: impl Fn(&BigInt, &BigInt) -> Completion<BigInt>,
) -> Completion {
    if let (Value::BigInt(x), Value::BigInt(y)) = (x, y) {
        return Ok(Value::BigInt(bigint(x, y)?));
    }
    let x = to_numeric(x)?;
    let y = to_numeric(y)?;
    match (&x, &y) {
        (Value::Number(x), Value::Number(y)) => Ok(Value::number(number(x.get(), y.get()))),
        (Value::BigInt(x), Value::BigInt(y)) => Ok(bigint(x, y)?.into()),
        _ => Err(mixed_types()),
    }
}

pub(crate) fn mixed_types() -> crate::Throw {
    error::type_error("Cannot mix BigInt and other types, use explicit conversions")
}

/// Declares a binary operator's function.
macro_rules! numeric_operators {
    ($($(#[$doc:meta])* $name:ident = $number:expr, $bigint:expr;)*) => {$(
        $(#[$doc])*
        #[inline]
        pub fn $name(x: &Value, y: &Value) -> Completion {
            let number: fn(f64, f64) -> f64 = $number;
            if let (Value::Number(x), Value::Number(y)) = (x, y) {
                return Ok(Value::number(number(x.get(), y.get())));
            }
            numeric(x, y, number, $bigint)
        }
    )*};
}

/// `x << y`, `x >> y` and so on work on the count modulo 32.
fn count(y: f64) -> u32 {
    number_to_uint32(y) & 31
}

numeric_operators! {
    /// `x - y`.
    subtract = |x, y| x - y, |x, y| Ok(x - y);
    /// `x * y`.
    multiply = |x, y| x * y, |x, y| Ok(x * y);
    /// `x / y`.
    divide = |x, y| x / y, BigInt::divide;
    /// `x % y`.
    remainder = number_remainder, BigInt::remainder;
    /// `x ** y`.
    exponentiate = number_exponentiate, BigInt::exponentiate;
    /// `x << y`.
    left_shift = |x, y| f64::from(number_to_int32(x) << count(y)), BigInt::left_shift;
    /// `x >> y`.
    signed_right_shift = |x, y| f64::from(number_to_int32(x) >> count(y)), BigInt::right_shift;
    /// `x >>> y`.
    unsigned_right_shift = |x, y| f64::from(number_to_uint32(x) >> count(y)), |_, _| {
        Err(error::type_error("BigInts have no unsigned right shift, use >> instead"))
    };
    /// `x & y`.
    bitwise_and = |x, y| f64::from(number_to_int32(x) & number_to_int32(y)), |x, y| Ok(x & y);
    /// `x | y`.
    bitwise_or = |x, y| f64::from(number_to_int32(x) | number_to_int32(y)), |x, y| Ok(x | y);
    /// `x ^ y`.
    bitwise_xor = |x, y| f64::from(number_to_int32(x) ^ number_to_int32(y)), |x, y| Ok(x ^ y);
}

/// `Number::remainder`. Rust's `%` is exact, but slow even for the whole numbers that nearly every
/// program uses it with.
#[inline]
pub fn number_remainder(x: f64, y: f64) -> f64 {
    // A negative dividend, -0 too, can give -0.
    if x.is_sign_positive() {
        whole_remainder(x, y).unwrap_or_else(|| x % y)
    } else {
        remainder_of_negative(x, y)
    }
}

#[inline(never)]
fn remainder_of_negative(x: f64, y: f64) -> f64 {
    // The sign is that of the dividend.
    whole_remainder(-x, y).map_or_else(|| x % y, |it| -it)
}

/// The remainder of two numbers that aren't negative, if they are whole and not too large.
#[inline(always)]
#[expect(
    clippy::cast_precision_loss,
    clippy::float_cmp,
    reason = "only used where the conversions are exact"
)]
fn whole_remainder(x: f64, y: f64) -> Option<f64> {
    const LIMIT: f64 = (1_u64 << 53) as f64;
    if !(x <= LIMIT && (1.0..=LIMIT).contains(&y)) {
        return None;
    }
    // SAFETY: both are between 0 and 2^53.
    let (dividend, divisor) = unsafe { (x.to_int_unchecked::<i64>(), y.to_int_unchecked::<i64>()) };
    let is_whole = dividend as f64 == x && divisor as f64 == y;
    is_whole.then(|| {
        let (dividend, divisor) = (dividend.cast_unsigned(), divisor.cast_unsigned());
        // Processors divide 32 bits sooner than 64.
        match (u32::try_from(dividend), u32::try_from(divisor)) {
            (Ok(dividend), Ok(divisor)) => f64::from(dividend % divisor),
            _ => (dividend % divisor) as f64,
        }
    })
}

/// The same for whole numbers.
#[inline]
pub fn integer_remainder(x: i64, y: i64) -> f64 {
    match (u32::try_from(x), u32::try_from(y)) {
        (Ok(x), Ok(y)) if y != 0 => f64::from(x % y),
        _ => remainder_of_others(x, y),
    }
}

#[inline(never)]
#[expect(
    clippy::cast_precision_loss,
    reason = "integers of programs are exact as `f64`"
)]
fn remainder_of_others(x: i64, y: i64) -> f64 {
    let Some(rest) = x.unsigned_abs().checked_rem(y.unsigned_abs()) else {
        return f64::NAN;
    };
    // The sign is that of the dividend, also of 0.
    if x < 0 { -(rest as f64) } else { rest as f64 }
}

/// `Number::exponentiate`.
pub fn number_exponentiate(base: f64, exponent: f64) -> f64 {
    trioxide_rt::math::pow(base, exponent)
}

/// `-value`.
pub fn unary_minus(value: &Value) -> Completion {
    Ok(match to_numeric(value)? {
        Value::BigInt(value) => (-&value).into(),
        value => Value::number(-super::to_number(&value)?),
    })
}

/// `~value`.
pub fn bitwise_not(value: &Value) -> Completion {
    Ok(match to_numeric(value)? {
        Value::BigInt(value) => (!&value).into(),
        value => Value::from(!super::to_int32(&value)?),
    })
}

/// `value + 1` for `++`, where `value` is already numeric.
pub fn increment(value: &Value) -> Completion {
    Ok(match value {
        Value::BigInt(value) => (value + &1_i64.into()).into(),
        _ => Value::number(super::to_number(value)? + 1.0),
    })
}

/// `value - 1` for `--`, where `value` is already numeric.
pub fn decrement(value: &Value) -> Completion {
    Ok(match value {
        Value::BigInt(value) => (value - &1_i64.into()).into(),
        _ => Value::number(super::to_number(value)? - 1.0),
    })
}

/// `typeof value`.
pub fn typeof_operator(value: &Value) -> Value {
    match value {
        Value::Undefined => crate::string!("undefined"),
        Value::Null => crate::string!("object"),
        Value::Boolean(_) => crate::string!("boolean"),
        Value::Number(_) => crate::string!("number"),
        Value::String(_) => crate::string!("string"),
        Value::Symbol(_) => crate::string!("symbol"),
        Value::BigInt(_) => crate::string!("bigint"),
        Value::Object(object) if emulates_undefined(object) => crate::string!("undefined"),
        Value::Object(object) if object.is_callable() => crate::string!("function"),
        Value::Object(_) => crate::string!("object"),
    }
}

/// The Number in a value that the compiler proved to be one.
#[inline]
pub fn known_number(value: &Value) -> f64 {
    match value {
        Value::Number(number) => number.get(),
        _ => disproved(),
    }
}

/// The Boolean in a value that the compiler proved to be one.
#[inline]
pub fn known_boolean(value: &Value) -> bool {
    match value {
        Value::Boolean(boolean) => boolean.get(),
        _ => disproved(),
    }
}

/// The integer in a value that the compiler proved to be a `BigInt` in the range of `T`, unless a
/// value in it broke its type.
#[inline]
pub fn known_bigint<T: From<KnownInteger>>(value: &Value) -> Completion<T> {
    let Value::BigInt(value) = value else {
        return Err(mixed_types());
    };
    Ok(KnownInteger(match value.small() {
        Some(small) => small.into(),
        None => value.to_i128(),
    })
    .into())
}

/// An integer that fits in the type it is converted to.
pub struct KnownInteger(i128);

macro_rules! from_known {
    ($($ty:ty)*) => {$(
        impl From<KnownInteger> for $ty {
            #[inline]
            #[expect(
                clippy::allow_attributes,
                reason = "not every one of these types is smaller"
            )]
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                trivial_numeric_casts,
                clippy::unnecessary_cast,
                reason = "it is an integer in range"
            )]
            fn from(value: KnownInteger) -> Self {
                value.0 as Self
            }
        }
    )*};
}
from_known!(i64 u64 i128);

/// `ToBigInt`, modulo 2^64.
pub fn to_low_bits(value: &Value) -> Completion<u64> {
    match value {
        Value::BigInt(value) => Ok(value.low_bits()),
        _ => Ok(to_bigint(value)?.low_bits()),
    }
}

/// `value`, which a `BigInt` is divided by.
#[inline]
pub fn divisor<T: Default + PartialEq>(value: T) -> Completion<T> {
    if value == T::default() {
        return Err(error::range_error("Division by zero"));
    }
    Ok(value)
}

#[cold]
#[inline(never)]
pub(crate) fn disproved() -> ! {
    panic!("a value doesn't have the type that the compiler proved")
}

/// The body of a function that nothing calls.
#[cold]
#[inline(never)]
pub fn uncalled() -> ! {
    panic!("something called a function that the compiler found no calls of")
}

/// The integer that a Number is, which the compiler proved it to be.
#[cfg(target_arch = "x86_64")]
#[inline]
pub fn known_integer(number: f64) -> i64 {
    use std::arch::x86_64::{_mm_cvttsd_si64, _mm_set_sd};
    // `as` would also compare it with each end of the range.
    // SAFETY: every x86-64 processor has SSE2.
    unsafe { _mm_cvttsd_si64(_mm_set_sd(number)) }
}

/// The integer that a Number is, which the compiler proved it to be.
#[cfg(not(target_arch = "x86_64"))]
#[inline]
#[expect(clippy::cast_possible_truncation, reason = "it is an integer in range")]
pub fn known_integer(number: f64) -> i64 {
    number as i64
}

/// The Number that the result of a calculation with integers is rounded to.
#[inline]
pub fn rounded_integer(integer: i64) -> i64 {
    if integer.unsigned_abs() <= 1 << 53 {
        return integer;
    }
    round(integer)
}

/// In a function of its own, as calculating this every time to choose from the two takes longer than
/// all else that a loop does with its counter.
#[cold]
#[inline(never)]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "this is the rounding"
)]
fn round(integer: i64) -> i64 {
    integer as f64 as i64
}

/// `ToNumeric` of an operand whose other operand is a Number: a `BigInt` can't be mixed with it.
#[inline]
pub fn number_operand(value: &Value) -> Completion<f64> {
    match value {
        Value::Number(number) => Ok(number.get()),
        value => match to_numeric(value)? {
            Value::Number(number) => Ok(number.get()),
            _ => Err(mixed_types()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{integer_remainder, number_remainder};

    #[test]
    fn remainders_of_whole_numbers_are_those_of_floats() {
        let sizes = [
            0.0,
            0.5,
            1.0,
            3.0,
            7.25,
            100.0,
            4_294_967_295.0,
            4_294_967_296.0,
            4_294_967_297.0,
            9_007_199_254_740_991.0,
            9_007_199_254_740_992.0,
            9_223_372_036_854_775_807.0,
            1e300,
            5e-324,
            f64::INFINITY,
            f64::NAN,
        ];
        let numbers = || sizes.into_iter().flat_map(|size| [size, -size]);
        for x in numbers() {
            for y in numbers() {
                let (fast, exact) = (number_remainder(x, y), x % y);
                let is_same = fast.to_bits() == exact.to_bits() || fast.is_nan() && exact.is_nan();
                assert!(is_same, "{x} % {y} is {exact}, not {fast}");
            }
        }
    }

    #[test]
    #[expect(clippy::cast_precision_loss, reason = "these are exact")]
    fn remainders_of_integers_are_those_of_floats() {
        let sizes = [0, 1, 2, 3, 7, 100, 4_294_967_295, 4_294_967_296, 1 << 53];
        let numbers = || sizes.into_iter().flat_map(|size| [size, -size]);
        for x in numbers() {
            for y in numbers() {
                let (fast, exact) = (integer_remainder(x, y), x as f64 % y as f64);
                let is_same = fast.to_bits() == exact.to_bits() || fast.is_nan() && exact.is_nan();
                assert!(is_same, "{x} % {y} is {exact}, not {fast}");
            }
        }
    }
}
