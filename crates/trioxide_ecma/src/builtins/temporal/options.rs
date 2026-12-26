//! Options, in the order the specification reads them.

use temporal_rs::{
    options::{
        DifferenceSettings, Disambiguation, DisplayCalendar, DisplayOffset, DisplayTimeZone,
        OffsetDisambiguation, Overflow, RelativeTo, RoundingIncrement, RoundingMode,
        RoundingOptions, ToStringRoundingOptions, Unit,
    },
    parsers::Precision,
    partial::{PartialDate, PartialZonedDateTime},
};

use super::{
    TemporalSlots, calendar_of, check,
    fields::{Fields, Names},
    get, provider, slots, string_with_calendar, to_integer_with_truncation,
};
use crate::{Completion, Value, error, to_string};

/// `GetOptionsObject`.
pub fn options_object(options: &Value) -> Completion<&Value> {
    match options {
        Value::Undefined | Value::Object(_) => Ok(options),
        _ => Err(error::type_error("Options must be an object or undefined")),
    }
}

/// `GetRoundToOptions`' start: options, or the text of one of them.
pub enum RoundTo<'v> {
    Options(&'v Value),
    Unit(Unit),
}

/// The argument of `round` and `total`.
pub fn round_to<'v>(argument: &'v Value, name: &str) -> Completion<RoundTo<'v>> {
    match argument {
        Value::Undefined => Err(error::type_error(&format!("{name} is required"))),
        Value::String(text) => unit_of(&text.to_string(), name).map(RoundTo::Unit),
        options => options_object(options).map(RoundTo::Options),
    }
}

/// `GetOption` for one of some Strings.
fn choice<T: Copy>(options: &Value, name: &str, values: &[(&str, T)]) -> Completion<Option<T>> {
    let value = get(options, name)?;
    if value.is_undefined() {
        return Ok(None);
    }
    let text = to_string(&value)?.to_string();
    values
        .iter()
        .find(|(own, _)| *own == text)
        .map(|(_, value)| Some(*value))
        .ok_or_else(|| out_of_range(name, &text))
}

fn out_of_range(name: &str, value: &str) -> crate::Throw {
    error::range_error(&format!("Value {value} out of range for option {name}"))
}

/// `GetTemporalOverflowOption` of an options argument.
pub fn overflow(options: &Value) -> Completion<Overflow> {
    let options = options_object(options)?;
    let values = [
        ("constrain", Overflow::Constrain),
        ("reject", Overflow::Reject),
    ];
    Ok(choice(options, "overflow", &values)?.unwrap_or(Overflow::Constrain))
}

/// `GetTemporalDisambiguationOption`.
pub fn disambiguation(options: &Value) -> Completion<Disambiguation> {
    let values = [
        ("compatible", Disambiguation::Compatible),
        ("earlier", Disambiguation::Earlier),
        ("later", Disambiguation::Later),
        ("reject", Disambiguation::Reject),
    ];
    Ok(choice(options, "disambiguation", &values)?.unwrap_or(Disambiguation::Compatible))
}

/// `GetTemporalOffsetOption`.
pub fn offset(options: &Value, default: OffsetDisambiguation) -> Completion<OffsetDisambiguation> {
    let values = [
        ("prefer", OffsetDisambiguation::Prefer),
        ("use", OffsetDisambiguation::Use),
        ("ignore", OffsetDisambiguation::Ignore),
        ("reject", OffsetDisambiguation::Reject),
    ];
    Ok(choice(options, "offset", &values)?.unwrap_or(default))
}

/// `GetTemporalShowCalendarNameOption`.
pub fn display_calendar(options: &Value) -> Completion<DisplayCalendar> {
    let values = [
        ("auto", DisplayCalendar::Auto),
        ("always", DisplayCalendar::Always),
        ("never", DisplayCalendar::Never),
        ("critical", DisplayCalendar::Critical),
    ];
    Ok(choice(options, "calendarName", &values)?.unwrap_or_default())
}

/// `GetTemporalShowTimeZoneNameOption`.
pub fn display_time_zone(options: &Value) -> Completion<DisplayTimeZone> {
    let values = [
        ("auto", DisplayTimeZone::Auto),
        ("never", DisplayTimeZone::Never),
        ("critical", DisplayTimeZone::Critical),
    ];
    Ok(choice(options, "timeZoneName", &values)?.unwrap_or_default())
}

/// `GetTemporalShowOffsetOption`.
pub fn display_offset(options: &Value) -> Completion<DisplayOffset> {
    let values = [
        ("auto", DisplayOffset::Auto),
        ("never", DisplayOffset::Never),
    ];
    Ok(choice(options, "offset", &values)?.unwrap_or_default())
}

/// `GetRoundingModeOption`.
pub fn rounding_mode(options: &Value) -> Completion<Option<RoundingMode>> {
    let values = [
        ("ceil", RoundingMode::Ceil),
        ("floor", RoundingMode::Floor),
        ("expand", RoundingMode::Expand),
        ("trunc", RoundingMode::Trunc),
        ("halfCeil", RoundingMode::HalfCeil),
        ("halfFloor", RoundingMode::HalfFloor),
        ("halfExpand", RoundingMode::HalfExpand),
        ("halfTrunc", RoundingMode::HalfTrunc),
        ("halfEven", RoundingMode::HalfEven),
    ];
    choice(options, "roundingMode", &values)
}

/// `GetRoundingIncrementOption`.
pub fn rounding_increment(options: &Value) -> Completion<Option<RoundingIncrement>> {
    let value = get(options, "roundingIncrement")?;
    if value.is_undefined() {
        return Ok(None);
    }
    let increment = to_integer_with_truncation(&value)?;
    if !(1.0..=1e9).contains(&increment) {
        return Err(out_of_range("roundingIncrement", &increment.to_string()));
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked"
    )]
    let increment = increment as u32;
    check(RoundingIncrement::try_new(increment)).map(Some)
}

/// `GetTemporalFractionalSecondDigitsOption`.
pub fn fractional_second_digits(options: &Value) -> Completion<Precision> {
    const NAME: &str = "fractionalSecondDigits";
    match get(options, NAME)? {
        Value::Undefined => Ok(Precision::Auto),
        Value::Number(digits) => {
            let digits = digits.get().floor();
            if !(0.0..=9.0).contains(&digits) {
                return Err(out_of_range(NAME, &digits.to_string()));
            }
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "checked"
            )]
            let digits = digits as u8;
            Ok(Precision::Digit(digits))
        }
        value => {
            let text = to_string(&value)?.to_string();
            if text == "auto" {
                Ok(Precision::Auto)
            } else {
                Err(out_of_range(NAME, &text))
            }
        }
    }
}

fn unit_of(text: &str, name: &str) -> Completion<Unit> {
    Ok(match text {
        "auto" => Unit::Auto,
        "year" | "years" => Unit::Year,
        "month" | "months" => Unit::Month,
        "week" | "weeks" => Unit::Week,
        "day" | "days" => Unit::Day,
        "hour" | "hours" => Unit::Hour,
        "minute" | "minutes" => Unit::Minute,
        "second" | "seconds" => Unit::Second,
        "millisecond" | "milliseconds" => Unit::Millisecond,
        "microsecond" | "microseconds" => Unit::Microsecond,
        "nanosecond" | "nanoseconds" => Unit::Nanosecond,
        text => return Err(out_of_range(name, text)),
    })
}

/// `GetTemporalUnitValuedOption`. Whether the unit fits is checked when all options are read.
pub fn unit(options: &Value, name: &str) -> Completion<Option<Unit>> {
    match get(options, name)? {
        Value::Undefined => Ok(None),
        value => unit_of(&to_string(&value)?.to_string(), name).map(Some),
    }
}

/// `GetDifferenceSettings`, whose checks `temporal_rs` does.
pub fn difference_settings(options: &Value) -> Completion<DifferenceSettings> {
    let options = options_object(options)?;
    let mut settings = DifferenceSettings::default();
    settings.largest_unit = unit(options, "largestUnit")?;
    settings.increment = rounding_increment(options)?;
    settings.rounding_mode = rounding_mode(options)?;
    settings.smallest_unit = unit(options, "smallestUnit")?;
    Ok(settings)
}

/// The options of `round`, but for durations.
pub fn rounding_options(argument: &Value) -> Completion<RoundingOptions> {
    let mut own = RoundingOptions::default();
    own.largest_unit = None;
    match round_to(argument, "smallestUnit")? {
        RoundTo::Unit(unit) => own.smallest_unit = Some(unit),
        RoundTo::Options(options) => {
            own.increment = rounding_increment(options)?;
            own.rounding_mode = rounding_mode(options)?;
            own.smallest_unit = unit(options, "smallestUnit")?;
        }
    }
    Ok(own)
}

/// Checks the `smallestUnit` option of `toString`.
pub fn check_text_unit(unit: Option<Unit>) -> Completion<()> {
    match unit {
        None
        | Some(
            Unit::Minute | Unit::Second | Unit::Millisecond | Unit::Microsecond | Unit::Nanosecond,
        ) => Ok(()),
        Some(_) => Err(error::range_error(
            "smallestUnit must be a unit of time below hours",
        )),
    }
}

/// The options of `toString` of a class that has only a time.
pub fn text_options(options: &Value) -> Completion<ToStringRoundingOptions> {
    let precision = fractional_second_digits(options)?;
    let rounding_mode = rounding_mode(options)?;
    let smallest_unit = unit(options, "smallestUnit")?;
    check_text_unit(smallest_unit)?;
    Ok(ToStringRoundingOptions {
        precision,
        smallest_unit,
        rounding_mode,
    })
}

/// `GetTemporalRelativeToOption`.
pub fn relative_to(options: &Value) -> Completion<Option<RelativeTo>> {
    let value = get(options, "relativeTo")?;
    if value.is_undefined() {
        return Ok(None);
    }
    if value.as_object().is_none() {
        let text = string_with_calendar(&value, "relativeTo")?;
        return check(RelativeTo::try_from_str_with_provider(
            &text,
            provider::zones(),
        ))
        .map(Some);
    }
    match slots(&value) {
        Some(TemporalSlots::ZonedDateTime(it)) => return Ok(Some(it.clone().into())),
        Some(TemporalSlots::PlainDate(it)) => return Ok(Some(it.clone().into())),
        Some(TemporalSlots::PlainDateTime(it)) => return Ok(Some(it.to_plain_date().into())),
        _ => {}
    }
    let calendar = calendar_of(&value)?;
    let fields = Fields::read(&calendar, &value, Names::ZONED, Some(&[]))?;
    let calendar_fields = fields.whole(true)?;
    let time = fields.time(Overflow::Constrain)?;
    let relative = if fields.time_zone.is_some() {
        let mut partial = PartialZonedDateTime::new()
            .with_calendar_fields(calendar_fields)
            .with_time(time)
            .with_timezone(fields.time_zone);
        partial.calendar = calendar;
        partial.fields.offset = fields.offset;
        let date_time = temporal_rs::ZonedDateTime::from_partial_with_provider(
            partial,
            Some(Overflow::Constrain),
            Some(Disambiguation::Compatible),
            Some(OffsetDisambiguation::Reject),
            provider::zones(),
        );
        check(date_time)?.into()
    } else {
        let partial = PartialDate {
            calendar_fields,
            calendar,
        };
        check(temporal_rs::PlainDate::from_partial(
            partial,
            Some(Overflow::Constrain),
        ))?
        .into()
    };
    Ok(Some(relative))
}
