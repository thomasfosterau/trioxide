//! `BigInt` values (ECMA-262 §6.1.6.2).

use std::{
    borrow::Cow,
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    ops::{Add, BitAnd, BitOr, BitXor, Mul, Neg, Not, Sub},
    ptr::{self, NonNull},
    rc::Rc,
};

use num_bigint::{BigInt as Large, Sign};
use num_traits::{One as _, ToPrimitive as _};

use crate::{Completion, error};

/// The most bits that a `BigInt` has in V8.
const MOST_BITS: u64 = 1 << 30;

/// An integer of any size.
///
/// It is one word. An integer of one bit less than that is in the word itself, above a lowest bit
/// that is set. Any other is an [`Rc`], whose lowest bit is never set. An integer that fits in the
/// word is never an `Rc`, so equal integers are stored alike.
#[repr(transparent)]
pub struct BigInt(NonNull<Large>);

impl BigInt {
    /// The integer in the word, if it is there.
    #[inline]
    #[must_use]
    pub fn small(&self) -> Option<i64> {
        let word = self.0.addr().get().cast_signed();
        // `isize` has at most 64 bits.
        (word & 1 == 1).then_some((word >> 1) as i64)
    }

    /// The integer in the `Rc`, if it is there.
    fn as_large(&self) -> Option<&Large> {
        if self.0.addr().get() & 1 == 1 {
            return None;
        }
        // SAFETY: without the lowest bit, the word is a pointer from `Rc::into_raw`, of which
        // this owns a reference.
        Some(unsafe { self.0.as_ref() })
    }

    /// The integer in the form that can be of any size.
    #[must_use]
    pub fn large(&self) -> Cow<'_, Large> {
        match (self.as_large(), self.small()) {
            (Some(large), _) => Cow::Borrowed(large),
            (None, small) => Cow::Owned(small.unwrap_or_default().into()),
        }
    }

    /// The same as an `i64`, if it is one.
    #[inline]
    #[must_use]
    pub fn to_i64(&self) -> Option<i64> {
        self.small().or_else(|| self.as_large()?.to_i64())
    }

    /// Whether it is `0n`.
    #[inline]
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.small() == Some(0)
    }

    /// Whether it is below `0n`.
    #[must_use]
    pub fn is_negative(&self) -> bool {
        match self.small() {
            Some(value) => value < 0,
            None => self.large().sign() == Sign::Minus,
        }
    }

    /// The same as an `i128`, which it has to fit in.
    pub(crate) fn to_i128(&self) -> i128 {
        self.large().to_i128().unwrap_or_default()
    }

    /// The integer modulo 2^64, as `ToBigInt64` and `ToBigUint64` need.
    #[must_use]
    pub fn low_bits(&self) -> u64 {
        if let Some(value) = self.small() {
            return value.cast_unsigned();
        }
        let large = self.large();
        let low = large.iter_u64_digits().next().unwrap_or(0);
        if large.sign() == Sign::Minus {
            low.wrapping_neg()
        } else {
            low
        }
    }

    /// The digits in `radix`.
    #[must_use]
    pub fn to_text(&self, radix: u32) -> String {
        match self.small() {
            Some(value) if radix == 10 => value.to_string(),
            _ => self.large().to_str_radix(radix),
        }
    }

    /// `BigInt.asUintN(bits, value)`.
    #[must_use]
    pub fn as_unsigned(&self, bits: usize) -> Self {
        match self.small() {
            Some(value) if value >= 0 && (bits >= 64 || value >> bits == 0) => return self.clone(),
            _ if bits < 64 => return (self.low_bits() & ((1 << bits) - 1)).into(),
            _ if bits == 64 => return self.low_bits().into(),
            _ => {}
        }
        (&*self.large() & &((Large::one() << bits) - 1)).into()
    }

    /// `BigInt.asIntN(bits, value)`.
    #[must_use]
    pub fn as_signed(&self, bits: usize) -> Self {
        match (bits, self.small()) {
            (0, _) => return 0_i64.into(),
            (1..=64, _) => {
                let unused = 64 - bits;
                return (self.low_bits().cast_signed() << unused >> unused).into();
            }
            (_, Some(_)) => return self.clone(),
            _ => {}
        }
        let value = &*self.large() & &((Large::one() << bits) - 1);
        if value.bits() == bits as u64 {
            (value - (Large::one() << bits)).into()
        } else {
            value.into()
        }
    }

    /// `BigInt::divide`.
    #[inline]
    pub fn divide(&self, other: &Self) -> Completion<Self> {
        self.quotient(other, i64::checked_div, |x, y| x / y)
    }

    /// `BigInt::remainder`.
    #[inline]
    pub fn remainder(&self, other: &Self) -> Completion<Self> {
        self.quotient(other, i64::checked_rem, |x, y| x % y)
    }

    #[inline]
    fn quotient(
        &self,
        other: &Self,
        small: fn(i64, i64) -> Option<i64>,
        large: fn(&Large, &Large) -> Large,
    ) -> Completion<Self> {
        if other.is_zero() {
            return Err(error::range_error("Division by zero"));
        }
        if let (Some(x), Some(y)) = (self.small(), other.small())
            && let Some(result) = small(x, y)
        {
            return Ok(result.into());
        }
        Ok(large(&self.large(), &other.large()).into())
    }

    /// `BigInt::exponentiate`.
    pub fn exponentiate(&self, exponent: &Self) -> Completion<Self> {
        if exponent.is_negative() {
            return Err(error::range_error("Exponent must be non-negative"));
        }
        let exponent = exponent.small().and_then(|it| u32::try_from(it).ok());
        let exponent = exponent.ok_or_else(too_large)?;
        let small = self.small().and_then(|value| value.checked_pow(exponent));
        Ok(small.map_or_else(|| self.large().pow(exponent).into(), Self::from))
    }

    /// `BigInt::leftShift`.
    #[inline]
    pub fn left_shift(&self, distance: &Self) -> Completion<Self> {
        self.shift(distance, distance.is_negative())
    }

    /// `BigInt::signedRightShift`.
    #[inline]
    pub fn right_shift(&self, distance: &Self) -> Completion<Self> {
        self.shift(distance, !distance.is_negative())
    }

    #[inline]
    fn shift(&self, distance: &Self, is_right: bool) -> Completion<Self> {
        let distance = distance.to_i64().map_or(u64::MAX, i64::unsigned_abs);
        if let Some(value) = self.small() {
            if is_right {
                return Ok((value >> distance.min(63)).into());
            }
            if distance < 64 {
                return Ok((i128::from(value) << distance).into());
            }
        }
        if is_right {
            Ok((&*self.large() >> distance).into())
        } else if self.is_zero() {
            Ok(self.clone())
        } else if distance <= MOST_BITS {
            Ok((&*self.large() << distance).into())
        } else {
            Err(too_large())
        }
    }
}

#[cold]
fn too_large() -> crate::Throw {
    error::range_error("Maximum BigInt size exceeded")
}

impl Clone for BigInt {
    #[inline]
    fn clone(&self) -> Self {
        if let Some(large) = self.as_large() {
            // SAFETY: this owns a reference of the `Rc`, and the copy owns the new one.
            unsafe { Rc::increment_strong_count(ptr::from_ref(large)) };
        }
        Self(self.0)
    }
}

impl Drop for BigInt {
    #[inline]
    fn drop(&mut self) {
        if self.as_large().is_some() {
            // SAFETY: the pointer is from `Rc::into_raw`, and this owns a reference of it.
            unsafe { Rc::decrement_strong_count(self.0.as_ptr()) };
        }
    }
}

/// The word of an integer, if it fits.
#[inline]
fn word(value: i64) -> Option<BigInt> {
    let short = isize::try_from(value).ok()?;
    let word = short.wrapping_shl(1);
    let word = (word >> 1 == short).then_some(word | 1)?;
    NonNull::new(ptr::without_provenance_mut(word.cast_unsigned())).map(BigInt)
}

#[cold]
fn stored(value: Large) -> BigInt {
    let pointer = Rc::into_raw(Rc::new(value)).cast_mut();
    // SAFETY: a pointer to what is in an `Rc` isn't null.
    BigInt(unsafe { NonNull::new_unchecked(pointer) })
}

impl From<i64> for BigInt {
    #[inline]
    fn from(value: i64) -> Self {
        word(value).unwrap_or_else(|| stored(value.into()))
    }
}

impl From<i128> for BigInt {
    #[inline]
    fn from(value: i128) -> Self {
        let small = i64::try_from(value).ok().and_then(word);
        small.unwrap_or_else(|| stored(value.into()))
    }
}

impl From<Large> for BigInt {
    fn from(value: Large) -> Self {
        let small = value.to_i64().and_then(word);
        small.unwrap_or_else(|| stored(value))
    }
}

macro_rules! from_others {
    ($($ty:ty)*) => {$(
        impl From<$ty> for BigInt {
            #[inline]
            fn from(value: $ty) -> Self {
                i64::try_from(value).map_or_else(|_| Large::from(value).into(), Self::from)
            }
        }
    )*};
}

from_others!(u8 u32 i32 u64 u128 usize);

/// Operators that have a result for any two integers.
macro_rules! operators {
    ($($trait:ident $method:ident $small:expr;)*) => {$(
        impl $trait for &BigInt {
            type Output = BigInt;

            #[inline]
            fn $method(self, other: Self) -> BigInt {
                let small: fn(i64, i64) -> Option<i64> = $small;
                if let (Some(x), Some(y)) = (self.small(), other.small())
                    && let Some(result) = small(x, y)
                {
                    return result.into();
                }
                $trait::$method(&*self.large(), &*other.large()).into()
            }
        }
    )*};
}

operators! {
    Add add i64::checked_add;
    Sub sub i64::checked_sub;
    Mul mul i64::checked_mul;
    BitAnd bitand |x, y| Some(x & y);
    BitOr bitor |x, y| Some(x | y);
    BitXor bitxor |x, y| Some(x ^ y);
}

impl Neg for &BigInt {
    type Output = BigInt;

    #[inline]
    fn neg(self) -> BigInt {
        // One of 63 bits has a negative.
        self.small()
            .map_or_else(|| (-&*self.large()).into(), |value| (-value).into())
    }
}

impl Not for &BigInt {
    type Output = BigInt;

    #[inline]
    fn not(self) -> BigInt {
        self.small()
            .map_or_else(|| (!&*self.large()).into(), |value| (!value).into())
    }
}

impl PartialEq for BigInt {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
            || matches!((self.as_large(), other.as_large()), (Some(x), Some(y)) if x == y)
    }
}

impl Eq for BigInt {}

impl PartialOrd for BigInt {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for BigInt {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.small(), other.small()) {
            (Some(x), Some(y)) => x.cmp(&y),
            _ => self.large().cmp(&other.large()),
        }
    }
}

impl Hash for BigInt {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self.small() {
            Some(value) => value.hash(state),
            None => self.large().hash(state),
        }
    }
}

impl fmt::Display for BigInt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.small() {
            Some(value) => value.fmt(f),
            None => self.large().fmt(f),
        }
    }
}

impl fmt::Debug for BigInt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}n")
    }
}

#[cfg(test)]
mod tests {
    use num_traits::ToPrimitive as _;

    use super::{BigInt, Large};

    /// Integers around the ends of every form, and of 64 bits.
    fn samples() -> Vec<Large> {
        let near = |power: u32| {
            let power = Large::from(1) << power;
            (-2..=2).flat_map(move |offset| [&power + offset, -&power + offset])
        };
        [0, 3, 31, 32, 61, 62, 63, 64, 65, 127, 200]
            .into_iter()
            .flat_map(near)
            .collect()
    }

    #[test]
    fn results_do_not_depend_on_where_integers_are_stored() {
        let all = samples();
        for x in &all {
            let own = BigInt::from(x.clone());
            assert_eq!(
                own.small().is_none(),
                x.bits() > 62 && own.as_large().is_some()
            );
            assert_eq!(own.to_string(), x.to_string());
            assert_eq!(own.to_i64(), x.to_i64());
            assert_eq!(*(-&own).large(), -x);
            assert_eq!(*(!&own).large(), !x);
            for bits in [0, 1, 31, 62, 63, 64, 65, 200] {
                let modulus = Large::from(1) << bits;
                let unsigned: Large = x & (&modulus - 1);
                let is_upper = bits > 0 && &unsigned * 2 >= modulus;
                let signed = if is_upper {
                    &unsigned - modulus
                } else {
                    unsigned.clone()
                };
                assert_eq!(*own.as_unsigned(bits).large(), unsigned, "{x} {bits}");
                assert_eq!(*own.as_signed(bits).large(), signed, "{x} {bits}");
                let distance = BigInt::from(bits);
                let left = own.left_shift(&distance).expect("not too large");
                let right = own.right_shift(&distance).expect("smaller");
                assert_eq!(*left.large(), x << bits);
                assert_eq!(*right.large(), x >> bits);
                assert_eq!(own.right_shift(&-&distance).ok(), Some(left));
            }
            for y in &all {
                let other = BigInt::from(y.clone());
                assert_eq!(*(&own + &other).large(), x + y);
                assert_eq!(*(&own - &other).large(), x - y);
                assert_eq!(*(&own * &other).large(), x * y);
                assert_eq!(*(&own & &other).large(), x & y);
                assert_eq!(*(&own | &other).large(), x | y);
                assert_eq!(*(&own ^ &other).large(), x ^ y);
                assert_eq!(own == other, x == y);
                assert_eq!(own.cmp(&other), x.cmp(y));
                if !other.is_zero() {
                    let quotient = own.divide(&other).expect("not zero");
                    let remainder = own.remainder(&other).expect("not zero");
                    assert_eq!(*quotient.large(), x / y);
                    assert_eq!(*remainder.large(), x % y);
                }
            }
        }
    }
}
