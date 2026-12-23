//! `Math` (ECMA-262 §21.3), on `trioxide_rt`'s functions, which match V8's.

use std::cell::Cell;

use trioxide_rt::math;

use crate::{Attributes, Call, Completion, Object, realm::Intrinsics, to_number};

/// The first argument as a Number.
fn x(call: &Call<'_>) -> Completion<f64> {
    to_number(&call.argument(0))
}

/// Every argument as a Number.
fn all(call: &Call<'_>) -> Completion<Vec<f64>> {
    call.arguments.iter().map(to_number).collect()
}

thread_local!(static RANDOM: Cell<u64> = Cell::new(seed()));

fn seed() -> u64 {
    use std::hash::{BuildHasher as _, RandomState};
    RandomState::new().hash_one(0) | 1
}

/// xorshift64*, which is plenty for `Math.random`.
#[expect(clippy::cast_precision_loss, reason = "the value has 53 bits")]
fn random() -> f64 {
    let mut state = RANDOM.get();
    state ^= state >> 12;
    state ^= state << 25;
    state ^= state >> 27;
    RANDOM.set(state);
    (state.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / 9_007_199_254_740_992.0
}

pub(super) fn set_up(realm: &Intrinsics) {
    let object = Object::create(Some(realm.object_prototype.clone()));
    for (name, value) in [
        ("E", std::f64::consts::E),
        ("LN10", std::f64::consts::LN_10),
        ("LN2", std::f64::consts::LN_2),
        ("LOG10E", std::f64::consts::LOG10_E),
        ("LOG2E", std::f64::consts::LOG2_E),
        ("PI", std::f64::consts::PI),
        ("SQRT1_2", std::f64::consts::FRAC_1_SQRT_2),
        ("SQRT2", std::f64::consts::SQRT_2),
    ] {
        object.define(name, value.into(), Attributes::NONE);
    }
    object.methods(&[
        ("abs", 1, |call| Ok(math::abs(x(call)?).into())),
        ("acos", 1, |call| Ok(math::acos(x(call)?).into())),
        ("acosh", 1, |call| Ok(math::acosh(x(call)?).into())),
        ("asin", 1, |call| Ok(math::asin(x(call)?).into())),
        ("asinh", 1, |call| Ok(math::asinh(x(call)?).into())),
        ("atan", 1, |call| Ok(math::atan(x(call)?).into())),
        ("atanh", 1, |call| Ok(math::atanh(x(call)?).into())),
        ("atan2", 2, |call| {
            let y = x(call)?;
            Ok(math::atan2(y, to_number(&call.argument(1))?).into())
        }),
        ("ceil", 1, |call| Ok(math::ceil(x(call)?).into())),
        ("cbrt", 1, |call| Ok(math::cbrt(x(call)?).into())),
        ("expm1", 1, |call| Ok(math::expm1(x(call)?).into())),
        ("clz32", 1, |call| Ok(math::clz32(x(call)?).into())),
        ("cos", 1, |call| Ok(math::cos(x(call)?).into())),
        ("cosh", 1, |call| Ok(math::cosh(x(call)?).into())),
        ("exp", 1, |call| Ok(math::exp(x(call)?).into())),
        ("floor", 1, |call| Ok(math::floor(x(call)?).into())),
        ("fround", 1, |call| Ok(math::fround(x(call)?).into())),
        ("hypot", 2, |call| Ok(math::hypot(&all(call)?).into())),
        ("imul", 2, |call| {
            let a = x(call)?;
            Ok(math::imul(a, to_number(&call.argument(1))?).into())
        }),
        ("log", 1, |call| Ok(math::log(x(call)?).into())),
        ("log1p", 1, |call| Ok(math::log1p(x(call)?).into())),
        ("log2", 1, |call| Ok(math::log2(x(call)?).into())),
        ("log10", 1, |call| Ok(math::log10(x(call)?).into())),
        ("max", 2, |call| Ok(math::max_of(&all(call)?).into())),
        ("min", 2, |call| Ok(math::min_of(&all(call)?).into())),
        ("pow", 2, |call| {
            let base = x(call)?;
            Ok(crate::number_exponentiate(base, to_number(&call.argument(1))?).into())
        }),
        ("random", 0, |_| Ok(random().into())),
        ("round", 1, |call| Ok(math::round(x(call)?).into())),
        ("sign", 1, |call| Ok(math::sign(x(call)?).into())),
        ("sin", 1, |call| Ok(math::sin(x(call)?).into())),
        ("sinh", 1, |call| Ok(math::sinh(x(call)?).into())),
        ("sqrt", 1, |call| Ok(math::sqrt(x(call)?).into())),
        ("tan", 1, |call| Ok(math::tan(x(call)?).into())),
        ("tanh", 1, |call| Ok(math::tanh(x(call)?).into())),
        ("trunc", 1, |call| Ok(math::trunc(x(call)?).into())),
    ]);
    object.to_string_tag("Math");
    realm.define_global("Math", object.into());
}
