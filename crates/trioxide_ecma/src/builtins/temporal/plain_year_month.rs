//! `Temporal.PlainYearMonth` (§9).

use temporal_rs::{
    PlainYearMonth,
    options::{DifferenceSettings, Overflow},
    parsed_intermediates::ParsedDate,
    partial::PartialYearMonth,
};

use super::{
    TemporalSlots, calendar_argument, calendar_of, check, construct, create, define_class,
    duration::to_duration,
    fields::{Fields, Names},
    getters, locale, options, ordering, part, part_or, partial_argument, same_calendar, slots,
    string_with_calendar, this, to_integer_with_truncation,
};
use crate::{Completion, Object, Value, error};

/// `ToTemporalYearMonth`.
pub fn to_year_month(item: &Value, options: &Value) -> Completion<PlainYearMonth> {
    if item.as_object().is_none() {
        let text = string_with_calendar(item, "Year and month")?;
        let parsed = check(ParsedDate::year_month_from_utf8(text.as_bytes()))?;
        options::overflow(options)?;
        return check(PlainYearMonth::from_parsed(parsed));
    }
    if let Some(TemporalSlots::PlainYearMonth(it)) = slots(item) {
        options::overflow(options)?;
        return Ok(it.clone());
    }
    let calendar = calendar_of(item)?;
    let fields = Fields::read(&calendar, item, Names::YEAR_MONTH, Some(&[]))?;
    let overflow = options::overflow(options)?;
    let partial = PartialYearMonth {
        calendar_fields: fields.whole(false)?.into(),
        calendar,
    };
    check(PlainYearMonth::from_partial(partial, Some(overflow)))
}

fn difference(
    own: &PlainYearMonth,
    other: &PlainYearMonth,
    options: &Value,
) -> Completion<DifferenceSettings> {
    same_calendar(own.calendar(), other.calendar())?;
    options::difference_settings(options)
}

pub(super) fn set_up(temporal: &Object) {
    let (constructor, prototype) = define_class::<PlainYearMonth>(temporal, 2, |call| {
        construct(call, |call| {
            let year = to_integer_with_truncation(call.borrowed(0))?;
            let month = to_integer_with_truncation(call.borrowed(1))?;
            let calendar = calendar_argument(call.borrowed(2))?;
            let day = part_or(call.borrowed(3), 1)?;
            check(PlainYearMonth::new_with_overflow(
                part(year)?,
                part(month)?,
                Some(day),
                calendar,
                Overflow::Reject,
            ))
        })
    });
    constructor.methods(&[
        ("from", 1, |call| {
            create(to_year_month(call.borrowed(0), call.borrowed(1))?)
        }),
        ("compare", 2, |call| {
            let one = to_year_month(call.borrowed(0), &Value::Undefined)?;
            let two = to_year_month(call.borrowed(1), &Value::Undefined)?;
            ordering(one.compare_iso(&two))
        }),
    ]);
    getters!(prototype, PlainYearMonth, |it| {
        "calendarId" => it.calendar_id(),
        "era" => it.era().map(|era| Value::from(era.as_str())),
        "eraYear" => it.era_year(),
        "year" => it.year(),
        "month" => u32::from(it.month()),
        "monthCode" => it.month_code().as_str(),
        "daysInYear" => u32::from(it.days_in_year()),
        "daysInMonth" => u32::from(it.days_in_month()),
        "monthsInYear" => u32::from(it.months_in_year()),
        "inLeapYear" => it.in_leap_year(),
    });
    prototype.methods(&[
        ("with", 1, |call| {
            let own = this::<PlainYearMonth>(call, "with")?;
            let item = partial_argument(call)?;
            let fields = Fields::read(own.calendar(), item, Names::YEAR_MONTH, None)?;
            let overflow = options::overflow(call.borrowed(1))?;
            create(check(own.with(fields.calendar().into(), Some(overflow)))?)
        }),
        ("add", 1, |call| {
            let own = this::<PlainYearMonth>(call, "add")?;
            let duration = to_duration(call.borrowed(0))?;
            let overflow = options::overflow(call.borrowed(1))?;
            create(check(own.add(&duration, overflow))?)
        }),
        ("subtract", 1, |call| {
            let own = this::<PlainYearMonth>(call, "subtract")?;
            let duration = to_duration(call.borrowed(0))?;
            let overflow = options::overflow(call.borrowed(1))?;
            create(check(own.subtract(&duration, overflow))?)
        }),
        ("until", 1, |call| {
            let own = this::<PlainYearMonth>(call, "until")?;
            let other = to_year_month(call.borrowed(0), &Value::Undefined)?;
            let settings = difference(own, &other, call.borrowed(1))?;
            create(check(own.until(&other, settings))?)
        }),
        ("since", 1, |call| {
            let own = this::<PlainYearMonth>(call, "since")?;
            let other = to_year_month(call.borrowed(0), &Value::Undefined)?;
            let settings = difference(own, &other, call.borrowed(1))?;
            create(check(own.since(&other, settings))?)
        }),
        ("equals", 1, |call| {
            let own = this::<PlainYearMonth>(call, "equals")?;
            let other = to_year_month(call.borrowed(0), &Value::Undefined)?;
            Ok((*own == other).into())
        }),
        ("toString", 0, |call| {
            let own = this::<PlainYearMonth>(call, "toString")?;
            let options = options::options_object(call.borrowed(0))?;
            let calendar = options::display_calendar(options)?;
            Ok(own.to_ixdtf_string(calendar).into())
        }),
        ("toLocaleString", 0, |call| {
            locale::plain_year_month(this(call, "toLocaleString")?, call)
        }),
        ("toJSON", 0, |call| {
            Ok(this::<PlainYearMonth>(call, "toJSON")?.to_string().into())
        }),
        ("toPlainDate", 1, |call| {
            let own = this::<PlainYearMonth>(call, "toPlainDate")?;
            let item = call.borrowed(0);
            if item.as_object().is_none() {
                return Err(error::type_error("Expected an object with a day"));
            }
            let fields = Fields::read(own.calendar(), item, Names::DAY, Some(&["day"]))?;
            create(check(own.to_plain_date(Some(fields.calendar())))?)
        }),
    ]);
}
