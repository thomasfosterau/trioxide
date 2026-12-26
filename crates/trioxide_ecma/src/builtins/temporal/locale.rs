//! `toLocaleString` of `Temporal`'s classes, one function for each. They don't format for a locale
//! yet, which ECMA-262 allows: the text is that of `toString`.

#![expect(clippy::unnecessary_wraps, reason = "reading `Intl` options can throw")]

use temporal_rs::{
    Duration, Instant, PlainDate, PlainDateTime, PlainMonthDay, PlainTime, PlainYearMonth,
    ZonedDateTime,
};

use super::{instant, plain_time, zoned_date_time};
use crate::{Call, Completion};

pub fn duration(own: &Duration, _: &Call<'_>) -> Completion {
    Ok(own.to_string().into())
}

pub fn instant(own: &Instant, _: &Call<'_>) -> Completion {
    Ok(instant::text(own).into())
}

pub fn plain_date(own: &PlainDate, _: &Call<'_>) -> Completion {
    Ok(own.to_string().into())
}

pub fn plain_date_time(own: &PlainDateTime, _: &Call<'_>) -> Completion {
    Ok(own.to_string().into())
}

pub fn plain_month_day(own: &PlainMonthDay, _: &Call<'_>) -> Completion {
    Ok(own.to_string().into())
}

pub fn plain_time(own: &PlainTime, _: &Call<'_>) -> Completion {
    Ok(plain_time::text(own).into())
}

pub fn plain_year_month(own: &PlainYearMonth, _: &Call<'_>) -> Completion {
    Ok(own.to_string().into())
}

pub fn zoned_date_time(own: &ZonedDateTime, _: &Call<'_>) -> Completion {
    Ok(zoned_date_time::text(own).into())
}
