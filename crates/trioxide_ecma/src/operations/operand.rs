//! What operators and property reads work on: any value, or one whose type the compiler knows.
//!
//! The operations are generic over it, so that Rust compiles each for the types it is used with. A
//! Number then stays in a register, and a String isn't counted once more, where a [`Value`] would
//! have to be made, passed in memory and dropped.

use std::{mem::ManuallyDrop, ptr};

use crate::{Completion, JsString, PropertyKey, Symbol, Value};

/// A reference to a language value or to a String, or a Number or Boolean as it is.
pub trait Operand: Copy {
    /// Whether the compiler knows its type.
    const IS_KNOWN: bool = true;

    /// The Number, if it is one.
    #[inline]
    fn number(self) -> Option<f64> {
        None
    }

    /// The Number that `<` and the others compare, if that is known without calling anything.
    #[inline]
    fn ordered(self) -> Option<f64> {
        self.number()
    }

    /// The String, if it is one.
    #[inline]
    fn text<'s>(self) -> Option<&'s JsString>
    where
        Self: 's,
    {
        None
    }

    /// The Symbol, if it is one.
    #[inline]
    fn symbol<'s>(self) -> Option<&'s Symbol>
    where
        Self: 's,
    {
        None
    }

    /// Lends it as a language value.
    fn with<T>(self, read: impl FnOnce(&Value) -> T) -> T;

    /// `IsStrictlyEqual`.
    fn equals(self, other: &Value) -> bool;

    /// `ToPropertyKey`.
    fn to_key(self) -> Completion<PropertyKey>;

    /// Lends what `ToPropertyKey` returns, which can take less than making it.
    #[inline]
    fn with_key<T>(self, read: impl FnOnce(&PropertyKey) -> Completion<T>) -> Completion<T> {
        read(&self.to_key()?)
    }
}

impl Operand for &Value {
    const IS_KNOWN: bool = false;

    #[inline]
    fn symbol<'s>(self) -> Option<&'s Symbol>
    where
        Self: 's,
    {
        match self {
            Value::Symbol(symbol) => Some(symbol),
            _ => None,
        }
    }

    #[inline]
    fn number(self) -> Option<f64> {
        match self {
            Value::Number(number) => Some(number.get()),
            _ => None,
        }
    }

    #[inline]
    fn text<'s>(self) -> Option<&'s JsString>
    where
        Self: 's,
    {
        match self {
            Value::String(text) => Some(text),
            _ => None,
        }
    }

    #[inline]
    fn with<T>(self, read: impl FnOnce(&Value) -> T) -> T {
        read(self)
    }

    #[inline]
    fn equals(self, other: &Value) -> bool {
        super::compare::are_strictly_equal(self, other)
    }

    #[inline]
    fn to_key(self) -> Completion<PropertyKey> {
        super::convert::value_to_key(self)
    }

    #[inline]
    fn with_key<T>(self, read: impl FnOnce(&PropertyKey) -> Completion<T>) -> Completion<T> {
        match self {
            Value::String(text) => PropertyKey::lend(text, read),
            _ => read(&super::convert::value_to_key(self)?),
        }
    }
}

impl Operand for f64 {
    #[inline]
    fn number(self) -> Option<f64> {
        Some(self)
    }

    #[inline]
    fn with<T>(self, read: impl FnOnce(&Value) -> T) -> T {
        // Nothing has to be dropped, which the optimizer doesn't see once `read` has the reference.
        read(&ManuallyDrop::new(Value::number(self)))
    }

    #[inline]
    #[expect(clippy::float_cmp, reason = "`===` compares exactly")]
    fn equals(self, other: &Value) -> bool {
        matches!(other, Value::Number(other) if other.get() == self)
    }

    fn to_key(self) -> Completion<PropertyKey> {
        self.with(super::convert::value_to_key)
    }
}

impl Operand for bool {
    #[inline]
    fn with<T>(self, read: impl FnOnce(&Value) -> T) -> T {
        read(&ManuallyDrop::new(Value::boolean(self)))
    }

    #[inline]
    fn equals(self, other: &Value) -> bool {
        matches!(other, Value::Boolean(other) if other.get() == self)
    }

    fn to_key(self) -> Completion<PropertyKey> {
        self.with(super::convert::value_to_key)
    }
}

impl Operand for &JsString {
    #[inline]
    fn text<'s>(self) -> Option<&'s JsString>
    where
        Self: 's,
    {
        Some(self)
    }

    #[inline]
    fn with<T>(self, read: impl FnOnce(&Value) -> T) -> T {
        // SAFETY: the copy is never dropped, and `self` outlives it.
        let text = unsafe { ptr::read(self) };
        read(&ManuallyDrop::new(Value::String(text)))
    }

    #[inline]
    fn equals(self, other: &Value) -> bool {
        crate::is_string(other, self)
    }

    #[inline]
    fn to_key(self) -> Completion<PropertyKey> {
        Ok(self.into())
    }

    #[inline]
    fn with_key<T>(self, read: impl FnOnce(&PropertyKey) -> Completion<T>) -> Completion<T> {
        PropertyKey::lend(self, read)
    }
}

/// Lends two operands as language values.
#[inline]
pub(super) fn with_both<T>(
    x: impl Operand,
    y: impl Operand,
    read: impl FnOnce(&Value, &Value) -> T,
) -> T {
    x.with(|x| y.with(|y| read(x, y)))
}
