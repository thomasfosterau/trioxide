//! What Rust types for JavaScript's values have in common.
//!
//! [`Value`] is any value. A type that says more, such as `f64` or a struct for the instances of a
//! class, implements [`JsValue`], and [`JsObject`] too if all its values are objects. Its values
//! needn't exist as a `Value`: an object can be only a Rust struct until something needs an
//! [`Object`], and is that one from then on.
//!
//! What a type doesn't answer itself goes through the `Value` that it converts to, so a new type
//! starts with two methods, or three. Code should be generic over these traits and not use them as
//! `dyn`, so that Rust compiles it for each type and no value needs a table of methods.
//!
//! A type isn't always one class of JavaScript, as subclasses can share a struct. So
//! [`JsValue::from_value`] is no `instanceof`.

use crate::{
    Completion, Hint, JsString, Object, PropertyKey, Value,
    error::{describe, type_error},
    is_strictly_equal,
    operations::{to_boolean, to_number, to_primitive, to_string},
};

/// A type whose values are ECMAScript language values.
pub trait JsValue: Clone {
    /// The same value. An object keeps its identity: this gives the same one each time.
    fn to_value(&self) -> Value;

    /// The value as this type. `source` is the code that it comes from, for the error.
    ///
    /// # Errors
    ///
    /// A `TypeError` if it is of another type.
    fn from_value(value: &Value, source: &str) -> Completion<Self>;

    /// `ToPrimitive`.
    ///
    /// # Errors
    ///
    /// What the program's own methods throw, as with the others.
    #[inline]
    fn to_primitive(&self, hint: Hint) -> Completion {
        to_primitive(&self.to_value(), hint)
    }

    /// `ToNumber`.
    #[inline]
    fn to_number(&self) -> Completion<f64> {
        to_number(&self.to_value())
    }

    /// `ToString`.
    #[inline]
    fn to_js_string(&self) -> Completion<JsString> {
        to_string(&self.to_value())
    }

    /// `ToBoolean`.
    #[inline]
    fn to_boolean(&self) -> bool {
        to_boolean(&self.to_value())
    }

    /// `IsStrictlyEqual`, of two values of this type.
    #[inline]
    fn is_same(&self, other: &Self) -> bool {
        is_strictly_equal(&self.to_value(), &other.to_value())
    }
}

/// A type whose values are all objects.
pub trait JsObject: JsValue {
    /// The object, which the value becomes if it had none yet.
    fn to_object(&self) -> Object;

    /// `Get`. It finds what the program changed too, such as getters and replaced methods.
    ///
    /// # Errors
    ///
    /// What a getter throws.
    #[inline]
    fn get(&self, key: &PropertyKey) -> Completion {
        let object = self.to_object();
        object.get(key, &(&object).into())
    }
}

/// The error for a value that isn't of the type that `source` has.
#[cold]
fn mismatch<T>(value: &Value, source: &str, ty: &str) -> Completion<T> {
    let found = match value {
        Value::Object(_) => "an object".to_owned(),
        value => describe(value),
    };
    Err(type_error(&format!("{source} is {found}, not a {ty}")))
}

impl JsValue for Value {
    #[inline]
    fn to_value(&self) -> Value {
        self.clone()
    }

    #[inline]
    fn from_value(value: &Value, _source: &str) -> Completion<Self> {
        Ok(value.clone())
    }

    #[inline]
    fn to_primitive(&self, hint: Hint) -> Completion {
        to_primitive(self, hint)
    }

    #[inline]
    fn to_number(&self) -> Completion<f64> {
        to_number(self)
    }

    #[inline]
    fn to_js_string(&self) -> Completion<JsString> {
        to_string(self)
    }

    #[inline]
    fn to_boolean(&self) -> bool {
        to_boolean(self)
    }

    #[inline]
    fn is_same(&self, other: &Self) -> bool {
        is_strictly_equal(self, other)
    }
}

impl JsValue for f64 {
    #[inline]
    fn to_value(&self) -> Value {
        Value::number(*self)
    }

    fn from_value(value: &Value, source: &str) -> Completion<Self> {
        match value {
            Value::Number(number) => Ok(number.get()),
            _ => mismatch(value, source, "number"),
        }
    }

    #[inline]
    fn to_number(&self) -> Completion<f64> {
        Ok(*self)
    }
}

impl JsValue for bool {
    #[inline]
    fn to_value(&self) -> Value {
        Value::boolean(*self)
    }

    fn from_value(value: &Value, source: &str) -> Completion<Self> {
        match value {
            Value::Boolean(value) => Ok(value.get()),
            _ => mismatch(value, source, "boolean"),
        }
    }

    #[inline]
    fn to_boolean(&self) -> bool {
        *self
    }
}

impl JsValue for JsString {
    #[inline]
    fn to_value(&self) -> Value {
        Value::String(self.clone())
    }

    fn from_value(value: &Value, source: &str) -> Completion<Self> {
        match value {
            Value::String(text) => Ok(text.clone()),
            _ => mismatch(value, source, "string"),
        }
    }

    #[inline]
    fn to_js_string(&self) -> Completion<JsString> {
        Ok(self.clone())
    }

    #[inline]
    fn is_same(&self, other: &Self) -> bool {
        self == other
    }
}

impl JsValue for Object {
    #[inline]
    fn to_value(&self) -> Value {
        self.into()
    }

    fn from_value(value: &Value, source: &str) -> Completion<Self> {
        match value {
            Value::Object(object) => Ok(object.clone()),
            _ => mismatch(value, source, "object"),
        }
    }

    #[inline]
    fn is_same(&self, other: &Self) -> bool {
        self == other
    }
}

impl JsObject for Object {
    #[inline]
    fn to_object(&self) -> Object {
        self.clone()
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::OnceCell, rc::Rc};

    use super::*;
    use crate::{Attributes, Property, key};

    /// What a class with a Rust struct looks like: an object only once something needs one.
    #[derive(Clone)]
    struct Point(Rc<(f64, OnceCell<Object>)>);

    impl JsValue for Point {
        fn to_value(&self) -> Value {
            self.to_object().into()
        }

        fn from_value(value: &Value, source: &str) -> Completion<Self> {
            mismatch(value, source, "Point")
        }
    }

    impl JsObject for Point {
        fn to_object(&self) -> Object {
            let (x, object) = &*self.0;
            let make = || {
                let object = Object::new();
                object.store(&key!("x"), Property::data((*x).into(), Attributes::ALL));
                object
            };
            object.get_or_init(make).clone()
        }
    }

    #[test]
    fn an_object_keeps_its_identity() {
        let point = Point(Rc::new((2.0, OnceCell::new())));
        assert!(point.0.1.get().is_none());
        assert!(point.to_boolean() && point.is_same(&point.clone()));
        let x = point.get(&key!("x")).ok();
        assert!(x.is_some_and(|x| is_strictly_equal(&x, 2.0)));
        assert!(point.is_same(&point) && point.to_object() == point.to_object());
        let other = Point(Rc::new((2.0, OnceCell::new())));
        assert!(!point.is_same(&other));
    }

    #[test]
    fn values_of_another_type_are_errors() {
        let text = Value::from("5");
        assert!(f64::from_value(&text, "it").is_err());
        assert!(bool::from_value(&text, "it").is_err());
        assert!(Object::from_value(&text, "it").is_err());
        assert!(JsString::from_value(&text, "it").is_ok_and(|it| it.to_number().ok() == Some(5.0)));
    }
}
