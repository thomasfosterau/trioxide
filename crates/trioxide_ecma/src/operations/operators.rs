//! Operators (ECMA-262 §13.5-13.15): `ApplyStringOrNumericBinaryOperator` for each operator,
//! with Numbers handled first.

use num_traits::{Signed as _, Zero as _};

use super::{
    Hint, convert::NumberText, number_to_int32, number_to_uint32, shift_distance, to_numeric,
    to_primitive, to_string,
};
use crate::{BigInt, Completion, Value, error};

/// `x + y`.
#[inline]
pub fn add(x: &Value, y: &Value) -> Completion {
    match (x, y) {
        (Value::Number(x), Value::Number(y)) => Ok(Value::number(x.get() + y.get())),
        (Value::String(x), Value::String(y)) => {
            check_length(x.len() + y.len())?;
            Ok(Value::String(x.concat(y)))
        }
        (Value::String(x), Value::Number(y)) => {
            let y = NumberText::new(y.get());
            check_length(x.len() + y.as_bytes().len())?;
            Ok(Value::String(x.concat_ascii(y.as_bytes())))
        }
        _ => add_slow(x, y),
    }
}

/// The longest string V8 makes.
const MAX_LENGTH: usize = (1 << 29) - 24;

pub(crate) fn check_length(length: usize) -> Completion<()> {
    if length > MAX_LENGTH {
        return Err(error::range_error("Invalid string length"));
    }
    Ok(())
}

fn add_slow(x: &Value, y: &Value) -> Completion {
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
fn numeric(
    x: &Value,
    y: &Value,
    number: impl Fn(f64, f64) -> f64,
    bigint: impl Fn(&BigInt, &BigInt) -> Completion<BigInt>,
) -> Completion {
    let x = to_numeric(x)?;
    let y = to_numeric(y)?;
    match (&x, &y) {
        (Value::Number(x), Value::Number(y)) => Ok(Value::number(number(x.get(), y.get()))),
        (Value::BigInt(x), Value::BigInt(y)) => Ok(bigint(x, y)?.into()),
        _ => Err(mixed_types()),
    }
}

fn mixed_types() -> crate::Throw {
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
    divide = |x, y| x / y, |x, y| {
        if y.is_zero() {
            return Err(error::range_error("Division by zero"));
        }
        Ok(x / y)
    };
    /// `x % y`.
    remainder = number_remainder, |x, y| {
        if y.is_zero() {
            return Err(error::range_error("Division by zero"));
        }
        Ok(x % y)
    };
    /// `x ** y`.
    exponentiate = number_exponentiate, |x, y| {
        if y.is_negative() {
            return Err(error::range_error("Exponent must be non-negative"));
        }
        let exponent = u32::try_from(y)
            .map_err(|_| error::range_error("Maximum BigInt size exceeded"))?;
        Ok(x.pow(exponent))
    };
    /// `x << y`.
    left_shift = |x, y| f64::from(number_to_int32(x) << count(y)), |x, y| shift(x, shift_distance(y));
    /// `x >> y`.
    signed_right_shift = |x, y| f64::from(number_to_int32(x) >> count(y)), |x, y| {
        shift(x, shift_distance(y).map(|distance| -distance))
    };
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
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::float_cmp,
    reason = "only used where the conversions are exact"
)]
pub fn number_remainder(x: f64, y: f64) -> f64 {
    const LIMIT: i64 = 1 << 53;
    let (dividend, divisor) = (x as i64, y as i64);
    // A negative dividend, -0 too, can give -0.
    let is_whole = x.is_sign_positive()
        && dividend as f64 == x
        && divisor as f64 == y
        && dividend <= LIMIT
        && (1..=LIMIT).contains(&divisor);
    if is_whole {
        (dividend % divisor) as f64
    } else {
        x % y
    }
}

/// `Number::exponentiate`.
pub fn number_exponentiate(base: f64, exponent: f64) -> f64 {
    trioxide_rt::math::pow(base, exponent)
}

fn shift(value: &BigInt, distance: Option<i64>) -> Completion<BigInt> {
    match distance {
        Some(distance @ 0..=1_073_741_824) => Ok(value << distance),
        Some(distance) if distance < 0 => Ok(value >> distance.unsigned_abs()),
        _ if value.is_zero() => Ok(BigInt::ZERO),
        _ => Err(error::range_error("Maximum BigInt size exceeded")),
    }
}

/// `-value`.
pub fn unary_minus(value: &Value) -> Completion {
    Ok(match to_numeric(value)? {
        Value::BigInt(value) => (-&*value).into(),
        value => Value::number(-super::to_number(&value)?),
    })
}

/// `~value`.
pub fn bitwise_not(value: &Value) -> Completion {
    Ok(match to_numeric(value)? {
        Value::BigInt(value) => (!&*value).into(),
        value => Value::from(!super::to_int32(&value)?),
    })
}

/// `value + 1` for `++`, where `value` is already numeric.
pub fn increment(value: &Value) -> Completion {
    Ok(match value {
        Value::BigInt(value) => Value::from(BigInt::clone(value) + 1),
        _ => Value::number(super::to_number(value)? + 1.0),
    })
}

/// `value - 1` for `--`, where `value` is already numeric.
pub fn decrement(value: &Value) -> Completion {
    Ok(match value {
        Value::BigInt(value) => Value::from(BigInt::clone(value) - 1),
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

#[cold]
#[inline(never)]
pub(crate) fn disproved() -> ! {
    panic!("a value doesn't have the type that the compiler proved")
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
    use super::number_remainder;

    #[test]
    fn remainders_of_whole_numbers_are_those_of_floats() {
        let sizes = [
            0.0,
            0.5,
            1.0,
            3.0,
            7.25,
            100.0,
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
}
