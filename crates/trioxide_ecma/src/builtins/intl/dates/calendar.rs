//! The years, months and days of calendars.

use icu_calendar::{AnyCalendar, AnyCalendarKind, Date, cal::Julian, types::RataDie};

use super::super::data::{self, Pack};

/// The calendars, by their names in BCP 47, with ICU4X's names.
const CALENDARS: [(&str, AnyCalendarKind); 18] = [
    ("gregory", AnyCalendarKind::Gregorian),
    ("iso8601", AnyCalendarKind::Gregorian),
    ("buddhist", AnyCalendarKind::Gregorian),
    ("chinese", AnyCalendarKind::Chinese),
    ("coptic", AnyCalendarKind::Coptic),
    ("dangi", AnyCalendarKind::Dangi),
    ("ethioaa", AnyCalendarKind::EthiopianAmeteAlem),
    ("ethiopic", AnyCalendarKind::Ethiopian),
    ("hebrew", AnyCalendarKind::Hebrew),
    ("indian", AnyCalendarKind::Indian),
    // See `moon.rs`.
    ("islamic", AnyCalendarKind::HijriUmmAlQura),
    ("islamic-civil", AnyCalendarKind::HijriTabularTypeIIFriday),
    ("islamic-rgsa", AnyCalendarKind::HijriUmmAlQura),
    ("islamic-tbla", AnyCalendarKind::HijriTabularTypeIIThursday),
    ("islamic-umalqura", AnyCalendarKind::HijriUmmAlQura),
    ("japanese", AnyCalendarKind::Gregorian),
    ("persian", AnyCalendarKind::Persian),
    ("roc", AnyCalendarKind::Gregorian),
];

/// Days from the first of January of year 1 to 1970.
const EPOCH: i64 = 719_163;
/// The first day of the Gregorian calendar, 15 October 1582.
const REFORM: i64 = 577_736;

/// A day in a calendar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Day {
    /// The place of the era in CLDR's list, if it has one, or the number of the cycle.
    pub era: Option<i64>,
    pub year: i64,
    /// The year of the Gregorian calendar in which this one starts.
    pub related_year: i64,
    /// The place in the cycle of sixty years.
    pub cyclic_year: Option<usize>,
    pub month: usize,
    pub is_leap_month: bool,
    /// Whether the year is one with a thirteenth month in the Hebrew calendar.
    pub is_leap_year: bool,
    /// The day of the month.
    pub number: i64,
    /// Days since Sunday.
    pub weekday: usize,
}

/// The names of the known calendars.
pub fn is_known(name: &str) -> bool {
    CALENDARS.iter().any(|(own, _)| *own == name)
}

/// The day of a calendar that is `days` after 1 January 1970.
pub fn day(name: &str, days: i64) -> Day {
    let rata_die = RataDie::new(days + EPOCH);
    let weekday = usize::try_from((days + 4).rem_euclid(7)).unwrap_or(0);
    let kind = CALENDARS
        .iter()
        .find(|(own, _)| *own == name)
        .map_or(AnyCalendarKind::Gregorian, |(_, kind)| *kind);
    // ICU has these follow the Julian calendar before the reform, and V8 only the main one not.
    if matches!(name, "buddhist" | "japanese" | "roc") && days + EPOCH < REFORM {
        let date = Date::from_rata_die(rata_die, Julian::new());
        let own = Day {
            era: Some(0),
            year: date.year().extended_year().into(),
            related_year: date.year().extended_year().into(),
            cyclic_year: None,
            month: date.month().ordinal.into(),
            is_leap_month: false,
            is_leap_year: false,
            number: date.day_of_month().0.into(),
            weekday,
        };
        return with_era(name, own);
    }
    if matches!(name, "islamic" | "islamic-rgsa") {
        let (year, month, day) = super::moon::date(days);
        return Day {
            era: Some(0),
            year,
            related_year: year,
            cyclic_year: None,
            month,
            is_leap_month: false,
            is_leap_year: false,
            number: day,
            weekday,
        };
    }
    let calendar = AnyCalendar::new(kind);
    let date = Date::from_rata_die(rata_die, icu_calendar::Ref(&calendar));
    let month = date.month();
    let year = date.year();
    let own = Day {
        era: Some(0),
        year: year.extended_year().into(),
        related_year: year.era_year_or_related_iso().into(),
        cyclic_year: year.cyclic().map(|year| usize::from(year.year) - 1),
        month: month.number().into(),
        is_leap_month: month.to_input().is_leap(),
        is_leap_year: date.months_in_year() == 13,
        number: date.day_of_month().0.into(),
        weekday,
    };
    with_era(name, own)
}

/// Adds the era and its year to a day with the calendar's own count of years.
fn with_era(name: &str, mut day: Day) -> Day {
    let gregorian = day.year;
    match name {
        "gregory" | "iso8601" => {
            (day.era, day.year) = if gregorian > 0 {
                (Some(1), gregorian)
            } else {
                (Some(0), 1 - gregorian)
            };
        }
        "buddhist" => day.year = day.related_year + 543,
        "roc" => {
            let year = day.related_year - 1911;
            (day.era, day.year) = if year > 0 {
                (Some(1), year)
            } else {
                (Some(0), 1 - year)
            };
        }
        "japanese" => {
            let starts = data::find_in(Pack::Dates, "und", "japanese starts").unwrap_or_default();
            let own = (day.year, day.month, day.number);
            let mut found = (0, 645);
            for (index, start) in (0..).zip(starts.split(data::FIELD)) {
                let mut parts = start.split('-').filter_map(|part| part.parse::<i64>().ok());
                let (Some(year), Some(month), Some(first)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    continue;
                };
                if (year, usize::try_from(month).unwrap_or(0), first) <= own {
                    found = (index, year);
                }
            }
            day.era = Some(found.0);
            day.year = gregorian - found.1 + 1;
        }
        "chinese" | "dangi" => {
            // The era is the number of the cycle, since the reign of Huangdi.
            let years = day.related_year + 2636;
            day.era = Some(years.div_euclid(60) + 1);
            day.year = years.rem_euclid(60) + 1;
        }
        "coptic" if day.year < 1 => {
            // CLDR has no name for the years before.
            (day.era, day.year) = (None, 1 - day.year);
        }
        "ethiopic" => {
            (day.era, day.year) = if day.year > 0 {
                (Some(1), day.year)
            } else {
                (Some(0), day.year + 5500)
            };
        }
        _ => {}
    }
    day
}
