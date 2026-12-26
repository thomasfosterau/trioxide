//! `Temporal.PlainMonthDay` (§10).

use temporal_rs::{
    PlainMonthDay, options::Overflow, parsed_intermediates::ParsedDate, partial::PartialDate,
};

use super::{
    TemporalSlots, calendar_argument, calendar_of, check, construct, create, define_class,
    fields::{Fields, Names},
    getters, locale, options, part, part_or, partial_argument, slots, string_with_calendar, this,
    to_integer_with_truncation,
};
use crate::{Completion, Object, Value, error};

/// `ToTemporalMonthDay`.
pub fn to_month_day(item: &Value, options: &Value) -> Completion<PlainMonthDay> {
    if item.as_object().is_none() {
        let text = string_with_calendar(item, "Month and day")?;
        let parsed = check(ParsedDate::month_day_from_utf8(text.as_bytes()))?;
        options::overflow(options)?;
        return check(PlainMonthDay::from_parsed(parsed));
    }
    if let Some(TemporalSlots::PlainMonthDay(it)) = slots(item) {
        options::overflow(options)?;
        return Ok(it.clone());
    }
    let calendar = calendar_of(item)?;
    let fields = Fields::read(&calendar, item, Names::DATE, Some(&[]))?.with_any_year(&calendar);
    let overflow = options::overflow(options)?;
    let partial = PartialDate {
        calendar_fields: fields.whole(true)?,
        calendar,
    };
    check(PlainMonthDay::from_partial(partial, Some(overflow)))
}

pub(super) fn set_up(temporal: &Object) {
    let (constructor, prototype) = define_class::<PlainMonthDay>(temporal, 2, |call| {
        construct(call, |call| {
            let month = to_integer_with_truncation(call.borrowed(0))?;
            let day = to_integer_with_truncation(call.borrowed(1))?;
            let calendar = calendar_argument(call.borrowed(2))?;
            let year = part_or(call.borrowed(3), 1972)?;
            check(PlainMonthDay::new_with_overflow(
                part(month)?,
                part(day)?,
                calendar,
                Overflow::Reject,
                Some(year),
            ))
        })
    });
    constructor.methods(&[("from", 1, |call| {
        create(to_month_day(call.borrowed(0), call.borrowed(1))?)
    })]);
    getters!(prototype, PlainMonthDay, |it| {
        "calendarId" => it.calendar_id(),
        "monthCode" => it.month_code().as_str(),
        "day" => u32::from(it.day()),
    });
    prototype.methods(&[
        ("with", 1, |call| {
            let own = this::<PlainMonthDay>(call, "with")?;
            let item = partial_argument(call)?;
            let fields = Fields::read(own.calendar(), item, Names::DATE, None)?
                .with_any_year(own.calendar());
            let overflow = options::overflow(call.borrowed(1))?;
            create(check(own.with(fields.calendar(), Some(overflow)))?)
        }),
        ("equals", 1, |call| {
            let own = this::<PlainMonthDay>(call, "equals")?;
            let other = to_month_day(call.borrowed(0), &Value::Undefined)?;
            Ok((*own == other).into())
        }),
        ("toString", 0, |call| {
            let own = this::<PlainMonthDay>(call, "toString")?;
            let options = options::options_object(call.borrowed(0))?;
            let calendar = options::display_calendar(options)?;
            Ok(own.to_ixdtf_string(calendar).into())
        }),
        ("toLocaleString", 0, |call| {
            locale::plain_month_day(this(call, "toLocaleString")?, call)
        }),
        ("toJSON", 0, |call| {
            Ok(this::<PlainMonthDay>(call, "toJSON")?.to_string().into())
        }),
        ("toPlainDate", 1, |call| {
            let own = this::<PlainMonthDay>(call, "toPlainDate")?;
            let item = call.borrowed(0);
            if item.as_object().is_none() {
                return Err(error::type_error("Expected an object with a year"));
            }
            let fields = Fields::read(own.calendar(), item, Names::YEAR, Some(&[]))?;
            create(check(own.to_plain_date(Some(fields.calendar())))?)
        }),
    ]);
}
