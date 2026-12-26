//! Formats the values of `Temporal`, each with the fields that its class has.

use std::{cell::OnceCell, rc::Rc};

use super::{
    Fields, Format, NAME, create,
    format::Formatter,
    generator, hour_letter, items_skeleton,
    pattern::{Item, fill},
    pattern_locale, replace_hours, text,
    zone::Zone,
};
use crate::{
    Call, Completion, Object, Throw, Value,
    builtins::{Slots, temporal::TemporalSlots},
    error,
};

/// The classes that have formats of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Date,
    YearMonth,
    MonthDay,
    Time,
    DateTime,
    Instant,
}

impl Class {
    const COUNT: usize = 6;

    /// The letters of the fields that options can ask for.
    fn letters(self) -> &'static str {
        match self {
            Self::Date => "EyMd",
            Self::YearMonth => "yM",
            Self::MonthDay => "Md",
            Self::Time => "BhHkKmsS",
            Self::DateTime | Self::Instant => "EyMdBhHkKmsS",
        }
    }

    /// Whether a field that doesn't count as one to ask for is written with the others.
    fn has_other(self, letter: char) -> bool {
        match self {
            Self::Instant => true,
            Self::Date | Self::YearMonth | Self::DateTime => letter == 'G',
            Self::MonthDay | Self::Time => false,
        }
    }

    /// The fields to write if the options ask for none, with `j` for the hour.
    fn defaults(self) -> &'static str {
        match self {
            Self::Date => "yMd",
            Self::YearMonth => "yM",
            Self::MonthDay => "Md",
            Self::Time => "jms",
            Self::DateTime | Self::Instant => "yMdjms",
        }
    }
}

/// What the options ask for.
#[derive(Debug)]
pub enum Request {
    /// The fields, as a skeleton with the letter of the hour cycle.
    Fields(String),
    /// The patterns of `dateStyle` and `timeStyle`, and how to put them together.
    Styles {
        date: Option<Vec<Item>>,
        date_override: Option<(char, &'static str)>,
        time: Option<Vec<Item>>,
        glue: &'static str,
    },
}

/// The formats of the classes, made when each is first needed. There is none where the options
/// ask only for fields that a class doesn't have.
#[derive(Debug)]
pub struct Variants {
    request: Request,
    cycle: &'static str,
    formats: [OnceCell<Option<Format>>; Class::COUNT],
}

/// A value to format and the time that stands for it, in UTC for those without a time zone.
#[derive(Debug, Clone, Copy)]
pub struct Formattable {
    class: Class,
    calendar: Option<&'static str>,
    time: f64,
}

/// Whether a value isn't converted to a number.
pub fn is_temporal(value: &Value) -> bool {
    let slots = value.as_object().map(Object::slots);
    matches!(slots, Some(Slots::Temporal(slots)) if !matches!(**slots, TemporalSlots::Duration(_)))
}

pub fn different_classes() -> Throw {
    error::type_error("The start and the end of a range have to be of the same class")
}

/// The formattable of a value of `Temporal`, or nothing if it is another value.
pub fn formattable(value: &Value) -> Completion<Option<Formattable>> {
    let Some(Slots::Temporal(slots)) = value.as_object().map(Object::slots) else {
        return Ok(None);
    };
    let (class, nanoseconds) = match &**slots {
        TemporalSlots::PlainDate(it) => (Class::Date, it.epoch_ns_for_utc()),
        TemporalSlots::PlainDateTime(it) => (Class::DateTime, it.epoch_ns_for_utc()),
        TemporalSlots::PlainMonthDay(it) => (Class::MonthDay, it.epoch_ns_for_utc()),
        TemporalSlots::PlainTime(it) => (Class::Time, it.epoch_ns_for_utc()),
        TemporalSlots::PlainYearMonth(it) => (Class::YearMonth, it.epoch_ns_for_utc()),
        TemporalSlots::Instant(it) => (Class::Instant, *it.epoch_nanoseconds()),
        TemporalSlots::ZonedDateTime(_) => {
            return Err(error::type_error(&format!(
                "{NAME} can't format a Temporal.ZonedDateTime, whose toLocaleString can"
            )));
        }
        // Has no meaning as a time: `valueOf` throws.
        TemporalSlots::Duration(_) => return Ok(None),
    };
    Ok(Some(Formattable {
        class,
        calendar: slots.calendar().map(temporal_rs::Calendar::identifier),
        time: milliseconds(nanoseconds.as_i128()),
    }))
}

fn milliseconds(nanoseconds: i128) -> f64 {
    #[expect(clippy::cast_precision_loss, reason = "exact in the range of dates")]
    let time = nanoseconds.div_euclid(1_000_000) as f64;
    time
}

fn check_calendar(own: &str, calendar: &str, can_be_iso: bool) -> Completion<()> {
    if own == calendar || (can_be_iso && own == "iso8601") {
        return Ok(());
    }
    Err(error::range_error(&format!(
        "Can't format a date of the calendar {own} with the calendar {calendar}"
    )))
}

impl Variants {
    pub fn new(request: Request, cycle: &'static str) -> Self {
        Self {
            request,
            cycle,
            formats: Default::default(),
        }
    }

    /// The format of a value's class and the value's time. `own` is the format of dates.
    pub fn find(&self, own: &Format, value: &Formattable) -> Completion<(&Format, f64)> {
        let class = value.class;
        if let Some(calendar) = value.calendar {
            let can_be_iso = !matches!(class, Class::YearMonth | Class::MonthDay);
            check_calendar(calendar, &own.formatter.calendar, can_be_iso)?;
        }
        let format = self.formats[class as usize].get_or_init(|| self.create(own, class));
        let format = format.as_ref().ok_or_else(|| {
            error::type_error(&format!(
                "The options of this {NAME} ask for none of the value's fields"
            ))
        })?;
        Ok((format, value.time))
    }

    /// The same for both ends of a range, which have to be of one class.
    pub fn find_range(
        &self,
        own: &Format,
        start: &Formattable,
        end: &Formattable,
    ) -> Completion<(&Format, f64, f64)> {
        if start.class != end.class {
            return Err(different_classes());
        }
        let (format, start) = self.find(own, start)?;
        Ok((format, start, self.find(own, end)?.1))
    }

    fn create(&self, own: &Format, class: Class) -> Option<Format> {
        let formatter = &own.formatter;
        if class == Class::Instant && matches!(self.request, Request::Styles { .. }) {
            return Some(Format::new(formatter.clone(), own.system.clone()));
        }
        let (pattern, override_) = match &self.request {
            Request::Fields(skeleton) => {
                let skeleton = fields(skeleton, class)?;
                let skeleton = skeleton.replace('j', &hour_letter(self.cycle).to_string());
                (self.pattern(own, &skeleton), None)
            }
            Request::Styles {
                date,
                date_override,
                time,
                glue,
            } => {
                let adjust = |pattern: &Vec<Item>| self.adjust(own, pattern, class);
                match class {
                    Class::Date => (date.clone()?, *date_override),
                    Class::YearMonth | Class::MonthDay => (adjust(date.as_ref()?), None),
                    Class::Time => (adjust(time.as_ref()?), None),
                    Class::DateTime | Class::Instant => match (date, time) {
                        (Some(date), Some(time)) => {
                            (fill(glue, &[&adjust(time), date]), *date_override)
                        }
                        (Some(date), None) => (date.clone(), *date_override),
                        (None, time) => (adjust(time.as_ref()?), None),
                    },
                }
            }
        };
        let mut formatter = formatter.with_pattern(pattern);
        if override_.is_some() {
            formatter.override_ = override_;
        }
        if class != Class::Instant {
            formatter.zone = Rc::new(Zone::new("UTC")?);
        }
        Some(Format::new(formatter, own.system.clone()))
    }

    /// `AdjustDateTimeStyleFormat`: a style's pattern with only the fields of a class.
    fn adjust(&self, own: &Format, pattern: &[Item], class: Class) -> Vec<Item> {
        let is_known = |letter: char| {
            let letter = match letter {
                'c' | 'e' => 'E',
                'L' => 'M',
                // Years of calendars that name them.
                'r' | 'u' | 'U' => 'y',
                letter => letter,
            };
            class.has_other(letter) || class.letters().contains(letter)
        };
        let skeleton = items_skeleton(pattern, self.cycle);
        if skeleton.chars().all(is_known) {
            return pattern.to_vec();
        }
        let skeleton: String = skeleton.chars().filter(|own| is_known(*own)).collect();
        self.pattern(own, &skeleton)
    }

    fn pattern(&self, own: &Format, skeleton: &str) -> Vec<Item> {
        let Formatter {
            locale, calendar, ..
        } = &own.formatter;
        let patterns = pattern_locale(locale, calendar);
        let generator = generator(patterns, locale, calendar, &own.system);
        let mut pattern = generator.best_pattern(skeleton, true);
        replace_hours(&mut pattern, self.cycle);
        pattern
    }
}

/// `GetDateTimeFormat`'s choice of fields for a class.
fn fields(skeleton: &str, class: Class) -> Option<String> {
    let is_own = |letter: char| class.letters().contains(letter);
    let mut own: String = skeleton
        .chars()
        .filter(|letter| is_own(*letter) || class.has_other(*letter))
        .collect();
    if !skeleton.contains(is_own) {
        if skeleton.contains(|letter| Class::Instant.letters().contains(letter)) {
            return None;
        }
        own.push_str(class.defaults());
    }
    Some(own)
}

/// `toLocaleString` of the classes without a time zone and of `Temporal.Instant`.
pub(in crate::builtins) fn temporal_to_locale_string(
    call: &Call<'_>,
    fields: Fields,
) -> Completion {
    let formats = create(call.borrowed(0), call.borrowed(1), fields, fields, None)?.formats;
    let (format, time) = formats.find(call.this)?;
    Ok(text(&format.formatter, time).into())
}

/// `Temporal.ZonedDateTime.prototype.toLocaleString`.
pub(in crate::builtins) fn zoned_to_locale_string(
    call: &Call<'_>,
    own: &temporal_rs::ZonedDateTime,
    zone: &str,
) -> Completion {
    let (locales, options) = (call.borrowed(0), call.borrowed(1));
    let format = &create(locales, options, Fields::Any, Fields::Any, Some(zone))?
        .formats
        .own;
    let formatter = &format.formatter;
    check_calendar(own.calendar().identifier(), &formatter.calendar, true)?;
    let time = milliseconds(own.epoch_nanoseconds().as_i128());
    Ok(text(formatter, time).into())
}
