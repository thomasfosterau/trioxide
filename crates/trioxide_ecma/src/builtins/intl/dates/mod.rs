//! `Intl.DateTimeFormat` (ECMA-402 §11).

mod calendar;
mod format;
mod pattern;
mod range;
mod zone;

use std::{
    cell::{OnceCell, RefCell},
    rc::Rc,
};

use icu_locale::{Locale, extensions::unicode};
use rustc_hash::FxHashMap;

use self::{
    format::{Digits, Formatter, Part, calendar_value},
    pattern::{Generator, Item, Patterns, items},
    range::{Range, Source},
    zone::Zone,
};
use super::{
    IntlSlots, Service, boolean_option, canonicalize_locale_list, chain, data, define_class,
    keyword,
    locale::{hour_cycle, region},
    locale_matcher, lookup, number_option, prototypes, record, resolve_keyword, resolve_numbering,
    set_keyword, slots, string_option, supported_locales_of, type_option, unwrap,
};
use crate::{
    Call, Completion, Object, Value,
    builtins::{Slots, incompatible_receiver},
    create_array_from_list, error,
    function::{closure, get_prototype_from_constructor},
    get_v, to_number, to_object, to_string,
    trace::{Trace, Tracer},
};

const NAME: &str = "Intl.DateTimeFormat";

/// The internal slots of an `Intl.DateTimeFormat`.
#[derive(Debug)]
pub(crate) struct DateTimeFormat {
    locale: String,
    system: String,
    hour_cycle: Option<&'static str>,
    date_style: Option<&'static str>,
    time_style: Option<&'static str>,
    formatter: Rc<Formatter>,
    /// Made when a range is first asked for.
    range: OnceCell<Range>,
    /// The function `format` returns.
    format: OnceCell<Object>,
}

impl Trace for DateTimeFormat {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        if let Some(format) = self.format.get() {
            format.trace(tracer);
        }
    }
}

/// The fields that a format needs, or gets if it asks for none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::builtins) enum Fields {
    Date,
    Time,
    Any,
}

const WIDTHS: &[&str] = &["narrow", "short", "long"];
const NUMERIC: &[&str] = &["2-digit", "numeric"];
const STYLES: &[&str] = &["full", "long", "medium", "short"];
const HOUR_CYCLES: &[&str] = &["h11", "h12", "h23", "h24"];

/// An option for a field with its values, and the letters in a skeleton for each of them.
struct Component {
    name: &'static str,
    values: &'static [&'static str],
    letters: &'static [&'static str],
}

/// The components in the order in which their options are read. The hour's letter is that of
/// the hour cycle.
const COMPONENTS: [Component; 10] = [
    Component {
        name: "weekday",
        values: WIDTHS,
        letters: &["EEEEE", "EEE", "EEEE"],
    },
    Component {
        name: "era",
        values: WIDTHS,
        letters: &["GGGGG", "GGG", "GGGG"],
    },
    Component {
        name: "year",
        values: NUMERIC,
        letters: &["yy", "y"],
    },
    Component {
        name: "month",
        values: &["narrow", "short", "long", "2-digit", "numeric"],
        letters: &["MMMMM", "MMM", "MMMM", "MM", "M"],
    },
    Component {
        name: "day",
        values: NUMERIC,
        letters: &["dd", "d"],
    },
    Component {
        name: "dayPeriod",
        values: WIDTHS,
        letters: &["BBBBB", "B", "BBBB"],
    },
    Component {
        name: "hour",
        values: NUMERIC,
        letters: &["jj", "j"],
    },
    Component {
        name: "minute",
        values: NUMERIC,
        letters: &["mm", "m"],
    },
    Component {
        name: "second",
        values: NUMERIC,
        letters: &["ss", "s"],
    },
    Component {
        name: "timeZoneName",
        values: &[
            "short",
            "long",
            "shortOffset",
            "longOffset",
            "shortGeneric",
            "longGeneric",
        ],
        letters: &["z", "zzzz", "O", "OOOO", "v", "vvvv"],
    },
];

fn hour_letter(cycle: &str) -> char {
    match cycle {
        "h11" => 'K',
        "h12" => 'h',
        "h24" => 'k',
        _ => 'H',
    }
}

/// The fields of the options, as a skeleton with `j` for the hour.
struct Requested {
    skeleton: String,
    has_date: bool,
    has_time: bool,
    /// Whether an option was given that `dateStyle` and `timeStyle` can't be with.
    is_explicit: bool,
}

fn components(options: &Value) -> Completion<Requested> {
    let mut own = Requested {
        skeleton: String::new(),
        has_date: false,
        has_time: false,
        is_explicit: false,
    };
    for component in &COMPONENTS {
        if component.name == "timeZoneName"
            && let Some(digits) = number_option(options, "fractionalSecondDigits", 1, 3)?
        {
            own.has_time = true;
            own.is_explicit = true;
            own.skeleton.extend(std::iter::repeat_n(
                'S',
                usize::try_from(digits).unwrap_or(1),
            ));
        }
        let Some(value) = string_option(options, component.name, component.values, NAME)? else {
            continue;
        };
        own.is_explicit = true;
        match component.name {
            "weekday" | "year" | "month" | "day" => own.has_date = true,
            "dayPeriod" | "hour" | "minute" | "second" => own.has_time = true,
            _ => {}
        }
        let index = component.values.iter().position(|own| *own == value);
        own.skeleton
            .push_str(component.letters[index.unwrap_or_default()]);
    }
    Ok(own)
}

/// The calendar of a request, or else the usual one of the locale's region.
fn resolve_calendar(
    locale: &mut Locale,
    base: &Locale,
    keywords: &unicode::Keywords,
    option: Option<String>,
) -> String {
    let normalize = |name: String| match &*name {
        // The one that depends on where the moon is seen has no definition to calculate it by.
        "islamic" => "islamic-tbla".into(),
        "gregorian" => "gregory".into(),
        "ethiopic-amete-alem" => "ethioaa".into(),
        "islamicc" => "islamic-civil".into(),
        _ => name,
    };
    let mut keywords = keywords.clone();
    if keyword(&keywords, unicode::key!("ca")).as_deref() == Some("islamic")
        && let Ok(value) = "islamic-tbla".parse()
    {
        keywords.set(unicode::key!("ca"), value);
    }
    resolve_keyword(
        locale,
        &keywords,
        unicode::key!("ca"),
        option.map(normalize),
        |name| calendar::is_known(name),
    )
    .unwrap_or_else(|| {
        data::find("und", &format!("calendars {}", region(base)))
            .and_then(|own| own.split(data::FIELD).next())
            .unwrap_or("gregory")
            .into()
    })
}

/// A field of the four lengths of a style.
fn styled(locale: &str, calendar: &str, key: &str, style: &str) -> Option<&'static str> {
    let index = STYLES.iter().position(|own| *own == style)?;
    calendar_value(locale, calendar, key)?
        .split(data::FIELD)
        .nth(index)
}

/// The locale whose patterns a calendar has. ISO 8601 only has the root's.
fn pattern_locale<'l>(locale: &'l str, calendar: &str) -> &'l str {
    if calendar == "iso8601" { "und" } else { locale }
}

/// The generator of a calendar's patterns, with those of one locale and the names of another.
fn generator(patterns: &str, locale: &str, calendar: &str, system: &str) -> Rc<Generator> {
    thread_local!(static KNOWN: RefCell<FxHashMap<String, Rc<Generator>>> = RefCell::default());
    let key = format!("{locale} {calendar} {system}");
    if let Some(known) = KNOWN.with_borrow(|known| known.get(&key).cloned()) {
        return known;
    }
    let find = |key: &str| calendar_value(patterns, calendar, key).unwrap_or_default();
    let find_own = |key: &str| calendar_value(locale, calendar, key).unwrap_or_default();
    let generator = Rc::new(Generator::new(&Patterns {
        date: find("date"),
        time: find("time"),
        available: find("available"),
        glue: find_own("at"),
        append: find_own("append"),
        names: data::find_in(data::Pack::Dates, locale, "fields").unwrap_or_default(),
        decimal: data::system_value(locale, "symbols", system)
            .and_then(|symbols| symbols.split(data::FIELD).next())
            .unwrap_or("."),
    }));
    KNOWN.with_borrow_mut(|known| known.insert(key, generator.clone()));
    generator
}

/// Writes the hours of a pattern in another hour cycle.
fn replace_hours(pattern: &mut [Item], cycle: &str) {
    for item in pattern {
        if let Item::Field(letter, _) = item
            && matches!(letter, 'h' | 'H' | 'k' | 'K')
        {
            *letter = hour_letter(cycle);
        }
    }
}

/// The letter of the hour in a pattern.
fn pattern_hour(pattern: &[Item]) -> Option<char> {
    pattern.iter().find_map(|item| match item {
        Item::Field(letter @ ('h' | 'H' | 'k' | 'K'), _) => Some(*letter),
        _ => None,
    })
}

/// The numbering system that a style's pattern asks for, as `y=jpanyear` or `hebr`.
fn numbering_override(systems: &'static str) -> Option<(char, &'static str)> {
    match systems.split_once('=') {
        Some((letter, system)) => Some((letter.chars().next()?, system)),
        None if systems.is_empty() => None,
        None => Some(('*', systems)),
    }
}

/// `CreateDateTimeFormat`.
fn create(
    locales: &Value,
    options: &Value,
    required: Fields,
    defaults: Fields,
) -> Completion<DateTimeFormat> {
    let requested = canonicalize_locale_list(locales)?;
    let options = match options {
        Value::Undefined => Value::Undefined,
        Value::Null => {
            return Err(error::type_error(&format!(
                "{NAME} called on null or undefined"
            )));
        }
        options => to_object(options)?.into(),
    };
    locale_matcher(&options, NAME)?;
    let calendar = type_option(&options, "calendar")?;
    let system = type_option(&options, "numberingSystem")?;
    let hour12 = boolean_option(&options, "hour12")?;
    let cycle = string_option(&options, "hourCycle", HOUR_CYCLES, NAME)?;

    let (mut locale, base, system) = resolve_numbering(&requested, system);
    let (_, keywords) = lookup(&requested, Service::Any);
    let calendar = resolve_calendar(&mut locale, &base, &keywords, calendar);
    let usual_cycle = hour_cycle(&base);
    let own_cycle = keyword(&keywords, unicode::key!("hc"))
        .and_then(|own| HOUR_CYCLES.iter().find(|cycle| **cycle == own).copied());
    let cycle = match hour12 {
        Some(true) => match usual_cycle {
            "h11" | "h12" => usual_cycle,
            _ if region(&base) == "JP" => "h11",
            _ => "h12",
        },
        Some(false) => "h23",
        None => cycle.or(own_cycle).unwrap_or(usual_cycle),
    };
    if own_cycle == Some(cycle) {
        set_keyword(&mut locale, unicode::key!("hc"), cycle);
    }

    let zone = match &options {
        Value::Undefined => Value::Undefined,
        options => get_v(options, &"timeZone".into())?,
    };
    let zone = if zone.is_undefined() {
        Zone::system()
    } else {
        let name = to_string(&zone)?.to_string();
        Zone::new(&name)
            .ok_or_else(|| error::range_error(&format!("Invalid time zone specified: {name}")))?
    };

    let mut fields = components(&options)?;
    string_option(&options, "formatMatcher", &["best fit", "basic"], NAME)?;
    let date_style = string_option(&options, "dateStyle", STYLES, NAME)?;
    let time_style = string_option(&options, "timeStyle", STYLES, NAME)?;

    let tag = base.to_string();
    // How a date and a time are put together, by the length of the date.
    let glue = calendar_value(&tag, &calendar, "at").unwrap_or_default();
    let pattern_locale = pattern_locale(&tag, &calendar);
    let generator = || generator(pattern_locale, &tag, &calendar, &system);
    let mut override_ = None;
    let pattern = if date_style.is_some() || time_style.is_some() {
        if fields.is_explicit {
            return Err(error::type_error("Invalid option : option"));
        }
        if required == Fields::Date && time_style.is_some() {
            return Err(error::type_error("Invalid option : timeStyle"));
        }
        if required == Fields::Time && date_style.is_some() {
            return Err(error::type_error("Invalid option : dateStyle"));
        }
        let find = |key, style| styled(pattern_locale, &calendar, key, style).unwrap_or_default();
        let date = date_style.map(|style| items(find("date", style)));
        let time = time_style.map(|style| items(find("time", style)));
        override_ = date_style.and_then(|style| numbering_override(find("systems", style)));
        let mut pattern = match (date, time) {
            (Some(date), Some(time)) => {
                let index = STYLES.iter().position(|own| Some(*own) == date_style);
                let glue = glue.split(data::FIELD).nth(index.unwrap_or(0));
                pattern::fill(glue.unwrap_or_default(), &[&time, &date])
            }
            (date, time) => date.or(time).unwrap_or_default(),
        };
        if pattern_hour(&pattern).is_some_and(|hour| hour != hour_letter(cycle)) {
            override_ = None;
            let skeleton: String = pattern
                .iter()
                .filter_map(|item| match item {
                    Item::Literal(_) | Item::Field('a' | 'b' | 'B', _) => None,
                    Item::Field('h' | 'H' | 'k' | 'K', length) => {
                        Some(hour_letter(cycle).to_string().repeat(*length))
                    }
                    Item::Field(letter, length) => Some(letter.to_string().repeat(*length)),
                })
                .collect();
            pattern = generator().best_pattern(&skeleton, true);
            replace_hours(&mut pattern, cycle);
        }
        pattern
    } else {
        let needs_defaults = match required {
            Fields::Date => !fields.has_date,
            Fields::Time => !fields.has_time,
            Fields::Any => !(fields.has_date || fields.has_time),
        };
        if needs_defaults && defaults != Fields::Time {
            fields.skeleton.push_str("yMd");
        }
        if needs_defaults && defaults != Fields::Date {
            fields.skeleton.push_str("jms");
        }
        let skeleton = fields
            .skeleton
            .replace('j', &hour_letter(cycle).to_string());
        let mut pattern = generator().best_pattern(&skeleton, true);
        replace_hours(&mut pattern, cycle);
        pattern
    };
    let formatter = Formatter {
        region: region(&base),
        digits: Digits::new(&tag, &system),
        locale: tag,
        calendar,
        zone: Rc::new(zone),
        pattern: Vec::new(),
        override_,
    };
    let hour_cycle = pattern_hour(&pattern).map(|_| cycle);
    let formatter = match override_ {
        Some(_) => Formatter {
            pattern,
            ..formatter
        },
        None => formatter.with_pattern(pattern),
    };
    Ok(DateTimeFormat {
        locale: locale.to_string(),
        hour_cycle,
        date_style,
        time_style,
        formatter: Rc::new(formatter),
        system,
        range: OnceCell::new(),
        format: OnceCell::new(),
    })
}

impl DateTimeFormat {
    /// `PartitionDateTimeRangePattern`, with the source of each part.
    /// Without them if both dates are written the same.
    fn range_parts(&self, call: &Call<'_>) -> Completion<Result<Vec<(Part, Source)>, f64>> {
        let ends = [call.argument(0), call.argument(1)];
        if ends.iter().any(Value::is_undefined) {
            return Err(error::type_error("Invalid time value"));
        }
        let ends = [to_number(&ends[0])?, to_number(&ends[1])?];
        let [start, end] = [time_clip(ends[0])?, time_clip(ends[1])?];
        let range = self.range.get_or_init(|| {
            let Formatter {
                locale, calendar, ..
            } = &*self.formatter;
            let patterns = pattern_locale(locale, calendar);
            let generator = generator(patterns, locale, calendar, &self.system);
            let glue = calendar_value(locale, "gregory", "glue").unwrap_or("{1} {0}");
            Range::new(patterns, &self.formatter, &generator, glue)
        });
        Ok(range.parts(start, end).ok_or(start))
    }
}

/// The time that a format's argument stands for: now, without one.
fn time(value: &Value) -> Completion<f64> {
    let time = match value {
        Value::Undefined => crate::builtins::date::now(),
        value => to_number(value)?,
    };
    time_clip(time)
}

fn time_clip(time: f64) -> Completion<f64> {
    if time.is_nan() || time.abs() > 8.64e15 {
        return Err(error::range_error("Invalid time value"));
    }
    Ok(time.trunc() + 0.0)
}

/// The text of a time.
fn text(formatter: &Formatter, time: f64) -> String {
    let parts = parts(formatter, time).into_iter();
    parts.map(|(_, text)| text).collect()
}

/// The parts of a time's text. V8 writes plain spaces for narrow ones, though not in ranges, and
/// Node 22 not in the parts, which ECMA-402 wants to be those of the text.
fn parts(formatter: &Formatter, time: f64) -> Vec<(&'static str, String)> {
    let mut parts = formatter.parts(time);
    for (_, text) in &mut parts {
        if text.contains('\u{202f}') {
            *text = text.replace('\u{202f}', " ");
        }
    }
    parts
}

/// `toLocaleString` and its like of a valid time value.
pub(in crate::builtins) fn date_to_locale_string(
    call: &Call<'_>,
    time: f64,
    fields: Fields,
) -> Completion {
    thread_local!(static DEFAULTS: [OnceCell<Rc<Formatter>>; 3] = const {
        [OnceCell::new(), OnceCell::new(), OnceCell::new()]
    });
    let (locales, options) = (call.argument(0), call.argument(1));
    let new = || Ok(create(&locales, &options, fields, fields)?.formatter);
    let formatter = if locales.is_undefined() && options.is_undefined() {
        let index = fields as usize;
        if let Some(formatter) = DEFAULTS.with(|own| own[index].get().cloned()) {
            formatter
        } else {
            let formatter: Rc<Formatter> = new()?;
            DEFAULTS.with(|own| own[index].get_or_init(|| formatter).clone())
        }
    } else {
        new()?
    };
    Ok(text(&formatter, time).into())
}

fn this_format<'v>(this: &'v Value, method: &str) -> Completion<&'v DateTimeFormat> {
    match slots(this) {
        Some(IntlSlots::DateTime(format)) => Ok(format),
        _ => Err(incompatible_receiver(method, this)),
    }
}

/// What V8 looks for in a pattern to tell its options, longest first. It finds them in the
/// pattern's texts too, such as a `d` in Spanish dates.
fn described(component: &Component, pattern: &str) -> Option<&'static str> {
    const TWO_DIGITS: usize = 0;
    let has = |letters: &str| pattern.contains(letters);
    let any = |letters: &[char], length: usize| {
        letters
            .iter()
            .any(|letter| has(&letter.to_string().repeat(length)))
    };
    let widths = |letters: &[char], lengths: [usize; 3]| {
        // The names' order in `WIDTHS`: narrow, short, long.
        [(5, 0), (4, 2), (3, 1)]
            .into_iter()
            .find(|(length, _)| any(letters, lengths[5 - length]))
            .map(|(_, index)| WIDTHS[index])
    };
    let numeric = |letters: &[char]| {
        letters.iter().find_map(|letter| {
            let two = any(&[*letter], 2);
            any(&[*letter], 1).then(|| NUMERIC[if two { TWO_DIGITS } else { 1 }])
        })
    };
    match component.name {
        "weekday" => widths(&['E', 'c'], [5, 4, 3]),
        "era" => widths(&['G'], [5, 4, 3]),
        "dayPeriod" => widths(&['B', 'b'], [5, 4, 1]),
        "year" => numeric(&['y']),
        "month" => ['M', 'L']
            .into_iter()
            .find_map(|letter| widths(&[letter], [5, 4, 3]).or_else(|| numeric(&[letter]))),
        "day" => numeric(&['d']),
        "hour" => numeric(&['H', 'h', 'k', 'K']),
        "minute" => numeric(&['m']),
        "second" => numeric(&['s']),
        _ => ["zzzz", "z", "OOOO", "O", "vvvv", "v"]
            .into_iter()
            .find(|letters| has(letters))
            .and_then(|letters| {
                let index = component.letters.iter().position(|own| *own == letters)?;
                Some(component.values[index])
            }),
    }
}

fn resolved_options(own: &DateTimeFormat) -> Value {
    let formatter = &own.formatter;
    let mut properties: Vec<(&str, Value)> = vec![
        ("locale", own.locale.as_str().into()),
        ("calendar", formatter.calendar.as_str().into()),
        ("numberingSystem", own.system.as_str().into()),
        ("timeZone", formatter.zone.name.as_str().into()),
    ];
    if let Some(cycle) = own.hour_cycle {
        properties.push(("hourCycle", cycle.into()));
        properties.push(("hour12", matches!(cycle, "h11" | "h12").into()));
    }
    if own.date_style.is_none() && own.time_style.is_none() {
        let pattern: String = formatter
            .pattern
            .iter()
            .map(|item| match item {
                Item::Literal(text) => text.clone(),
                Item::Field(letter, length) => letter.to_string().repeat(*length),
            })
            .collect();
        for component in &COMPONENTS {
            if component.name == "timeZoneName" {
                let digits = pattern.matches('S').count();
                if let Some(digits) = i32::try_from(digits).ok().filter(|digits| *digits > 0) {
                    properties.push(("fractionalSecondDigits", digits.into()));
                }
            }
            let value = described(component, &pattern);
            if let Some(value) = value {
                properties.push((component.name, value.into()));
            }
        }
    }
    for (name, style) in [("dateStyle", own.date_style), ("timeStyle", own.time_style)] {
        if let Some(style) = style {
            properties.push((name, style.into()));
        }
    }
    record(&properties)
}

fn to_parts(parts: Vec<Part>) -> Value {
    let parts = parts
        .into_iter()
        .map(|(kind, text)| record(&[("type", kind.into()), ("value", text.into())]));
    create_array_from_list(parts).into()
}

pub(super) fn set_up(intl: &Object) {
    let prototype = &prototypes().date_time;
    let constructor = define_class(intl, "DateTimeFormat", prototype, |call| {
        let new_target = call.new_target.unwrap_or(call.function);
        let prototype = get_prototype_from_constructor(new_target, &prototypes().date_time)?;
        let format = create(
            call.borrowed(0),
            call.borrowed(1),
            Fields::Any,
            Fields::Date,
        )?;
        let slots = Slots::Intl(Box::new(IntlSlots::DateTime(Box::new(format))));
        let format = Object::with_slots(Some(prototype), slots);
        chain(call, &prototypes().date_time, format)
    });
    constructor.methods(&[("supportedLocalesOf", 1, |call| {
        supported_locales_of(call, Service::Any, NAME)
    })]);
    prototype.methods(&[
        ("resolvedOptions", 0, |call| {
            let method = "Intl.DateTimeFormat.prototype.resolvedOptions";
            let this = unwrap(call.this, &prototypes().date_time)?;
            Ok(resolved_options(this_format(&this, method)?))
        }),
        ("formatToParts", 1, |call| {
            let own = this_format(call.this, "Intl.DateTimeFormat.prototype.formatToParts")?;
            let time = time(call.borrowed(0))?;
            Ok(to_parts(parts(&own.formatter, time)))
        }),
        ("formatRange", 2, |call| {
            let own = this_format(call.this, "Intl.DateTimeFormat.prototype.formatRange")?;
            // V8 keeps narrow spaces in ranges.
            let text = match own.range_parts(call)? {
                Ok(parts) => parts.into_iter().map(|((_, text), _)| text).collect(),
                Err(time) => text(&own.formatter, time),
            };
            Ok(text.into())
        }),
        ("formatRangeToParts", 2, |call| {
            let own = this_format(
                call.this,
                "Intl.DateTimeFormat.prototype.formatRangeToParts",
            )?;
            let parts = own.range_parts(call)?.unwrap_or_else(|time| {
                let parts = parts(&own.formatter, time).into_iter();
                parts.map(|part| (part, "shared")).collect()
            });
            let parts = parts.into_iter().map(|((kind, text), source)| {
                record(&[
                    ("type", kind.into()),
                    ("value", text.into()),
                    ("source", source.into()),
                ])
            });
            Ok(create_array_from_list(parts).into())
        }),
    ]);
    prototype.getter("format", |call| {
        let this = unwrap(call.this, &prototypes().date_time)?;
        let own = this_format(&this, "get Intl.DateTimeFormat.prototype.format")?;
        let formatter = own.formatter.clone();
        let format = own.format.get_or_init(|| {
            closure(1, move |call| {
                Ok(text(&formatter, time(call.borrowed(0))?).into())
            })
        });
        Ok(format.into())
    });
}
