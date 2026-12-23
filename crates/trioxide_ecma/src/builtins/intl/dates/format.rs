//! Writes the fields of a date, as ICU's `SimpleDateFormat` does.

use std::rc::Rc;

use super::{
    super::data::{self, FIELD, Pack},
    calendar::{self, Day},
    pattern::Item,
    zone::{Names, Style, Zone},
};

const MS_PER_DAY: f64 = 86_400_000.0;

/// The digits and the minus sign of a locale.
#[derive(Debug, Clone)]
pub struct Digits {
    digits: [char; 10],
    minus: &'static str,
}

impl Digits {
    pub fn new(locale: &str, system: &str) -> Self {
        Self {
            digits: data::digits(system)
                .unwrap_or(['0', '1', '2', '3', '4', '5', '6', '7', '8', '9']),
            minus: data::system_value(locale, "symbols", system)
                .and_then(|symbols| symbols.split(FIELD).nth(4))
                .unwrap_or("-"),
        }
    }

    /// A number with at least some digits.
    pub fn padded(&self, value: i64, least: usize) -> String {
        let mut text = String::new();
        if value < 0 {
            text.push_str(self.minus);
        }
        let digits = format!("{:0least$}", value.unsigned_abs());
        text.extend(
            digits
                .bytes()
                .map(|digit| self.digits[usize::from(digit - b'0')]),
        );
        text
    }
}

/// The names and digits for writing dates in a locale and calendar.
#[derive(Debug, Clone)]
pub struct Formatter {
    /// The locale without its extensions.
    pub locale: String,
    pub region: String,
    /// The calendar's name in BCP 47.
    pub calendar: String,
    pub digits: Digits,
    pub zone: Rc<Zone>,
    pub pattern: Vec<Item>,
    /// The numbering system of one letter's field or, with `*`, of all of the date's, if it isn't
    /// `digits`.
    pub override_: Option<(char, &'static str)>,
}

/// The text of a field with its letter, or of what is between two fields.
pub type Piece = (Option<char>, String);

/// A kind of part and its text.
pub type Part = (&'static str, String);

/// The value of a key for a calendar in a locale.
pub fn calendar_value(locale: &str, calendar: &str, key: &str) -> Option<&'static str> {
    let name = match calendar {
        // It has the names of the Gregorian calendar.
        "iso8601" if !matches!(key, "at" | "time" | "available") => "gregory",
        calendar if calendar.starts_with("islamic") => "islamic",
        calendar => calendar,
    };
    let value = data::find_in(Pack::Dates, locale, &format!("{name} {key}"))?;
    match value.strip_prefix('<') {
        Some(other) => calendar_value(locale, other, key),
        None => Some(value),
    }
}

/// The kind of part that a letter stands for.
pub fn kind(letter: char) -> &'static str {
    match letter {
        'G' => "era",
        'y' | 'Y' | 'u' => "year",
        'r' => "relatedYear",
        'U' => "yearName",
        'M' | 'L' => "month",
        'd' => "day",
        'E' | 'e' | 'c' => "weekday",
        'a' | 'b' | 'B' => "dayPeriod",
        'h' | 'H' | 'k' | 'K' => "hour",
        'm' => "minute",
        's' => "second",
        'S' => "fractionalSecond",
        'z' | 'Z' | 'O' | 'v' | 'V' | 'X' | 'x' => "timeZoneName",
        _ => "literal",
    }
}

fn width(length: usize) -> &'static str {
    match length {
        4 => "wide",
        5 => "narrow",
        6 => "short",
        _ => "abbreviated",
    }
}

/// A time in the time zone of a format.
pub struct Moment {
    time: f64,
    pub day: Day,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub millisecond: i64,
}

impl Formatter {
    pub fn moment(&self, time: f64) -> Moment {
        #[expect(clippy::cast_precision_loss, reason = "at most a day")]
        let local = time + self.zone.offset(time).milliseconds as f64;
        let days = (local / MS_PER_DAY).floor();
        #[expect(clippy::cast_possible_truncation, reason = "a time value")]
        let (days, ms) = (days as i64, (local - days * MS_PER_DAY) as i64);
        Moment {
            time,
            day: calendar::day(&self.calendar, days),
            hour: ms / 3_600_000,
            minute: ms / 60_000 % 60,
            second: ms / 1000 % 60,
            millisecond: ms % 1000,
        }
    }

    /// The same with another pattern. A Japanese year that isn't only between numbers has a
    /// name of its own for the first one.
    pub fn with_pattern(&self, pattern: Vec<Item>) -> Self {
        let has_han_year = pattern
            .iter()
            .any(|item| matches!(item, Item::Literal(text) if text.contains('年')));
        let is_japanese = self.calendar == "japanese"
            && self.locale.split('-').next().is_some_and(|own| own == "ja");
        Self {
            override_: (has_han_year && is_japanese).then_some(('y', "jpanyear")),
            pattern,
            ..self.clone()
        }
    }

    /// The fields of a time and the texts between them.
    pub fn pieces(&self, moment: &Moment) -> Vec<Piece> {
        let pieces = self.pattern.iter().map(|item| match item {
            Item::Literal(text) => (None, text.clone()),
            &Item::Field(letter, length) => (Some(letter), self.field(moment, letter, length)),
        });
        pieces.collect()
    }

    /// `PartitionDateTimePattern`.
    pub fn parts(&self, time: f64) -> Vec<Part> {
        let mut parts: Vec<Part> = Vec::new();
        for (letter, text) in self.pieces(&self.moment(time)) {
            if text.is_empty() {
                continue;
            }
            match (parts.last_mut(), letter) {
                (Some(("literal", before)), None) => before.push_str(&text),
                _ => parts.push((letter.map_or("literal", kind), text)),
            }
        }
        parts
    }

    fn value(&self, key: &str) -> Option<&'static str> {
        calendar_value(&self.locale, &self.calendar, key)
    }

    fn number(&self, letter: char, value: i64, least: usize) -> String {
        if let Some((own, system)) = self.override_
            && (own == letter || (own == '*' && !"HhKkmsS".contains(letter)))
            && let Some(text) = special_number(system, value, least)
        {
            return text;
        }
        self.digits.padded(value, least)
    }

    fn field(&self, moment: &Moment, letter: char, length: usize) -> String {
        let day = &moment.day;
        match letter {
            'G' => self.era(day, length),
            'y' if length == 2 => {
                let value = if self.calendar == "hebrew" && self.override_.is_some() {
                    day.year
                } else {
                    day.year.abs() % 100 * day.year.signum()
                };
                self.number(letter, value, 2)
            }
            // The year that a week is in, which ICU counts as in the Gregorian calendar.
            'Y' if matches!(&*self.calendar, "buddhist" | "japanese" | "roc") => {
                self.number(letter, day.related_year, length)
            }
            'y' | 'Y' | 'u' => self.number(letter, day.year, length),
            'r' => self.number(letter, day.related_year, length),
            'U' => day
                .cyclic_year
                .and_then(|year| self.value("years")?.split(FIELD).nth(year))
                .map_or_else(|| self.number(letter, day.year, 1), Into::into),
            'M' | 'L' => self.month(day, letter, length),
            'd' => self.number(letter, day.number, length),
            'E' | 'e' | 'c' => self.weekday(day, letter, length),
            'a' => self.period(usize::from(moment.hour >= 12), length),
            'b' | 'B' => self.day_period(moment, letter, length),
            'H' => self.number(letter, moment.hour, length),
            'K' => self.number(letter, moment.hour % 12, length),
            'h' => self.number(letter, (moment.hour + 11) % 12 + 1, length),
            'k' => self.number(letter, (moment.hour + 23) % 24 + 1, length),
            'm' => self.number(letter, moment.minute, length),
            's' => self.number(letter, moment.second, length),
            'S' => {
                let digits = length.min(3);
                let scale = [100, 10, 1][digits.max(1) - 1];
                self.number(letter, moment.millisecond / scale, digits)
            }
            _ => {
                let names = Names {
                    locale: &self.locale,
                    region: &self.region,
                    digits: &self.digits,
                };
                let style = match letter {
                    'z' => Style::Specific,
                    'v' | 'V' => Style::Generic,
                    _ => Style::Offset,
                };
                names.format(&self.zone, moment.time, style, length >= 4)
            }
        }
    }

    fn era(&self, day: &Day, length: usize) -> String {
        let width = if length == 6 {
            "abbreviated"
        } else {
            width(length)
        };
        match (&*self.calendar, day.era) {
            // Cycles of sixty years, which have no names.
            ("chinese" | "dangi", Some(cycle)) => self.digits.padded(cycle, 1),
            ("iso8601", _) | (_, None) => String::new(),
            (_, Some(era)) => self
                .value(&format!("era {width}"))
                .and_then(|names| names.split(FIELD).nth(usize::try_from(era).ok()?))
                .unwrap_or_default()
                .into(),
        }
    }

    fn month(&self, day: &Day, letter: char, length: usize) -> String {
        let context = if letter == 'L' {
            "stand-alone"
        } else {
            "format"
        };
        // The Hebrew calendar's list has Adar I, and the name of Adar in years that have it.
        let is_hebrew = self.calendar == "hebrew";
        let index = match day.month {
            month if !is_hebrew => month - 1,
            5 if day.is_leap_month => 5,
            6 if day.is_leap_year && length >= 3 => 13,
            month if month >= 6 => month,
            month => month - 1,
        };
        let (text, leap) = if length < 3 {
            let number = if is_hebrew && (!day.is_leap_year && day.month >= 6) {
                index
            } else {
                index + 1
            };
            let number = i64::try_from(number).unwrap_or(0);
            (self.number(letter, number, length), "leap numeric".into())
        } else {
            let width = width(length);
            if self.calendar == "iso8601" && width != "narrow" {
                return String::new();
            }
            let name = self
                .value(&format!("month {width} {context}"))
                .and_then(|names| names.split(FIELD).nth(index))
                .unwrap_or_default();
            (name.into(), format!("leap {width} {context}"))
        };
        match self.value(&leap) {
            Some(leap) if day.is_leap_month => leap.replace("{0}", &text),
            _ => text,
        }
    }

    fn weekday(&self, day: &Day, letter: char, length: usize) -> String {
        if letter != 'E' && length < 3 {
            return self.number(letter, i64::try_from(day.weekday).unwrap_or(0) + 1, length);
        }
        let context = if letter == 'c' {
            "stand-alone"
        } else {
            "format"
        };
        let key = format!("days {} {context}", width(length));
        data::find_in(Pack::Dates, &self.locale, &key)
            .and_then(|names| names.split(FIELD).nth(day.weekday))
            .unwrap_or_default()
            .into()
    }

    /// A name of CLDR's list of parts of the day.
    fn period(&self, index: usize, length: usize) -> String {
        data::find_in(
            Pack::Dates,
            &self.locale,
            &format!("periods {}", width(length)),
        )
        .and_then(|names| names.split(FIELD).nth(index))
        .unwrap_or_default()
        .into()
    }

    /// Such as "noon" or "in the morning".
    fn day_period(&self, moment: &Moment, letter: char, length: usize) -> String {
        const NAMES: [&str; 12] = [
            "am",
            "pm",
            "midnight",
            "noon",
            "morning1",
            "morning2",
            "afternoon1",
            "afternoon2",
            "evening1",
            "evening2",
            "night1",
            "night2",
        ];
        let half = usize::from(moment.hour >= 12);
        let language = self.locale.split('-').next().unwrap_or_default();
        let rules = data::find_in(Pack::Dates, "und", &format!("hours {}", self.locale))
            .or_else(|| data::find_in(Pack::Dates, "und", &format!("hours {language}")));
        let Some(rules) = rules else {
            return self.period(half, length);
        };
        let has = |letter: char| {
            self.pattern
                .iter()
                .any(|item| matches!(item, Item::Field(own, _) if *own == letter))
        };
        let is_exact = (!has('m') || moment.minute == 0) && (!has('s') || moment.second == 0);
        let find = |is_exact: bool| {
            rules.split(FIELD).find_map(|rule| {
                let mut parts = rule.split(':');
                // As ICU, has no use for `midnight`.
                let name = parts.next().filter(|name| *name != "midnight")?;
                let from: i64 = parts.next()?.parse().ok()?;
                let hour = moment.hour;
                let is_now = match parts.next().and_then(|before| before.parse::<i64>().ok()) {
                    None => is_exact && from == hour,
                    Some(_) if is_exact => false,
                    Some(before) if before < from => hour >= from || hour < before,
                    Some(before) => from <= hour && hour < before,
                };
                is_now
                    .then(|| NAMES.iter().position(|own| *own == name))?
                    .map(|index| self.period(index, length))
                    .filter(|name| !name.is_empty())
            })
        };
        let exact = is_exact.then(|| find(true)).flatten();
        exact
            .or_else(|| (letter == 'B').then(|| find(false)).flatten())
            .unwrap_or_else(|| self.period(half, length))
    }
}

/// A number in a system that isn't made of ten digits, where a date's pattern asks for one.
fn special_number(system: &str, value: i64, least: usize) -> Option<String> {
    let number = usize::try_from(value).ok()?;
    match system {
        "jpanyear" => (value == 1).then(|| "元".into()),
        "hanidec" => {
            data::digits(system).map(|digits| Digits { digits, minus: "-" }.padded(value, least))
        }
        "hanidays" => {
            const ONES: [&str; 11] = [
                "", "一", "二", "三", "四", "五", "六", "七", "八", "九", "十",
            ];
            Some(match number {
                1..=10 => format!("初{}", ONES[number]),
                11..=19 => format!("十{}", ONES[number - 10]),
                20 => "二十".into(),
                21..=29 => format!("廿{}", ONES[number - 20]),
                30 => "三十".into(),
                _ => return None,
            })
        }
        "romanlow" => {
            const ONES: [&str; 14] = [
                "", "i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x", "xi", "xii",
                "xiii",
            ];
            ONES.get(number)
                .filter(|_| number > 0)
                .map(|text| (*text).into())
        }
        "hebr" => Some(hebrew(number)),
        _ => None,
    }
}

/// Hebrew numerals, without the thousands of this millennium's years.
fn hebrew(number: usize) -> String {
    const HUNDREDS: [&str; 10] = ["", "ק", "ר", "ש", "ת", "תק", "תר", "תש", "תת", "תתק"];
    const TENS: [&str; 10] = ["", "י", "כ", "ל", "מ", "נ", "ס", "ע", "פ", "צ"];
    const ONES: [&str; 10] = ["", "א", "ב", "ג", "ד", "ה", "ו", "ז", "ח", "ט"];
    let below = |number: usize| {
        let tens = match number % 100 {
            15 => "טו".into(),
            16 => "טז".into(),
            rest => format!("{}{}", TENS[rest / 10], ONES[rest % 10]),
        };
        let text = format!("{}{tens}", HUNDREDS[number / 100 % 10]);
        let count = text.chars().count();
        match text.char_indices().last() {
            Some(_) if count == 1 => format!("{text}׳"),
            Some((last, _)) => format!("{}״{}", &text[..last], &text[last..]),
            None => text,
        }
    };
    let number = if number > 5000 && number < 6000 {
        number - 5000
    } else {
        number
    };
    if number < 1000 {
        below(number)
    } else {
        format!("{}{}", below(number / 1000), below(number % 1000))
    }
}
