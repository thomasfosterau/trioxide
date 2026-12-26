//! `Temporal.PlainDate` (§3).

use temporal_rs::{
    PlainDate, options::Overflow, parsed_intermediates::ParsedDate, partial::PartialDate,
};

use super::{
    TemporalSlots, calendar_argument, calendar_of, check, construct, create, date_getters,
    define_class,
    duration::to_duration,
    fields::{Fields, Names},
    get, locale, options, ordering, part, partial_argument,
    plain_date_time::optional_time,
    plain_time::to_time,
    provider, slots, string_with_calendar, this, to_calendar, to_integer_with_truncation,
    to_time_zone,
};
use crate::{Completion, Object, Value};

/// `ToTemporalDate`.
pub fn to_date(item: &Value, options: &Value) -> Completion<PlainDate> {
    if item.as_object().is_none() {
        let text = string_with_calendar(item, "Date")?;
        let parsed = check(ParsedDate::from_utf8(text.as_bytes()))?;
        options::overflow(options)?;
        return check(PlainDate::from_parsed(parsed));
    }
    let own = match slots(item) {
        Some(TemporalSlots::PlainDate(it)) => Some(it.clone()),
        Some(TemporalSlots::PlainDateTime(it)) => Some(it.to_plain_date()),
        Some(TemporalSlots::ZonedDateTime(it)) => Some(it.to_plain_date()),
        _ => None,
    };
    if let Some(own) = own {
        options::overflow(options)?;
        return Ok(own);
    }
    let calendar = calendar_of(item)?;
    let fields = Fields::read(&calendar, item, Names::DATE, Some(&[]))?;
    let overflow = options::overflow(options)?;
    let partial = PartialDate {
        calendar_fields: fields.whole(true)?,
        calendar,
    };
    check(PlainDate::from_partial(partial, Some(overflow)))
}

pub(super) fn set_up(temporal: &Object) {
    let (constructor, prototype) = define_class::<PlainDate>(temporal, 3, |call| {
        construct(call, |call| {
            let year = to_integer_with_truncation(call.borrowed(0))?;
            let month = to_integer_with_truncation(call.borrowed(1))?;
            let day = to_integer_with_truncation(call.borrowed(2))?;
            let calendar = calendar_argument(call.borrowed(3))?;
            let date = PlainDate::new_with_overflow(
                part(year)?,
                part(month)?,
                part(day)?,
                calendar,
                Overflow::Reject,
            );
            check(date)
        })
    });
    constructor.methods(&[
        ("from", 1, |call| {
            create(to_date(call.borrowed(0), call.borrowed(1))?)
        }),
        ("compare", 2, |call| {
            let one = to_date(call.borrowed(0), &Value::Undefined)?;
            let two = to_date(call.borrowed(1), &Value::Undefined)?;
            ordering(one.compare_iso(&two))
        }),
    ]);
    date_getters!(prototype, PlainDate);
    prototype.methods(&[
        ("toPlainYearMonth", 0, |call| {
            let own = this::<PlainDate>(call, "toPlainYearMonth")?;
            create(check(own.to_plain_year_month())?)
        }),
        ("toPlainMonthDay", 0, |call| {
            let own = this::<PlainDate>(call, "toPlainMonthDay")?;
            create(check(own.to_plain_month_day())?)
        }),
        ("add", 1, |call| {
            let own = this::<PlainDate>(call, "add")?;
            let duration = to_duration(call.borrowed(0))?;
            let overflow = options::overflow(call.borrowed(1))?;
            create(check(own.add(&duration, Some(overflow)))?)
        }),
        ("subtract", 1, |call| {
            let own = this::<PlainDate>(call, "subtract")?;
            let duration = to_duration(call.borrowed(0))?;
            let overflow = options::overflow(call.borrowed(1))?;
            create(check(own.subtract(&duration, Some(overflow)))?)
        }),
        ("with", 1, |call| {
            let own = this::<PlainDate>(call, "with")?;
            let item = partial_argument(call)?;
            let fields = Fields::read(own.calendar(), item, Names::DATE, None)?;
            let overflow = options::overflow(call.borrowed(1))?;
            create(check(own.with(fields.calendar(), Some(overflow)))?)
        }),
        ("withCalendar", 1, |call| {
            let own = this::<PlainDate>(call, "withCalendar")?;
            create(own.with_calendar(to_calendar(call.borrowed(0))?))
        }),
        ("until", 1, |call| {
            let own = this::<PlainDate>(call, "until")?;
            let other = to_date(call.borrowed(0), &Value::Undefined)?;
            let settings = difference(own, &other, call.borrowed(1))?;
            create(check(own.until(&other, settings))?)
        }),
        ("since", 1, |call| {
            let own = this::<PlainDate>(call, "since")?;
            let other = to_date(call.borrowed(0), &Value::Undefined)?;
            let settings = difference(own, &other, call.borrowed(1))?;
            create(check(own.since(&other, settings))?)
        }),
        ("equals", 1, |call| {
            let own = this::<PlainDate>(call, "equals")?;
            let other = to_date(call.borrowed(0), &Value::Undefined)?;
            Ok((*own == other).into())
        }),
        ("toPlainDateTime", 0, |call| {
            let own = this::<PlainDate>(call, "toPlainDateTime")?;
            let time = optional_time(call.borrowed(0))?;
            create(check(own.to_plain_date_time(time))?)
        }),
        ("toZonedDateTime", 1, |call| {
            let own = this::<PlainDate>(call, "toZonedDateTime")?;
            let item = call.borrowed(0);
            let mut time = Value::Undefined;
            let is_zoned = matches!(slots(item), Some(TemporalSlots::ZonedDateTime(_)));
            let zone = if item.as_object().is_some() && !is_zoned {
                match get(item, "timeZone")? {
                    Value::Undefined => to_time_zone(item)?,
                    zone => {
                        let zone = to_time_zone(&zone)?;
                        time = get(item, "plainTime")?;
                        zone
                    }
                }
            } else {
                to_time_zone(item)?
            };
            let time = match &time {
                Value::Undefined => None,
                time => Some(to_time(time, &Value::Undefined)?),
            };
            let zones = provider::zones();
            create(check(
                own.to_zoned_date_time_with_provider(zone, time, zones),
            )?)
        }),
        ("toString", 0, |call| {
            let own = this::<PlainDate>(call, "toString")?;
            let options = options::options_object(call.borrowed(0))?;
            let calendar = options::display_calendar(options)?;
            Ok(own.to_ixdtf_string(calendar).into())
        }),
        ("toLocaleString", 0, |call| {
            locale::plain_date(this(call, "toLocaleString")?, call)
        }),
        ("toJSON", 0, |call| {
            Ok(this::<PlainDate>(call, "toJSON")?.to_string().into())
        }),
    ]);
}

/// Checks that two dates have the same calendar, before the settings of their difference are read.
fn difference(
    own: &PlainDate,
    other: &PlainDate,
    options: &Value,
) -> Completion<temporal_rs::options::DifferenceSettings> {
    super::same_calendar(own.calendar(), other.calendar())?;
    options::difference_settings(options)
}
