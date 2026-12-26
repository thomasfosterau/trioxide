//! `BigInt`s that are Rust integers, or `undefined`, such as the elements of lists of them.

use super::{ListElement, wrong_type};
use crate::{
    BigInt, Completion, JsString, Value,
    copy::{Copied, Copies},
    json::{JsonWriter, ToJson},
    operations::{KnownInteger, known_bigint, mixed_types, to_string},
};

/// A Rust integer that holds `BigInt`s.
pub trait BigIntRepresentation: Copy + Eq + Into<BigInt> + From<KnownInteger> + 'static {
    /// One that the compiler proved to never be needed.
    const UNUSED: Self;
    /// `0n`.
    const ZERO: Self;
    /// `undefined`, where a reference to it is needed.
    const MISSING: &'static OptionalBigInt<Self>;
}

impl BigIntRepresentation for i64 {
    const UNUSED: Self = Self::MIN;
    const ZERO: Self = 0;
    const MISSING: &'static OptionalBigInt<Self> = &OptionalBigInt::UNDEFINED;
}

impl BigIntRepresentation for u64 {
    const UNUSED: Self = Self::MAX;
    const ZERO: Self = 0;
    const MISSING: &'static OptionalBigInt<Self> = &OptionalBigInt::UNDEFINED;
}

impl BigIntRepresentation for i128 {
    const UNUSED: Self = Self::MIN;
    const ZERO: Self = 0;
    const MISSING: &'static OptionalBigInt<Self> = &OptionalBigInt::UNDEFINED;
}

/// A `BigInt` or `undefined`, which is what reading a list of `BigInt`s gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptionalBigInt<T>(T);

impl<T: BigIntRepresentation> OptionalBigInt<T> {
    /// `undefined`.
    pub const UNDEFINED: Self = Self(T::UNUSED);

    /// One of the `BigInt`s that the compiler proved to fit.
    #[inline]
    pub const fn of(integer: T) -> Self {
        Self(integer)
    }

    /// The same for one that another integer holds, or `undefined`.
    #[inline]
    pub fn converted<U: BigIntRepresentation>(
        self,
        convert: impl FnOnce(T) -> U,
    ) -> OptionalBigInt<U> {
        if self.is_undefined() {
            OptionalBigInt::UNDEFINED
        } else {
            OptionalBigInt(convert(self.0))
        }
    }

    /// Whether it is `undefined`.
    #[inline]
    pub fn is_undefined(self) -> bool {
        self.0 == T::UNUSED
    }

    /// The integer, if this is proven not to be `undefined`.
    #[inline]
    pub const fn integer(self) -> T {
        self.0
    }

    /// The integer, as an operand next to a `BigInt`.
    #[inline]
    pub fn operand(self) -> Completion<T> {
        if self.is_undefined() {
            return Err(mixed_types());
        }
        Ok(self.0)
    }

    /// `ToBoolean`.
    #[inline]
    pub fn is_true(self) -> bool {
        !self.is_undefined() && self.0 != T::ZERO
    }

    /// As any value.
    #[inline]
    pub fn value(self) -> Value {
        if self.is_undefined() {
            Value::Undefined
        } else {
            Value::from(self.0.into())
        }
    }

    /// One in a value that is proven to be `undefined` or a `BigInt` that fits.
    #[inline]
    pub fn declared(value: &Value) -> Completion<Self> {
        match value {
            Value::Undefined => Ok(Self::UNDEFINED),
            Value::BigInt(_) => known_bigint(value).map(Self),
            value => Err(wrong_type(value, "bigint")),
        }
    }
}

impl<T: BigIntRepresentation> Default for OptionalBigInt<T> {
    #[inline]
    fn default() -> Self {
        Self::UNDEFINED
    }
}

impl<T: BigIntRepresentation> ListElement for OptionalBigInt<T> {
    const MISSING: &'static Self = T::MISSING;

    fn is_same(&self, other: &Self) -> bool {
        self == other
    }

    fn text(&self) -> Completion<JsString> {
        to_string(&self.value())
    }

    fn is_nullish(&self) -> bool {
        self.is_undefined()
    }
}

impl<T: BigIntRepresentation> ToJson for OptionalBigInt<T> {
    fn is_omitted(&self) -> bool {
        self.is_undefined()
    }

    fn write(&self, key: &dyn Fn() -> JsString, out: &mut JsonWriter) -> Completion<()> {
        self.value().write(key, out)
    }
}

impl<T: BigIntRepresentation> Copied for OptionalBigInt<T> {
    fn copied(&self, _: &mut Copies) -> Value {
        self.value()
    }
}
