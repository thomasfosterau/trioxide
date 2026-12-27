//! What the compiler knows to be a `Date`.
//!
//! A program's types say which values are, so these methods return Rust types, which the compiler
//! then knows too. While nothing changed `Date.prototype`, they neither look for a function nor
//! call one. Anything else that has the type, such as an instance of a class that extends `Date`,
//! has its methods called in the usual way.

use super::{
    Slots,
    date::{self, Fields, fields, iso_string, local_time, time_clip, timezone_offset},
};
use crate::{
    Completion, JsString, Method, Site, Value, error, evaluate_new, list::wrong_type,
    realm::intrinsics,
};

/// A value that the program's types say is a `Date`.
#[derive(Debug, Clone, Copy)]
pub struct Date<'v>(&'v Value);

/// Makes methods that return a part of a time value.
macro_rules! parts {
    ($($name:ident $utc_name:ident $method:literal $utc_method:literal $part:expr;)+) => {$(
        #[doc = concat!("`date.", $method, "()`.")]
        #[inline]
        pub fn $name(self, source: &str) -> Completion<f64> {
            match self.time() {
                Some(time) if time.is_nan() => Ok(time),
                Some(time) => Ok($part(fields(local_time(time)))),
                None => self.number(crate::site!($method), source),
            }
        }

        #[doc = concat!("`date.", $utc_method, "()`.")]
        #[inline]
        pub fn $utc_name(self, source: &str) -> Completion<f64> {
            match self.time() {
                Some(time) if time.is_nan() => Ok(time),
                Some(time) => Ok($part(fields(time))),
                None => self.number(crate::site!($utc_method), source),
            }
        }
    )+};
}

impl<'v> Date<'v> {
    /// `value`, which may turn out to be something else.
    #[inline]
    #[must_use]
    pub const fn of(value: &'v Value) -> Self {
        Self(value)
    }

    /// `new Date(time)`, where `constructor` is what the program finds under that name.
    #[inline]
    pub fn create(constructor: &Value, time: f64) -> Completion {
        if matches!(constructor, Value::Object(it) if intrinsics().date() == *it) {
            return Ok(date::create(time_clip(time)).into());
        }
        evaluate_new(constructor, &[Value::number(time)], "Date")
    }

    /// The time value, if all that the object has is what each `Date` starts with.
    #[inline]
    pub(crate) fn time(self) -> Option<f64> {
        match self.0 {
            Value::Object(object)
                if let Slots::Date(time) = object.slots()
                    && object.has_only_inherited(&intrinsics().date_prototype) =>
            {
                Some(time.get())
            }
            _ => None,
        }
    }

    /// `date.getTime()`.
    #[inline]
    pub fn get_time(self, source: &str) -> Completion<f64> {
        match self.time() {
            Some(time) => Ok(time),
            None => self.number(crate::site!("getTime"), source),
        }
    }

    /// `date.valueOf()`.
    #[inline]
    pub fn value_of(self, source: &str) -> Completion<f64> {
        match self.time() {
            Some(time) => Ok(time),
            None => self.number(crate::site!("valueOf"), source),
        }
    }

    /// `date.getTimezoneOffset()`.
    #[inline]
    pub fn get_timezone_offset(self, source: &str) -> Completion<f64> {
        match self.time() {
            Some(time) => Ok(timezone_offset(time)),
            None => self.number(crate::site!("getTimezoneOffset"), source),
        }
    }

    parts! {
        get_date get_utc_date "getDate" "getUTCDate" |it: Fields| it.day;
        get_day get_utc_day "getDay" "getUTCDay" |it: Fields| small(it.weekday);
        get_full_year get_utc_full_year "getFullYear" "getUTCFullYear" |it: Fields| it.year;
        get_hours get_utc_hours "getHours" "getUTCHours" |it: Fields| it.hour;
        get_milliseconds get_utc_milliseconds "getMilliseconds" "getUTCMilliseconds"
            |it: Fields| it.millisecond;
        get_minutes get_utc_minutes "getMinutes" "getUTCMinutes" |it: Fields| it.minute;
        get_month get_utc_month "getMonth" "getUTCMonth" |it: Fields| small(it.month);
        get_seconds get_utc_seconds "getSeconds" "getUTCSeconds" |it: Fields| it.second;
    }

    /// `date.toISOString()`.
    pub fn to_iso_string(self, source: &str) -> Completion<JsString> {
        if let Some(time) = self.time() {
            return iso_string(time).ok_or_else(|| error::range_error("Invalid time value"));
        }
        match self.call(crate::site!("toISOString"), source)? {
            Value::String(text) => Ok(text),
            value => Err(wrong_type(&value, "string")),
        }
    }

    /// Calls the method that `site` finds, which returns a Number.
    #[cold]
    fn number(self, site: &'static Site, source: &str) -> Completion<f64> {
        match self.call(site, source)? {
            Value::Number(number) => Ok(number.get()),
            value => Err(wrong_type(&value, "number")),
        }
    }

    fn call(self, site: &'static Site, source: &str) -> Completion {
        Method::member(self.0, site)?.call(&[], source)
    }
}

/// A month or a day of the week.
#[expect(clippy::cast_precision_loss, reason = "small integers")]
fn small(number: usize) -> f64 {
    number as f64
}
