//! `Temporal.Instant` (§8).

use temporal_rs::{Instant, options::ToStringRoundingOptions};

use super::{
    TemporalSlots, check, construct, create, define_class, duration::to_duration, get, getters,
    locale, options, ordering, primitive_string, provider, slots, this, to_time_zone,
};
use crate::{BigInt, Completion, Object, Value, error, number_to_bigint, to_bigint, to_number};

/// `ToTemporalInstant`.
pub fn to_instant(item: &Value) -> Completion<Instant> {
    match slots(item) {
        Some(TemporalSlots::Instant(it)) => return Ok(*it),
        Some(TemporalSlots::ZonedDateTime(it)) => return Ok(it.to_instant()),
        _ => {}
    }
    let text = primitive_string(item, "Instant")?;
    check(Instant::from_utf8(text.as_bytes()))
}

/// Nanoseconds since the epoch, which have to be some that an instant can have.
pub fn nanoseconds(value: &BigInt) -> Completion<i128> {
    // `i128` has room for many more, and what it can't hold has more digits.
    match value.large().bits() {
        0..=100 => Ok(value.to_i128()),
        _ => Err(error::range_error("Instant out of range")),
    }
}

/// `Date.prototype.toTemporalInstant`.
pub(in crate::builtins) fn from_milliseconds(milliseconds: f64) -> Completion {
    let nanoseconds = nanoseconds(&number_to_bigint(milliseconds)?)? * 1_000_000;
    create(check(Instant::try_new(nanoseconds))?)
}

/// The instant as `toJSON` has it.
pub fn text(instant: &Instant) -> String {
    let options = ToStringRoundingOptions::default();
    instant
        .to_ixdtf_string_with_provider(None, options, provider::zones())
        .unwrap_or_default()
}

pub(super) fn set_up(temporal: &Object) {
    let (constructor, prototype) = define_class::<Instant>(temporal, 1, |call| {
        construct(call, |call| {
            let nanoseconds = nanoseconds(&to_bigint(call.borrowed(0))?)?;
            check(Instant::try_new(nanoseconds))
        })
    });
    constructor.methods(&[
        ("from", 1, |call| create(to_instant(call.borrowed(0))?)),
        ("fromEpochMilliseconds", 1, |call| {
            from_milliseconds(to_number(call.borrowed(0))?)
        }),
        ("fromEpochNanoseconds", 1, |call| {
            let nanoseconds = nanoseconds(&to_bigint(call.borrowed(0))?)?;
            create(check(Instant::try_new(nanoseconds))?)
        }),
        ("compare", 2, |call| {
            let one = to_instant(call.borrowed(0))?;
            let two = to_instant(call.borrowed(1))?;
            ordering(one.cmp(&two))
        }),
    ]);
    getters!(prototype, Instant, |it| {
        "epochMilliseconds" => milliseconds(it.epoch_milliseconds()),
        "epochNanoseconds" => BigInt::from(it.as_i128()),
    });
    prototype.methods(&[
        ("add", 1, |call| {
            let own = this::<Instant>(call, "add")?;
            create(check(own.add(&to_duration(call.borrowed(0))?))?)
        }),
        ("subtract", 1, |call| {
            let own = this::<Instant>(call, "subtract")?;
            create(check(own.subtract(&to_duration(call.borrowed(0))?))?)
        }),
        ("until", 1, |call| {
            let own = this::<Instant>(call, "until")?;
            let other = to_instant(call.borrowed(0))?;
            let settings = options::difference_settings(call.borrowed(1))?;
            create(check(own.until(&other, settings))?)
        }),
        ("since", 1, |call| {
            let own = this::<Instant>(call, "since")?;
            let other = to_instant(call.borrowed(0))?;
            let settings = options::difference_settings(call.borrowed(1))?;
            create(check(own.since(&other, settings))?)
        }),
        ("round", 1, |call| {
            let own = this::<Instant>(call, "round")?;
            create(check(
                own.round(options::rounding_options(call.borrowed(0))?),
            )?)
        }),
        ("equals", 1, |call| {
            let own = this::<Instant>(call, "equals")?;
            Ok((*own == to_instant(call.borrowed(0))?).into())
        }),
        ("toString", 0, |call| {
            let own = this::<Instant>(call, "toString")?;
            let options = options::options_object(call.borrowed(0))?;
            let precision = options::fractional_second_digits(options)?;
            let rounding_mode = options::rounding_mode(options)?;
            let smallest_unit = options::unit(options, "smallestUnit")?;
            let zone = get(options, "timeZone")?;
            options::check_text_unit(smallest_unit)?;
            let zone = match &zone {
                Value::Undefined => None,
                zone => Some(to_time_zone(zone)?),
            };
            let options = ToStringRoundingOptions {
                precision,
                smallest_unit,
                rounding_mode,
            };
            let zones = provider::zones();
            Ok(check(own.to_ixdtf_string_with_provider(zone, options, zones))?.into())
        }),
        ("toLocaleString", 0, |call| {
            locale::instant(this(call, "toLocaleString")?, call)
        }),
        ("toJSON", 0, |call| {
            Ok(text(this::<Instant>(call, "toJSON")?).into())
        }),
        ("toZonedDateTimeISO", 1, |call| {
            let own = this::<Instant>(call, "toZonedDateTimeISO")?;
            let zone = to_time_zone(call.borrowed(0))?;
            let zones = provider::zones();
            create(check(
                own.to_zoned_date_time_iso_with_provider(zone, zones),
            )?)
        }),
    ]);
}

/// Milliseconds since the epoch as a Number.
#[expect(
    clippy::cast_precision_loss,
    reason = "instants have fewer milliseconds than 2^53"
)]
pub fn milliseconds(value: i64) -> f64 {
    value as f64
}
