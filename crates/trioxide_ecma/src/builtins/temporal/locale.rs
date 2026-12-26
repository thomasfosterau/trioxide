//! `toLocaleString` of `Temporal`'s classes, one function for each. A program that is built
//! without `Intl` gets the text of `toString`, which ECMA-262 allows.

use temporal_rs::{
    Duration, Instant, PlainDate, PlainDateTime, PlainMonthDay, PlainTime, PlainYearMonth,
    ZonedDateTime,
};

#[cfg(feature = "intl-dates")]
use crate::builtins::intl::{
    DateFields as Fields, duration_to_locale_string, temporal_to_locale_string,
    zoned_to_locale_string,
};
use crate::{Call, Completion};

#[cfg(not(feature = "intl-dates"))]
enum Fields {
    Date,
    Time,
    Any,
}

#[cfg(feature = "intl-dates")]
fn format(call: &Call<'_>, fields: Fields, _: impl FnOnce() -> String) -> Completion {
    temporal_to_locale_string(call, fields)
}

#[cfg(not(feature = "intl-dates"))]
#[expect(clippy::unnecessary_wraps, reason = "reading `Intl` options can throw")]
fn format(_: &Call<'_>, _: Fields, text: impl FnOnce() -> String) -> Completion {
    Ok(text().into())
}

#[cfg(feature = "intl-dates")]
pub fn duration(_: &Duration, call: &Call<'_>) -> Completion {
    duration_to_locale_string(call)
}

#[cfg(not(feature = "intl-dates"))]
pub fn duration(own: &Duration, call: &Call<'_>) -> Completion {
    format(call, Fields::Any, || own.to_string())
}

pub fn instant(own: &Instant, call: &Call<'_>) -> Completion {
    format(call, Fields::Any, || super::instant::text(own))
}

pub fn plain_date(own: &PlainDate, call: &Call<'_>) -> Completion {
    format(call, Fields::Date, || own.to_string())
}

pub fn plain_date_time(own: &PlainDateTime, call: &Call<'_>) -> Completion {
    format(call, Fields::Any, || own.to_string())
}

pub fn plain_month_day(own: &PlainMonthDay, call: &Call<'_>) -> Completion {
    format(call, Fields::Date, || own.to_string())
}

pub fn plain_time(own: &PlainTime, call: &Call<'_>) -> Completion {
    format(call, Fields::Time, || super::plain_time::text(own))
}

pub fn plain_year_month(own: &PlainYearMonth, call: &Call<'_>) -> Completion {
    format(call, Fields::Date, || own.to_string())
}

#[cfg(feature = "intl-dates")]
pub fn zoned_date_time(own: &ZonedDateTime, call: &Call<'_>) -> Completion {
    zoned_to_locale_string(call, own, &super::zoned_date_time::time_zone_id(own)?)
}

#[cfg(not(feature = "intl-dates"))]
pub fn zoned_date_time(own: &ZonedDateTime, call: &Call<'_>) -> Completion {
    format(call, Fields::Any, || super::zoned_date_time::text(own))
}
