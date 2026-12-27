//! Testing and comparison (ECMA-262 §7.2).

use super::{
    Hint, Operand, operand::with_both, string_to_bigint, string_to_number, to_number, to_primitive,
};
use crate::{
    BigInt, Completion, Object, Value,
    builtins::{Slots, is_has_instance, known_date::Dated as _},
    error,
    html_dda::emulates_undefined,
    site::symbol_site,
};

/// `SameValue`.
pub fn same_value(x: &Value, y: &Value) -> bool {
    match (x, y) {
        (Value::Number(x), Value::Number(y)) => {
            x.get().is_nan() && y.get().is_nan() || x.get().to_bits() == y.get().to_bits()
        }
        _ => is_strictly_equal(x, y),
    }
}

/// `SameValue` of two Numbers.
#[inline]
pub fn same_number(x: f64, y: f64) -> bool {
    x.is_nan() && y.is_nan() || x.to_bits() == y.to_bits()
}

/// `SameValueZero`.
pub fn same_value_zero(x: &Value, y: &Value) -> bool {
    is_strictly_equal(x, y)
        || matches!((x, y), (Value::Number(x), Value::Number(y)) if x.get().is_nan() && y.get().is_nan())
}

/// `IsStrictlyEqual`: `===`.
#[inline]
#[expect(clippy::float_cmp, reason = "`===` compares exactly")]
pub fn is_strictly_equal<X: Operand, Y: Operand>(x: X, y: Y) -> bool {
    match (x.number(), y.number()) {
        (Some(x), Some(y)) => x == y,
        _ if X::IS_KNOWN => y.with(|y| x.equals(y)),
        _ => x.with(|x| y.equals(x)),
    }
}

/// The same for any two values of which one isn't a Number, or both are.
#[inline(never)]
pub(super) fn are_strictly_equal(x: &Value, y: &Value) -> bool {
    match (x, y) {
        #[expect(clippy::float_cmp, reason = "`===` compares exactly")]
        (Value::Number(x), Value::Number(y)) => x.get() == y.get(),
        (Value::Undefined, Value::Undefined) | (Value::Null, Value::Null) => true,
        (Value::Boolean(x), Value::Boolean(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Symbol(x), Value::Symbol(y)) => x == y,
        (Value::BigInt(x), Value::BigInt(y)) => x == y,
        (Value::Object(x), Value::Object(y)) => x == y,
        _ => false,
    }
}

/// `value === text`, for a literal of only ASCII characters.
#[inline]
pub fn is_text(value: &Value, text: &'static str) -> bool {
    matches!(value, Value::String(own) if own.is_ascii_text(text.as_bytes()))
}

/// `typeof value === name`, for a literal.
#[expect(
    clippy::inline_always,
    reason = "little is left of it where the name is known"
)]
#[inline(always)]
pub fn is_type(value: &Value, name: &'static str) -> bool {
    match value {
        Value::Undefined => name == "undefined",
        Value::Null => name == "object",
        Value::Boolean(_) => name == "boolean",
        Value::Number(_) => name == "number",
        Value::String(_) => name == "string",
        Value::Symbol(_) => name == "symbol",
        Value::BigInt(_) => name == "bigint",
        Value::Object(object) if emulates_undefined(object) => name == "undefined",
        Value::Object(object) => match name {
            "function" => object.is_callable(),
            "object" => !object.is_callable(),
            _ => false,
        },
    }
}

/// `IsLooselyEqual`: `==`.
#[inline]
#[expect(clippy::float_cmp, reason = "`==` compares exactly")]
pub fn is_loosely_equal<X: Operand, Y: Operand>(x: X, y: Y) -> Completion<bool> {
    match (x.number(), y.number()) {
        (Some(x), Some(y)) => Ok(x == y),
        _ => with_both(x, y, are_loosely_equal),
    }
}

/// The same for any two values.
#[inline(never)]
fn are_loosely_equal(x: &Value, y: &Value) -> Completion<bool> {
    Ok(match (x, y) {
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Undefined | Value::Null, Value::Undefined | Value::Null) => true,
        (Value::Undefined | Value::Null, Value::Object(object))
        | (Value::Object(object), Value::Undefined | Value::Null) => emulates_undefined(object),
        (Value::Undefined | Value::Null, _) | (_, Value::Undefined | Value::Null) => false,
        (Value::Number(number), Value::String(text))
        | (Value::String(text), Value::Number(number)) => {
            #[expect(clippy::float_cmp, reason = "`==` compares exactly")]
            let equal = string_to_number(text) == number.get();
            equal
        }
        (Value::BigInt(value), Value::String(text))
        | (Value::String(text), Value::BigInt(value)) => {
            string_to_bigint(text).is_some_and(|text| text == *value)
        }
        (Value::BigInt(big), Value::Number(number))
        | (Value::Number(number), Value::BigInt(big)) => {
            compare_bigint(big, number.get()) == Some(std::cmp::Ordering::Equal)
        }
        (Value::Boolean(a), Value::Boolean(b)) => a == b,
        (Value::Boolean(_), _) => are_loosely_equal(&to_number(x)?.into(), y)?,
        (_, Value::Boolean(_)) => are_loosely_equal(x, &to_number(y)?.into())?,
        (Value::Object(a), Value::Object(b)) => a == b,
        (Value::Object(_), _) => are_loosely_equal(&to_primitive(x, Hint::Default)?, y)?,
        (_, Value::Object(_)) => are_loosely_equal(x, &to_primitive(y, Hint::Default)?)?,
        _ => is_strictly_equal(x, y),
    })
}

fn compare_bigint(big: &BigInt, number: f64) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    if number.is_nan() {
        return None;
    }
    if number.is_infinite() {
        return Some(if number > 0.0 {
            Ordering::Less
        } else {
            Ordering::Greater
        });
    }
    let whole = super::number_to_bigint(number.trunc()).ok()?;
    Some(big.cmp(&whole).then_with(|| {
        0.0_f64
            .partial_cmp(&number.fract())
            .unwrap_or(Ordering::Equal)
    }))
}

/// `IsLessThan` and its three uses: compares two values for `<`, `>`, `<=` or `>=`.
/// `None` means one is NaN.
#[inline(never)]
fn compare(x: &Value, y: &Value) -> Completion<Option<std::cmp::Ordering>> {
    match (x, y) {
        (Value::String(x), Value::String(y)) => return Ok(Some(x.cmp(y))),
        (Value::BigInt(x), Value::BigInt(y)) => return Ok(Some(x.cmp(y))),
        (Value::Object(_), Value::Object(_)) => {
            if let (Some(x), Some(y)) = (x.time(), y.time()) {
                return Ok(x.partial_cmp(&y));
            }
        }
        _ => {}
    }
    let x = to_primitive(x, Hint::Number)?;
    let y = to_primitive(y, Hint::Number)?;
    if let (Value::String(x), Value::String(y)) = (&x, &y) {
        return Ok(Some(x.cmp(y)));
    }
    if let (Value::BigInt(x), Value::String(y)) = (&x, &y) {
        return Ok(string_to_bigint(y).map(|y| x.cmp(&y)));
    }
    if let (Value::String(x), Value::BigInt(y)) = (&x, &y) {
        return Ok(string_to_bigint(x).map(|x| x.cmp(y)));
    }
    let x = super::to_numeric(&x)?;
    let y = super::to_numeric(&y)?;
    Ok(match (&x, &y) {
        (Value::Number(x), Value::Number(y)) => x.get().partial_cmp(&y.get()),
        (Value::BigInt(x), Value::BigInt(y)) => Some(x.cmp(y)),
        (Value::BigInt(x), Value::Number(y)) => compare_bigint(x, y.get()),
        (Value::Number(x), Value::BigInt(y)) => {
            compare_bigint(y, x.get()).map(std::cmp::Ordering::reverse)
        }
        _ => None,
    })
}

/// `x < y`.
#[inline]
pub fn is_less_than<X: Operand, Y: Operand>(x: X, y: Y) -> Completion<bool> {
    if let (Some(x), Some(y)) = (x.ordered(), y.ordered()) {
        return Ok(x < y);
    }
    Ok(with_both(x, y, compare)?.is_some_and(std::cmp::Ordering::is_lt))
}

/// `x > y`.
#[inline]
pub fn is_greater_than<X: Operand, Y: Operand>(x: X, y: Y) -> Completion<bool> {
    if let (Some(x), Some(y)) = (x.ordered(), y.ordered()) {
        return Ok(x > y);
    }
    Ok(with_both(x, y, compare)?.is_some_and(std::cmp::Ordering::is_gt))
}

/// `x <= y`.
#[inline]
pub fn is_less_than_or_equal<X: Operand, Y: Operand>(x: X, y: Y) -> Completion<bool> {
    if let (Some(x), Some(y)) = (x.ordered(), y.ordered()) {
        return Ok(x <= y);
    }
    Ok(with_both(x, y, compare)?.is_some_and(std::cmp::Ordering::is_le))
}

/// `x >= y`.
#[inline]
pub fn is_greater_than_or_equal<X: Operand, Y: Operand>(x: X, y: Y) -> Completion<bool> {
    if let (Some(x), Some(y)) = (x.ordered(), y.ordered()) {
        return Ok(x >= y);
    }
    Ok(with_both(x, y, compare)?.is_some_and(std::cmp::Ordering::is_ge))
}

/// `IsArray`.
pub fn is_array(value: &Value) -> Completion<bool> {
    let Value::Object(object) = value else {
        return Ok(false);
    };
    is_array_object(object)
}

/// [`is_array`] of an object.
pub(crate) fn is_array_object(object: &Object) -> Completion<bool> {
    match object.slots() {
        Slots::Array(_) => Ok(true),
        Slots::Proxy(proxy) => match proxy.target() {
            Some(target) => is_array_object(&target),
            None => Err(error::type_error(
                "Cannot perform 'IsArray' on a proxy that has been revoked",
            )),
        },
        _ => Ok(false),
    }
}

/// `Number.isInteger` of a Number.
#[inline]
pub fn is_integer(number: f64) -> bool {
    number.is_finite() && number.fract() == 0.0
}

/// Whether a value is a Number that is an integer (`IsIntegralNumber`).
pub(crate) fn is_integral_number(value: &Value) -> bool {
    matches!(value, Value::Number(number) if is_integer(number.get()))
}

/// `IsRegExp`.
pub(crate) fn is_regexp(value: &Value) -> Completion<bool> {
    let Value::Object(object) = value else {
        return Ok(false);
    };
    let matcher = object.read(symbol_site!(match_))?;
    Ok(super::to_boolean(&matcher))
}

/// `value instanceof target` (`InstanceofOperator`).
pub fn instanceof_at(
    value: &Value,
    target: &Value,
    site: &'static crate::InstanceSite,
) -> Completion<bool> {
    if let Value::Object(function) = target
        && let Some(is_instance) = function.has_instance_at(value, site)
    {
        return Ok(is_instance);
    }
    instanceof_operator(value, target)
}

/// [`instanceof_at`] without a place in the program.
pub fn instanceof_operator(value: &Value, target: &Value) -> Completion<bool> {
    let Value::Object(function) = target else {
        return Err(error::type_error(
            "Right-hand side of 'instanceof' is not an object",
        ));
    };
    if let Some(prototype) = function.instance_prototype() {
        let Value::Object(object) = value else {
            return Ok(false);
        };
        if let Some(is_instance) = object.inherits(&prototype, 32) {
            return Ok(is_instance);
        }
    }
    let handler = super::get_method_at(target, symbol_site!(has_instance))?;
    if !handler.is_undefined() && !is_has_instance(&handler) {
        return Ok(super::to_boolean(&crate::call(
            &handler,
            target,
            std::slice::from_ref(value),
        )?));
    }
    if target.as_callable().is_none() {
        return Err(error::type_error(
            "Right-hand side of 'instanceof' is not callable",
        ));
    }
    ordinary_has_instance(target, value)
}

/// `OrdinaryHasInstance`.
pub fn ordinary_has_instance(constructor: &Value, value: &Value) -> Completion<bool> {
    let Some(function) = constructor.as_callable() else {
        return Ok(false);
    };
    if let Slots::BoundFunction(bound) = function.slots() {
        return instanceof_operator(value, &(&bound.target).into());
    }
    let Value::Object(object) = value else {
        return Ok(false);
    };
    let prototype = crate::get_v_at(constructor, crate::site!("prototype"))?;
    let Value::Object(prototype) = prototype else {
        return Err(error::type_error(&format!(
            "Function has non-object prototype '{}' in instanceof check",
            error::describe(&prototype).trim_matches('"')
        )));
    };
    if let Some(is_instance) = object.inherits(&prototype, 32) {
        return Ok(is_instance);
    }
    let mut parent: Option<Object> = object.get_prototype_of()?;
    while let Some(object) = parent {
        if object == prototype {
            return Ok(true);
        }
        parent = object.get_prototype_of()?;
    }
    Ok(false)
}
