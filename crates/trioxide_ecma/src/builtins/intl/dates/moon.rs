//! The months of the Islamic calendar that start with the new moon, as ICU calculates them.
//!
//! ICU4X only has a calendar for Mecca. This is ICU's own, with the method of Duffett-Smith's
//! "Practical Astronomy with your Calculator", so that dates are those of other engines.

use std::f64::consts::{PI, TAU};

/// The days between new moons.
const SYNODIC_MONTH: f64 = 29.530_588_853;
/// Days from 1 January 1970 to the day before the first one of the calendar.
const HIJRA: f64 = -492_148.0;
/// Days from the epoch of the Sun's and the Moon's elements, the start of 1990.
const ELEMENTS: f64 = 7_304.0;

/// An angle from 0 to a full turn.
fn normalize(angle: f64) -> f64 {
    angle - TAU * (angle / TAU).floor()
}

/// The place of a body on its orbit, by Kepler's equation.
fn true_anomaly(mean: f64, eccentricity: f64) -> f64 {
    let mut own = mean;
    loop {
        let delta = own - eccentricity * own.sin() - mean;
        own -= delta / (1.0 - eccentricity * own.cos());
        if delta.abs() <= 1e-5 {
            break;
        }
    }
    2.0 * ((own / 2.0).tan() * ((1.0 + eccentricity) / (1.0 - eccentricity)).sqrt()).atan()
}

/// How far the Moon is ahead of the Sun on some day after 1970, in degrees up to 180.
fn moon_age(day: f64) -> f64 {
    let day = day - ELEMENTS;
    let degree = PI / 180.0;

    let perigee = 282.768_422 * degree;
    let sun_anomaly = normalize(TAU / 365.242_191 * day + 279.403_303 * degree - perigee);
    let sun = normalize(true_anomaly(sun_anomaly, 0.016_713) + perigee);

    let mean = normalize(13.176_396_6 * degree * day + 318.351_648 * degree);
    let anomaly = normalize(mean - 0.111_404_1 * degree * day - 36.340_410 * degree);
    let evection = 1.273_9 * degree * (2.0 * (mean - sun) - anomaly).sin();
    let annual = 0.185_8 * degree * sun_anomaly.sin();
    let anomaly = anomaly + evection - annual - 0.37 * degree * sun_anomaly.sin();
    let center = 6.288_6 * degree * anomaly.sin();
    let moon = mean + evection + center - annual + 0.214 * degree * (2.0 * anomaly).sin();
    let moon = moon + 0.658_3 * degree * (2.0 * (moon - sun)).sin();

    let node = normalize(318.510_107 * degree - 0.052_953_9 * degree * day)
        - 0.16 * degree * sun_anomaly.sin();
    let (y, x) = (moon - node).sin_cos();
    let moon = (y * (5.145_366 * degree).cos()).atan2(x) + node;

    let age = normalize(moon - sun) / degree;
    if age > 180.0 { age - 360.0 } else { age }
}

/// The first day of a month, counted from the first one of the calendar.
fn month_start(month: f64) -> f64 {
    let mut day = HIJRA + (month * SYNODIC_MONTH).floor();
    if moon_age(day) >= 0.0 {
        while moon_age(day) >= 0.0 {
            day -= 1.0;
        }
    } else {
        while moon_age(day) < 0.0 {
            day += 1.0;
        }
    }
    day - HIJRA + 1.0
}

/// The year, month and day of a day after 1970.
pub fn date(day: i64) -> (i64, usize, i64) {
    #[expect(clippy::cast_precision_loss, reason = "a time value has few days")]
    let days = day as f64 - HIJRA;
    let mut month = (days / SYNODIC_MONTH).floor() + 1.0;
    let mut start = month_start(month);
    while start > days {
        month -= 1.0;
        start = month_start(month);
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a time value has few months"
    )]
    let (month, day) = (month as i64, (days - start) as i64 + 1);
    (
        month.div_euclid(12) + 1,
        usize::try_from(month.rem_euclid(12)).unwrap_or(0) + 1,
        day,
    )
}
