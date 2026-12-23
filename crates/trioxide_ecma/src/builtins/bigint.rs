//! `BigInt` (ECMA-262 §21.2).

use num_traits::One as _;

use crate::{
    BigInt, Completion, Value, builtins::Slots, error, number_to_bigint, realm::Intrinsics,
    to_bigint, to_index, to_primitive,
};

pub(super) fn set_up(realm: &Intrinsics) {
    let prototype = &realm.bigint_prototype;
    let constructor = realm.constructor("BigInt", 1, prototype, |call| {
        if call.new_target.is_some() {
            return Err(error::type_error("BigInt is not a constructor"));
        }
        let value = to_primitive(&call.argument(0), crate::Hint::Number)?;
        Ok(match value {
            Value::Number(value) => number_to_bigint(value)?,
            value => to_bigint(&value)?,
        }
        .into())
    });
    constructor.methods(&[
        ("asIntN", 2, |call| {
            let bits = to_index(&call.argument(0))?;
            let value = modulo(&to_bigint(&call.argument(1))?, bits);
            let half = bits.checked_sub(1).map(|bits| BigInt::one() << bits);
            Ok(match half {
                Some(half) if value >= half => value - (BigInt::one() << bits),
                _ => value,
            }
            .into())
        }),
        ("asUintN", 2, |call| {
            let bits = to_index(&call.argument(0))?;
            Ok(modulo(&to_bigint(&call.argument(1))?, bits).into())
        }),
    ]);
    prototype.methods(&[
        ("toLocaleString", 0, |call| {
            let value = this_bigint(call.this)?;
            #[cfg(feature = "intl")]
            return super::intl::to_locale_string(
                &BigInt::clone(&value).into(),
                &call.argument(0),
                &call.argument(1),
            );
            #[cfg(not(feature = "intl"))]
            let value = value.to_string();
            #[cfg(not(feature = "intl"))]
            Ok(match value.strip_prefix('-') {
                Some(digits) => format!("-{}", super::number::group_digits(digits)),
                None => super::number::group_digits(&value),
            }
            .into())
        }),
        ("toString", 0, |call| {
            let value = this_bigint(call.this)?;
            let radix = super::number::radix_argument(&call.argument(0))?;
            Ok(value.to_str_radix(radix).into())
        }),
        ("valueOf", 0, |call| Ok(this_bigint(call.this)?.into())),
    ]);
    prototype.to_string_tag("BigInt");
}

/// `value` modulo 2^`bits`, not negative.
fn modulo(value: &BigInt, bits: usize) -> BigInt {
    value & ((BigInt::one() << bits) - 1)
}

fn this_bigint(this: &Value) -> Completion<BigInt> {
    match this {
        Value::BigInt(value) => Ok((**value).clone()),
        Value::Object(object) if let Slots::BigInt(value) = object.slots() => Ok((**value).clone()),
        _ => Err(super::incompatible_receiver(
            "BigInt.prototype.valueOf",
            this,
        )),
    }
}
