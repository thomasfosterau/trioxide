//! Quick access to the elements of typed arrays, for code that knows which type they have.

use std::ptr;

use super::{Slots, typed_array::Element};
use crate::{
    BigInt, Completion, Depth, ListKey, Object, OptionalBigInt, OptionalInteger, OptionalNumber,
    Value, get_element, get_number_element, get_numbers_length, number_to_uint32, put_element,
    put_number_element, site::Site, value::length_to_number,
};

/// The Rust type of a typed array's elements.
pub trait TypedElement: Copy {
    /// Which of the element types it is.
    const KIND: u8;

    /// What reading an element gives, as one that isn't there is `undefined`.
    type Read;

    /// What it gives for this element.
    fn read(self) -> Self::Read;

    /// What it gives for one that isn't there.
    fn missing() -> Self::Read;

    /// Reads one in the way that works for any value.
    fn read_other(value: &Value, index: f64) -> Completion<Self::Read>;
}

/// One that is a Number.
pub trait NumberTypedElement: TypedElement {
    /// `NumericToRawBytes` of a Number.
    fn of_number(number: f64) -> Self;

    /// The same of an integer.
    fn of_integer(integer: i64) -> Self;
}

/// One that is an integer of 32 bits.
pub trait Word: TypedElement<Read = OptionalNumber> {
    /// `ToInt32` of it.
    fn word(self) -> i32;
}

impl Word for i32 {
    #[inline]
    fn word(self) -> i32 {
        self
    }
}

impl Word for u32 {
    #[inline]
    fn word(self) -> i32 {
        self.cast_signed()
    }
}

/// What an element of type `T` can be set to: for a Number an `f64`, or an `i64` that one holds
/// exactly, and for a `BigInt` an `i128`.
pub trait TypedValue<T: TypedElement>: Copy {
    /// As an element.
    fn element(self) -> T;

    /// Assigns it in the way that works for any value.
    fn put_other(self, value: &Value, index: f64) -> Completion<()>;
}

impl<T: NumberTypedElement> TypedValue<T> for f64 {
    #[inline]
    fn element(self) -> T {
        T::of_number(self)
    }

    fn put_other(self, value: &Value, index: f64) -> Completion<()> {
        put_number_element(value, index, self)
    }
}

impl<T: NumberTypedElement> TypedValue<T> for i64 {
    #[inline]
    fn element(self) -> T {
        T::of_integer(self)
    }

    fn put_other(self, value: &Value, index: f64) -> Completion<()> {
        put_number_element(value, index, exact(self))
    }
}

#[expect(clippy::cast_precision_loss, reason = "the compiler proved it exact")]
fn exact(integer: i64) -> f64 {
    integer as f64
}

macro_rules! bigints {
    ($($ty:ty: $element:ident,)*) => {$(
        impl TypedElement for $ty {
            const KIND: u8 = Element::$element as u8;
            type Read = OptionalBigInt<i128>;

            #[inline]
            fn read(self) -> OptionalBigInt<i128> {
                OptionalBigInt::of(self.into())
            }

            #[inline]
            fn missing() -> OptionalBigInt<i128> {
                OptionalBigInt::UNDEFINED
            }

            fn read_other(value: &Value, index: f64) -> Completion<OptionalBigInt<i128>> {
                OptionalBigInt::declared(&get_element(value, &Value::number(index))?)
            }
        }

        impl TypedValue<$ty> for i128 {
            #[inline]
            #[allow(clippy::allow_attributes, reason = "depends on the type")]
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "modulo a power of 2"
            )]
            fn element(self) -> $ty {
                self as $ty
            }

            fn put_other(self, value: &Value, index: f64) -> Completion<()> {
                put_element(value, &Value::number(index), BigInt::from(self).into())
            }
        }
    )*};
}
bigints! {
    i64: BigInt64,
    u64: BigUint64,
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

            #[inline]
            fn missing() -> OptionalInteger {
                OptionalInteger::UNDEFINED
            }

            fn read_other(value: &Value, index: f64) -> Completion<OptionalInteger> {
                get_number_element(value, index).map(OptionalInteger::known)
            }
        }

        impl NumberTypedElement for $ty {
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

            #[inline]
            fn missing() -> OptionalNumber {
                OptionalNumber::UNDEFINED
            }

            fn read_other(value: &Value, index: f64) -> Completion<OptionalNumber> {
                get_number_element(value, index)
            }
        }

        impl NumberTypedElement for $ty {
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

    #[inline]
    fn missing() -> OptionalInteger {
        OptionalInteger::UNDEFINED
    }

    fn read_other(value: &Value, index: f64) -> Completion<OptionalInteger> {
        get_number_element(value, index).map(OptionalInteger::known)
    }
}

impl NumberTypedElement for Clamped {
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

            #[inline]
            fn missing() -> OptionalNumber {
                OptionalNumber::UNDEFINED
            }

            fn read_other(value: &Value, index: f64) -> Completion<OptionalNumber> {
                get_number_element(value, index)
            }
        }

        impl NumberTypedElement for $ty {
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

/// `ToInt32` of [`get_typed_element`] for elements of 32 bits, without making a Number.
#[inline]
pub fn get_typed_word<T: Word>(holder: impl Holder, index: impl ListKey) -> Completion<i32> {
    match holder.look(|value| place::<T>(value, index)) {
        // SAFETY: the element is there, and any bytes are one.
        Some(place) => Ok(unsafe { place.read_unaligned() }.word()),
        None => word_of(get_other::<T>(&holder.held(), index.number())),
    }
}

#[cold]
fn word_of(read: Completion<OptionalNumber>) -> Completion<i32> {
    read.map(|it| number_to_uint32(it.number()).cast_signed())
}

// These can run code of the program, which may call the function that this is in. That doesn't
// count its calls, as it usually runs no other code.
#[cold]
#[inline(never)]
fn get_other<T: TypedElement>(value: &Value, index: f64) -> Completion<T::Read> {
    let _depth = Depth::enter()?;
    T::read_other(value, index)
}

/// [`put_number_element`] of what the program declares to be a typed array of this type.
#[inline]
pub fn put_typed_element<T: TypedElement>(
    holder: impl Holder,
    index: impl ListKey,
    new: impl TypedValue<T>,
) -> Completion<()> {
    match holder.look(|value| place::<T>(value, index)) {
        Some(place) => {
            // SAFETY: the element is there, and nothing has a reference to it.
            unsafe { place.write_unaligned(new.element()) };
            Ok(())
        }
        None => put_other::<T>(&holder.held(), index.number(), new),
    }
}

#[cold]
#[inline(never)]
fn put_other<T: TypedElement>(
    value: &Value,
    index: f64,
    new: impl TypedValue<T>,
) -> Completion<()> {
    let _depth = Depth::enter()?;
    new.put_other(value, index)
}

/// Where the elements of a typed array are, for a loop that runs no code but its own.
///
/// The compiler only makes one of these where, until the loop ends, nothing can detach or resize a
/// buffer, and what holds the array keeps it.
#[derive(Debug, Clone, Copy)]
pub struct TypedView<T> {
    first: *mut T,
    /// How many elements there are, or 0 if that isn't known.
    count: usize,
    is_known: bool,
    /// An access to the array's `length`.
    site: &'static Site,
}

#[expect(
    clippy::inline_always,
    reason = "loops are only fast if their own checks go, which needs these in them"
)]
impl<T: TypedElement> TypedView<T> {
    /// Looks at what the program declares to be a typed array of this type. `site` is an access
    /// to its `length`.
    #[inline]
    pub fn of(holder: impl Holder, site: &'static Site) -> Self {
        let found = holder.look(|value| {
            let Value::Object(object) = value else {
                return None;
            };
            let Slots::TypedArray(array) = object.slots() else {
                return None;
            };
            let is_known = array.element as u8 == T::KIND
                && (object.typed_array_length().is_some()
                    || object.typed_array_length_at(site).is_some()
                    || find_length(value, object, site));
            is_known.then(|| array.elements())?
        });
        match found {
            Some((first, count)) => Self {
                first,
                count,
                is_known: true,
                site,
            },
            None => Self {
                first: ptr::null_mut(),
                count: 0,
                is_known: false,
                site,
            },
        }
    }

    /// Whether it is such an array, in memory that isn't shared, whose `length` is the language's.
    #[inline]
    pub fn is_known(&self) -> bool {
        self.is_known
    }

    /// Whether this and another one are both known, and have no memory in common.
    #[must_use]
    pub fn is_apart<U: TypedElement>(&self, other: &TypedView<U>) -> bool {
        let bytes = self.first.addr()..self.first.wrapping_add(self.count).addr();
        let others = other.first.addr()..other.first.wrapping_add(other.count).addr();
        self.is_known && other.is_known && (bytes.end <= others.start || others.end <= bytes.start)
    }

    /// Makes all of this look at the array again each time, because using another one that isn't
    /// known can run code.
    #[inline]
    pub fn forget(&mut self) {
        self.count = 0;
        self.is_known = false;
    }

    #[inline(always)]
    fn place(&self, index: impl ListKey) -> Option<*mut T> {
        let index = index.place()?;
        // SAFETY: there are `count` elements.
        (index < self.count).then(|| unsafe { self.first.add(index) })
    }

    /// [`get_typed_element`] of the array, which `holder` holds.
    #[inline(always)]
    pub fn get(&self, holder: impl Holder, index: impl ListKey) -> Completion<T::Read> {
        match self.place(index) {
            // SAFETY: the element is there, and any bytes are one.
            Some(place) => Ok(unsafe { place.read_unaligned() }.read()),
            None if self.is_known => Ok(T::missing()),
            None => get_again::<T>(&holder.held(), index.number()),
        }
    }

    /// [`get_typed_word`] of the array, which `holder` holds.
    #[inline(always)]
    pub fn word(&self, holder: impl Holder, index: impl ListKey) -> Completion<i32>
    where
        T: Word,
    {
        match self.place(index) {
            // SAFETY: the element is there, and any bytes are one.
            Some(place) => Ok(unsafe { place.read_unaligned() }.word()),
            None if self.is_known => Ok(0),
            None => word_of(get_again::<T>(&holder.held(), index.number())),
        }
    }

    /// [`put_typed_element`] of the array, which `holder` holds.
    #[inline(always)]
    pub fn put(
        &self,
        holder: impl Holder,
        index: impl ListKey,
        new: impl TypedValue<T>,
    ) -> Completion<()> {
        match self.place(index) {
            Some(place) => {
                // SAFETY: the element is there, and nothing has a reference to it.
                unsafe { place.write_unaligned(new.element()) };
                Ok(())
            }
            None if self.is_known => Ok(()),
            None => put_again::<T>(&holder.held(), index.number(), new),
        }
    }

    /// [`get_numbers_length`] of the array, which `holder` holds.
    #[inline(always)]
    pub fn length(&self, holder: impl Holder) -> Completion<f64> {
        if self.is_known {
            return Ok(length_to_number(self.count));
        }
        length_again(&holder.held(), self.site)
    }

    /// Whether the `length` of the array, which `holder` holds, is more than an integer.
    #[inline(always)]
    pub fn is_longer(&self, holder: impl Holder, index: i64) -> Completion<bool> {
        if self.is_known {
            return Ok(index < self.count.cast_signed() as i64);
        }
        Ok(exact(index) < length_again(&holder.held(), self.site)?)
    }
}

/// Whether a typed array has the language's `length`, which `site` finds then the next time.
#[cold]
#[inline(never)]
fn find_length(value: &Value, object: &Object, site: &'static Site) -> bool {
    object.has_typed_array_length() && get_numbers_length(value, site).is_ok()
}

#[cold]
#[inline(never)]
fn get_again<T: TypedElement>(value: &Value, index: f64) -> Completion<T::Read> {
    get_typed_element::<T>(value, index)
}

#[cold]
#[inline(never)]
fn put_again<T: TypedElement>(
    value: &Value,
    index: f64,
    new: impl TypedValue<T>,
) -> Completion<()> {
    put_typed_element::<T>(value, index, new)
}

#[cold]
#[inline(never)]
fn length_again(value: &Value, site: &'static Site) -> Completion<f64> {
    get_numbers_length(value, site)
}
