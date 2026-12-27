//! Instances of a few plain fields, which are passed and stored by value.
//!
//! The compiler does this for objects, tuples and instances that nothing changes once they are
//! made, and that nothing compares with another. A copy can't be told apart from the instance
//! then, so there is no need for one place on the heap, nor to count what refers to that. The
//! Rust compiler sees where each field comes from, and leaves out those that nothing reads.
//!
//! [`Small`] has the methods of [`Instance`](crate::Instance), and [`NullableSmall`] those of [`Nullable`], so
//! that code which uses them looks the same.

use std::{
    cell::Cell,
    mem::ManuallyDrop,
    ops::Deref,
};

use crate::{
    Completion, Nullable, Throw, Value,
    environment::uninitialized,
    list::{ListElement, wrong_type},
};

/// An instance with the fields `T`.
#[derive(Clone)]
#[repr(transparent)]
pub struct Small<T>(T);

impl<T> Small<T> {
    /// A new instance.
    #[inline]
    pub fn new(fields: T) -> Self {
        Self(fields)
    }
}

impl<T> Deref for Small<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        &self.0
    }
}

/// An instance, `null` or `undefined`.
#[derive(Clone, Default)]
pub enum NullableSmall<T> {
    /// `undefined`.
    #[default]
    Undefined,
    /// `null`.
    Null,
    /// An instance.
    Object(Small<T>),
}

impl<T> NullableSmall<T> {
    /// `undefined`.
    pub const UNDEFINED: Self = Self::Undefined;

    /// `null`.
    pub const NULL: Self = Self::Null;

    /// An instance.
    #[inline]
    pub fn of(instance: Small<T>) -> Self {
        Self::Object(instance)
    }

    /// Whether it is neither `null` nor `undefined`, which is also `ToBoolean`.
    #[inline]
    pub fn is_object(&self) -> bool {
        matches!(self, Self::Object(_))
    }

    /// The instance, if it is one.
    #[inline]
    pub fn object(&self) -> Option<&Small<T>> {
        match self {
            Self::Object(instance) => Some(instance),
            Self::Undefined | Self::Null => None,
        }
    }

    /// The instance itself, if it is one.
    #[inline]
    pub fn into_object(self) -> Option<Small<T>> {
        match self {
            Self::Object(instance) => Some(instance),
            Self::Undefined | Self::Null => None,
        }
    }

    /// Whether it is `null` or `undefined`.
    #[inline]
    pub fn is_nullish(&self) -> bool {
        !self.is_object()
    }

    /// Whether it is `undefined`.
    #[inline]
    pub fn is_undefined(&self) -> bool {
        matches!(self, Self::Undefined)
    }

    /// Whether it is `null`.
    #[inline]
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// [`Nullable::is_loosely_equal`].
    #[inline]
    pub fn is_loosely_equal(&self, other: &Self) -> bool {
        self.is_nullish() && other.is_nullish() || self == other
    }

    /// [`Nullable::reading`].
    #[inline]
    pub fn reading(&self, key: &str) -> Completion<&Small<T>> {
        self.object().ok_or_else(|| self.no_property(key))
    }

    /// The instance in a variable or field that the compiler knows holds one.
    #[inline]
    pub fn known(self) -> Small<T> {
        match self.into_object() {
            Some(instance) => instance,
            None => unreachable!("the compiler proved this to be an instance"),
        }
    }

    /// A reference to that.
    #[inline]
    pub fn known_ref(&self) -> &Small<T> {
        match self.object() {
            Some(instance) => instance,
            None => unreachable!("the compiler proved this to be an instance"),
        }
    }

    /// The value of one that isn't an instance.
    pub fn nullish(&self) -> Value {
        match self {
            Self::Undefined => Value::Undefined,
            Self::Null => Value::Null,
            Self::Object(_) => unreachable!("the compiler keeps instances out of values"),
        }
    }

    /// One that is `null` or `undefined`, as `value` is.
    pub fn from_nullish(value: &Value) -> Self {
        match value {
            Value::Undefined => Self::Undefined,
            Value::Null => Self::Null,
            _ => unreachable!("the compiler proved this to be null or undefined"),
        }
    }

    /// The same for a value that the program declares to be an instance, `null` or `undefined`.
    ///
    /// # Errors
    ///
    /// If it is anything else, as no value holds such an instance.
    pub fn declared(value: &Value) -> Completion<Self> {
        match value {
            Value::Undefined => Ok(Self::Undefined),
            Value::Null => Ok(Self::Null),
            value => Err(wrong_type(value, "class that is compiled to a struct")),
        }
    }

    #[cold]
    fn no_property(&self, key: &str) -> Throw {
        let nullable: Nullable<()> = Nullable::from_nullish(&self.nullish());
        nullable.no_property(key, false)
    }
}

/// `IsStrictlyEqual` with `null` or `undefined`. The compiler compares no two such instances.
impl<T> PartialEq for NullableSmall<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Undefined, Self::Undefined) | (Self::Null, Self::Null) => true,
            (Self::Object(_), Self::Object(_)) => {
                unreachable!("the compiler compares no such instances")
            }
            _ => false,
        }
    }
}

impl<T: Clone + 'static> ListElement for NullableSmall<T> {
    const MISSING: &'static Self = &Self::Undefined;

    /// `sort` puts `undefined` last.
    fn is_same(&self, other: &Self) -> bool {
        self == other
    }
}

/// A top-level variable that holds them.
pub struct SmallVariable<T>(ManuallyDrop<Cell<NullableSmall<T>>>);

impl<T: Clone> SmallVariable<T> {
    /// A variable that isn't initialised yet.
    #[expect(clippy::new_without_default, reason = "`Default` can't be `const`")]
    pub const fn new() -> Self {
        Self(ManuallyDrop::new(Cell::new(NullableSmall::Undefined)))
    }

    #[inline]
    fn peek(&self) -> &NullableSmall<T> {
        // SAFETY: the cell belongs to this thread, and nothing changes it while this is used:
        // copying an instance runs no code of the program, and the compiler knows of `lasting`
        // variables that they don't change.
        unsafe { &*self.0.as_ptr() }
    }

    /// Its value, or `undefined` before it has one.
    #[inline]
    pub fn get(&self) -> NullableSmall<T> {
        self.peek().clone()
    }

    /// `InstanceVariable::known`.
    #[inline]
    pub fn known(&self, name: &str) -> Completion<Small<T>> {
        let instance = self.peek().object().cloned();
        instance.ok_or_else(|| uninitialized(name))
    }

    /// `InstanceVariable::lasting`.
    #[inline]
    pub fn lasting(&self, name: &str) -> Completion<&'static Small<T>> {
        // SAFETY: a thread's variables stay where they are for as long as it runs the program,
        // and nothing changes this one while the reference is used, as the compiler knows.
        let value: &'static NullableSmall<T> = unsafe { &*self.0.as_ptr() };
        value.object().ok_or_else(|| uninitialized(name))
    }

    /// Changes its value.
    #[inline]
    pub fn set(&self, value: NullableSmall<T>) {
        self.0.set(value);
    }
}

/// Declares a module's top-level variables that hold them.
#[macro_export]
macro_rules! small_environment {
    ($($name:ident: $of:ty),* $(,)?) => {
        $(::std::thread_local! {
            pub static $name: $crate::SmallVariable<$of> =
                const { $crate::SmallVariable::new() };
        })*
    };
}
