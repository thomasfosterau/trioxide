//! Quick access to the elements of typed arrays, for code that knows which type they have.

use super::{Slots, typed_array::Element};
use crate::{
    Completion, ListKey, OptionalInteger, OptionalNumber, Value, get_number_element,
    number_to_uint32, put_number_element,
};

/// The Rust type of a typed array's elements, which are Numbers.
pub trait TypedElement: Copy {
    /// Which of the element types it is.
    const KIND: u8;

    /// What reading an element gives, as one that isn't there is `undefined`.
    type Read;

    /// What it gives for this element.
    fn read(self) -> Self::Read;

    /// What it gives for one that was read in another way.
    fn known(number: OptionalNumber) -> Self::Read;

    /// `NumericToRawBytes` of a Number.
    fn of_number(number: f64) -> Self;

    /// The same of an integer.
    fn of_integer(integer: i64) -> Self;
}

/// A Number that an element can be set to: an `f64`, or an `i64` that one holds exactly.
pub trait TypedNumber: Copy {
    /// As an element.
    fn element<T: TypedElement>(self) -> T;

    /// As any Number.
    fn number(self) -> f64;
}

impl TypedNumber for f64 {
    #[inline]
    fn element<T: TypedElement>(self) -> T {
        T::of_number(self)
    }

    #[inline]
    fn number(self) -> f64 {
        self
    }
}

impl TypedNumber for i64 {
    #[inline]
    fn element<T: TypedElement>(self) -> T {
        T::of_integer(self)
    }

    #[inline]
    #[expect(clippy::cast_precision_loss, reason = "the compiler proved it exact")]
    fn number(self) -> f64 {
        self as f64
    }
}

/// An element of a `Uint8ClampedArray`.
#[derive(Debug, Clone, Copy)]
#[repr(transparent)]
pub struct Clamped(u8);

/// The conversions that `of_number` and `of_integer` make: a Number is an integer modulo 2^32.
macro_rules! modulo {
    ($ty:ty) => {
        #[inline]
        #[allow(clippy::allow_attributes, reason = "depends on the type")]
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_possible_wrap,
            trivial_numeric_casts,
            reason = "modulo a power of 2"
        )]
        fn of_number(number: f64) -> Self {
            number_to_uint32(number) as Self
        }

        #[inline]
        #[expect(clippy::cast_possible_truncation, reason = "modulo a power of 2")]
        #[allow(clippy::allow_attributes, reason = "depends on the type")]
        #[allow(clippy::cast_sign_loss, reason = "modulo a power of 2")]
        fn of_integer(integer: i64) -> Self {
            integer as Self
        }
    };
}

macro_rules! small_integers {
    ($($ty:ty: $element:ident,)*) => {$(
        impl TypedElement for $ty {
            const KIND: u8 = Element::$element as u8;
            type Read = OptionalInteger;

            #[inline]
            fn read(self) -> OptionalInteger {
                OptionalInteger::of(self.into())
            }

            fn known(number: OptionalNumber) -> OptionalInteger {
                OptionalInteger::known(number)
            }

            modulo!($ty);
        }
    )*};
}
small_integers! {
    i8: Int8,
    u8: Uint8,
    i16: Int16,
    u16: Uint16,
}

macro_rules! large_integers {
    ($($ty:ty: $element:ident,)*) => {$(
        impl TypedElement for $ty {
            const KIND: u8 = Element::$element as u8;
            type Read = OptionalNumber;

            #[inline]
            fn read(self) -> OptionalNumber {
                f64::from(self).into()
            }

            fn known(number: OptionalNumber) -> OptionalNumber {
                number
            }

            modulo!($ty);
        }
    )*};
}
large_integers! {
    i32: Int32,
    u32: Uint32,
}

impl TypedElement for Clamped {
    const KIND: u8 = Element::Uint8Clamped as u8;
    type Read = OptionalInteger;

    #[inline]
    fn read(self) -> OptionalInteger {
        OptionalInteger::of(self.0.into())
    }

    fn known(number: OptionalNumber) -> OptionalInteger {
        OptionalInteger::known(number)
    }

    #[inline]
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a cast of NaN gives 0, as it should"
    )]
    fn of_number(number: f64) -> Self {
        Self(number.clamp(0.0, 255.0).round_ties_even() as u8)
    }

    #[inline]
    #[expect(clippy::cast_sign_loss, reason = "in range by then")]
    fn of_integer(integer: i64) -> Self {
        Self(integer.clamp(0, 255) as u8)
    }
}

macro_rules! floats {
    ($($ty:ty: $element:ident,)*) => {$(
        impl TypedElement for $ty {
            const KIND: u8 = Element::$element as u8;
            type Read = OptionalNumber;

            #[inline]
            fn read(self) -> OptionalNumber {
                f64::from(self).into()
            }

            fn known(number: OptionalNumber) -> OptionalNumber {
                number
            }

            #[inline]
            #[allow(clippy::allow_attributes, reason = "depends on the type")]
            #[allow(
                clippy::cast_possible_truncation,
                trivial_numeric_casts,
                reason = "rounds to the nearest"
            )]
            fn of_number(number: f64) -> Self {
                number as Self
            }

            #[inline]
            #[expect(clippy::cast_precision_loss, reason = "rounds to the nearest")]
            fn of_integer(integer: i64) -> Self {
                integer as Self
            }
        }
    )*};
}
floats! {
    f32: Float32,
    f64: Float64,
}

/// A reference to what holds a value, which can be looked at without a copy.
pub trait Holder: Copy {
    /// What `look` gets of the value. It must not run code that could change the holder.
    fn look<R>(self, look: impl FnOnce(&Value) -> R) -> R;

    /// A copy of the value.
    fn held(self) -> Value {
        self.look(Value::clone)
    }
}

/// Captured variables are already references where they are used.
impl<H: Holder> Holder for &H {
    #[inline]
    fn look<R>(self, look: impl FnOnce(&Value) -> R) -> R {
        (*self).look(look)
    }
}

impl Holder for &Value {
    #[inline]
    fn look<R>(self, look: impl FnOnce(&Value) -> R) -> R {
        look(self)
    }
}

/// Where an element is, if `value` is a typed array of this type that has it.
#[inline]
fn place<T: TypedElement>(value: &Value, index: impl ListKey) -> Option<*mut T> {
    match value {
        Value::Object(object) => match object.slots() {
            Slots::TypedArray(array) if array.element as u8 == T::KIND => {
                array.place(index.place()?)
            }
            _ => None,
        },
        _ => None,
    }
}

/// [`get_number_element`] of what the program declares to be a typed array of this type.
#[inline]
pub fn get_typed_element<T: TypedElement>(
    holder: impl Holder,
    index: impl ListKey,
) -> Completion<T::Read> {
    match holder.look(|value| place::<T>(value, index)) {
        // SAFETY: the element is there, and any bytes are one.
        Some(place) => Ok(unsafe { place.read_unaligned() }.read()),
        None => get_other::<T>(&holder.held(), index.number()),
    }
}

#[cold]
#[inline(never)]
fn get_other<T: TypedElement>(value: &Value, index: f64) -> Completion<T::Read> {
    get_number_element(value, index).map(T::known)
}

/// [`put_number_element`] of what the program declares to be a typed array of this type.
#[inline]
pub fn put_typed_element<T: TypedElement>(
    holder: impl Holder,
    index: impl ListKey,
    new: impl TypedNumber,
) -> Completion<()> {
    match holder.look(|value| place::<T>(value, index)) {
        Some(place) => {
            // SAFETY: the element is there, and nothing has a reference to it.
            unsafe { place.write_unaligned(new.element()) };
            Ok(())
        }
        None => put_other(&holder.held(), index.number(), new.number()),
    }
}

#[cold]
#[inline(never)]
fn put_other(value: &Value, index: f64, new: f64) -> Completion<()> {
    put_number_element(value, index, new)
}
