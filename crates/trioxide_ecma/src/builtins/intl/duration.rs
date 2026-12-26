//! `Intl.DurationFormat` (ECMA-402 §13).

use std::cell::OnceCell;

use icu_locale::Locale;

use super::{
    IntlSlots, Service, canonicalize_locale_list, data,
    decimal::{Amount, Decimal, DigitOptions},
    define_class,
    list::ListFormat,
    locale_matcher,
    number::{Formatter, Kind, Settings, Style},
    number_option, options_object, prototypes, record, resolve_numbering, slots, string_option,
    supported_locales_of, type_option,
};
use crate::{
    Call, Completion, JsString, Object, Value,
    builtins::{Slots, create_from_constructor, incompatible_receiver},
    create_array_from_list, error, get_v, to_number,
};

const NAME: &str = "Intl.DurationFormat";

/// How a unit is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnitStyle {
    /// `long`, `short` or `narrow`.
    Named(&'static str),
    Numeric,
    TwoDigit,
    /// As a part of the seconds, or of the unit that is a thousand times it.
    Fractional,
}

impl UnitStyle {
    fn of(name: &'static str) -> Self {
        match name {
            "numeric" => Self::Numeric,
            "2-digit" => Self::TwoDigit,
            name => Self::Named(name),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Named(name) => name,
            Self::Numeric | Self::Fractional => "numeric",
            Self::TwoDigit => "2-digit",
        }
    }

    fn is_numeric(self) -> bool {
        matches!(self, Self::Numeric | Self::TwoDigit)
    }
}

/// A unit's options.
#[derive(Debug, Clone, Copy)]
struct UnitOptions {
    style: UnitStyle,
    is_always: bool,
}

/// The units, from the largest to the smallest, with the option for how each is displayed.
const UNITS: [(&str, &str); 10] = [
    ("years", "yearsDisplay"),
    ("months", "monthsDisplay"),
    ("weeks", "weeksDisplay"),
    ("days", "daysDisplay"),
    ("hours", "hoursDisplay"),
    ("minutes", "minutesDisplay"),
    ("seconds", "secondsDisplay"),
    ("milliseconds", "millisecondsDisplay"),
    ("microseconds", "microsecondsDisplay"),
    ("nanoseconds", "nanosecondsDisplay"),
];
const DAYS: usize = 3;
const HOURS: usize = 4;
const MINUTES: usize = 5;
const SECONDS: usize = 6;
const MILLISECONDS: usize = 7;
const NANOSECONDS: usize = 9;

/// How many nanoseconds the units from days on have.
const LENGTHS: [i128; 7] = [
    86_400_000_000_000,
    3_600_000_000_000,
    60_000_000_000,
    1_000_000_000,
    1_000_000,
    1_000,
    1,
];

/// The internal slots of an `Intl.DurationFormat`.
#[derive(Debug)]
pub(crate) struct DurationFormat {
    base: Locale,
    locale: String,
    system: String,
    style: &'static str,
    units: [UnitOptions; 10],
    fractional_digits: Option<i32>,
    separator: &'static str,
    list: ListFormat,
    /// Made when each is first needed.
    formatters: [OnceCell<Formatter>; 10],
}

/// A Duration Record: how many of each unit there are, all with the same sign.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Duration([i128; 10]);

/// A part, and the unit it is of.
type Part = (Kind, JsString, Option<&'static str>);

/// Reads numbers with one of the designators each, in order.
fn read_numbers(
    mut text: &str,
    designators: &[u8],
    mut set: impl FnMut(usize, f64, Option<&str>) -> Option<()>,
) -> Option<()> {
    let mut next = 0;
    while !text.is_empty() {
        let end = text.find(|c: char| !matches!(c, '0'..='9' | '.' | ','))?;
        let designator = text.as_bytes()[end].to_ascii_uppercase();
        let place = designators[next..]
            .iter()
            .position(|own| *own == designator)?;
        next += place + 1;
        let number = &text[..end];
        text = &text[end + 1..];
        let (whole, fraction) = match number.split_once(['.', ',']) {
            // Only the last one may have a fraction.
            Some((whole, fraction)) if text.is_empty() => (whole, Some(fraction)),
            Some(_) => return None,
            None => (number, None),
        };
        if whole.is_empty() {
            return None;
        }
        set(next - 1, whole.parse().ok()?, fraction)?;
    }
    Some(())
}

impl Duration {
    /// `IsValidDuration`, for whole numbers.
    fn new(values: [f64; 10]) -> Option<Self> {
        const LIMIT: i128 = (1 << 53) * 1_000_000_000;
        let mut own = [0; 10];
        for (index, value) in values.into_iter().enumerate() {
            // More than any unit may have, but not too much to calculate with.
            if value.abs() > 1e25 {
                return None;
            }
            #[expect(clippy::cast_possible_truncation, reason = "checked")]
            let value = value as i128;
            if index < DAYS && value.abs() >= 1 << 32 {
                return None;
            }
            own[index] = value;
        }
        let has_both = own.iter().any(|value| *value < 0) && own.iter().any(|value| *value > 0);
        let total: i128 = own[DAYS..].iter().zip(LENGTHS).map(|(n, ns)| n * ns).sum();
        (!has_both && total.abs() < LIMIT).then_some(Self(own))
    }

    fn is_negative(&self) -> bool {
        self.0.iter().any(|value| *value < 0)
    }

    /// `DurationToFractional`: a unit with all smaller ones as its fraction.
    fn with_fraction(&self, unit: usize) -> Decimal {
        let own = &self.0[unit..];
        let lengths = &LENGTHS[unit - DAYS..];
        let total: i128 = own.iter().zip(lengths).map(|(n, ns)| n * ns).sum();
        Decimal::parse(&format!("{total}e-{}", 3 * (NANOSECONDS - unit)))
    }

    /// `ParseTemporalDurationString`.
    fn parse(text: &str) -> Option<Self> {
        let (sign, text) = match text.as_bytes().first()? {
            b'-' => (-1, &text[1..]),
            b'+' => (1, &text[1..]),
            _ => (1, text),
        };
        let text = text.strip_prefix(['P', 'p'])?;
        let (date, time) = match text.split_once(['T', 't']) {
            Some((_, "")) => return None,
            Some((date, time)) => (date, time),
            None if text.is_empty() => return None,
            None => (text, ""),
        };
        let mut values = [0.0; 10];
        read_numbers(date, b"YMWD", |index, value, fraction| {
            values[index] = value;
            fraction.is_none().then_some(())
        })?;
        read_numbers(time, b"HMS", |index, value, fraction| {
            values[HOURS + index] = value;
            let Some(fraction) = fraction else {
                return Some(());
            };
            let is_valid =
                (1..=9).contains(&fraction.len()) && fraction.bytes().all(|b| b.is_ascii_digit());
            if !is_valid {
                return None;
            }
            // In nanoseconds.
            let mut rest = format!("{fraction:0<9}").parse::<u64>().ok()?
                * [3600, 60, 1].get(index).copied()?;
            for (unit, length) in [60_000_000_000, 1_000_000_000, 1_000_000, 1_000, 1]
                .into_iter()
                .enumerate()
                .skip(index)
            {
                #[expect(clippy::cast_precision_loss, reason = "less than a thousand")]
                let count = (rest / length) as f64;
                rest %= length;
                values[MINUTES + unit] += count;
            }
            Some(())
        })?;
        Self::new(values.map(|value| value * f64::from(sign)))
    }

    #[cfg(feature = "temporal")]
    fn of_temporal(value: &Value) -> Option<Self> {
        use crate::builtins::temporal::TemporalSlots;

        let Slots::Temporal(slots) = value.as_object()?.slots() else {
            return None;
        };
        let TemporalSlots::Duration(own) = &**slots else {
            return None;
        };
        Some(Self([
            own.years().into(),
            own.months().into(),
            own.weeks().into(),
            own.days().into(),
            own.hours().into(),
            own.minutes().into(),
            own.seconds().into(),
            own.milliseconds().into(),
            own.microseconds(),
            own.nanoseconds(),
        ]))
    }

    /// `ToDurationRecord`.
    fn read(value: &Value) -> Completion<Self> {
        #[cfg(feature = "temporal")]
        if let Some(own) = Self::of_temporal(value) {
            return Ok(own);
        }
        let invalid = || error::range_error("Invalid duration");
        match value {
            Value::String(text) => return Self::parse(&text.to_string()).ok_or_else(invalid),
            Value::Object(_) => {}
            _ => {
                return Err(error::type_error(
                    "Duration argument must be an object or a string",
                ));
            }
        }
        let mut names: Vec<(usize, &str)> =
            UNITS.iter().map(|(name, _)| *name).enumerate().collect();
        names.sort_unstable_by_key(|(_, name)| *name);
        let mut values = [0.0; 10];
        let mut is_empty = true;
        for (index, name) in names {
            let own = get_v(value, &name.into())?;
            if own.is_undefined() {
                continue;
            }
            is_empty = false;
            // `ToIntegerIfIntegral`.
            let own = to_number(&own)?;
            if !own.is_finite() || own.fract() != 0.0 {
                return Err(error::range_error(&format!(
                    "Invalid duration: {name} must be an integer"
                )));
            }
            values[index] = own;
        }
        if is_empty {
            return Err(error::type_error(
                "Duration argument has none of a duration's fields",
            ));
        }
        Self::new(values).ok_or_else(invalid)
    }
}

/// `GetDurationUnitOptions`.
fn unit_options(
    options: &Value,
    unit: usize,
    base: &'static str,
    previous: Option<UnitStyle>,
) -> Completion<UnitOptions> {
    let (name, display_name) = UNITS[unit];
    let styles = ["long", "short", "narrow", "numeric", "2-digit"];
    let styles = match unit {
        ..HOURS => &styles[..3],
        HOURS..=SECONDS => &styles,
        _ => &styles[..4],
    };
    let is_time = matches!(unit, HOURS..=SECONDS);
    let follows_numeric = previous.is_some_and(|own| !matches!(own, UnitStyle::Named(_)));
    let (mut style, is_always) = match string_option(options, name, styles, NAME)? {
        Some(style) => (UnitStyle::of(style), true),
        None if base == "digital" => {
            let style = if unit < HOURS { "short" } else { "numeric" };
            (UnitStyle::of(style), is_time)
        }
        None if follows_numeric => (UnitStyle::Numeric, matches!(unit, MINUTES | SECONDS)),
        None => (UnitStyle::Named(base), false),
    };
    let mut display = if is_always { "always" } else { "auto" };
    if unit >= MILLISECONDS && style == UnitStyle::Numeric {
        style = UnitStyle::Fractional;
        display = "auto";
    }
    let display =
        string_option(options, display_name, &["auto", "always"], NAME)?.unwrap_or(display);
    // `ValidateDurationUnitStyle`.
    let is_valid = match previous {
        _ if style == UnitStyle::Fractional && display == "always" => false,
        Some(UnitStyle::Fractional) => style == UnitStyle::Fractional,
        Some(UnitStyle::Numeric | UnitStyle::TwoDigit) => !matches!(style, UnitStyle::Named(_)),
        _ => true,
    };
    if !is_valid {
        return Err(error::range_error(&format!(
            "Invalid style or display of {name} for {NAME}"
        )));
    }
    if matches!(unit, MINUTES | SECONDS) && previous.is_some_and(UnitStyle::is_numeric) {
        style = UnitStyle::TwoDigit;
    }
    Ok(UnitOptions {
        style,
        is_always: display == "always",
    })
}

fn create(call: &Call<'_>) -> Completion<DurationFormat> {
    let requested = canonicalize_locale_list(call.borrowed(0))?;
    let options = options_object(call.argument(1))?;
    locale_matcher(&options, NAME)?;
    let system = type_option(&options, "numberingSystem")?;
    let (locale, base, system) = resolve_numbering(&requested, system);
    let styles = ["long", "short", "narrow", "digital"];
    let style = string_option(&options, "style", &styles, NAME)?.unwrap_or("short");
    let mut units = [UnitOptions {
        style: UnitStyle::Numeric,
        is_always: false,
    }; 10];
    let mut previous = None;
    for (unit, own) in units.iter_mut().enumerate() {
        *own = unit_options(&options, unit, style, previous)?;
        if unit >= HOURS {
            previous = Some(own.style);
        }
    }
    let fractional_digits = number_option(&options, "fractionalDigits", 0, 9)?;
    let tag = base.to_string();
    Ok(DurationFormat {
        locale: locale.to_string(),
        style,
        units,
        fractional_digits,
        separator: data::system_value(&tag, "symbols", &system)
            .and_then(|symbols| symbols.split(data::FIELD).nth(11))
            .filter(|separator| !separator.is_empty())
            .unwrap_or(":"),
        list: ListFormat::new(
            &[base.clone().into()],
            "unit",
            if style == "digital" { "short" } else { style },
        )?,
        base,
        system,
        formatters: Default::default(),
    })
}

/// `Temporal.Duration.prototype.toLocaleString`.
#[cfg(all(feature = "intl-dates", feature = "temporal"))]
pub(in crate::builtins) fn to_locale_string(call: &Call<'_>) -> Completion {
    create(call)?.text(&Duration::read(call.this)?)
}

impl DurationFormat {
    fn text(&self, duration: &Duration) -> Completion {
        let parts = self.parts(duration)?.into_iter();
        let text: String = parts.map(|(_, text, _)| text.to_string()).collect();
        Ok(text.as_str().into())
    }

    /// Whether the units after one are its fraction.
    fn has_fraction(&self, unit: usize) -> bool {
        self.units
            .get(unit + 1)
            .is_some_and(|next| next.style == UnitStyle::Fractional)
    }

    /// The name of a unit for number formats.
    fn singular(unit: usize) -> &'static str {
        UNITS[unit].0.trim_end_matches('s')
    }

    fn formatter(&self, unit: usize) -> Completion<&Formatter> {
        if let Some(formatter) = self.formatters[unit].get() {
            return Ok(formatter);
        }
        let UnitOptions { style, .. } = self.units[unit];
        let mut digits = DigitOptions::read(&Value::Undefined, (0, 0), false, NAME)?;
        if self.has_fraction(unit) {
            digits.minimum_fraction = self.fractional_digits.unwrap_or(0);
            digits.maximum_fraction = self.fractional_digits.unwrap_or(9);
            digits.mode = "trunc";
        }
        if style == UnitStyle::TwoDigit {
            digits.minimum_integer = 2;
        }
        let (style, grouping) = match style {
            UnitStyle::Named(display) => (
                Style::Unit {
                    name: Self::singular(unit).into(),
                    display,
                },
                Some("auto"),
            ),
            _ => (Style::Decimal, None),
        };
        let settings = Settings {
            style,
            digits,
            grouping,
            notation: "standard",
            compact_display: "short",
            sign_display: "auto",
        };
        let formatter = Formatter::new(&self.base, &self.system, settings, false);
        Ok(self.formatters[unit].get_or_init(|| formatter))
    }

    /// `PartitionDurationFormatPattern`.
    fn parts(&self, duration: &Duration) -> Completion<Vec<Part>> {
        let mut elements: Vec<Vec<Part>> = Vec::new();
        // Only the first number has a sign.
        let mut needs_sign = duration.is_negative();
        let mut is_after_numeric = false;
        for (unit, own) in self.units.iter().enumerate() {
            let has_fraction = self.has_fraction(unit);
            let mut value = if has_fraction {
                duration.with_fraction(unit)
            } else {
                Decimal::parse(&duration.0[unit].to_string())
            };
            // Minutes of zero are there between hours and seconds.
            let is_between = unit == MINUTES
                && is_after_numeric
                && (self.units[SECONDS].is_always
                    || duration.0[SECONDS..].iter().any(|value| *value != 0));
            if !value.is_zero() || own.is_always || is_between {
                value.is_negative = std::mem::take(&mut needs_sign);
                let singular = Self::singular(unit);
                let number = self.formatter(unit)?.format(&Amount::Finite(value));
                let number = number
                    .into_iter()
                    .map(|(kind, text)| (kind, text.as_str().into(), Some(singular)));
                match elements.last_mut().filter(|_| is_after_numeric) {
                    Some(last) => {
                        last.push(("literal", self.separator.into(), None));
                        last.extend(number);
                    }
                    None => elements.push(number.collect()),
                }
                is_after_numeric |= own.style.is_numeric();
            }
            if has_fraction {
                break;
            }
        }
        // `ListFormatParts`.
        let texts: Vec<JsString> = elements
            .iter()
            .map(|parts| {
                let text: String = parts.iter().map(|(_, text, _)| text.to_string()).collect();
                text.as_str().into()
            })
            .collect();
        let mut elements = elements.into_iter();
        let mut parts = Vec::new();
        for (is_element, text) in self.list.parts(&texts) {
            if is_element {
                parts.extend(elements.next().unwrap_or_default());
            } else {
                parts.push(("literal", text, None));
            }
        }
        Ok(parts)
    }
}

fn this_format<'v>(call: &Call<'v>, method: &str) -> Completion<&'v DurationFormat> {
    match slots(call.this) {
        Some(IntlSlots::Duration(format)) => Ok(format),
        _ => Err(incompatible_receiver(
            &format!("{NAME}.prototype.{method}"),
            call.this,
        )),
    }
}

pub(super) fn set_up(intl: &Object) {
    let prototype = &prototypes().duration;
    let constructor = define_class(intl, "DurationFormat", prototype, |call| {
        if call.new_target.is_none() {
            return create_from_constructor(call, NAME, &prototypes().duration, Slots::Ordinary)
                .map(Value::from);
        }
        let slots = Slots::Intl(Box::new(IntlSlots::Duration(Box::new(create(call)?))));
        Ok(create_from_constructor(call, NAME, &prototypes().duration, slots)?.into())
    });
    constructor.methods(&[("supportedLocalesOf", 1, |call| {
        supported_locales_of(call, Service::Any, NAME)
    })]);
    prototype.methods(&[
        ("resolvedOptions", 0, |call| {
            let own = this_format(call, "resolvedOptions")?;
            let mut properties: Vec<(&str, Value)> = vec![
                ("locale", own.locale.as_str().into()),
                ("numberingSystem", own.system.as_str().into()),
                ("style", own.style.into()),
            ];
            for ((name, display_name), options) in UNITS.into_iter().zip(&own.units) {
                let display = if options.is_always { "always" } else { "auto" };
                properties.push((name, options.style.name().into()));
                properties.push((display_name, display.into()));
            }
            if let Some(digits) = own.fractional_digits {
                properties.push(("fractionalDigits", digits.into()));
            }
            Ok(record(&properties))
        }),
        ("format", 1, |call| {
            let own = this_format(call, "format")?;
            own.text(&Duration::read(call.borrowed(0))?)
        }),
        ("formatToParts", 1, |call| {
            let own = this_format(call, "formatToParts")?;
            let parts = own.parts(&Duration::read(call.borrowed(0))?)?;
            let parts = parts.into_iter().map(|(kind, text, unit)| {
                let mut properties: Vec<(&str, Value)> =
                    vec![("type", kind.into()), ("value", text.into())];
                if let Some(unit) = unit {
                    properties.push(("unit", unit.into()));
                }
                record(&properties)
            });
            Ok(create_array_from_list(parts).into())
        }),
    ]);
}

#[cfg(test)]
mod tests {
    use super::Duration;

    #[test]
    fn durations_are_read_from_strings() {
        let parse = |text| Duration::parse(text).map(|own| own.0);
        assert_eq!(
            parse("P1Y2M3W4DT5H6M7.008009010S"),
            Some([1, 2, 3, 4, 5, 6, 7, 8, 9, 10])
        );
        assert_eq!(parse("-pt1.5h"), Some([0, 0, 0, 0, -1, -30, 0, 0, 0, 0]));
        assert_eq!(parse("+PT0,51M"), Some([0, 0, 0, 0, 0, 0, 30, 600, 0, 0]));
        assert_eq!(parse("P2W"), Some([0, 0, 2, 0, 0, 0, 0, 0, 0, 0]));
        for text in [
            "",
            "P",
            "PT",
            "P1",
            "P1DT",
            "1D",
            "P1D1Y",
            "P1.5D",
            "PT1.5H1M",
            "PT1.S",
            "PT.5S",
            "PT1.0000000001S",
            "P1H",
            "P-1D",
            "P4294967296Y",
            "P1Y1Y",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }
}
