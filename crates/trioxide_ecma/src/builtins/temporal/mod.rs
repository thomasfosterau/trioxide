//! `Temporal` (ECMA-262's proposal of that name), on the `temporal_rs` crate.
//!
//! The crate has the arithmetic, the calendars and the text formats. What is here is what a
//! program can see of the rest: the classes, and in which order they read objects and options.
//! Only programs that use `Temporal` are built with the `temporal` feature.

mod duration;
mod fields;
mod instant;
mod locale;
mod now;
mod options;
mod plain_date;
mod plain_date_time;
mod plain_month_day;
mod plain_time;
mod plain_year_month;
mod provider;
mod zoned_date_time;

use temporal_rs::{
    Calendar, Duration, Instant, PlainDate, PlainDateTime, PlainMonthDay, PlainTime,
    PlainYearMonth, TemporalError, TimeZone, ZonedDateTime, error::ErrorKind,
};

pub(super) use self::instant::from_milliseconds as instant_from_milliseconds;
use crate::{
    Attributes, Call, Code, Completion, Hint, Object, Throw, Value,
    builtins::{Slots, create_from_constructor, incompatible_receiver},
    error,
    function::builtin_constructor,
    get_v, key,
    realm::{Intrinsics, intrinsics},
    to_number, to_primitive,
};

/// The internal slots of the objects this module makes.
#[derive(Debug)]
pub(crate) enum TemporalSlots {
    Duration(Duration),
    Instant(Instant),
    PlainDate(PlainDate),
    PlainDateTime(PlainDateTime),
    PlainMonthDay(PlainMonthDay),
    PlainTime(PlainTime),
    PlainYearMonth(PlainYearMonth),
    ZonedDateTime(ZonedDateTime),
}

impl TemporalSlots {
    /// The calendar, if the class has one.
    pub(crate) fn calendar(&self) -> Option<&Calendar> {
        match self {
            Self::Duration(_) | Self::Instant(_) | Self::PlainTime(_) => None,
            Self::PlainDate(it) => Some(it.calendar()),
            Self::PlainDateTime(it) => Some(it.calendar()),
            Self::PlainMonthDay(it) => Some(it.calendar()),
            Self::PlainYearMonth(it) => Some(it.calendar()),
            Self::ZonedDateTime(it) => Some(it.calendar()),
        }
    }

    /// The name of the class and the text of the value, for `console.log`.
    pub(crate) fn describe(&self) -> (&'static str, String) {
        let text = match self {
            Self::Duration(it) => it.to_string(),
            Self::Instant(it) => instant::text(it),
            Self::PlainDate(it) => it.to_string(),
            Self::PlainDateTime(it) => it.to_string(),
            Self::PlainMonthDay(it) => it.to_string(),
            Self::PlainTime(it) => plain_time::text(it),
            Self::PlainYearMonth(it) => it.to_string(),
            Self::ZonedDateTime(it) => zoned_date_time::text(it),
        };
        (self.name(), text)
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Duration(_) => Duration::NAME,
            Self::Instant(_) => Instant::NAME,
            Self::PlainDate(_) => PlainDate::NAME,
            Self::PlainDateTime(_) => PlainDateTime::NAME,
            Self::PlainMonthDay(_) => PlainMonthDay::NAME,
            Self::PlainTime(_) => PlainTime::NAME,
            Self::PlainYearMonth(_) => PlainYearMonth::NAME,
            Self::ZonedDateTime(_) => ZonedDateTime::NAME,
        }
    }
}

/// The prototypes of `Temporal`'s classes.
pub(crate) struct Prototypes {
    duration: Object,
    instant: Object,
    plain_date: Object,
    plain_date_time: Object,
    plain_month_day: Object,
    plain_time: Object,
    plain_year_month: Object,
    zoned_date_time: Object,
}

impl Prototypes {
    /// All of them, in the same order in every realm.
    pub(crate) fn all(&self) -> [&Object; 8] {
        [
            &self.duration,
            &self.instant,
            &self.plain_date,
            &self.plain_date_time,
            &self.plain_month_day,
            &self.plain_time,
            &self.plain_year_month,
            &self.zoned_date_time,
        ]
    }
}

/// The current realm's prototypes.
fn prototypes() -> &'static Prototypes {
    prototypes_of(intrinsics())
}

/// A realm's prototypes, which are made at the first use.
pub(crate) fn prototypes_of(realm: &Intrinsics) -> &Prototypes {
    realm.temporal.get_or_init(|| {
        let new = || Object::create(Some(realm.object_prototype.clone()));
        Box::new(Prototypes {
            duration: new(),
            instant: new(),
            plain_date: new(),
            plain_date_time: new(),
            plain_month_day: new(),
            plain_time: new(),
            plain_year_month: new(),
            zoned_date_time: new(),
        })
    })
}

/// A class of `Temporal`.
trait Class: Clone + Sized + 'static {
    const NAME: &'static str;

    fn of(slots: &TemporalSlots) -> Option<&Self>;
    fn into_slots(self) -> TemporalSlots;
    fn prototype(prototypes: &'static Prototypes) -> &'static Object;
}

macro_rules! classes {
    ($($class:ident $prototype:ident $name:literal;)*) => {$(
        impl Class for $class {
            const NAME: &'static str = $name;

            fn of(slots: &TemporalSlots) -> Option<&Self> {
                match slots {
                    TemporalSlots::$class(it) => Some(it),
                    _ => None,
                }
            }

            fn into_slots(self) -> TemporalSlots {
                TemporalSlots::$class(self)
            }

            fn prototype(prototypes: &'static Prototypes) -> &'static Object {
                &prototypes.$prototype
            }
        }
    )*};
}

classes! {
    Duration duration "Temporal.Duration";
    Instant instant "Temporal.Instant";
    PlainDate plain_date "Temporal.PlainDate";
    PlainDateTime plain_date_time "Temporal.PlainDateTime";
    PlainMonthDay plain_month_day "Temporal.PlainMonthDay";
    PlainTime plain_time "Temporal.PlainTime";
    PlainYearMonth plain_year_month "Temporal.PlainYearMonth";
    ZonedDateTime zoned_date_time "Temporal.ZonedDateTime";
}

fn slots(value: &Value) -> Option<&TemporalSlots> {
    match value.as_object()?.slots() {
        Slots::Temporal(slots) => Some(slots),
        _ => None,
    }
}

/// `RequireInternalSlot`, for a method's `this`.
fn this<'v, T: Class>(call: &Call<'v>, method: &str) -> Completion<&'v T> {
    slots(call.this)
        .and_then(T::of)
        .ok_or_else(|| incompatible_receiver(&format!("{}.prototype.{method}", T::NAME), call.this))
}

/// A new object of a class.
#[expect(clippy::unnecessary_wraps, reason = "methods end with it")]
fn create<T: Class>(value: T) -> Completion {
    let prototype = T::prototype(prototypes()).clone();
    let slots = Slots::Temporal(Box::new(value.into_slots()));
    Ok(Object::with_slots(Some(prototype), slots).into())
}

/// The object that a constructor makes of what `read` finds in its arguments.
fn construct<T: Class>(
    call: &Call<'_>,
    read: impl FnOnce(&Call<'_>) -> Completion<T>,
) -> Completion {
    if call.new_target.is_none() {
        return Err(error::type_error(&format!(
            "Constructor {} requires 'new'",
            T::NAME
        )));
    }
    let slots = Slots::Temporal(Box::new(read(call)?.into_slots()));
    Ok(create_from_constructor(call, T::NAME, T::prototype(prototypes()), slots)?.into())
}

/// What `temporal_rs` says is wrong, as the error the specification throws.
fn check<T>(result: Result<T, TemporalError>) -> Completion<T> {
    result.map_err(|error| {
        let message = error.into_message();
        let message = if message.is_empty() {
            "Invalid Temporal value"
        } else {
            message
        };
        match error.kind() {
            ErrorKind::Type => error::type_error(message),
            _ => error::range_error(message),
        }
    })
}

/// Defines the constructor of a class, `valueOf` and the tag.
fn define_class<T: Class>(temporal: &Object, length: u32, code: Code) -> (Object, &'static Object) {
    let name = T::NAME.trim_start_matches("Temporal.");
    let prototype = T::prototype(prototypes());
    let constructor = builtin_constructor(name, length, code);
    constructor.define(key!("prototype"), prototype.into(), Attributes::NONE);
    prototype.define(
        key!("constructor"),
        (&constructor).into(),
        Attributes::HIDDEN,
    );
    prototype.to_string_tag(T::NAME);
    prototype.methods(&[("valueOf", 0, |_| {
        Err(error::type_error(
            "Temporal objects can't be converted to primitive values: use compare() or equals()",
        ))
    })]);
    temporal.define(name, (&constructor).into(), Attributes::HIDDEN);
    (constructor, prototype)
}

/// Defines getters of a class, each with the value it has for one of its objects.
macro_rules! getters {
    ($prototype:expr, $class:ty, |$it:ident| { $($name:literal => $value:expr,)* }) => {
        $($prototype.getter($name, |call| {
            let $it = $crate::builtins::temporal::this::<$class>(call, $name)?;
            Ok($crate::Value::from($value))
        });)*
    };
}
use getters;

/// Defines the getters of a class with whole dates.
macro_rules! date_getters {
    ($prototype:expr, $class:ty) => {
        $crate::builtins::temporal::getters!($prototype, $class, |it| {
            "calendarId" => it.calendar().identifier(),
            "era" => it.era().map(|era| Value::from(era.as_str())),
            "eraYear" => it.era_year(),
            "year" => it.year(),
            "month" => u32::from(it.month()),
            "monthCode" => it.month_code().as_str(),
            "day" => u32::from(it.day()),
            "dayOfWeek" => u32::from(it.day_of_week()),
            "dayOfYear" => u32::from(it.day_of_year()),
            "weekOfYear" => it.week_of_year().map(u32::from),
            "yearOfWeek" => it.year_of_week(),
            "daysInWeek" => u32::from(it.days_in_week()),
            "daysInMonth" => u32::from(it.days_in_month()),
            "daysInYear" => u32::from(it.days_in_year()),
            "monthsInYear" => u32::from(it.months_in_year()),
            "inLeapYear" => it.in_leap_year(),
        });
    };
}
use date_getters;

/// Defines the getters of a class with a time.
macro_rules! time_getters {
    ($prototype:expr, $class:ty) => {
        $crate::builtins::temporal::getters!($prototype, $class, |it| {
            "hour" => u32::from(it.hour()),
            "minute" => u32::from(it.minute()),
            "second" => u32::from(it.second()),
            "millisecond" => u32::from(it.millisecond()),
            "microsecond" => u32::from(it.microsecond()),
            "nanosecond" => u32::from(it.nanosecond()),
        });
    };
}
use time_getters;

/// The Number for the result of a comparison.
#[expect(clippy::unnecessary_wraps, reason = "methods end with it")]
fn ordering(ordering: std::cmp::Ordering) -> Completion {
    Ok((ordering as i32).into())
}

/// Gets a property of an object, or of options that were left out.
fn get(object: &Value, key: &str) -> Completion {
    match object {
        Value::Undefined => Ok(Value::Undefined),
        object => get_v(object, &key.into()),
    }
}

/// `ToIntegerWithTruncation`.
fn to_integer_with_truncation(value: &Value) -> Completion<f64> {
    let number = to_number(value)?;
    if number.is_finite() {
        // `-0` is `0`.
        Ok(number.trunc() + 0.0)
    } else {
        Err(error::range_error("Expected a finite number"))
    }
}

/// `ToIntegerIfIntegral`.
fn to_integer_if_integral(value: &Value) -> Completion<f64> {
    let number = to_number(value)?;
    if number.is_finite() && number.fract() == 0.0 {
        Ok(number + 0.0)
    } else {
        Err(error::range_error("Expected an integer"))
    }
}

/// An argument of a constructor, which has to fit in the field it is for.
fn part<T: TryFrom<i64>>(value: f64) -> Completion<T> {
    #[expect(clippy::cast_possible_truncation, reason = "saturates")]
    T::try_from(value as i64).map_err(|_| error::range_error("Date or time value out of range"))
}

/// An argument of a constructor that may be left out.
fn part_or<T: TryFrom<i64>>(value: &Value, default: T) -> Completion<T> {
    match value {
        Value::Undefined => Ok(default),
        value => part(to_integer_with_truncation(value)?),
    }
}

fn not_a_string(value: &Value, what: &str) -> Throw {
    error::type_error(&format!(
        "{what} must be a string: {}",
        error::describe(value)
    ))
}

/// The text of a String. A `/` can only be in the name of a time zone, and `temporal_rs` doesn't
/// mind if a digit or sign is after it.
fn string(value: &Value, what: &str) -> Completion<String> {
    let Value::String(text) = value else {
        return Err(not_a_string(value, what));
    };
    let text = text.to_string();
    let is_leading = |first: char| first.is_ascii_alphabetic() || matches!(first, '.' | '_');
    if text
        .split('/')
        .skip(1)
        .any(|part| !part.starts_with(is_leading))
    {
        return Err(error::range_error(&format!("{what} is invalid: {text}")));
    }
    Ok(text)
}

/// The text of a String that may name a calendar. `temporal_rs` takes `islamic` for
/// `islamic-civil`, but ECMA-402 only has it in `Intl.DateTimeFormat`.
fn string_with_calendar(value: &Value, what: &str) -> Completion<String> {
    let text = string(value, what)?;
    let named = text
        .split_once("u-ca=")
        .map_or(&*text, |(_, rest)| rest.split(']').next().unwrap_or(rest));
    if named.eq_ignore_ascii_case("islamic") {
        return Err(error::range_error("Unknown calendar: islamic"));
    }
    Ok(text)
}

/// `ToPrimitive` of something that has to become a String.
fn primitive_string(value: &Value, what: &str) -> Completion<String> {
    string(&to_primitive(value, Hint::String)?, what)
}

/// The calendar argument of a constructor: only a name.
fn calendar_argument(value: &Value) -> Completion<Calendar> {
    match value {
        Value::Undefined => Ok(Calendar::ISO),
        value => calendar_of_name(&string_with_calendar(value, "Calendar")?),
    }
}

/// `CanonicalizeCalendar`.
fn calendar_of_name(name: &str) -> Completion<Calendar> {
    check(Calendar::try_from_utf8(name.as_bytes()))
}

/// `ToTemporalCalendarIdentifier`.
fn to_calendar(value: &Value) -> Completion<Calendar> {
    if let Some(calendar) = slots(value).and_then(TemporalSlots::calendar) {
        return Ok(calendar.clone());
    }
    check(string_with_calendar(value, "Calendar")?.parse())
}

/// Two dates have no difference if their calendars aren't the same.
fn same_calendar(one: &Calendar, two: &Calendar) -> Completion<()> {
    if one == two {
        return Ok(());
    }
    Err(error::range_error("The calendars have to be the same"))
}

/// `GetTemporalCalendarIdentifierWithISODefault`.
fn calendar_of(item: &Value) -> Completion<Calendar> {
    if let Some(calendar) = slots(item).and_then(TemporalSlots::calendar) {
        return Ok(calendar.clone());
    }
    match get(item, "calendar")? {
        Value::Undefined => Ok(Calendar::ISO),
        calendar => to_calendar(&calendar),
    }
}

/// `ToTemporalTimeZoneIdentifier`.
fn to_time_zone(value: &Value) -> Completion<TimeZone> {
    if let Some(TemporalSlots::ZonedDateTime(it)) = slots(value) {
        return Ok(*it.time_zone());
    }
    let text = string(value, "Time zone")?;
    check(TimeZone::try_from_str_with_provider(
        &text,
        provider::zones(),
    ))
}

/// The argument of `with`: an object that is none of `Temporal`'s and has neither a calendar nor
/// a time zone (`RejectTemporalLikeObject`).
fn partial_argument<'v>(call: &'v Call<'_>) -> Completion<&'v Value> {
    let item = call.borrowed(0);
    if item.as_object().is_none() {
        return Err(error::type_error(
            "Expected an object with fields to change",
        ));
    }
    let is_own = slots(item)
        .is_some_and(|it| !matches!(it, TemporalSlots::Duration(_) | TemporalSlots::Instant(_)));
    if is_own || !get(item, "calendar")?.is_undefined() || !get(item, "timeZone")?.is_undefined() {
        return Err(error::type_error(
            "Fields to change can't include a calendar or a time zone",
        ));
    }
    Ok(item)
}

pub(super) fn set_up(realm: &Intrinsics) {
    let temporal = Object::create(Some(realm.object_prototype.clone()));
    temporal.to_string_tag("Temporal");
    now::set_up(&temporal);
    plain_date::set_up(&temporal);
    plain_time::set_up(&temporal);
    plain_date_time::set_up(&temporal);
    zoned_date_time::set_up(&temporal);
    duration::set_up(&temporal);
    instant::set_up(&temporal);
    plain_year_month::set_up(&temporal);
    plain_month_day::set_up(&temporal);
    realm.define_global("Temporal", temporal.into());
}
