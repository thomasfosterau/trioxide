//! Unions such as `string | Element`: a primitive value or an instance.

use crate::{
    Completion, Throw, Value,
    copy::{Copied, Copies, CopyStruct},
    face::Standing,
    heap::Header,
    instance::{Cyclic, Instance, Links, Nests, Nullable},
    json::{JsonWriter, ToJson, ToJsonStruct},
    list::{
        ListElement, OptionalBoolean, OptionalNumber, OptionalString, found_instead, wrong_type,
    },
    object::Object,
    operations::{disproved, is_strictly_equal, to_boolean, to_string},
    string::JsString,
    value::{Boolean, Number},
};

/// What a union of a struct and types of primitive values can be.
///
/// Like a [`Value`] it is two registers.
pub enum Mixed<T> {
    /// `undefined`.
    Undefined,
    /// `null`.
    Null,
    /// A Boolean.
    Boolean(Boolean),
    /// A Number.
    Number(Number),
    /// A String.
    Text(JsString),
    /// An instance.
    Object(Instance<T>),
}

impl<T> Mixed<T> {
    /// Whether it is an instance.
    #[inline]
    pub fn is_object(&self) -> bool {
        matches!(self, Self::Object(_))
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

    /// Whether it is `null` or `undefined`.
    #[inline]
    pub fn is_nullish(&self) -> bool {
        matches!(self, Self::Undefined | Self::Null)
    }

    /// Whether it is a String.
    #[inline]
    pub fn is_text(&self) -> bool {
        matches!(self, Self::Text(_))
    }

    /// Whether it is a Number.
    #[inline]
    pub fn is_number(&self) -> bool {
        matches!(self, Self::Number(_))
    }

    /// Whether it is a Boolean.
    #[inline]
    pub fn is_boolean(&self) -> bool {
        matches!(self, Self::Boolean(_))
    }

    /// `ToBoolean`.
    #[inline]
    pub fn is_true(&self) -> bool {
        match self {
            Self::Object(_) => true,
            Self::Undefined | Self::Null => false,
            Self::Boolean(value) => value.get(),
            _ => to_boolean(&self.value()),
        }
    }

    /// `IsLooselyEqual`, where one of both is `null` or `undefined`.
    #[inline]
    pub fn is_equally_nullish(&self, other: &Self) -> bool {
        self.is_nullish() && other.is_nullish()
    }

    /// `IsStrictlyEqual` with a Number.
    #[inline]
    #[expect(clippy::float_cmp, reason = "the specification compares exactly")]
    pub fn is_same_number(&self, other: f64) -> bool {
        matches!(self, Self::Number(number) if number.get() == other)
    }

    /// The same with a Boolean.
    #[inline]
    pub fn is_same_boolean(&self, other: bool) -> bool {
        matches!(self, Self::Boolean(value) if value.get() == other)
    }

    /// The same with a String.
    #[inline]
    pub fn is_same_text(&self, other: &JsString) -> bool {
        matches!(self, Self::Text(text) if text == other)
    }

    /// `typeof` of it, where instances are objects that nothing can call.
    #[inline]
    pub fn type_of(&self) -> &'static str {
        match self {
            Self::Undefined => "undefined",
            Self::Boolean(_) => "boolean",
            Self::Number(_) => "number",
            Self::Text(_) => "string",
            Self::Null | Self::Object(_) => "object",
        }
    }

    /// The instance, if it is one.
    #[inline]
    pub fn object(&self) -> Option<&Instance<T>> {
        match self {
            Self::Object(instance) => Some(instance),
            _ => None,
        }
    }

    /// The instance, where the program found out that it is one.
    #[inline]
    pub fn known_ref(&self) -> &Instance<T> {
        match self {
            Self::Object(instance) => instance,
            _ => disproved(),
        }
    }

    /// The instance, `null` or `undefined`, where the program found out that it is one of those.
    #[inline]
    pub fn nullable(&self) -> &Nullable<T> {
        match self {
            Self::Object(instance) => instance.as_nullable(),
            Self::Undefined => const { &Nullable::UNDEFINED },
            Self::Null => const { &Nullable::NULL },
            _ => disproved(),
        }
    }

    /// The instance that the program declares it to be.
    ///
    /// # Errors
    ///
    /// If it is anything else, as for the methods below.
    #[inline]
    pub fn declared(&self) -> Completion<&Instance<T>> {
        match self {
            Self::Object(instance) => Ok(instance),
            _ => Err(self.undeclared("object")),
        }
    }

    /// The instance, `null` or `undefined`, as the program declares.
    #[inline]
    pub fn declared_nullable(&self) -> Completion<&Nullable<T>> {
        match self {
            Self::Object(_) | Self::Undefined | Self::Null => Ok(self.nullable()),
            _ => Err(self.undeclared("object")),
        }
    }

    /// The Number or `undefined`, as the program declares.
    #[inline]
    pub fn declared_number(&self) -> Completion<OptionalNumber> {
        match self {
            Self::Undefined => Ok(OptionalNumber::UNDEFINED),
            Self::Number(number) => Ok(number.get().into()),
            _ => Err(self.undeclared("number")),
        }
    }

    /// The Boolean or `undefined`, as the program declares.
    #[inline]
    pub fn declared_boolean(&self) -> Completion<OptionalBoolean> {
        match self {
            Self::Undefined => Ok(OptionalBoolean::Undefined),
            Self::Boolean(value) => Ok(value.get().into()),
            _ => Err(self.undeclared("boolean")),
        }
    }

    /// The String or `undefined`, as the program declares.
    #[inline]
    pub fn declared_text(&self) -> Completion<OptionalString> {
        match self {
            Self::Undefined => Ok(OptionalString::UNDEFINED),
            Self::Text(text) => Ok(text.clone().into()),
            _ => Err(self.undeclared("string")),
        }
    }

    #[cold]
    fn undeclared(&self, ty: &str) -> Throw {
        match self {
            Self::Object(_) => found_instead("an object", ty),
            _ => wrong_type(&self.value(), ty),
        }
    }

    /// The String, where the program found out that it is one.
    #[inline]
    pub fn known_text(&self) -> &JsString {
        match self {
            Self::Text(text) => text,
            _ => disproved(),
        }
    }

    /// The Number, where the program found out that it is one.
    #[inline]
    pub fn known_number(&self) -> f64 {
        match self {
            Self::Number(number) => number.get(),
            _ => disproved(),
        }
    }

    /// The Boolean, where the program found out that it is one.
    #[inline]
    pub fn known_boolean(&self) -> bool {
        match self {
            Self::Boolean(value) => value.get(),
            _ => disproved(),
        }
    }

    /// The same in a union with other instances, where the compiler proved that it is none.
    #[inline]
    #[must_use]
    pub fn recast<U>(self) -> Mixed<U> {
        match self {
            Self::Undefined => Mixed::Undefined,
            Self::Null => Mixed::Null,
            Self::Boolean(value) => Mixed::Boolean(value),
            Self::Number(number) => Mixed::Number(number),
            Self::Text(text) => Mixed::Text(text),
            Self::Object(_) => disproved(),
        }
    }

    /// The value, where the program found out that it isn't an instance.
    #[inline]
    pub fn value(&self) -> Value {
        match self {
            Self::Undefined => Value::Undefined,
            Self::Null => Value::Null,
            Self::Boolean(value) => Value::Boolean(*value),
            Self::Number(number) => Value::Number(*number),
            Self::Text(text) => Value::String(text.clone()),
            Self::Object(_) => disproved(),
        }
    }
}

impl<T> Default for Mixed<T> {
    #[inline]
    fn default() -> Self {
        Self::Undefined
    }
}

/// Counts a reference, if it has one, and copies the rest as it is, like that of [`Value`].
impl<T> Clone for Mixed<T> {
    #[inline]
    fn clone(&self) -> Self {
        match self {
            Self::Undefined | Self::Null | Self::Boolean(_) | Self::Number(_) => {}
            Self::Text(text) => {
                let copy = text.clone();
                if !copy.is_same(text) {
                    // It was only there for a while, so the copy is another string.
                    return Self::Text(copy);
                }
                std::mem::forget(copy);
            }
            Self::Object(instance) => std::mem::forget(instance.clone()),
        }
        // SAFETY: the copy owns the reference that was counted above and not given back.
        unsafe { std::ptr::read(self) }
    }
}

/// `IsStrictlyEqual`.
impl<T> PartialEq for Mixed<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Object(one), Self::Object(other)) => one == other,
            (Self::Object(_), _) | (_, Self::Object(_)) => false,
            (Self::Text(one), Self::Text(other)) => one == other,
            _ => is_strictly_equal(&self.value(), &other.value()),
        }
    }
}

impl<T> From<f64> for Mixed<T> {
    #[inline]
    fn from(value: f64) -> Self {
        Self::Number(Number::new(value))
    }
}

impl<T> From<bool> for Mixed<T> {
    #[inline]
    fn from(value: bool) -> Self {
        Self::Boolean(if value { Boolean::True } else { Boolean::False })
    }
}

impl<T> From<JsString> for Mixed<T> {
    #[inline]
    fn from(text: JsString) -> Self {
        Self::Text(text)
    }
}

impl<T> From<Instance<T>> for Mixed<T> {
    #[inline]
    fn from(instance: Instance<T>) -> Self {
        Self::Object(instance)
    }
}

impl<T> From<Nullable<T>> for Mixed<T> {
    #[inline]
    fn from(value: Nullable<T>) -> Self {
        if value.is_null() {
            return Self::Null;
        }
        value.into_object().map_or(Self::Undefined, Self::Object)
    }
}

/// A value that isn't an object, a Symbol or a `BigInt`, which the compiler proved.
impl<T> From<Value> for Mixed<T> {
    #[inline]
    fn from(value: Value) -> Self {
        match value {
            Value::Undefined => Self::Undefined,
            Value::Null => Self::Null,
            Value::Boolean(value) => Self::Boolean(value),
            Value::Number(number) => Self::Number(number),
            Value::String(text) => Self::Text(text),
            _ => disproved(),
        }
    }
}

impl<T> From<OptionalNumber> for Mixed<T> {
    #[inline]
    fn from(value: OptionalNumber) -> Self {
        value.value().into()
    }
}

impl<T> From<OptionalBoolean> for Mixed<T> {
    #[inline]
    fn from(value: OptionalBoolean) -> Self {
        value.value().into()
    }
}

impl<T> From<OptionalString> for Mixed<T> {
    #[inline]
    fn from(value: OptionalString) -> Self {
        value.value().into()
    }
}

impl<T: 'static> Nests for Mixed<T> {
    #[inline]
    fn free_later(self) {
        if let Self::Object(instance) = self {
            Nests::free_later(instance);
        }
    }
}

impl<T: 'static> ListElement for Mixed<T> {
    const MISSING: &'static Self = &Self::Undefined;

    fn free_later(self) {
        Nests::free_later(self);
    }

    fn is_same(&self, other: &Self) -> bool {
        self == other
    }

    fn text(&self) -> Completion<JsString> {
        to_string(&self.value())
    }

    fn is_nullish(&self) -> bool {
        self.is_nullish()
    }

    fn is_nan(&self) -> bool {
        matches!(self, Self::Number(number) if number.get().is_nan())
    }
}

impl<T: CopyStruct> Copied for Mixed<T> {
    fn copied(&self, copies: &mut Copies) -> Value {
        match self {
            Self::Object(instance) => instance.copied(copies),
            _ => self.value(),
        }
    }
}

impl<T: ToJsonStruct> ToJson for Mixed<T> {
    fn is_omitted(&self) -> bool {
        self.is_undefined()
    }

    fn write(&self, key: &dyn Fn() -> JsString, out: &mut JsonWriter) -> Completion<()> {
        match self {
            Self::Object(instance) => T::write_converted(instance, out),
            _ => self.value().write(key, out),
        }
    }
}

/// Stands for the instances in a union that has none, like `number | null`.
#[derive(Debug, Clone, Copy)]
pub enum Primitives {}

impl Cyclic for Primitives {
    fn header(&self) -> &Header {
        match *self {}
    }

    fn trace(&self, _links: &mut Links<'_, '_>) {
        match *self {}
    }
}

impl Standing for Primitives {
    fn object(_this: &Instance<Self>) -> Object {
        disproved()
    }

    fn behind(_value: &Value) -> Option<Instance<Self>> {
        None
    }
}

impl CopyStruct for Primitives {
    fn fill(&self, _object: &Object, _copies: &mut Copies) {
        match *self {}
    }
}

impl ToJsonStruct for Primitives {
    fn write_instance(&self, _out: &mut JsonWriter) -> Completion<()> {
        match *self {}
    }
}

/// [`crate::List::is_newer`] for a list of unions that can be part of a cycle.
#[inline]
pub fn is_newer_mixed<L: Cyclic, T: Cyclic>(list: &L, value: &Mixed<T>) -> bool {
    matches!(value, Mixed::Object(value)
        if list.header().is_older_than_node(value.header()))
}

#[cfg(test)]
mod tests {
    use super::Mixed;

    #[test]
    fn is_two_registers() {
        assert_eq!(size_of::<Mixed<u8>>(), 16);
    }
}
