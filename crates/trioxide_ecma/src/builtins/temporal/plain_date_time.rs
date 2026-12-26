//! `Temporal.PlainDateTime` (§5).

use temporal_rs::{
    PlainDateTime, PlainTime,
    fields::CalendarFields,
    options::{DifferenceSettings, DisplayCalendar, Overflow, ToStringRoundingOptions},
    parsed_intermediates::ParsedDateTime,
    partial::PartialDateTime,
};

use super::{
    TemporalSlots, calendar_argument, calendar_of, check, construct, create, date_getters,
    define_class,
    duration::to_duration,
    fields::{Fields, Names},
    locale, options, ordering, part, partial_argument,
    plain_time::to_time,
    provider, same_calendar, slots, string_with_calendar, this, time_getters, to_calendar,
    to_integer_with_truncation, to_time_zone,
};
use crate::{Completion, Object, Value};

/// `ToTemporalDateTime`.
pub fn to_date_time(item: &Value, options: &Value) -> Completion<PlainDateTime> {
    if item.as_object().is_none() {
        let text = string_with_calendar(item, "Date and time")?;
        let parsed = check(ParsedDateTime::from_utf8(text.as_bytes()))?;
        options::overflow(options)?;
        return check(PlainDateTime::from_parsed(parsed));
    }
    let own = match slots(item) {
        Some(TemporalSlots::PlainDateTime(it)) => Some(Ok(it.clone())),
        Some(TemporalSlots::ZonedDateTime(it)) => Some(Ok(it.to_plain_date_time())),
        Some(TemporalSlots::PlainDate(it)) => Some(it.to_plain_date_time(None)),
        _ => None,
    };
    if let Some(own) = own {
        options::overflow(options)?;
        return check(own);
    }
    let calendar = calendar_of(item)?;
    let fields = Fields::read(&calendar, item, Names::DATE_TIME, Some(&[]))?;
    let overflow = options::overflow(options)?;
    let partial = PartialDateTime {
        fields: date_time_fields(&fields, fields.whole(true)?, overflow)?,
        calendar,
    };
    check(PlainDateTime::from_partial(partial, Some(overflow)))
}

fn date_time_fields(
    fields: &Fields,
    calendar_fields: CalendarFields,
    overflow: Overflow,
) -> Completion<temporal_rs::fields::DateTimeFields> {
    Ok(temporal_rs::fields::DateTimeFields {
        calendar_fields,
        time: fields.time(overflow)?,
    })
}

/// `ToTimeRecordOrMidnight`.
pub fn optional_time(value: &Value) -> Completion<Option<PlainTime>> {
    match value {
        Value::Undefined => Ok(None),
        value => to_time(value, &Value::Undefined).map(Some),
    }
}

fn difference(
    own: &PlainDateTime,
    other: &PlainDateTime,
    options: &Value,
) -> Completion<DifferenceSettings> {
    same_calendar(own.calendar(), other.calendar())?;
    options::difference_settings(options)
}

pub(super) fn set_up(temporal: &Object) {
    let (constructor, prototype) = define_class::<PlainDateTime>(temporal, 3, |call| {
        construct(call, |call| {
            let mut parts = [0.0; 9];
            for (index, part) in parts.iter_mut().enumerate() {
                let value = call.borrowed(index);
                if index < 3 || !value.is_undefined() {
                    *part = to_integer_with_truncation(value)?;
                }
            }
            let calendar = calendar_argument(call.borrowed(9))?;
            check(PlainDateTime::new_with_overflow(
                part(parts[0])?,
                part(parts[1])?,
                part(parts[2])?,
                part(parts[3])?,
                part(parts[4])?,
                part(parts[5])?,
                part(parts[6])?,
                part(parts[7])?,
                part(parts[8])?,
                calendar,
                Overflow::Reject,
            ))
        })
    });
    constructor.methods(&[
        ("from", 1, |call| {
            create(to_date_time(call.borrowed(0), call.borrowed(1))?)
        }),
        ("compare", 2, |call| {
            let one = to_date_time(call.borrowed(0), &Value::Undefined)?;
            let two = to_date_time(call.borrowed(1), &Value::Undefined)?;
            ordering(one.compare_iso(&two))
        }),
    ]);
    date_getters!(prototype, PlainDateTime);
    time_getters!(prototype, PlainDateTime);
    prototype.methods(&[
        ("with", 1, |call| {
            let own = this::<PlainDateTime>(call, "with")?;
            let item = partial_argument(call)?;
            let fields = Fields::read(own.calendar(), item, Names::DATE_TIME, None)?;
            let overflow = options::overflow(call.borrowed(1))?;
            let fields = date_time_fields(&fields, fields.calendar(), overflow)?;
            create(check(own.with(fields, Some(overflow)))?)
        }),
        ("withPlainTime", 0, |call| {
            let own = this::<PlainDateTime>(call, "withPlainTime")?;
            create(check(own.with_time(optional_time(call.borrowed(0))?))?)
        }),
        ("withCalendar", 1, |call| {
            let own = this::<PlainDateTime>(call, "withCalendar")?;
            create(own.with_calendar(to_calendar(call.borrowed(0))?))
        }),
        ("add", 1, |call| {
            let own = this::<PlainDateTime>(call, "add")?;
            let duration = to_duration(call.borrowed(0))?;
            let overflow = options::overflow(call.borrowed(1))?;
            create(check(own.add(&duration, Some(overflow)))?)
        }),
        ("subtract", 1, |call| {
            let own = this::<PlainDateTime>(call, "subtract")?;
            let duration = to_duration(call.borrowed(0))?;
            let overflow = options::overflow(call.borrowed(1))?;
            create(check(own.subtract(&duration, Some(overflow)))?)
        }),
        ("until", 1, |call| {
            let own = this::<PlainDateTime>(call, "until")?;
            let other = to_date_time(call.borrowed(0), &Value::Undefined)?;
            let settings = difference(own, &other, call.borrowed(1))?;
            create(check(own.until(&other, settings))?)
        }),
        ("since", 1, |call| {
            let own = this::<PlainDateTime>(call, "since")?;
            let other = to_date_time(call.borrowed(0), &Value::Undefined)?;
            let settings = difference(own, &other, call.borrowed(1))?;
            create(check(own.since(&other, settings))?)
        }),
        ("round", 1, |call| {
            let own = this::<PlainDateTime>(call, "round")?;
            create(check(
                own.round(options::rounding_options(call.borrowed(0))?),
            )?)
        }),
        ("equals", 1, |call| {
            let own = this::<PlainDateTime>(call, "equals")?;
            let other = to_date_time(call.borrowed(0), &Value::Undefined)?;
            Ok((*own == other).into())
        }),
        ("toString", 0, |call| {
            let own = this::<PlainDateTime>(call, "toString")?;
            let options = options::options_object(call.borrowed(0))?;
            let calendar = options::display_calendar(options)?;
            let options = options::text_options(options)?;
            Ok(check(own.to_ixdtf_string(options, calendar))?.into())
        }),
        ("toLocaleString", 0, |call| {
            locale::plain_date_time(this(call, "toLocaleString")?, call)
        }),
        ("toJSON", 0, |call| {
            let own = this::<PlainDateTime>(call, "toJSON")?;
            let options = ToStringRoundingOptions::default();
            Ok(check(own.to_ixdtf_string(options, DisplayCalendar::default()))?.into())
        }),
        ("toZonedDateTime", 1, |call| {
            let own = this::<PlainDateTime>(call, "toZonedDateTime")?;
            let zone = to_time_zone(call.borrowed(0))?;
            let options = options::options_object(call.borrowed(1))?;
            let disambiguation = options::disambiguation(options)?;
            let zones = provider::zones();
            create(check(own.to_zoned_date_time_with_provider(
                zone,
                disambiguation,
                zones,
            ))?)
        }),
        ("toPlainDate", 0, |call| {
            create(this::<PlainDateTime>(call, "toPlainDate")?.to_plain_date())
        }),
        ("toPlainTime", 0, |call| {
            create(this::<PlainDateTime>(call, "toPlainTime")?.to_plain_time())
        }),
    ]);
}
