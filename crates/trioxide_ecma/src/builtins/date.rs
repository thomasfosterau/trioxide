//! `Date` (ECMA-262 §21.4).

use std::cell::{Cell, OnceCell};

use jiff::{
    SignedDuration, Timestamp,
    civil::DateTime,
    tz::{AmbiguousOffset, TimeZone},
};

use crate::{
    Attributes, Call, Completion, Hint, JsString, Object, Symbol, Value,
    builtins::Slots,
    builtins::create_from_constructor,
    error, function, key,
    realm::{IntrinsicFunction, Intrinsics, intrinsics},
    to_number, to_primitive, to_string,
};

const MS_PER_DAY: f64 = 86_400_000.0;

const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const LONG_DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// A time value split into its parts.
#[derive(Debug, Clone, Copy)]
pub(super) struct Fields {
    pub(super) year: f64,
    pub(super) month: usize,
    pub(super) day: f64,
    pub(super) hour: f64,
    pub(super) minute: f64,
    pub(super) second: f64,
    pub(super) millisecond: f64,
    pub(super) weekday: usize,
}

impl Fields {
    fn as_array(self) -> [f64; 7] {
        #[expect(clippy::cast_precision_loss, reason = "a month")]
        let month = self.month as f64;
        [
            self.year,
            month,
            self.day,
            self.hour,
            self.minute,
            self.second,
            self.millisecond,
        ]
    }

    fn month_name(self) -> &'static str {
        MONTHS[self.month]
    }

    fn day_name(self) -> &'static str {
        DAYS[self.weekday]
    }
}

/// `YearFromTime`, `MonthFromTime` and the rest, for a finite time value.
///
/// Inlined, so that a caller that needs one part only pays for that.
#[expect(
    clippy::inline_always,
    clippy::cast_possible_truncation,
    reason = "time values are integers under 2^53"
)]
#[inline(always)]
pub(super) fn fields(t: f64) -> Fields {
    let t = t as i64;
    let days = t.div_euclid(86_400_000);
    let ms = t.rem_euclid(86_400_000) as u32;
    let (year, month, day) = day_of_calendar(days);
    Fields {
        year: f64::from(year),
        month: month as usize,
        day: f64::from(day),
        hour: f64::from(ms / 3_600_000),
        minute: f64::from(ms / 60_000 % 60),
        second: f64::from(ms / 1000 % 60),
        millisecond: f64::from(ms % 1000),
        weekday: (days + 4).rem_euclid(7) as usize,
    }
}

/// The year, the month from 0 and the day of the month that is this many days after 1 January 1970.
///
/// As in Neri and Schneider's "Euclidean affine functions and their application to calendar
/// algorithms", which finds quotients and remainders by multiplying.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    reason = "days are at most 10^8 away from 1970"
)]
#[inline]
fn day_of_calendar(days: i64) -> (i32, u32, u32) {
    /// How many times 400 years, all as long, to add so that nothing is negative.
    const ERAS: u32 = 700;
    // Days and years count from 1 March, so that a leap day is the last of its year.
    let days = (days + i64::from(ERAS * 146_097 + 719_468)) as u32;
    let quarters = 4 * days + 3;
    let century = quarters / 146_097;
    let day_of_century = quarters % 146_097 / 4;
    let scaled = 2_939_745 * u64::from(4 * day_of_century + 3);
    let year_of_century = (scaled >> 32) as u32;
    let day_of_year = scaled as u32 / 2_939_745 / 4;
    let scaled = 2141 * day_of_year + 197_913;
    let (month, day) = (scaled >> 16, (scaled & 0xffff) / 2141 + 1);
    let is_next_year = day_of_year >= 306;
    let year = 100 * century + year_of_century + u32::from(is_next_year);
    // `month` is 3 for March and 13 for January.
    let month = if is_next_year { month - 13 } else { month - 1 };
    (year as i32 - 400 * ERAS as i32, month, day)
}

/// `MakeTime`.
fn make_time(hour: f64, minute: f64, second: f64, ms: f64) -> f64 {
    if !(hour.is_finite() && minute.is_finite() && second.is_finite() && ms.is_finite()) {
        return f64::NAN;
    }
    hour.trunc() * 3_600_000.0 + minute.trunc() * 60_000.0 + second.trunc() * 1000.0 + ms.trunc()
}

/// `MakeDay`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "years are checked first"
)]
fn make_day(year: f64, month: f64, day: f64) -> f64 {
    if !(year.is_finite() && month.is_finite() && day.is_finite()) {
        return f64::NAN;
    }
    let (year, month) = (year.trunc(), month.trunc());
    let year = year + (month / 12.0).floor();
    if year.abs() > 400_000.0 {
        return f64::NAN;
    }
    let month = month.rem_euclid(12.0) as i64;
    let year = year as i64 - i64::from(month < 2);
    let shifted_month = (month + 10) % 12;
    let year_of_era = year.rem_euclid(400);
    let day_of_era =
        year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + (153 * shifted_month + 2) / 5;
    let days = year.div_euclid(400) * 146_097 + day_of_era - 719_468;
    days as f64 + day.trunc() - 1.0
}

/// `MakeDate`.
fn make_date(day: f64, time: f64) -> f64 {
    day * MS_PER_DAY + time
}

/// `MakeFullYear`.
fn make_full_year(year: f64) -> f64 {
    let truncated = year.trunc();
    if (0.0..=99.0).contains(&truncated) {
        1900.0 + truncated
    } else {
        truncated
    }
}

/// `TimeClip`.
pub(super) fn time_clip(time: f64) -> f64 {
    if time.is_finite() && time.abs() <= 8.64e15 {
        time.trunc() + 0.0
    } else {
        f64::NAN
    }
}

fn from_parts(parts: &[f64; 7]) -> f64 {
    make_date(
        make_day(parts[0], parts[1], parts[2]),
        make_time(parts[3], parts[4], parts[5], parts[6]),
    )
}

thread_local!(static ZONE: OnceCell<TimeZone> = const { OnceCell::new() });

fn with_zone<T>(action: impl FnOnce(&TimeZone) -> T) -> T {
    ZONE.with(|zone| action(zone.get_or_init(TimeZone::system)))
}

/// The instant whose offset stands for `t`'s, in the years the time zone database covers.
fn timestamp(t: f64) -> Timestamp {
    #[expect(clippy::cast_possible_truncation, reason = "clamped")]
    let ms = t.clamp(-3e14, 2.5e14) as i64;
    Timestamp::from_millisecond(ms).unwrap_or_default()
}

/// The offset of the local time zone between two of its changes, all in milliseconds.
#[derive(Clone, Copy)]
struct Period {
    /// The first time value that has it.
    start: f64,
    /// The first after it that doesn't.
    end: f64,
    offset: f64,
}

thread_local! {
    /// The one that was needed last, which most often is needed again.
    static PERIOD: Cell<Period> = const {
        Cell::new(Period { start: f64::NAN, end: f64::NAN, offset: 0.0 })
    };
}

/// `GetNamedTimeZoneOffsetNanoseconds` of the local time zone, in milliseconds.
#[inline]
fn offset_at(t: f64) -> f64 {
    let period = PERIOD.get();
    if t >= period.start && t < period.end {
        return period.offset;
    }
    find_offset(t)
}

fn find_offset(t: f64) -> f64 {
    let period = with_zone(|zone| Period::around(zone, t));
    if t >= period.start && t < period.end {
        PERIOD.set(period);
    }
    period.offset
}

impl Period {
    /// The one that a time value is in, or the nearest that is known.
    fn around(zone: &TimeZone, t: f64) -> Self {
        #[expect(clippy::cast_precision_loss, reason = "under 2^53")]
        let time_of = |it: Timestamp| it.as_millisecond() as f64;
        let at = timestamp(t);
        let next = zone.following(at).next();
        let after = at.saturating_add(SignedDuration::from_nanos(1));
        let last = after.ok().and_then(|it| zone.preceding(it).next());
        Self {
            // All before the first change that is known have the same, as have all after the last.
            start: last.map_or(f64::NEG_INFINITY, |it| time_of(it.timestamp())),
            end: next.map_or(f64::INFINITY, |it| time_of(it.timestamp())),
            offset: f64::from(zone.to_offset(at).seconds()) * 1000.0,
        }
    }
}

/// `Date.prototype.getTimezoneOffset` of a time value.
#[inline]
pub(super) fn timezone_offset(t: f64) -> f64 {
    // There is no -0.
    if t.is_nan() {
        t
    } else {
        0.0 - offset_at(t) / 60_000.0
    }
}

/// `LocalTime`.
#[inline]
pub(super) fn local_time(t: f64) -> f64 {
    t + offset_at(t)
}

/// `UTC`.
fn utc(t: f64) -> f64 {
    if !t.is_finite() {
        return f64::NAN;
    }
    let civil: DateTime = TimeZone::UTC.to_datetime(timestamp(t));
    let offset = match with_zone(|zone| zone.to_ambiguous_timestamp(civil).offset()) {
        AmbiguousOffset::Unambiguous { offset } => offset,
        AmbiguousOffset::Gap { before, .. } | AmbiguousOffset::Fold { before, .. } => before,
    };
    t - f64::from(offset.seconds()) * 1000.0
}

/// The long English name of the zone in effect at `t`, or its offset if it isn't a common one.
fn zone_name(t: f64) -> String {
    with_zone(|zone| {
        let info = zone.to_offset_info(timestamp(t));
        let region = zone.iana_name().unwrap_or_default();
        let is_in = |area: &str| region.starts_with(area);
        let name = match info.abbreviation() {
            "UTC" | "Etc/UTC" => "Coordinated Universal Time",
            "GMT" => "Greenwich Mean Time",
            "BST" if is_in("Europe/") => "British Summer Time",
            "IST" if is_in("Asia/Kolkata") || is_in("Asia/Calcutta") => "India Standard Time",
            "IST" if is_in("Europe/Dublin") => "Irish Standard Time",
            "WET" => "Western European Standard Time",
            "WEST" => "Western European Summer Time",
            "CET" => "Central European Standard Time",
            "CEST" => "Central European Summer Time",
            "EET" => "Eastern European Standard Time",
            "EEST" => "Eastern European Summer Time",
            "MSK" => "Moscow Standard Time",
            "EST" => "Eastern Standard Time",
            "EDT" => "Eastern Daylight Time",
            "CST" if is_in("Asia/") => "China Standard Time",
            "CST" => "Central Standard Time",
            "CDT" => "Central Daylight Time",
            "MST" => "Mountain Standard Time",
            "MDT" => "Mountain Daylight Time",
            "PST" if is_in("America/") => "Pacific Standard Time",
            "PDT" => "Pacific Daylight Time",
            "AKST" => "Alaska Standard Time",
            "AKDT" => "Alaska Daylight Time",
            "HST" => "Hawaii-Aleutian Standard Time",
            "JST" => "Japan Standard Time",
            "KST" => "Korean Standard Time",
            "HKT" => "Hong Kong Standard Time",
            "SAST" => "South Africa Standard Time",
            "AWST" => "Australian Western Standard Time",
            "ACST" => "Australian Central Standard Time",
            "ACDT" => "Australian Central Daylight Time",
            "AEST" => "Australian Eastern Standard Time",
            "AEDT" => "Australian Eastern Daylight Time",
            "NZST" => "New Zealand Standard Time",
            "NZDT" => "New Zealand Daylight Time",
            _ => {
                let (sign, hours, minutes) = split_offset(info.offset().seconds());
                return format!("GMT{sign}{hours:02}:{minutes:02}");
            }
        };
        name.to_owned()
    })
}

fn split_offset(seconds: i32) -> (char, i32, i32) {
    let minutes = seconds.abs() / 60;
    (
        if seconds < 0 { '-' } else { '+' },
        minutes / 60,
        minutes % 60,
    )
}

fn padded_year(year: f64) -> String {
    if year < 0.0 {
        format!("-{:04}", -year)
    } else {
        format!("{year:04}")
    }
}

/// `DateString`, of a local time.
fn date_string(it: Fields) -> String {
    format!(
        "{} {} {:02} {}",
        it.day_name(),
        it.month_name(),
        it.day,
        padded_year(it.year)
    )
}

/// `TimeString` and `TimeZoneString`.
fn time_string(t: f64, it: Fields) -> String {
    #[expect(clippy::cast_possible_truncation, reason = "at most a day")]
    let (sign, hours, minutes) = split_offset((offset_at(t) / 1000.0) as i32);
    format!(
        "{:02}:{:02}:{:02} GMT{sign}{hours:02}{minutes:02} ({})",
        it.hour,
        it.minute,
        it.second,
        zone_name(t)
    )
}

/// `ToDateString`.
fn to_date_string(t: f64) -> String {
    if t.is_nan() {
        return INVALID.to_owned();
    }
    let it = fields(local_time(t));
    format!("{} {}", date_string(it), time_string(t, it))
}

const INVALID: &str = "Invalid Date";

/// `Date.prototype.toISOString` of a valid time value.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the parts of a date are small, and its year has at most six digits"
)]
pub(crate) fn iso_string(t: f64) -> Option<JsString> {
    if !t.is_finite() {
        return None;
    }
    let it = fields(t);
    let mut text = *b"+000000-00-00T00:00:00.000Z";
    let mut write = |end: usize, mut number: u32| {
        let mut at = end;
        while number > 0 {
            at -= 1;
            text[at] = b'0' + (number % 10) as u8;
            number /= 10;
        }
    };
    write(7, it.year.abs() as u32);
    write(10, it.month as u32 + 1);
    write(13, it.day as u32);
    write(16, it.hour as u32);
    write(19, it.minute as u32);
    write(22, it.second as u32);
    write(26, it.millisecond as u32);
    if it.year < 0.0 {
        text[0] = b'-';
    }
    let has_sign = !(0.0..=9999.0).contains(&it.year);
    Some(JsString::from_latin1(&[
        &text[if has_sign { 0 } else { 3 }..]
    ]))
}

/// The date in the `en-US` locale, for programs without the `intl-dates` feature.
#[cfg(not(feature = "intl-dates"))]
fn locale_date(it: Fields) -> String {
    let year = if it.year > 0.0 {
        it.year.to_string()
    } else {
        format!("{} B", 1.0 - it.year)
    };
    format!("{}/{}/{year}", it.month + 1, it.day)
}

#[cfg(not(feature = "intl-dates"))]
fn locale_time(it: Fields) -> String {
    let half = if it.hour < 12.0 { "AM" } else { "PM" };
    let hour = if it.hour % 12.0 == 0.0 {
        12.0
    } else {
        it.hour % 12.0
    };
    format!("{hour}:{:02}:{:02} {half}", it.minute, it.second)
}

/// Formats as `Intl.DateTimeFormat` does.
#[cfg(feature = "intl-dates")]
fn locale_string(call: &Call<'_>, has_date: bool, has_time: bool) -> Completion {
    use super::intl::{DateFields, date_to_locale_string};

    let t = this_time(call.this)?;
    if t.is_nan() {
        return Ok(INVALID.into());
    }
    let fields = match (has_date, has_time) {
        (true, true) => DateFields::Any,
        (true, false) => DateFields::Date,
        _ => DateFields::Time,
    };
    date_to_locale_string(call, t, fields)
}

/// Formats in the `en-US` locale.
#[cfg(not(feature = "intl-dates"))]
fn locale_string(call: &Call<'_>, has_date: bool, has_time: bool) -> Completion {
    let mut t = this_time(call.this)?;
    if t.is_nan() {
        return Ok(INVALID.into());
    }
    let options = call.argument(1);
    let zone = if options.is_undefined() {
        Value::Undefined
    } else {
        crate::get_v_at(&options, crate::site!("timeZone"))?
    };
    if zone.is_undefined() {
        t = local_time(t);
    } else {
        let name = to_string(&zone)?.to_string();
        let zone = TimeZone::get(&name)
            .map_err(|_| error::range_error(&format!("Invalid time zone specified: {name}")))?;
        t += f64::from(zone.to_offset(timestamp(t)).seconds()) * 1000.0;
    }
    let it = fields(t);
    Ok(match (has_date, has_time) {
        (true, true) => format!("{}, {}", locale_date(it), locale_time(it)),
        (true, false) => locale_date(it),
        _ => locale_time(it),
    }
    .into())
}

/// The current time.
pub(super) fn now() -> f64 {
    #[expect(clippy::cast_precision_loss, reason = "under 2^53")]
    let ms = Timestamp::now().as_millisecond() as f64;
    ms
}

#[inline]
pub(super) fn slot(value: &Value) -> Option<&Cell<f64>> {
    match value {
        Value::Object(object) if let Slots::Date(cell) = object.slots() => Some(cell),
        _ => None,
    }
}

/// `thisTimeValue`.
fn this_slot(value: &Value) -> Completion<&Cell<f64>> {
    slot(value).ok_or_else(|| error::type_error("this is not a Date object."))
}

fn this_time(value: &Value) -> Completion<f64> {
    Ok(this_slot(value)?.get())
}

fn construct(call: &Call<'_>) -> Completion {
    if call.new_target.is_none() {
        return Ok(to_date_string(now()).into());
    }
    let time = match call.arguments {
        [] => now(),
        [value] => {
            if let Some(time) = slot(value) {
                time.get()
            } else {
                match to_primitive(value, Hint::Default)? {
                    Value::String(text) => parse(&text.to_string()),
                    value => time_clip(to_number(&value)?),
                }
            }
        }
        _ => time_clip(utc(from_arguments(call)?)),
    };
    let slots = Slots::Date(Cell::new(time));
    Ok(create_from_constructor(call, "Date", &intrinsics().date_prototype, slots)?.into())
}

/// The time value of the arguments of `new Date(…)` and `Date.UTC(…)`.
fn from_arguments(call: &Call<'_>) -> Completion<f64> {
    let mut parts = [f64::NAN, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
    for (part, argument) in parts.iter_mut().zip(call.arguments) {
        *part = to_number(argument)?;
    }
    parts[0] = make_full_year(parts[0]);
    Ok(from_parts(&parts))
}

/// `Date.prototype.set…`: sets up to `count` parts, starting with the one at `start`.
fn set(call: &Call<'_>, start: usize, count: usize, is_local: bool) -> Completion {
    let cell = this_slot(call.this)?;
    let time = cell.get();
    let mut values = Vec::new();
    for index in 0..count.min(call.arguments.len().max(1)) {
        values.push(to_number(call.borrowed(index))?);
    }
    // Only a year can make an invalid date valid.
    let time = if time.is_nan() && start == 0 {
        0.0
    } else if time.is_nan() {
        return Ok(f64::NAN.into());
    } else if is_local {
        local_time(time)
    } else {
        time
    };
    let mut parts = fields(time).as_array();
    parts[start..start + values.len()].copy_from_slice(&values);
    let date = from_parts(&parts);
    let time = time_clip(if is_local { utc(date) } else { date });
    cell.set(time);
    Ok(time.into())
}

fn get(call: &Call<'_>, is_local: bool, part: fn(Fields) -> f64) -> Completion {
    let time = this_time(call.this)?;
    if time.is_nan() {
        return Ok(f64::NAN.into());
    }
    Ok(part(fields(if is_local { local_time(time) } else { time })).into())
}

#[expect(clippy::cast_precision_loss, reason = "small integers")]
fn set_up_parts(prototype: &Object) {
    prototype.methods(&[
        ("getDate", 0, |call| get(call, true, |it| it.day)),
        ("getDay", 0, |call| get(call, true, |it| it.weekday as f64)),
        ("getFullYear", 0, |call| get(call, true, |it| it.year)),
        ("getHours", 0, |call| get(call, true, |it| it.hour)),
        ("getMilliseconds", 0, |call| {
            get(call, true, |it| it.millisecond)
        }),
        ("getMinutes", 0, |call| get(call, true, |it| it.minute)),
        ("getMonth", 0, |call| get(call, true, |it| it.month as f64)),
        ("getSeconds", 0, |call| get(call, true, |it| it.second)),
        ("getUTCDate", 0, |call| get(call, false, |it| it.day)),
        ("getUTCDay", 0, |call| {
            get(call, false, |it| it.weekday as f64)
        }),
        ("getUTCFullYear", 0, |call| get(call, false, |it| it.year)),
        ("getUTCHours", 0, |call| get(call, false, |it| it.hour)),
        ("getUTCMilliseconds", 0, |call| {
            get(call, false, |it| it.millisecond)
        }),
        ("getUTCMinutes", 0, |call| get(call, false, |it| it.minute)),
        ("getUTCMonth", 0, |call| {
            get(call, false, |it| it.month as f64)
        }),
        ("getUTCSeconds", 0, |call| get(call, false, |it| it.second)),
        ("getYear", 0, |call| get(call, true, |it| it.year - 1900.0)),
        ("setDate", 1, |call| set(call, 2, 1, true)),
        ("setFullYear", 3, |call| set(call, 0, 3, true)),
        ("setHours", 4, |call| set(call, 3, 4, true)),
        ("setMilliseconds", 1, |call| set(call, 6, 1, true)),
        ("setMinutes", 3, |call| set(call, 4, 3, true)),
        ("setMonth", 2, |call| set(call, 1, 2, true)),
        ("setSeconds", 2, |call| set(call, 5, 2, true)),
        ("setUTCDate", 1, |call| set(call, 2, 1, false)),
        ("setUTCFullYear", 3, |call| set(call, 0, 3, false)),
        ("setUTCHours", 4, |call| set(call, 3, 4, false)),
        ("setUTCMilliseconds", 1, |call| set(call, 6, 1, false)),
        ("setUTCMinutes", 3, |call| set(call, 4, 3, false)),
        ("setUTCMonth", 2, |call| set(call, 1, 2, false)),
        ("setUTCSeconds", 2, |call| set(call, 5, 2, false)),
    ]);
}

pub(super) fn set_up(realm: &Intrinsics) {
    let prototype = &realm.date_prototype;
    let constructor = realm.constructor("Date", 7, prototype, construct);
    realm.set_function(IntrinsicFunction::date, constructor.clone());
    constructor.methods(&[
        ("now", 0, |_| Ok(now().into())),
        ("parse", 1, |call| {
            Ok(parse(&to_string(call.borrowed(0))?.to_string()).into())
        }),
        ("UTC", 7, |call| Ok(time_clip(from_arguments(call)?).into())),
    ]);
    set_up_parts(prototype);
    prototype.methods(&[
        ("getTime", 0, |call| Ok(this_time(call.this)?.into())),
        ("getTimezoneOffset", 0, |call| {
            let time = this_time(call.this)?;
            Ok(timezone_offset(time).into())
        }),
        ("setYear", 1, |call| {
            let cell = this_slot(call.this)?;
            let time = cell.get();
            let year = make_full_year(to_number(call.borrowed(0))?);
            let mut parts = fields(if time.is_nan() { 0.0 } else { local_time(time) }).as_array();
            parts[0] = year;
            let time = time_clip(utc(from_parts(&parts)));
            cell.set(time);
            Ok(time.into())
        }),
        ("setTime", 1, |call| {
            let cell = this_slot(call.this)?;
            let time = time_clip(to_number(call.borrowed(0))?);
            cell.set(time);
            Ok(time.into())
        }),
        ("toDateString", 0, |call| {
            let time = this_time(call.this)?;
            Ok(if time.is_nan() {
                INVALID.into()
            } else {
                date_string(fields(local_time(time))).into()
            })
        }),
        ("toISOString", 0, |call| {
            iso_string(this_time(call.this)?)
                .map(Into::into)
                .ok_or_else(|| error::range_error("Invalid time value"))
        }),
        ("toJSON", 1, |call| {
            let object: Value = crate::to_object(call.this)?.into();
            let time = to_primitive(&object, Hint::Number)?;
            if matches!(time, Value::Number(time) if !time.get().is_finite()) {
                return Ok(Value::Null);
            }
            crate::invoke(&object, &key!("toISOString"), &[])
        }),
        ("toLocaleDateString", 0, |call| {
            locale_string(call, true, false)
        }),
        ("toLocaleString", 0, |call| locale_string(call, true, true)),
        ("toLocaleTimeString", 0, |call| {
            locale_string(call, false, true)
        }),
        ("toString", 0, |call| {
            Ok(to_date_string(this_time(call.this)?).into())
        }),
        ("toTimeString", 0, |call| {
            let time = this_time(call.this)?;
            Ok(if time.is_nan() {
                INVALID.into()
            } else {
                time_string(time, fields(local_time(time))).into()
            })
        }),
        ("valueOf", 0, |call| Ok(this_time(call.this)?.into())),
    ]);
    #[cfg(feature = "temporal")]
    prototype.methods(&[("toTemporalInstant", 0, |call| {
        super::temporal::instant_from_milliseconds(this_time(call.this)?)
    })]);
    let to_utc_string = function::builtin("toUTCString", 0, |call| {
        let time = this_time(call.this)?;
        if time.is_nan() {
            return Ok(INVALID.into());
        }
        let it = fields(time);
        Ok(format!(
            "{}, {:02} {} {} {:02}:{:02}:{:02} GMT",
            it.day_name(),
            it.day,
            it.month_name(),
            padded_year(it.year),
            it.hour,
            it.minute,
            it.second
        )
        .into())
    });
    for name in ["toUTCString", "toGMTString"] {
        prototype.define(name, (&to_utc_string).into(), Attributes::HIDDEN);
    }
    let to_primitive = function::builtin(Symbol::to_primitive(), 1, |call| {
        let Value::Object(object) = call.this else {
            return Err(super::incompatible_receiver(
                "Date.prototype [ @@toPrimitive ]",
                call.this,
            ));
        };
        let hint = match call.argument(0) {
            Value::String(hint) if hint == *"default" || hint == *"string" => Hint::String,
            Value::String(hint) if hint == *"number" => Hint::Number,
            hint => {
                return Err(error::type_error(&format!(
                    "Invalid hint: {}",
                    error::describe(&hint)
                )));
            }
        };
        crate::operations::ordinary_to_primitive(object, hint)
    });
    prototype.define(
        Symbol::to_primitive(),
        to_primitive.into(),
        Attributes::CONFIGURABLE,
    );
}

/// `Date.parse`: the specification's format, then what V8 also accepts.
fn parse(text: &str) -> f64 {
    // There is no year -0.
    if text.starts_with("-000000") {
        return f64::NAN;
    }
    time_clip(
        parse_iso(text)
            .or_else(|| parse_legacy(text))
            .unwrap_or(f64::NAN),
    )
}

/// Reads fixed-width numbers.
#[derive(Debug)]
struct Digits<'t>(&'t [u8]);

impl Digits<'_> {
    fn number(&mut self, width: usize) -> Option<f64> {
        let digits = self.0.get(..width)?;
        let mut value = 0.0;
        for digit in digits {
            if !digit.is_ascii_digit() {
                return None;
            }
            value = value * 10.0 + f64::from(digit - b'0');
        }
        self.0 = &self.0[width..];
        Some(value)
    }

    fn eat(&mut self, byte: u8) -> bool {
        let is_next = self.0.first() == Some(&byte);
        if is_next {
            self.0 = &self.0[1..];
        }
        is_next
    }
}

/// The Date Time String Format (§21.4.1.32).
fn parse_iso(text: &str) -> Option<f64> {
    let mut digits = Digits(text.as_bytes());
    let year = if digits.eat(b'+') {
        digits.number(6)?
    } else if digits.eat(b'-') {
        let year = digits.number(6)?;
        if year == 0.0 {
            return None;
        }
        -year
    } else {
        digits.number(4)?
    };
    let mut parts = [year, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
    if digits.eat(b'-') {
        let month = digits.number(2)?;
        if !(1.0..=12.0).contains(&month) {
            return None;
        }
        parts[1] = month - 1.0;
        if digits.eat(b'-') {
            parts[2] = digits.number(2)?;
            if !(1.0..=31.0).contains(&parts[2]) {
                return None;
            }
        }
    }
    if digits.0.is_empty() {
        return Some(from_parts(&parts));
    }
    if !(digits.eat(b'T') || digits.eat(b't') || digits.eat(b' ')) {
        return None;
    }
    parts[3] = digits.number(2)?;
    if !digits.eat(b':') {
        return None;
    }
    parts[4] = digits.number(2)?;
    if digits.eat(b':') {
        parts[5] = digits.number(2)?;
        if digits.eat(b'.') {
            let mut scale = 100.0;
            let mut count = 0;
            while let Some(digit) = digits.number(1) {
                parts[6] += digit * scale;
                scale /= 10.0;
                count += 1;
            }
            if count == 0 {
                return None;
            }
            parts[6] = (parts[6] + 1e-9).floor();
        }
    }
    let is_midnight = parts[3..] == [24.0, 0.0, 0.0, 0.0];
    if (parts[3] > 23.0 && !is_midnight) || parts[4] > 59.0 || parts[5] > 59.0 {
        return None;
    }
    let time = from_parts(&parts);
    if digits.0.is_empty() {
        return Some(utc(time));
    }
    if digits.eat(b'Z') || digits.eat(b'z') {
        return digits.0.is_empty().then_some(time);
    }
    let sign = if digits.eat(b'+') {
        1.0
    } else if digits.eat(b'-') {
        -1.0
    } else {
        return None;
    };
    let hours = digits.number(2)?;
    digits.eat(b':');
    let minutes = digits.number(2)?;
    if !digits.0.is_empty() || hours > 23.0 || minutes > 59.0 {
        return None;
    }
    Some(time - sign * (hours * 60.0 + minutes) * 60_000.0)
}

/// What `Date.parse` has read of a date in V8's fallback format.
#[derive(Debug, Default)]
struct Legacy {
    date: Vec<f64>,
    time: Vec<f64>,
    month: Option<f64>,
    is_afternoon: Option<bool>,
    /// Minutes east of UTC.
    offset: Option<f64>,
}

/// The dates other than ISO's that V8 reads: a month's name or `/` between numbers, a time with
/// `:`, a zone's name or offset, and text in parentheses that means nothing.
fn parse_legacy(text: &str) -> Option<f64> {
    let bytes = text.as_bytes();
    let mut found = Legacy::default();
    let mut index = 0;
    // A year of six digits can be negative. V8 reads dates like ISO's first.
    if let Some(digits) = text.strip_prefix('-').and_then(|it| it.get(..6))
        && digits.bytes().all(|it| it.is_ascii_digit())
        && !bytes.get(7).is_some_and(u8::is_ascii_digit)
    {
        found.date.push(-digits.parse::<f64>().ok()?);
        index = 7 + usize::from(bytes.get(7) == Some(&b'-'));
    }
    let run = |from: usize, test: fn(&u8) -> bool| {
        from + bytes[from..].iter().take_while(|byte| test(byte)).count()
    };
    while let Some(&byte) = bytes.get(index) {
        match byte {
            b'(' => {
                let mut depth = 0;
                while let Some(&byte) = bytes.get(index) {
                    depth += i32::from(byte == b'(') - i32::from(byte == b')');
                    index += 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
            b'0'..=b'9' => {
                let end = run(index, u8::is_ascii_digit);
                let value: f64 = text[index..end].parse().ok()?;
                let next = bytes.get(end).copied();
                if next == Some(b':')
                    || (!found.time.is_empty()
                        && index > 0
                        && matches!(bytes[index - 1], b':' | b'.'))
                {
                    if bytes[index.saturating_sub(1)] == b'.' && index > 0 {
                        let fraction: f64 = format!("0.{}", &text[index..end]).parse().ok()?;
                        found.time.resize(3, 0.0);
                        found.time.push((fraction * 1000.0).floor());
                    } else {
                        found.time.push(value);
                        let is_z = next.is_some_and(|it| it.eq_ignore_ascii_case(&b'z'));
                        let is_z = is_z && run(end, u8::is_ascii_alphabetic) == end + 1;
                        let ends = matches!(next, None | Some(b':' | b'.' | b'+' | b'-'))
                            || next.is_some_and(|it| it.is_ascii_whitespace());
                        if !ends && !is_z {
                            return None;
                        }
                    }
                    index = end + usize::from(matches!(next, Some(b':' | b'.')));
                } else if found.date.len() == 3 {
                    return None;
                } else {
                    found.date.push(value);
                    index = end + usize::from(matches!(next, Some(b'/' | b'-')));
                }
            }
            b'+' | b'-' if found.offset == Some(0.0) || !found.time.is_empty() => {
                let sign = if byte == b'-' { -1.0 } else { 1.0 };
                let end = run(index + 1, u8::is_ascii_digit);
                let digits = &text[index + 1..end];
                let value: f64 = digits.parse().ok()?;
                let mut minutes = if digits.len() > 2 {
                    (value / 100.0).floor() * 60.0 + value % 100.0
                } else {
                    value * 60.0
                };
                index = end;
                if digits.len() <= 2 && bytes.get(end) == Some(&b':') {
                    let end = run(index + 1, u8::is_ascii_digit);
                    minutes += text[index + 1..end].parse::<f64>().ok()?;
                    index = end;
                }
                found.offset = Some(sign * minutes);
            }
            b'+' | b'-' | b')' if !found.date.is_empty() => return None,
            byte if byte.is_ascii_alphabetic() => {
                let end = run(index, u8::is_ascii_alphabetic);
                word(&mut found, &text[index..end].to_ascii_lowercase())?;
                index = end + usize::from(found.month.is_some() && bytes.get(end) == Some(&b'-'));
            }
            byte if byte.is_ascii() => index += 1,
            _ => return None,
        }
    }
    legacy_time(&found)
}

fn word(found: &mut Legacy, word: &str) -> Option<()> {
    let is_prefix_of = |name: &str| word.len() >= 3 && word[..3] == name[..3].to_ascii_lowercase();
    match word {
        "am" => found.is_afternoon = Some(false),
        "pm" => found.is_afternoon = Some(true),
        "z" | "gmt" | "utc" | "ut" => found.offset = Some(0.0),
        "edt" => found.offset = Some(-240.0),
        "est" | "cdt" => found.offset = Some(-300.0),
        "cst" | "mdt" => found.offset = Some(-360.0),
        "mst" | "pdt" => found.offset = Some(-420.0),
        "pst" => found.offset = Some(-480.0),
        _ => {
            if let Some(month) = MONTHS.iter().position(|name| is_prefix_of(name)) {
                #[expect(clippy::cast_precision_loss, reason = "a month")]
                let month = month as f64;
                found.month = Some(month);
            } else if !LONG_DAYS.iter().any(|name| is_prefix_of(name)) && !found.date.is_empty() {
                // V8 skips unknown words only before the first number.
                return None;
            }
        }
    }
    Some(())
}

fn legacy_time(found: &Legacy) -> Option<f64> {
    let first = *found.date.first()?;
    let at = |index: usize| found.date.get(index).copied().unwrap_or(1.0);
    let is_day = (1.0..=31.0).contains(&first);
    let (year, month, day) = match found.month {
        Some(month) if is_day => (at(1), month, first),
        Some(month) => (first, month, at(1)),
        None if is_day => (at(2), first - 1.0, at(1)),
        None => (first, at(1) - 1.0, at(2)),
    };
    if !(0.0..=11.0).contains(&month) || !(1.0..=31.0).contains(&day) {
        return None;
    }
    let year = match year {
        year if (0.0..=49.0).contains(&year) => 2000.0 + year,
        year if (50.0..=99.0).contains(&year) => 1900.0 + year,
        year => year,
    };
    let part = |index: usize| found.time.get(index).copied().unwrap_or(0.0);
    let mut hour = part(0);
    if let Some(is_afternoon) = found.is_afternoon {
        if !(1.0..=12.0).contains(&hour) {
            return None;
        }
        hour = hour % 12.0 + if is_afternoon { 12.0 } else { 0.0 };
    }
    if hour > 24.0 || part(1) > 59.0 || part(2) > 59.0 {
        return None;
    }
    let time = from_parts(&[year, month, day, hour, part(1), part(2), part(3)]);
    Some(match found.offset {
        Some(offset) => time - offset * 60_000.0,
        None => utc(time),
    })
}

/// A new `Date`.
pub(crate) fn create(time: f64) -> Object {
    Object::with_slots(
        Some(intrinsics().date_prototype.clone()),
        Slots::Date(Cell::new(time)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_have_the_parts_that_make_them() {
        // Every day of the years around 1970, some of all others, and the first and last ones.
        let near = -400_000..400_000;
        let far = (-100_000_000..=100_000_000).step_by(997);
        let ends = [-100_000_000, 100_000_000];
        for days in near.chain(far).chain(ends) {
            let (year, month, day) = day_of_calendar(days);
            assert!(month < 12 && (1..=31).contains(&day), "{days}");
            let made = make_day(year.into(), month.into(), day.into());
            #[expect(clippy::cast_precision_loss, reason = "under 2^53")]
            let expected = days as f64;
            assert!(made.to_bits() == (expected + 0.0).to_bits(), "{days}");
            let (_, next_month, next_day) = day_of_calendar(days + 1);
            let is_next = if next_day == 1 {
                next_month == (month + 1) % 12
            } else {
                (next_month, next_day) == (month, day + 1)
            };
            assert!(is_next, "{days}");
        }
    }

    #[test]
    fn a_period_has_one_offset() {
        const DAY: f64 = 86_400_000.0;
        let zones = [
            "AEST-10AEDT,M10.1.0,M4.1.0/3",
            "EST5EDT,M3.2.0,M11.1.0",
            "UTC0",
        ];
        for name in zones {
            let zone = TimeZone::posix(name).expect("a valid rule");
            let offset_of = |t| f64::from(zone.to_offset(timestamp(t)).seconds()) * 1000.0;
            // Twice a day's length and a bit, so that the times of day vary.
            let times = (-20_000..20_000).map(|it| f64::from(it) * 2.01 * DAY);
            let mut changes = 0;
            for t in times {
                let period = Period::around(&zone, t);
                assert!(period.start <= t && t < period.end, "{name} at {t}");
                assert_eq!(period.offset, offset_of(t), "{name} at {t}");
                if period.start.is_finite() {
                    changes += 1;
                    assert_eq!(offset_of(period.start), period.offset);
                    assert_ne!(offset_of(period.start - 1.0), period.offset);
                }
                if period.end.is_finite() {
                    assert_eq!(offset_of(period.end - 1.0), period.offset);
                    assert_ne!(offset_of(period.end), period.offset);
                }
            }
            assert_eq!(changes > 0, name != "UTC0");
        }
    }
}
