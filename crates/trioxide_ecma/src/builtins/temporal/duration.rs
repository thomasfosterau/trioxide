//! `Temporal.Duration` (§7).

use temporal_rs::{
    Duration, Sign,
    options::{RoundingOptions, ToStringRoundingOptions},
};

use super::{
    TemporalSlots, check, construct, create, define_class, get, getters, locale,
    options::{self, RoundTo},
    ordering, provider, slots, string, this, to_integer_if_integral,
};
use crate::{Completion, Object, Value, error};

/// The names of a duration's parts, with the largest first.
const PARTS: [&str; 10] = [
    "years",
    "months",
    "weeks",
    "days",
    "hours",
    "minutes",
    "seconds",
    "milliseconds",
    "microseconds",
    "nanoseconds",
];

/// The places of [`PARTS`] in alphabetical order.
const ALPHABETICAL: [usize; 10] = [3, 4, 8, 7, 5, 1, 9, 6, 2, 0];

/// `ToTemporalPartialDurationRecord`: the parts an object has, in the order of [`PARTS`].
fn read(item: &Value) -> Completion<[Option<f64>; 10]> {
    if item.as_object().is_none() {
        return Err(error::type_error("Expected an object with a duration"));
    }
    let mut parts = [None; 10];
    for index in ALPHABETICAL {
        let value = get(item, PARTS[index])?;
        if !value.is_undefined() {
            parts[index] = Some(to_integer_if_integral(&value)?);
        }
    }
    if parts.iter().all(Option::is_none) {
        return Err(error::type_error("A duration needs at least one part"));
    }
    Ok(parts)
}

/// `CreateTemporalDuration`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "saturates, and no duration is so long"
)]
fn from_parts(parts: [f64; 10]) -> Completion<Duration> {
    let [
        years,
        months,
        weeks,
        days,
        hours,
        minutes,
        seconds,
        milliseconds,
        ..,
    ] = parts.map(|it| it as i64);
    let duration = Duration::new(
        years,
        months,
        weeks,
        days,
        hours,
        minutes,
        seconds,
        milliseconds,
        parts[8] as i128,
        parts[9] as i128,
    );
    check(duration)
}

/// Whether the text of a duration has no number that is too large for any part, nor the same unit
/// twice. `temporal_rs` takes both, and makes some of the numbers negative.
fn has_valid_parts(text: &str) -> bool {
    let mut numbers = text.split(|unit: char| !unit.is_ascii_digit());
    let fits = |digits: &str| digits.parse::<u64>().is_ok_and(|number| number < 1 << 53);
    let text = text.to_ascii_uppercase();
    numbers.all(|digits| digits.is_empty() || fits(digits))
        && text.split('T').all(|parts| {
            let is_repeated = |unit: char| parts.matches(unit).count() > 1;
            !"YMWDHS".contains(is_repeated)
        })
}

/// `ToTemporalDuration`.
pub fn to_duration(item: &Value) -> Completion<Duration> {
    if let Some(TemporalSlots::Duration(it)) = slots(item) {
        return Ok(*it);
    }
    if item.as_object().is_none() {
        let text = string(item, "Duration")?;
        if !has_valid_parts(&text) {
            return Err(error::range_error(&format!("Invalid duration: {text}")));
        }
        return check(Duration::from_utf8(text.as_bytes()));
    }
    from_parts(read(item)?.map(Option::unwrap_or_default))
}

/// A part of a duration as a Number.
trait Part {
    fn number(self) -> f64;
}

impl Part for i64 {
    #[expect(clippy::cast_precision_loss, reason = "𝔽(x)")]
    fn number(self) -> f64 {
        self as f64
    }
}

impl Part for i128 {
    #[expect(clippy::cast_precision_loss, reason = "𝔽(x)")]
    fn number(self) -> f64 {
        self as f64
    }
}

pub(super) fn set_up(temporal: &Object) {
    let (constructor, prototype) = define_class::<Duration>(temporal, 0, |call| {
        construct(call, |call| {
            let mut parts = [0.0; 10];
            for (index, part) in parts.iter_mut().enumerate() {
                let value = call.borrowed(index);
                if !value.is_undefined() {
                    *part = to_integer_if_integral(value)?;
                }
            }
            from_parts(parts)
        })
    });
    constructor.methods(&[
        ("from", 1, |call| create(to_duration(call.borrowed(0))?)),
        ("compare", 2, |call| {
            let one = to_duration(call.borrowed(0))?;
            let two = to_duration(call.borrowed(1))?;
            let options = options::options_object(call.borrowed(2))?;
            let relative = options::relative_to(options)?;
            let zones = provider::zones();
            ordering(check(one.compare_with_provider(&two, relative, zones))?)
        }),
    ]);
    getters!(prototype, Duration, |it| {
        "years" => it.years().number(),
        "months" => it.months().number(),
        "weeks" => it.weeks().number(),
        "days" => it.days().number(),
        "hours" => it.hours().number(),
        "minutes" => it.minutes().number(),
        "seconds" => it.seconds().number(),
        "milliseconds" => it.milliseconds().number(),
        "microseconds" => it.microseconds().number(),
        "nanoseconds" => it.nanoseconds().number(),
        "sign" => sign(it),
        "blank" => it.is_zero(),
    });
    prototype.methods(&[
        ("with", 1, |call| {
            let own = this::<Duration>(call, "with")?;
            let own = [
                own.years().number(),
                own.months().number(),
                own.weeks().number(),
                own.days().number(),
                own.hours().number(),
                own.minutes().number(),
                own.seconds().number(),
                own.milliseconds().number(),
                own.microseconds().number(),
                own.nanoseconds().number(),
            ];
            let changed = read(call.borrowed(0))?;
            create(from_parts(std::array::from_fn(|index| {
                changed[index].unwrap_or(own[index])
            }))?)
        }),
        ("negated", 0, |call| {
            create(this::<Duration>(call, "negated")?.negated())
        }),
        ("abs", 0, |call| {
            create(this::<Duration>(call, "abs")?.abs())
        }),
        ("add", 1, |call| {
            let own = this::<Duration>(call, "add")?;
            create(check(own.add(&to_duration(call.borrowed(0))?))?)
        }),
        ("subtract", 1, |call| {
            let own = this::<Duration>(call, "subtract")?;
            create(check(own.subtract(&to_duration(call.borrowed(0))?))?)
        }),
        ("round", 1, |call| {
            let own = this::<Duration>(call, "round")?;
            let mut settings = RoundingOptions::default();
            settings.largest_unit = None;
            let mut relative = None;
            match options::round_to(call.borrowed(0), "smallestUnit")? {
                RoundTo::Unit(unit) => settings.smallest_unit = Some(unit),
                RoundTo::Options(options) => {
                    settings.largest_unit = options::unit(options, "largestUnit")?;
                    relative = options::relative_to(options)?;
                    settings.increment = options::rounding_increment(options)?;
                    settings.rounding_mode = options::rounding_mode(options)?;
                    settings.smallest_unit = options::unit(options, "smallestUnit")?;
                }
            }
            let zones = provider::zones();
            create(check(own.round_with_provider(settings, relative, zones))?)
        }),
        ("total", 1, |call| {
            let own = this::<Duration>(call, "total")?;
            let mut relative = None;
            let unit = match options::round_to(call.borrowed(0), "unit")? {
                RoundTo::Unit(unit) => unit,
                RoundTo::Options(options) => {
                    relative = options::relative_to(options)?;
                    options::unit(options, "unit")?
                        .ok_or_else(|| error::range_error("The option unit is required"))?
                }
            };
            let zones = provider::zones();
            let total = check(own.total_with_provider(unit, relative, zones))?;
            Ok(total.as_inner().into())
        }),
        ("toString", 0, |call| {
            let own = this::<Duration>(call, "toString")?;
            let options = options::options_object(call.borrowed(0))?;
            let options = options::text_options(options)?;
            Ok(check(own.as_temporal_string(options))?.into())
        }),
        ("toLocaleString", 0, |call| {
            locale::duration(this(call, "toLocaleString")?, call)
        }),
        ("toJSON", 0, |call| {
            let own = this::<Duration>(call, "toJSON")?;
            let options = ToStringRoundingOptions::default();
            Ok(check(own.as_temporal_string(options))?.into())
        }),
    ]);
}

fn sign(duration: &Duration) -> f64 {
    match duration.sign() {
        Sign::Positive => 1.0,
        Sign::Zero => 0.0,
        Sign::Negative => -1.0,
    }
}
