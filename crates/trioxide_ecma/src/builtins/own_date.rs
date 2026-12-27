//! `Date` as a Rust type.

use std::{cell::OnceCell, rc::Rc};

use super::{
    date::{self, time_clip},
    known_date::Dated,
};
use crate::{
    Completion, JsString, JsValue, Operand, PropertyKey, Value,
    copy::{Copied, Copies},
    evaluate_new,
    face::Fit,
    json::{JsonWriter, ToJson},
    realm::intrinsics,
};

/// What the program's types say is a `Date`, `null` or `undefined`.
///
/// One that typed code made is only a time until something needs an object. It is that object from
/// then on, which also has the time.
#[derive(Debug)]
pub enum OwnDate {
    /// Made by typed code.
    Made(Rc<Made>),
    /// What came from elsewhere, which may turn out to be something else.
    Value(Value),
}

/// A `Date` that typed code made.
#[derive(Debug)]
pub struct Made {
    time: f64,
    object: OnceCell<Value>,
}

/// As for [`Value`]: counts a reference, and copies all of it as it is.
impl Clone for OwnDate {
    #[inline]
    fn clone(&self) -> Self {
        match self {
            Self::Made(made) => std::mem::forget(Rc::clone(made)),
            Self::Value(value) => std::mem::forget(value.clone()),
        }
        // SAFETY: the copy owns the reference that was counted above and not given back.
        unsafe { std::ptr::read(self) }
    }
}

impl OwnDate {
    /// `undefined`.
    pub const UNDEFINED: Self = Self::Value(Value::Undefined);

    /// `new Date(time)`, where `constructor` is what the program finds under that name.
    #[inline]
    pub fn create(constructor: &Value, time: f64) -> Completion<Self> {
        if matches!(constructor, Value::Object(it) if intrinsics().date() == *it) {
            return Ok(Self::new(time));
        }
        evaluate_new(constructor, &[Value::number(time)], "Date").map(Self::Value)
    }

    /// `new Date(time)`.
    #[inline]
    #[must_use]
    pub fn new(time: f64) -> Self {
        Self::Made(Rc::new(Made {
            time: time_clip(time),
            object: OnceCell::new(),
        }))
    }

    /// The value, if that exists already.
    fn known(&self) -> Option<&Value> {
        match self {
            Self::Made(made) => made.object.get(),
            Self::Value(value) => Some(value),
        }
    }
}

/// `===`.
impl PartialEq for OwnDate {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Made(one), Self::Made(other)) if Rc::ptr_eq(one, other) => true,
            _ => match (self.known(), other.known()) {
                (Some(one), Some(other)) => crate::is_strictly_equal(one, other),
                // Nothing else can be an object that doesn't exist yet.
                _ => false,
            },
        }
    }
}

impl Default for OwnDate {
    fn default() -> Self {
        Self::UNDEFINED
    }
}

impl From<Value> for OwnDate {
    #[inline]
    fn from(value: Value) -> Self {
        Self::Value(value)
    }
}

impl Fit for OwnDate {
    fn fit(value: &Value) -> Option<Self> {
        Some(Self::Value(value.clone()))
    }
}

impl Dated for OwnDate {
    #[inline]
    fn time(&self) -> Option<f64> {
        if let Self::Made(made) = self
            && made.object.get().is_none()
            && intrinsics().date_prototype.is_as_set_up()
        {
            return Some(made.time);
        }
        self.time_of_object()
    }
}

impl OwnDate {
    /// The time value of one that is an object. Its own function keeps the usual case small.
    #[inline(never)]
    fn time_of_object(&self) -> Option<f64> {
        self.known()?.time()
    }
}

impl JsValue for OwnDate {
    #[inline]
    fn to_value(&self) -> Value {
        match self {
            Self::Made(made) => {
                let make = || date::create(made.time).into();
                made.object.get_or_init(make).clone()
            }
            Self::Value(value) => value.clone(),
        }
    }

    #[inline]
    fn from_value(value: &Value, _source: &str) -> Completion<Self> {
        Ok(Self::Value(value.clone()))
    }

    #[inline]
    fn to_number(&self) -> Completion<f64> {
        match self.time() {
            Some(time) => Ok(time),
            None => crate::to_number(&self.to_value()),
        }
    }

    #[inline]
    fn to_boolean(&self) -> bool {
        match self {
            Self::Made(_) => true,
            Self::Value(value) => crate::to_boolean(value),
        }
    }
}

impl Operand for &OwnDate {
    #[inline]
    fn ordered(self) -> Option<f64> {
        self.time()
    }

    #[inline]
    fn with<T>(self, read: impl FnOnce(&Value) -> T) -> T {
        match self {
            OwnDate::Value(value) => read(value),
            OwnDate::Made(_) => read(&self.to_value()),
        }
    }

    #[inline]
    fn equals(self, other: &Value) -> bool {
        match self {
            OwnDate::Made(_) if !matches!(other, Value::Object(_)) => false,
            _ => self.with(|it| it.equals(other)),
        }
    }

    fn to_key(self) -> Completion<PropertyKey> {
        self.with(|it| it.to_key())
    }
}

/// What `console` prints.
impl Copied for OwnDate {
    fn copied(&self, _: &mut Copies) -> Value {
        self.to_value()
    }
}

impl ToJson for OwnDate {
    fn is_omitted(&self) -> bool {
        matches!(self, Self::Value(Value::Undefined))
    }

    fn write(&self, key: &dyn Fn() -> JsString, out: &mut JsonWriter) -> Completion<()> {
        self.with(|it| it.write(key, out))
    }
}
