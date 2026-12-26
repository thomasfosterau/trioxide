//! `Temporal.Now` (§2).

use temporal_rs::{Instant, TimeZone, ZonedDateTime};

use super::{check, create, provider, to_time_zone};
use crate::{
    Attributes, Call, Completion, Object, Value,
    clock::{SystemTime, UNIX_EPOCH},
    realm::intrinsics,
};

/// `SystemUTCEpochNanoseconds`.
fn nanoseconds() -> i128 {
    let since = |time: std::time::Duration| i128::try_from(time.as_nanos()).unwrap_or(0);
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(after) => since(after),
        Err(before) => -since(before.duration()),
    }
}

/// `SystemTimeZoneIdentifier`, or UTC if the system's time zone has no name.
fn system_zone() -> TimeZone {
    let zones = provider::zones();
    jiff::tz::TimeZone::system()
        .iana_name()
        .and_then(|name| TimeZone::try_from_identifier_str_with_provider(name, zones).ok())
        .unwrap_or_else(|| TimeZone::utc_with_provider(zones))
}

/// Now, in the time zone that is the argument or else the system's.
fn zoned(call: &Call<'_>) -> Completion<ZonedDateTime> {
    let zone = match call.borrowed(0) {
        Value::Undefined => system_zone(),
        zone => to_time_zone(zone)?,
    };
    check(ZonedDateTime::try_new_iso_with_provider(
        nanoseconds(),
        zone,
        provider::zones(),
    ))
}

pub(super) fn set_up(temporal: &Object) {
    let now = Object::create(Some(intrinsics().object_prototype.clone()));
    now.to_string_tag("Temporal.Now");
    now.methods(&[
        ("timeZoneId", 0, |_| {
            let zone = system_zone();
            Ok(check(zone.identifier_with_provider(provider::zones()))?.into())
        }),
        ("instant", 0, |_| {
            create(check(Instant::try_new(nanoseconds()))?)
        }),
        ("plainDateTimeISO", 0, |call| {
            create(zoned(call)?.to_plain_date_time())
        }),
        ("zonedDateTimeISO", 0, |call| create(zoned(call)?)),
        ("plainDateISO", 0, |call| {
            create(zoned(call)?.to_plain_date())
        }),
        ("plainTimeISO", 0, |call| {
            create(zoned(call)?.to_plain_time())
        }),
    ]);
    temporal.define("Now", now.into(), Attributes::HIDDEN);
}
