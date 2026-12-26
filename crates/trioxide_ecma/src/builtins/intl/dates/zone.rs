//! Time zones and their names, by the rules of UTS #35 that ICU's `TimeZoneFormat` has.

use jiff::{
    Timestamp,
    tz::{Dst, TimeZone},
};

use super::super::data::{self, FIELD, Pack};
use super::format::Digits;

/// How a time zone is named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// Such as "Pacific Standard Time".
    Specific,
    /// Such as "Pacific Time".
    Generic,
    /// Such as "GMT-8".
    Offset,
}

/// A time zone, by the name it was asked for with.
#[derive(Debug)]
pub struct Zone {
    pub name: String,
    /// CLDR's name for it.
    id: &'static str,
    rules: TimeZone,
}

/// The offset from UTC at some time in milliseconds, and whether it is that of summer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offset {
    pub milliseconds: i64,
    is_summer: bool,
}

/// The names of time zones, each with the one that is preferred.
fn aliases() -> impl Iterator<Item = (&'static str, &'static str)> {
    data::find_in(Pack::Dates, "und", "aliases")
        .into_iter()
        .flat_map(|aliases| aliases.split(FIELD))
        .filter_map(|alias| alias.split_once(':'))
}

/// The minutes of an offset such as `+05:30`.
fn parse_offset(name: &str) -> Option<i32> {
    let (sign, rest) = if let Some(rest) = name.strip_prefix('+') {
        (1, rest)
    } else {
        (-1, name.strip_prefix('-')?)
    };
    if !rest
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b':')
    {
        return None;
    }
    let (hours, minutes) = match rest.len() {
        2 => (rest, "0"),
        4 => rest.split_at(2),
        5 => rest.split_once(':').filter(|(hours, _)| hours.len() == 2)?,
        _ => return None,
    };
    let (hours, minutes): (i32, i32) = (hours.parse().ok()?, minutes.parse().ok()?);
    (hours < 24 && minutes < 60).then_some(sign * (hours * 60 + minutes))
}

fn timestamp(time: f64) -> Timestamp {
    #[expect(clippy::cast_possible_truncation, reason = "clamped")]
    let ms = time.clamp(-3e14, 2.5e14) as i64;
    Timestamp::from_millisecond(ms).unwrap_or_default()
}

impl Zone {
    /// The time zone of a name or an offset.
    pub fn new(name: &str) -> Option<Self> {
        if let Some(minutes) = parse_offset(name) {
            let sign = if minutes < 0 { '-' } else { '+' };
            let offset = jiff::tz::Offset::from_seconds(minutes * 60).ok()?;
            return Some(Self {
                name: format!("{sign}{:02}:{:02}", minutes.abs() / 60, minutes.abs() % 60),
                id: if minutes == 0 { "Etc/GMT" } else { "" },
                rules: TimeZone::fixed(offset),
            });
        }
        let (own, canonical) = aliases().find(|(own, _)| own.eq_ignore_ascii_case(name))?;
        let rules = if canonical == "UTC" {
            TimeZone::UTC
        } else {
            // A system may have a zone by only one of its names.
            TimeZone::get(canonical).ok().or_else(|| {
                aliases()
                    .filter(|(_, own)| *own == canonical)
                    .find_map(|(own, _)| TimeZone::get(own).ok())
            })?
        };
        Some(Self {
            name: own.into(),
            id: match canonical {
                "UTC"
                    if name.len() > 7
                        && name.as_bytes()[4..].eq_ignore_ascii_case(b"greenwich") =>
                {
                    "Etc/GMT"
                }
                "UTC" if name.len() > 7 && name.ends_with('0') => "Etc/GMT",
                "UTC" => "Etc/UTC",
                canonical => canonical,
            },
            rules,
        })
    }

    /// The time zone of the system.
    pub fn system() -> Self {
        let rules = TimeZone::system();
        let own = rules.iana_name().and_then(Self::new).map(|own| Self {
            // As in Node, the name that CLDR has for it.
            name: if own.id.starts_with("Etc/") {
                "UTC".into()
            } else {
                own.id.into()
            },
            ..own
        });
        own.unwrap_or_else(|| Self {
            name: "UTC".into(),
            id: "Etc/UTC",
            rules,
        })
    }

    pub fn offset(&self, time: f64) -> Offset {
        let info = self.rules.to_offset_info(timestamp(time));
        let seconds = info.offset().seconds();
        // ICU's data has no time zones whose clocks go back for the winter.
        let is_summer = match self.id {
            "Europe/Dublin" if time >= 57_722_400_000.0 => seconds == 3600,
            "Africa/Casablanca" | "Africa/El_Aaiun" if time >= 1_540_692_000_000.0 => {
                seconds == 3600
            }
            "Africa/Windhoek" if time >= 764_200_800_000.0 => {
                seconds == 7200 && time < 1_508_803_200_000.0
            }
            _ => info.dst() == Dst::Yes,
        };
        Offset {
            milliseconds: i64::from(seconds) * 1000,
            is_summer,
        }
    }

    /// Whether the clocks change within half a year of a time.
    fn changes_near(&self, time: f64) -> bool {
        const RANGE: f64 = 184.0 * 86_400_000.0;
        let at = timestamp(time);
        let is_near = |other: Timestamp| {
            #[expect(clippy::cast_precision_loss, reason = "a time value")]
            let other = other.as_millisecond() as f64;
            (time - other).abs() < RANGE
        };
        #[expect(clippy::cast_precision_loss, reason = "a time value")]
        let is_summer = |at: Timestamp| self.offset(at.as_millisecond() as f64).is_summer;
        let before = self.rules.preceding(at).next().map(|own| own.timestamp());
        let after = self.rules.following(at).next().map(|own| own.timestamp());
        before.is_some_and(|before| {
            is_near(before)
                && is_summer(
                    before
                        .checked_sub(jiff::Span::new().seconds(1))
                        .unwrap_or(before),
                )
        }) || after.is_some_and(|after| is_near(after) && is_summer(after))
    }
}

/// The names of time zones in a locale.
#[derive(Debug)]
pub struct Names<'l> {
    pub locale: &'l str,
    pub region: &'l str,
    pub digits: &'l Digits,
}

/// The places of a time zone's names in CLDR's list: the generic one, that of the winter and
/// that of the summer.
#[derive(Clone, Copy)]
enum Season {
    Generic,
    Standard,
    Summer,
}

impl Names<'_> {
    fn find(&self, key: &str) -> Option<&'static str> {
        data::find_in(Pack::Dates, self.locale, key)
    }

    fn name(&self, key: &str, season: Season, is_long: bool) -> Option<&'static str> {
        let index = season as usize + if is_long { 0 } else { 3 };
        self.find(key)?
            .split(FIELD)
            .nth(index)
            .filter(|name| !name.is_empty())
    }

    /// The name of a time zone at a time.
    pub fn format(&self, zone: &Zone, time: f64, style: Style, is_long: bool) -> String {
        let offset = zone.offset(time);
        let id = zone.id;
        let meta = metazone(id, time);
        let name = match style {
            Style::Offset => None,
            Style::Specific => {
                let season = if offset.is_summer {
                    Season::Summer
                } else {
                    Season::Standard
                };
                self.specific(id, meta, season, is_long).map(Into::into)
            }
            Style::Generic => self
                .generic(zone, time, meta, is_long)
                .or_else(|| self.of_place(id)),
        };
        name.unwrap_or_else(|| self.offset(offset.milliseconds, is_long))
    }

    fn specific(
        &self,
        id: &str,
        meta: Option<&str>,
        season: Season,
        is_long: bool,
    ) -> Option<&'static str> {
        self.name(&format!("zone {id}"), season, is_long)
            .or_else(|| self.name(&format!("meta {}", meta?), season, is_long))
    }

    /// A name that isn't of one season, nor of one place unless others that share the name have
    /// another time.
    fn generic(
        &self,
        zone: &Zone,
        time: f64,
        meta: Option<&'static str>,
        is_long: bool,
    ) -> Option<String> {
        let id = zone.id;
        if let Some(name) = self.name(&format!("zone {id}"), Season::Generic, is_long) {
            return Some(name.into());
        }
        let meta = meta?;
        let own = self.name(&format!("meta {meta}"), Season::Generic, is_long);
        let offset = zone.offset(time);
        if !offset.is_summer && !zone.changes_near(time) {
            let standard = self.specific(id, Some(meta), Season::Standard, is_long);
            if let Some(standard) = standard
                && own.is_none_or(|own| own.to_lowercase() != standard.to_lowercase())
            {
                return Some(standard.into());
            }
        }
        let own = own?;
        let golden = golden(meta, self.region)?;
        if golden != id
            && let Some(golden) = Zone::new(golden)
        {
            #[expect(clippy::cast_precision_loss, reason = "at most a day")]
            let shift = (offset.milliseconds - golden.offset(time).milliseconds) as f64;
            if golden.offset(time + shift) != offset {
                return Some(self.partial(id, meta, own));
            }
        }
        Some(own.into())
    }

    /// Such as "Mountain Time (Phoenix)".
    fn partial(&self, id: &str, meta: &str, name: &str) -> String {
        let place = place(id)
            .map(|place| place.trim_end_matches(':'))
            .filter(|region| golden(meta, region) == Some(id))
            .map_or_else(|| self.city(id), |region| self.country(region));
        self.formats()[3]
            .replace("{0}", &place)
            .replace("{1}", name)
    }

    /// Such as "Germany Time".
    fn of_place(&self, id: &str) -> Option<String> {
        let place = place(id)?;
        let name = if place.ends_with(':') {
            self.city(id)
        } else {
            self.country(place)
        };
        Some(self.formats()[2].replace("{0}", &name))
    }

    fn country(&self, region: &str) -> String {
        self.find(&format!("region {region}"))
            .unwrap_or(region)
            .into()
    }

    fn city(&self, id: &str) -> String {
        self.find(&format!("city {id}")).map_or_else(
            || id.rsplit('/').next().unwrap_or(id).replace('_', " "),
            Into::into,
        )
    }

    fn formats(&self) -> [&'static str; 4] {
        let mut formats = ["+HH:mm;-HH:mm", "GMT{0}", "{0}", "{1} ({0})"];
        let own = self.find("gmt").unwrap_or_default().split(FIELD);
        for (format, own) in formats.iter_mut().zip(own) {
            *format = own;
        }
        formats
    }

    /// Such as "GMT-8" or "GMT-08:00".
    fn offset(&self, milliseconds: i64, is_long: bool) -> String {
        let formats = self.formats();
        let (ahead, behind) = formats[0].split_once(';').unwrap_or((formats[0], "-HH:mm"));
        let pattern = if milliseconds < 0 { behind } else { ahead };
        let seconds = milliseconds.abs() / 1000;
        let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
        let start = pattern.find('H').unwrap_or(0);
        let end = pattern.rfind('H').map_or(0, |end| end + 1);
        let least = if is_long { 2 } else { 1 };
        let mut text = format!("{}{}", &pattern[..start], self.digits.padded(hours, least));
        let minute = pattern.find("mm").unwrap_or(pattern.len());
        let separator = pattern.get(end..minute).unwrap_or_default();
        if is_long || minutes != 0 || seconds != 0 {
            text.push_str(separator);
            text.push_str(&self.digits.padded(minutes, 2));
            if seconds != 0 {
                text.push_str(separator);
                text.push_str(&self.digits.padded(seconds, 2));
            }
            text.push_str(pattern.get(minute + 2..).unwrap_or_default());
        }
        formats[1].replace("{0}", &text)
    }
}

/// The region of a time zone, with a colon if it has others.
fn place(id: &str) -> Option<&'static str> {
    data::find_in(Pack::Dates, "und", &format!("place {id}"))
}

/// The group of time zones that one belongs to at a time.
fn metazone(id: &str, time: f64) -> Option<&'static str> {
    let minute = (time / 60_000.0).floor();
    data::find_in(Pack::Dates, "und", &format!("uses {id}"))?
        .split(FIELD)
        .find_map(|span| {
            let mut parts = span.splitn(3, ':');
            let from: f64 = parts.next()?.parse().ok()?;
            let to: f64 = parts.next()?.parse().ok()?;
            (from <= minute && minute < to).then(|| parts.next())?
        })
}

/// The time zone that a group is named for in a region.
fn golden(meta: &str, region: &str) -> Option<&'static str> {
    data::find_in(Pack::Dates, "und", &format!("golden {meta} {region}"))
        .or_else(|| data::find_in(Pack::Dates, "und", &format!("golden {meta}")))
}
