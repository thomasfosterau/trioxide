//! `PrepareCalendarFields` (§12.3.3) and the records it makes.

use temporal_rs::{
    Calendar, MonthCode, TimeZone, TinyAsciiStr, UtcOffset, fields::CalendarFields,
    options::Overflow, partial::PartialTime,
};

use super::{check, get, primitive_string, to_integer_with_truncation, to_time_zone};
use crate::{Completion, Value, error};

/// Which fields to read.
#[derive(Debug, Clone, Copy)]
pub struct Names {
    pub year: bool,
    pub month: bool,
    pub day: bool,
    pub time: bool,
    pub offset: bool,
    pub time_zone: bool,
}

impl Names {
    const NONE: Self = Self {
        year: false,
        month: false,
        day: false,
        time: false,
        offset: false,
        time_zone: false,
    };
    pub const YEAR: Self = Self {
        year: true,
        ..Self::NONE
    };
    pub const DAY: Self = Self {
        day: true,
        ..Self::NONE
    };
    pub const YEAR_MONTH: Self = Self {
        month: true,
        ..Self::YEAR
    };
    pub const DATE: Self = Self {
        day: true,
        ..Self::YEAR_MONTH
    };
    pub const DATE_TIME: Self = Self {
        time: true,
        ..Self::DATE
    };
    pub const ZONED_PARTIAL: Self = Self {
        offset: true,
        ..Self::DATE_TIME
    };
    pub const ZONED: Self = Self {
        time_zone: true,
        ..Self::ZONED_PARTIAL
    };
}

/// The fields of a date and time that an object has.
#[derive(Debug, Default)]
pub struct Fields {
    day: Option<f64>,
    era: Option<TinyAsciiStr<19>>,
    era_year: Option<f64>,
    hour: Option<f64>,
    microsecond: Option<f64>,
    millisecond: Option<f64>,
    minute: Option<f64>,
    month: Option<f64>,
    month_code: Option<MonthCode>,
    nanosecond: Option<f64>,
    pub offset: Option<UtcOffset>,
    second: Option<f64>,
    pub time_zone: Option<TimeZone>,
    year: Option<f64>,
}

/// `CalendarSupportsEra`.
fn has_eras(calendar: &Calendar) -> bool {
    !matches!(calendar.identifier(), "iso8601" | "chinese" | "dangi")
}

/// `ToPositiveIntegerWithTruncation`.
fn positive(value: &Value) -> Completion<f64> {
    let integer = to_integer_with_truncation(value)?;
    if integer < 1.0 {
        return Err(error::range_error("Months and days have to be positive"));
    }
    Ok(integer)
}

/// `ToOffsetString`.
fn to_offset(value: &Value) -> Completion<UtcOffset> {
    let text = primitive_string(value, "Offset")?;
    check(UtcOffset::from_utf8(text.as_bytes()))
}

fn to_era(value: &Value) -> Completion<TinyAsciiStr<19>> {
    let text = primitive_string(value, "Era")?;
    text.parse()
        .map_err(|_| error::range_error(&format!("Invalid era: {text}")))
}

fn to_month_code(value: &Value) -> Completion<MonthCode> {
    let text = primitive_string(value, "Month code")?;
    check(MonthCode::try_from_utf8(text.as_bytes()))
}

impl Fields {
    /// `PrepareCalendarFields`: reads the fields in alphabetical order. The names in `required`
    /// have to be there; without a list, at least one of the fields.
    pub fn read(
        calendar: &Calendar,
        item: &Value,
        names: Names,
        required: Option<&[&str]>,
    ) -> Completion<Self> {
        let mut any = false;
        let mut read = |name: &str| -> Completion<Option<Value>> {
            let value = get(item, name)?;
            if value.is_undefined() {
                if required.is_some_and(|required| required.contains(&name)) {
                    return Err(error::type_error(&format!("Property {name} is required")));
                }
                return Ok(None);
            }
            any = true;
            Ok(Some(value))
        };
        let mut own = Self::default();
        let eras = names.year && has_eras(calendar);
        macro_rules! fields {
            ($($field:ident $name:literal if $is_wanted:expr => $convert:path;)*) => {
                $(if $is_wanted && let Some(value) = read($name)? {
                    own.$field = Some($convert(&value)?);
                })*
            };
        }
        fields! {
            day "day" if names.day => positive;
            era "era" if eras => to_era;
            era_year "eraYear" if eras => to_integer_with_truncation;
            hour "hour" if names.time => to_integer_with_truncation;
            microsecond "microsecond" if names.time => to_integer_with_truncation;
            millisecond "millisecond" if names.time => to_integer_with_truncation;
            minute "minute" if names.time => to_integer_with_truncation;
            month "month" if names.month => positive;
            month_code "monthCode" if names.month => to_month_code;
            nanosecond "nanosecond" if names.time => to_integer_with_truncation;
            offset "offset" if names.offset => to_offset;
            second "second" if names.time => to_integer_with_truncation;
            time_zone "timeZone" if names.time_zone => to_time_zone;
            year "year" if names.year => to_integer_with_truncation;
        }
        if required.is_none() && !any {
            return Err(error::type_error("Expected at least one field"));
        }
        Ok(own)
    }

    /// `ToTemporalTimeRecord`.
    pub fn read_time(item: &Value) -> Completion<Self> {
        let names = Names {
            time: true,
            ..Names::NONE
        };
        Self::read(&Calendar::ISO, item, names, None)
    }

    /// The fields of a date. Numbers that don't fit become the largest that do, which no calendar
    /// has.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "saturates, and months and days are positive"
    )]
    pub fn calendar(&self) -> CalendarFields {
        CalendarFields::new()
            .with_era(self.era)
            .with_era_year(self.era_year.map(|it| it as i32))
            .with_optional_year(self.year.map(|it| it as i32))
            .with_optional_month(self.month.map(|it| it as u8))
            .with_optional_month_code(self.month_code)
            .with_optional_day(self.day.map(|it| it as u8))
    }

    /// The fields of a whole date, or of a month without a day. ECMA-262 looks for those that are
    /// missing before it looks at how large the others are, but `temporal_rs` checks the year first.
    pub fn whole(&self, has_day: bool) -> Completion<CalendarFields> {
        let missing = if self.month.is_none() && self.month_code.is_none() {
            "month or monthCode"
        } else if has_day && self.day.is_none() {
            "day"
        } else {
            return Ok(self.calendar());
        };
        Err(error::type_error(&format!(
            "Property {missing} is required"
        )))
    }

    /// For a month and day: in the ISO calendar, the year only says if it is a leap year, so any
    /// year is allowed.
    pub fn with_any_year(mut self, calendar: &Calendar) -> Self {
        if calendar.is_iso() {
            self.year = self.year.map(|year| 2000.0 + year.rem_euclid(400.0));
        }
        self
    }

    /// The fields of a time. The records of `temporal_rs` have no negative numbers, so those are
    /// checked here.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "saturates"
    )]
    pub fn time(&self, overflow: Overflow) -> Completion<PartialTime> {
        let parts = [
            self.hour,
            self.minute,
            self.second,
            self.millisecond,
            self.microsecond,
            self.nanosecond,
        ];
        if overflow == Overflow::Reject && parts.iter().flatten().any(|part| *part < 0.0) {
            return Err(error::range_error("Time value out of range"));
        }
        Ok(PartialTime::new()
            .with_hour(self.hour.map(|it| it as u8))
            .with_minute(self.minute.map(|it| it as u8))
            .with_second(self.second.map(|it| it as u8))
            .with_millisecond(self.millisecond.map(|it| it as u16))
            .with_microsecond(self.microsecond.map(|it| it as u16))
            .with_nanosecond(self.nanosecond.map(|it| it as u16)))
    }
}
