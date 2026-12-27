//! Elements of lists that only hold integers of 32 bits.

use super::{ListElement, OptionalNumber, wrong_type};
use crate::{Completion, JsString, Value, integer_remainder, number_to_string};

/// A Number that is an integer, or `undefined`, in half the space of an [`OptionalNumber`].
///
/// The compiler only uses it for integers larger than `i32::MIN`, which stands for `undefined`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptionalInteger(pub(super) i32);

impl OptionalInteger {
    /// `undefined`.
    pub const UNDEFINED: Self = Self(i32::MIN);

    /// One of the integers that the compiler proved to fit.
    #[inline]
    #[expect(clippy::cast_possible_truncation, reason = "the compiler proved it")]
    pub const fn of(integer: i64) -> Self {
        Self(integer as i32)
    }

    /// One that is proven to be `undefined` or such an integer.
    #[inline]
    #[expect(clippy::cast_possible_truncation, reason = "the compiler proved it")]
    pub fn known(number: OptionalNumber) -> Self {
        if number.is_undefined() {
            Self::UNDEFINED
        } else {
            Self(number.number() as i32)
        }
    }

    /// `ToNumber`.
    #[inline]
    pub fn number(self) -> f64 {
        if self.is_undefined() {
            f64::NAN
        } else {
            f64::from(self.0)
        }
    }

    /// As any Number or `undefined`.
    #[inline]
    pub fn optional(self) -> OptionalNumber {
        if self.is_undefined() {
            OptionalNumber::UNDEFINED
        } else {
            OptionalNumber(f64::from(self.0))
        }
    }

    /// `ToInt32`.
    #[inline]
    pub const fn to_int32(self) -> i32 {
        if self.is_undefined() { 0 } else { self.0 }
    }

    /// The integer, if this is proven not to be `undefined`.
    #[inline]
    pub fn integer(self) -> i64 {
        i64::from(self.0)
    }

    /// The integer, or an error for `undefined`: the program compared the index with the length, but
    /// the array lost the element since.
    #[inline]
    pub fn present(self) -> Completion<i64> {
        if self.is_undefined() {
            return Err(wrong_type(&Value::Undefined, "number"));
        }
        Ok(self.integer())
    }

    /// `Number::remainder` with an integer.
    #[inline]
    pub fn remainder(self, divisor: i64) -> f64 {
        match (u32::try_from(self.0), u32::try_from(divisor)) {
            (Ok(x), Ok(y)) if y != 0 => f64::from(x % y),
            _ => self.remainder_of_others(divisor),
        }
    }

    #[inline(never)]
    fn remainder_of_others(self, divisor: i64) -> f64 {
        if self.is_undefined() {
            f64::NAN
        } else {
            integer_remainder(self.integer(), divisor)
        }
    }

    /// Whether it is `undefined`.
    #[inline]
    pub const fn is_undefined(self) -> bool {
        self.0 == i32::MIN
    }

    /// `ToBoolean`.
    #[inline]
    pub const fn is_true(self) -> bool {
        self.0 != 0 && !self.is_undefined()
    }
}

/// `IsStrictlyEqual`: a Number isn't `undefined`.
impl PartialEq<i64> for OptionalInteger {
    #[inline]
    fn eq(&self, other: &i64) -> bool {
        i64::from(self.0) == *other && !self.is_undefined()
    }
}

/// An integer, or `undefined`, which is neither less nor more than anything.
pub trait IntegerOperand: Copy {
    /// Whether it can be `undefined`.
    const IS_OPTIONAL: bool;

    /// The integer. For `undefined`, it is less than that of any other `OptionalInteger`.
    fn whole(self) -> i64;
}

impl IntegerOperand for i64 {
    const IS_OPTIONAL: bool = false;

    #[inline]
    fn whole(self) -> i64 {
        self
    }
}

impl IntegerOperand for OptionalInteger {
    const IS_OPTIONAL: bool = true;

    #[inline]
    fn whole(self) -> i64 {
        i64::from(self.0)
    }
}

#[inline]
fn is_missing<T: IntegerOperand>(value: T) -> bool {
    T::IS_OPTIONAL && value.whole() == OptionalInteger::UNDEFINED.whole()
}

/// `left < right`.
#[inline]
pub fn is_less<L: IntegerOperand, R: IntegerOperand>(left: L, right: R) -> bool {
    // Nothing that is optional is less than `undefined` here.
    left.whole() < right.whole() && !is_missing(left) && (L::IS_OPTIONAL || !is_missing(right))
}

/// `left <= right`.
#[inline]
pub fn is_at_most<L: IntegerOperand, R: IntegerOperand>(left: L, right: R) -> bool {
    left.whole() <= right.whole() && !is_missing(left) && (L::IS_OPTIONAL || !is_missing(right))
}

/// `left > right`.
#[inline]
pub fn is_greater<L: IntegerOperand, R: IntegerOperand>(left: L, right: R) -> bool {
    is_less(right, left)
}

/// `left >= right`.
#[inline]
pub fn is_at_least<L: IntegerOperand, R: IntegerOperand>(left: L, right: R) -> bool {
    is_at_most(right, left)
}

impl Default for OptionalInteger {
    #[inline]
    fn default() -> Self {
        Self::UNDEFINED
    }
}

impl ListElement for OptionalInteger {
    const MISSING: &'static Self = &Self::UNDEFINED;

    fn is_same(&self, other: &Self) -> bool {
        self == other
    }

    fn text(&self) -> Completion<JsString> {
        Ok(number_to_string(self.number()))
    }

    fn is_nullish(&self) -> bool {
        self.is_undefined()
    }
}

#[cfg(test)]
mod tests {
    use super::{OptionalInteger, is_at_least, is_at_most, is_greater, is_less};

    #[test]
    fn undefined_is_neither_less_nor_more_than_anything() {
        let undefined = OptionalInteger::UNDEFINED;
        let least = i64::from(i32::MIN);
        for other in [least - 1, least, least + 1, 0, 5] {
            assert!(!is_less(undefined, other) && !is_less(other, undefined));
            assert!(!is_at_most(undefined, other) && !is_at_most(other, undefined));
            assert!(!is_greater(undefined, other) && !is_greater(other, undefined));
            assert!(!is_at_least(undefined, other) && !is_at_least(other, undefined));
            assert_ne!(undefined, other);
        }
        let one = OptionalInteger::of(1);
        assert!(!is_less(undefined, one) && !is_less(one, undefined));
        assert!(!is_at_most(undefined, undefined) && !is_at_least(undefined, undefined));
        assert!(is_at_most(one, one) && is_greater(one, least) && is_less(least, one));
    }
}
