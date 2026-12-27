//! `Math` (ECMA-262 §21.3), on `trioxide_rt`'s functions, which match V8's.

use std::cell::Cell;

use trioxide_rt::math;

use super::typed_array::{half_to_number, number_to_half};
use crate::{
    Attributes, Call, Completion, Object, Value, error, get_iterator, host, realm::Intrinsics,
    to_number,
};

/// The first argument as a Number.
fn x(call: &Call<'_>) -> Completion<f64> {
    to_number(call.borrowed(0))
}

/// Every argument as a Number.
fn all(call: &Call<'_>) -> Completion<Vec<f64>> {
    call.arguments.iter().map(to_number).collect()
}

/// `Math.sumPrecise`.
fn sum_precise(call: &Call<'_>) -> Completion {
    let mut iterator = get_iterator(call.borrowed(0), "")?;
    let mut sum = Sum::default();
    // The sum of what isn't finite, and otherwise -0 until there is another number.
    let mut special = -0.0;
    while let Some(value) = iterator.step_value()? {
        let Value::Number(number) = &value else {
            let message = format!("{} is not a number", error::describe(&value));
            return Err(iterator.close_after_throw(error::type_error(&message)));
        };
        let number = number.get();
        if number.is_finite() {
            sum.add(number);
            special += if number.to_bits() == (-0.0_f64).to_bits() {
                -0.0
            } else {
                0.0
            };
        } else {
            special += number;
        }
    }
    Ok(if special == 0.0 && special.is_sign_positive() {
        sum.rounded()
    } else {
        special
    }
    .into())
}

/// A sum of finite Numbers without rounding: an integer count of 2^-1074, the smallest Number.
struct Sum {
    /// Digits of 32 bits from the lowest, which can each be out of range or negative until
    /// [`Self::carry`].
    digits: [i64; Self::LENGTH],
    /// How many numbers were added since.
    pending: u32,
}

impl Default for Sum {
    fn default() -> Self {
        Self {
            digits: [0; Self::LENGTH],
            pending: 0,
        }
    }
}

impl Sum {
    /// Room for the 2098 bits of a Number, 64 more for how many there are, and a sign.
    const LENGTH: usize = 69;

    #[expect(clippy::cast_possible_truncation, reason = "takes the lowest digit")]
    fn add(&mut self, number: f64) {
        let bits = number.to_bits();
        let exponent = (bits >> 52 & 0x7ff) as usize;
        let fraction = bits & ((1 << 52) - 1);
        let (significand, shift) = match exponent {
            0 => (fraction, 0),
            _ => (fraction | 1 << 52, exponent - 1),
        };
        let mut rest = u128::from(significand) << (shift % 32);
        for digit in &mut self.digits[shift / 32..][..3] {
            let part = i64::from(rest as u32);
            *digit += if number < 0.0 { -part } else { part };
            rest >>= 32;
        }
        self.pending += 1;
        if self.pending == 1 << 30 {
            self.carry();
        }
    }

    /// Brings every digit but the last, which has the sign, into range.
    fn carry(&mut self) {
        let mut carried = 0;
        let (last, digits) = self.digits.split_last_mut().expect("it has digits");
        for digit in digits {
            let value = *digit + carried;
            *digit = value & 0xffff_ffff;
            carried = value >> 32;
        }
        *last += carried;
        self.pending = 0;
    }

    /// The nearest Number, ties to even.
    #[expect(clippy::cast_possible_truncation, reason = "takes the lowest 53 bits")]
    fn rounded(mut self) -> f64 {
        self.carry();
        let is_negative = self.digits[Self::LENGTH - 1] < 0;
        if is_negative {
            self.digits.iter_mut().for_each(|digit| *digit = -*digit);
            self.carry();
        }
        let Some(top) = self.digits.iter().rposition(|&digit| digit != 0) else {
            return 0.0;
        };
        let highest = top * 32 + self.digits[top].ilog2() as usize;
        // The bits below the 53 that a Number has.
        let below = highest.saturating_sub(52);
        let digit = |index: usize| {
            let digit = self.digits.get(index).copied().unwrap_or(0);
            u128::from(digit.unsigned_abs())
        };
        let start = below / 32;
        let wide = digit(start) | digit(start + 1) << 32 | digit(start + 2) << 64;
        let significand = (wide >> (below % 32)) as u64 & ((1 << 53) - 1);
        let is_set = |bit: usize| digit(bit / 32) >> (bit % 32) & 1 == 1;
        let rounds_up = below > 0 && is_set(below - 1) && {
            let half = below - 1;
            let has_more = digit(half / 32) & ((1 << (half % 32)) - 1) != 0
                || self.digits[..half / 32].iter().any(|&digit| digit != 0);
            has_more || significand & 1 == 1
        };
        // The significand's highest bit adds one to the exponent, and so does one that rounding
        // carries into.
        let bits = ((below as u64) << 52) + significand + u64::from(rounds_up);
        let magnitude = f64::from_bits(bits.min(f64::INFINITY.to_bits()));
        if is_negative { -magnitude } else { magnitude }
    }
}

thread_local!(static RANDOM: Cell<u64> = Cell::new(seed()));

fn seed() -> u64 {
    use std::hash::{BuildHasher as _, RandomState};
    // Only the embedder has something random, if there is one.
    let start = host::embedded(|embedder| embedder.random().to_bits()).unwrap_or(0);
    RandomState::new().hash_one(start) | 1
}

/// `Math.random()`, with xorshift64*, which is plenty for it.
#[inline]
#[must_use]
#[expect(clippy::cast_precision_loss, reason = "the value has 53 bits")]
pub fn random() -> f64 {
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
            Ok(math::atan2(y, to_number(call.borrowed(1))?).into())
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
        ("f16round", 1, |call| {
            Ok(half_to_number(number_to_half(x(call)?)).into())
        }),
        ("hypot", 2, |call| Ok(math::hypot(&all(call)?).into())),
        ("imul", 2, |call| {
            let a = x(call)?;
            Ok(math::imul(a, to_number(call.borrowed(1))?).into())
        }),
        ("log", 1, |call| Ok(math::log(x(call)?).into())),
        ("log1p", 1, |call| Ok(math::log1p(x(call)?).into())),
        ("log2", 1, |call| Ok(math::log2(x(call)?).into())),
        ("log10", 1, |call| Ok(math::log10(x(call)?).into())),
        ("max", 2, |call| Ok(math::max_of(&all(call)?).into())),
        ("min", 2, |call| Ok(math::min_of(&all(call)?).into())),
        ("pow", 2, |call| {
            let base = x(call)?;
            Ok(crate::number_exponentiate(base, to_number(call.borrowed(1))?).into())
        }),
        ("random", 0, |_| Ok(random().into())),
        ("round", 1, |call| Ok(math::round(x(call)?).into())),
        ("sign", 1, |call| Ok(math::sign(x(call)?).into())),
        ("sin", 1, |call| Ok(math::sin(x(call)?).into())),
        ("sinh", 1, |call| Ok(math::sinh(x(call)?).into())),
        ("sqrt", 1, |call| Ok(math::sqrt(x(call)?).into())),
        ("sumPrecise", 1, sum_precise),
        ("tan", 1, |call| Ok(math::tan(x(call)?).into())),
        ("tanh", 1, |call| Ok(math::tanh(x(call)?).into())),
        ("trunc", 1, |call| Ok(math::trunc(x(call)?).into())),
    ]);
    object.to_string_tag("Math");
    realm.define_global("Math", object.into());
}
