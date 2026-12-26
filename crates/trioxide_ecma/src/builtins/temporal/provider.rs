//! Time zones: their rules from the system, by way of `jiff`, as those of `Date` are, and their
//! names from `timezone_provider`.

use std::cell::RefCell;

use jiff::{
    SignedDuration, Timestamp, civil,
    tz::{AmbiguousOffset, TimeZone},
};
use timezone_provider::{
    CompiledNormalizer, TimeZoneProviderError,
    epoch_nanoseconds::EpochNanoseconds,
    provider::{
        CandidateEpochNanoseconds, EpochNanosecondsAndOffset, GapEntryOffsets, IsoDateTime,
        NormalizerAndResolver, ResolvedId, TimeZoneNormalizer, TimeZoneResolver,
        TransitionDirection, UtcOffsetSeconds,
    },
};

type Result<T> = std::result::Result<T, TimeZoneProviderError>;

/// The rules of time zones.
#[derive(Debug, Default, Clone, Copy)]
pub struct Rules;

/// Every time zone, by its names.
pub type Zones = NormalizerAndResolver<CompiledNormalizer, Rules>;

thread_local! {
    static ZONES: &'static Zones = Box::leak(Box::new(Zones::new(Rules)));
    /// The time zones that were asked for. Their places are their ids.
    static KNOWN: RefCell<Vec<(String, TimeZone)>> = const { RefCell::new(Vec::new()) };
}

pub fn zones() -> &'static Zones {
    ZONES.with(|zones| *zones)
}

const SECOND: i128 = 1_000_000_000;
/// The Gregorian calendar repeats after 400 years, and with it the rules of time zones.
const CYCLE_YEARS: i32 = 400;
const CYCLE: i128 = 146_097 * 86_400 * SECOND;
/// `jiff` has the years to 9999, and no time zone has rules for one before 1800.
const LAST_YEAR: i32 = 9998;
const FIRST_YEAR: i32 = -9998;

/// The start of a year, in nanoseconds since the epoch.
fn start_of(year: i32) -> i128 {
    let days = i128::from(year - 1);
    (days * 365 + days.div_euclid(4) - days.div_euclid(100) + days.div_euclid(400) - 719_162)
        * 86_400
        * SECOND
}

/// A time that `jiff` can have, and how much was taken off for that.
fn within(time: i128) -> (Timestamp, i128) {
    let last = start_of(LAST_YEAR);
    let shift = if time > last {
        (time - last).div_euclid(CYCLE) * CYCLE + CYCLE
    } else {
        0
    };
    let time = (time - shift).max(start_of(FIRST_YEAR));
    (Timestamp::from_nanosecond(time).unwrap_or_default(), shift)
}

fn seconds(offset: jiff::tz::Offset) -> UtcOffsetSeconds {
    UtcOffsetSeconds(offset.seconds().into())
}

fn with_zone<T>(id: ResolvedId, action: impl FnOnce(&TimeZone) -> T) -> Result<T> {
    let zone = KNOWN.with_borrow(|known| known.get(id.0).map(|(_, zone)| zone.clone()));
    zone.map(|zone| action(&zone))
        .ok_or(TimeZoneProviderError::Range("Unknown time zone"))
}

/// Reads the rules of a time zone, by its main name if the system has that: names of the same time
/// zone are equal, but some systems have older rules for some of them.
fn load(name: &str) -> Option<TimeZone> {
    if name == "UTC" {
        return Some(TimeZone::UTC);
    }
    let main = || {
        let id = CompiledNormalizer.normalized(name.as_bytes()).ok()?;
        let main = CompiledNormalizer.canonicalized(id).ok()?;
        let main = CompiledNormalizer.identifier(main).ok()?;
        if main == "UTC" {
            return Some(TimeZone::UTC);
        }
        TimeZone::get(main).ok()
    };
    main().or_else(|| TimeZone::get(name).ok())
}

/// The changes of a zone's offset after or before a time, without those that only change its
/// name.
fn transition(zone: &TimeZone, time: i128, direction: TransitionDirection) -> Option<i128> {
    let (start, shift) = within(time);
    let is_change = |at: Timestamp| {
        at.checked_sub(SignedDuration::from_nanos(1))
            .is_ok_and(|before| zone.to_offset(before) != zone.to_offset(at))
    };
    let found = match direction {
        TransitionDirection::Next => zone
            .following(start)
            .map(|it| it.timestamp())
            .find(|at| is_change(*at)),
        TransitionDirection::Previous => zone
            .preceding(start)
            .map(|it| it.timestamp())
            .find(|at| is_change(*at)),
    }?
    .as_nanosecond();
    // The last change of a zone without rules for the future isn't repeated.
    let is_repeated = start.as_nanosecond() - found < 2 * 366 * 86_400 * SECOND;
    Some(if is_repeated { found + shift } else { found })
}

impl TimeZoneResolver for Rules {
    fn get_id(&self, name: &[u8]) -> Result<ResolvedId> {
        const UNKNOWN: TimeZoneProviderError =
            TimeZoneProviderError::Range("The system has no rules for this time zone");
        let name = std::str::from_utf8(name).map_err(|_| UNKNOWN)?;
        let known = KNOWN.with_borrow(|known| known.iter().position(|(own, _)| own == name));
        if let Some(known) = known {
            return Ok(ResolvedId(known));
        }
        let zone = load(name).ok_or(UNKNOWN)?;
        KNOWN.with_borrow_mut(|known| {
            known.push((name.to_owned(), zone));
            Ok(ResolvedId(known.len() - 1))
        })
    }

    fn candidate_nanoseconds_for_local_epoch_nanoseconds(
        &self,
        id: ResolvedId,
        local: IsoDateTime,
    ) -> Result<CandidateEpochNanoseconds> {
        let year = if local.year > LAST_YEAR {
            local.year - ((local.year - LAST_YEAR) / CYCLE_YEARS + 1) * CYCLE_YEARS
        } else if local.year < FIRST_YEAR {
            local.year + ((FIRST_YEAR - local.year) / CYCLE_YEARS + 1) * CYCLE_YEARS
        } else {
            local.year
        };
        let [month, day, hour, minute, second] = [
            local.month,
            local.day,
            local.hour,
            local.minute,
            local.second,
        ]
        .map(u8::cast_signed);
        let civil = i16::try_from(year)
            .ok()
            .and_then(|year| civil::DateTime::new(year, month, day, hour, minute, second, 0).ok())
            .ok_or(TimeZoneProviderError::Range("Date out of range"))?;
        let wall = local.as_nanoseconds().0;
        let at = |offset: jiff::tz::Offset| EpochNanosecondsAndOffset {
            ns: EpochNanoseconds(wall - i128::from(offset.seconds()) * SECOND),
            offset: seconds(offset),
        };
        with_zone(id, |zone| {
            match zone.to_ambiguous_timestamp(civil).offset() {
                AmbiguousOffset::Unambiguous { offset } => {
                    CandidateEpochNanoseconds::One(at(offset))
                }
                AmbiguousOffset::Fold { before, after } => {
                    CandidateEpochNanoseconds::Two([at(before), at(after)])
                }
                AmbiguousOffset::Gap { before, after } => {
                    // With the offset from before the change, the time is after it.
                    let after_change = at(before).ns.0 + 1;
                    let change = transition(zone, after_change, TransitionDirection::Previous);
                    CandidateEpochNanoseconds::Zero(GapEntryOffsets {
                        offset_before: seconds(before),
                        offset_after: seconds(after),
                        transition_epoch: EpochNanoseconds(change.unwrap_or(after_change)),
                    })
                }
            }
        })
    }

    fn transition_nanoseconds_for_utc_epoch_nanoseconds(
        &self,
        id: ResolvedId,
        time: i128,
    ) -> Result<UtcOffsetSeconds> {
        with_zone(id, |zone| seconds(zone.to_offset(within(time).0)))
    }

    fn get_time_zone_transition(
        &self,
        id: ResolvedId,
        time: i128,
        direction: TransitionDirection,
    ) -> Result<Option<EpochNanoseconds>> {
        with_zone(id, |zone| {
            transition(zone, time, direction).map(EpochNanoseconds)
        })
    }
}
