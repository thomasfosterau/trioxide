//! `Temporal.ZonedDateTime` (§6).

use temporal_rs::{
    ZonedDateTime,
    fields::{CalendarFields, ZonedDateTimeFields},
    options::{
        DifferenceSettings, Disambiguation, OffsetDisambiguation, Overflow, ToStringRoundingOptions,
    },
    parsed_intermediates::ParsedZonedDateTime,
    partial::PartialZonedDateTime,
    provider::TransitionDirection,
};

use super::{
    TemporalSlots, calendar_argument, calendar_of, check, construct, create, date_getters,
    define_class,
    duration::to_duration,
    fields::{Fields, Names},
    get, getters, instant, locale, options, ordering, partial_argument,
    plain_date_time::optional_time,
    provider, same_calendar, slots, string, string_with_calendar, this, time_getters, to_calendar,
    to_time_zone,
};
use crate::{BigInt, Completion, Object, Value, error, to_bigint, to_string};

/// The options of `from`, in the order they are read.
fn from_options(options: &Value) -> Completion<(Disambiguation, OffsetDisambiguation, Overflow)> {
    let options = options::options_object(options)?;
    Ok((
        options::disambiguation(options)?,
        options::offset(options, OffsetDisambiguation::Reject)?,
        options::overflow(options)?,
    ))
}

/// `ToTemporalZonedDateTime`.
pub fn to_zoned_date_time(item: &Value, options: &Value) -> Completion<ZonedDateTime> {
    let zones = provider::zones();
    if item.as_object().is_none() {
        let text = string_with_calendar(item, "Date, time and time zone")?;
        let parsed = check(ParsedZonedDateTime::from_utf8_with_provider(
            text.as_bytes(),
            zones,
        ))?;
        let (disambiguation, offset, _) = from_options(options)?;
        return check(ZonedDateTime::from_parsed_with_provider(
            parsed,
            disambiguation,
            offset,
            zones,
        ));
    }
    if let Some(TemporalSlots::ZonedDateTime(it)) = slots(item) {
        from_options(options)?;
        return Ok(it.clone());
    }
    let calendar = calendar_of(item)?;
    let fields = Fields::read(&calendar, item, Names::ZONED, Some(&["timeZone"]))?;
    let (disambiguation, offset, overflow) = from_options(options)?;
    let partial = PartialZonedDateTime {
        fields: zoned_fields(&fields, fields.whole(true)?, overflow)?,
        timezone: fields.time_zone,
        calendar,
    };
    check(ZonedDateTime::from_partial_with_provider(
        partial,
        Some(overflow),
        Some(disambiguation),
        Some(offset),
        zones,
    ))
}

fn zoned_fields(
    fields: &Fields,
    calendar_fields: CalendarFields,
    overflow: Overflow,
) -> Completion<ZonedDateTimeFields> {
    Ok(ZonedDateTimeFields {
        calendar_fields,
        time: fields.time(overflow)?,
        offset: fields.offset,
    })
}

/// The date and time as `toJSON` has it.
pub fn text(it: &ZonedDateTime) -> String {
    it.to_string_with_provider(provider::zones())
        .unwrap_or_default()
}

fn difference(
    own: &ZonedDateTime,
    other: &ZonedDateTime,
    options: &Value,
) -> Completion<DifferenceSettings> {
    same_calendar(own.calendar(), other.calendar())?;
    options::difference_settings(options)
}

pub fn time_zone_id(it: &ZonedDateTime) -> Completion<String> {
    check(it.time_zone().identifier_with_provider(provider::zones()))
}

/// `GetDirectionOption`.
fn direction(argument: &Value) -> Completion<TransitionDirection> {
    let value = match argument {
        Value::Undefined => return Err(error::type_error("A direction is required")),
        Value::String(_) => argument.clone(),
        options => get(options::options_object(options)?, "direction")?,
    };
    if value.is_undefined() {
        return Err(error::range_error("The option direction is required"));
    }
    let text = to_string(&value)?.to_string();
    text.parse()
        .map_err(|_| error::range_error(&format!("Value {text} out of range for option direction")))
}

pub(super) fn set_up(temporal: &Object) {
    let (constructor, prototype) = define_class::<ZonedDateTime>(temporal, 2, |call| {
        construct(call, |call| {
            let nanoseconds = instant::nanoseconds(&to_bigint(call.borrowed(0))?)?;
            check(temporal_rs::Instant::try_new(nanoseconds))?;
            let zones = provider::zones();
            let zone = string(call.borrowed(1), "Time zone")?;
            let zone = temporal_rs::TimeZone::try_from_identifier_str_with_provider(&zone, zones);
            let zone = check(zone)?;
            let calendar = calendar_argument(call.borrowed(2))?;
            check(ZonedDateTime::try_new_with_provider(
                nanoseconds,
                zone,
                calendar,
                zones,
            ))
        })
    });
    constructor.methods(&[
        ("from", 1, |call| {
            create(to_zoned_date_time(call.borrowed(0), call.borrowed(1))?)
        }),
        ("compare", 2, |call| {
            let one = to_zoned_date_time(call.borrowed(0), &Value::Undefined)?;
            let two = to_zoned_date_time(call.borrowed(1), &Value::Undefined)?;
            ordering(one.compare_instant(&two))
        }),
    ]);
    date_getters!(prototype, ZonedDateTime);
    time_getters!(prototype, ZonedDateTime);
    getters!(prototype, ZonedDateTime, |it| {
        "timeZoneId" => time_zone_id(it)?,
        "epochMilliseconds" => instant::milliseconds(it.epoch_milliseconds()),
        "epochNanoseconds" => BigInt::from(it.epoch_nanoseconds().as_i128()),
        "hoursInDay" => check(it.hours_in_day_with_provider(provider::zones()))?,
        "offsetNanoseconds" => instant::milliseconds(it.offset_nanoseconds()),
        "offset" => it.offset(),
    });
    prototype.methods(&[
        ("with", 1, |call| {
            let own = this::<ZonedDateTime>(call, "with")?;
            let item = partial_argument(call)?;
            let fields = Fields::read(own.calendar(), item, Names::ZONED_PARTIAL, None)?;
            let options = options::options_object(call.borrowed(1))?;
            let disambiguation = options::disambiguation(options)?;
            let offset = options::offset(options, OffsetDisambiguation::Prefer)?;
            let overflow = options::overflow(options)?;
            create(check(own.with_with_provider(
                zoned_fields(&fields, fields.calendar(), overflow)?,
                Some(disambiguation),
                Some(offset),
                Some(overflow),
                provider::zones(),
            ))?)
        }),
        ("withPlainTime", 0, |call| {
            let own = this::<ZonedDateTime>(call, "withPlainTime")?;
            let time = optional_time(call.borrowed(0))?;
            create(check(
                own.with_plain_time_and_provider(time, provider::zones()),
            )?)
        }),
        ("withTimeZone", 1, |call| {
            let own = this::<ZonedDateTime>(call, "withTimeZone")?;
            let zone = to_time_zone(call.borrowed(0))?;
            create(check(
                own.with_time_zone_with_provider(zone, provider::zones()),
            )?)
        }),
        ("withCalendar", 1, |call| {
            let own = this::<ZonedDateTime>(call, "withCalendar")?;
            create(own.with_calendar(to_calendar(call.borrowed(0))?))
        }),
        ("add", 1, |call| {
            let own = this::<ZonedDateTime>(call, "add")?;
            let duration = to_duration(call.borrowed(0))?;
            let overflow = options::overflow(call.borrowed(1))?;
            create(check(own.add_with_provider(
                &duration,
                Some(overflow),
                provider::zones(),
            ))?)
        }),
        ("subtract", 1, |call| {
            let own = this::<ZonedDateTime>(call, "subtract")?;
            let duration = to_duration(call.borrowed(0))?;
            let overflow = options::overflow(call.borrowed(1))?;
            create(check(own.subtract_with_provider(
                &duration,
                Some(overflow),
                provider::zones(),
            ))?)
        }),
        ("until", 1, |call| {
            let own = this::<ZonedDateTime>(call, "until")?;
            let other = to_zoned_date_time(call.borrowed(0), &Value::Undefined)?;
            let settings = difference(own, &other, call.borrowed(1))?;
            create(check(own.until_with_provider(
                &other,
                settings,
                provider::zones(),
            ))?)
        }),
        ("since", 1, |call| {
            let own = this::<ZonedDateTime>(call, "since")?;
            let other = to_zoned_date_time(call.borrowed(0), &Value::Undefined)?;
            let settings = difference(own, &other, call.borrowed(1))?;
            create(check(own.since_with_provider(
                &other,
                settings,
                provider::zones(),
            ))?)
        }),
        ("round", 1, |call| {
            let own = this::<ZonedDateTime>(call, "round")?;
            let options = options::rounding_options(call.borrowed(0))?;
            create(check(own.round_with_provider(options, provider::zones()))?)
        }),
        ("equals", 1, |call| {
            let own = this::<ZonedDateTime>(call, "equals")?;
            let other = to_zoned_date_time(call.borrowed(0), &Value::Undefined)?;
            Ok(check(own.equals_with_provider(&other, provider::zones()))?.into())
        }),
        ("toString", 0, |call| {
            let own = this::<ZonedDateTime>(call, "toString")?;
            let options = options::options_object(call.borrowed(0))?;
            let calendar = options::display_calendar(options)?;
            let precision = options::fractional_second_digits(options)?;
            let offset = options::display_offset(options)?;
            let rounding_mode = options::rounding_mode(options)?;
            let smallest_unit = options::unit(options, "smallestUnit")?;
            let zone = options::display_time_zone(options)?;
            options::check_text_unit(smallest_unit)?;
            let options = ToStringRoundingOptions {
                precision,
                smallest_unit,
                rounding_mode,
            };
            let text = own.to_ixdtf_string_with_provider(
                offset,
                zone,
                calendar,
                options,
                provider::zones(),
            );
            Ok(check(text)?.into())
        }),
        ("toLocaleString", 0, |call| {
            locale::zoned_date_time(this(call, "toLocaleString")?, call)
        }),
        ("toJSON", 0, |call| {
            Ok(text(this::<ZonedDateTime>(call, "toJSON")?).into())
        }),
        ("startOfDay", 0, |call| {
            let own = this::<ZonedDateTime>(call, "startOfDay")?;
            create(check(own.start_of_day_with_provider(provider::zones()))?)
        }),
        ("getTimeZoneTransition", 1, |call| {
            let own = this::<ZonedDateTime>(call, "getTimeZoneTransition")?;
            let direction = direction(call.borrowed(0))?;
            let zones = provider::zones();
            let found = own.get_time_zone_transition_with_provider(direction, zones);
            match check(found)? {
                Some(found) => create(found),
                None => Ok(Value::Null),
            }
        }),
        ("toInstant", 0, |call| {
            create(this::<ZonedDateTime>(call, "toInstant")?.to_instant())
        }),
        ("toPlainDate", 0, |call| {
            create(this::<ZonedDateTime>(call, "toPlainDate")?.to_plain_date())
        }),
        ("toPlainTime", 0, |call| {
            create(this::<ZonedDateTime>(call, "toPlainTime")?.to_plain_time())
        }),
        ("toPlainDateTime", 0, |call| {
            create(this::<ZonedDateTime>(call, "toPlainDateTime")?.to_plain_date_time())
        }),
    ]);
}
