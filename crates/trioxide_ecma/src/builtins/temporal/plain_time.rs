//! `Temporal.PlainTime` (§4).

use temporal_rs::{
    PlainMonthDay, PlainTime, PlainYearMonth,
    options::{Overflow, ToStringRoundingOptions},
};

use super::{
    TemporalSlots, check, construct, create, define_class, duration::to_duration, fields::Fields,
    locale, options, ordering, partial_argument, slots, string, this, time_getters,
};
use crate::{Completion, Object, Value};

/// `ToTemporalTime`.
pub fn to_time(item: &Value, options: &Value) -> Completion<PlainTime> {
    if item.as_object().is_none() {
        let text = string(item, "Time")?;
        let time = check(parse(&text))?;
        options::overflow(options)?;
        return Ok(time);
    }
    let own = match slots(item) {
        Some(TemporalSlots::PlainTime(it)) => Some(*it),
        Some(TemporalSlots::PlainDateTime(it)) => Some(it.to_plain_time()),
        Some(TemporalSlots::ZonedDateTime(it)) => Some(it.to_plain_time()),
        _ => None,
    };
    if let Some(own) = own {
        options::overflow(options)?;
        return Ok(own);
    }
    let fields = Fields::read_time(item)?;
    let overflow = options::overflow(options)?;
    check(PlainTime::from_partial(
        fields.time(overflow)?,
        Some(overflow),
    ))
}

/// `temporal_rs` rejects a time without `T` if a month and a day, or a year and a month, are at its
/// start. ECMA-262 does only if they are all of it.
fn parse(text: &str) -> temporal_rs::TemporalResult<PlainTime> {
    PlainTime::from_utf8(text.as_bytes()).or_else(|error| {
        let start = text.split('[').next().unwrap_or_default().as_bytes();
        let is_ambiguous =
            PlainMonthDay::from_utf8(start).is_ok() || PlainYearMonth::from_utf8(start).is_ok();
        if is_ambiguous || !start.first().is_some_and(u8::is_ascii_digit) {
            return Err(error);
        }
        PlainTime::from_utf8(format!("T{text}").as_bytes())
    })
}

/// The time as `toJSON` has it.
pub fn text(time: &PlainTime) -> String {
    time.to_ixdtf_string(ToStringRoundingOptions::default())
        .unwrap_or_default()
}

pub(super) fn set_up(temporal: &Object) {
    let (constructor, prototype) = define_class::<PlainTime>(temporal, 0, |call| {
        construct(call, |call| {
            let mut parts = [0.0; 6];
            for (index, part) in parts.iter_mut().enumerate() {
                let value = call.borrowed(index);
                if !value.is_undefined() {
                    *part = super::to_integer_with_truncation(value)?;
                }
            }
            check(PlainTime::new_with_overflow(
                super::part(parts[0])?,
                super::part(parts[1])?,
                super::part(parts[2])?,
                super::part(parts[3])?,
                super::part(parts[4])?,
                super::part(parts[5])?,
                Overflow::Reject,
            ))
        })
    });
    constructor.methods(&[
        ("from", 1, |call| {
            create(to_time(call.borrowed(0), call.borrowed(1))?)
        }),
        ("compare", 2, |call| {
            let one = to_time(call.borrowed(0), &Value::Undefined)?;
            let two = to_time(call.borrowed(1), &Value::Undefined)?;
            ordering(one.cmp(&two))
        }),
    ]);
    time_getters!(prototype, PlainTime);
    prototype.methods(&[
        ("add", 1, |call| {
            let own = this::<PlainTime>(call, "add")?;
            create(check(own.add(&to_duration(call.borrowed(0))?))?)
        }),
        ("subtract", 1, |call| {
            let own = this::<PlainTime>(call, "subtract")?;
            create(check(own.subtract(&to_duration(call.borrowed(0))?))?)
        }),
        ("with", 1, |call| {
            let own = this::<PlainTime>(call, "with")?;
            let fields = Fields::read_time(partial_argument(call)?)?;
            let overflow = options::overflow(call.borrowed(1))?;
            create(check(own.with(fields.time(overflow)?, Some(overflow)))?)
        }),
        ("until", 1, |call| {
            let own = this::<PlainTime>(call, "until")?;
            let other = to_time(call.borrowed(0), &Value::Undefined)?;
            let settings = options::difference_settings(call.borrowed(1))?;
            create(check(own.until(&other, settings))?)
        }),
        ("since", 1, |call| {
            let own = this::<PlainTime>(call, "since")?;
            let other = to_time(call.borrowed(0), &Value::Undefined)?;
            let settings = options::difference_settings(call.borrowed(1))?;
            create(check(own.since(&other, settings))?)
        }),
        ("round", 1, |call| {
            let own = this::<PlainTime>(call, "round")?;
            create(check(
                own.round(options::rounding_options(call.borrowed(0))?),
            )?)
        }),
        ("equals", 1, |call| {
            let own = this::<PlainTime>(call, "equals")?;
            let other = to_time(call.borrowed(0), &Value::Undefined)?;
            Ok((*own == other).into())
        }),
        ("toString", 0, |call| {
            let own = this::<PlainTime>(call, "toString")?;
            let options = options::options_object(call.borrowed(0))?;
            let options = options::text_options(options)?;
            Ok(check(own.to_ixdtf_string(options))?.into())
        }),
        ("toLocaleString", 0, |call| {
            locale::plain_time(this(call, "toLocaleString")?, call)
        }),
        ("toJSON", 0, |call| {
            Ok(text(this::<PlainTime>(call, "toJSON")?).into())
        }),
    ]);
}
