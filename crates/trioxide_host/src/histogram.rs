//! `native:histogram`: a high dynamic range histogram, for `node:perf_hooks`.
//!
//! It counts values in buckets whose width doubles as the values do, so that each value keeps the
//! same number of significant figures. The layout is that of `HdrHistogram`, which Node uses, so
//! that what comes out is the same.

use std::sync::{Mutex, PoisonError};

use trioxide_ecma::{self as js, BigInt, Call, Completion, Value};

struct Histogram {
    highest: i64,
    /// Values are counted in units of this power of two.
    unit_magnitude: u32,
    /// Each bucket has this power of two of parts, of which only the first uses its lower half.
    magnitude: u32,
    counts: Vec<i64>,
    total: i64,
    /// The least value that isn't zero.
    least: i64,
    most: i64,
    /// What was recorded, and what was too large to be. Those of `add` are what Node says they
    /// are, not what `total` is.
    recorded: i64,
    exceeds: i64,
    /// When `recordDelta` was last called, in nanoseconds, or 0.
    previous: i64,
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "as Node's"
)]
impl Histogram {
    fn new(lowest: i64, highest: i64, figures: u32) -> Self {
        let resolution = 2 * 10_u64.pow(figures);
        let magnitude = resolution.next_power_of_two().ilog2();
        let mut histogram = Self {
            highest,
            unit_magnitude: lowest.max(1).ilog2(),
            magnitude,
            counts: Vec::new(),
            total: 0,
            least: i64::MAX,
            most: 0,
            recorded: 0,
            exceeds: 0,
            previous: 0,
        };
        let bucket = histogram.bucket(highest);
        histogram.counts = vec![0; (bucket + 2) << (magnitude - 1)];
        histogram
    }

    fn bucket(&self, value: i64) -> usize {
        let first = ((1_i64 << self.magnitude) - 1).unbounded_shl(self.unit_magnitude);
        let size = (value | first).cast_unsigned().bit_width();
        size.saturating_sub(self.unit_magnitude + self.magnitude) as usize
    }

    fn index(&self, value: i64) -> usize {
        let bucket = self.bucket(value);
        let part = value >> (bucket as u32 + self.unit_magnitude);
        // The lower half of a bucket is the one before it.
        (bucket << (self.magnitude - 1)) + usize::try_from(part).unwrap_or(0)
    }

    /// The least value that is counted at an index.
    fn value_at(&self, index: usize) -> i64 {
        let half = 1 << (self.magnitude - 1);
        let bucket = (index / half).saturating_sub(1);
        let part = (index - bucket * half) as i64;
        part << (bucket as u32 + self.unit_magnitude)
    }

    /// How many values are counted together with this one.
    fn width(&self, value: i64) -> i64 {
        1 << (self.bucket(value) as u32 + self.unit_magnitude)
    }

    fn lowest_equivalent(&self, value: i64) -> i64 {
        value & !(self.width(value) - 1)
    }

    fn highest_equivalent(&self, value: i64) -> i64 {
        self.lowest_equivalent(value) + (self.width(value) - 1)
    }

    fn median_equivalent(&self, value: i64) -> i64 {
        self.lowest_equivalent(value) + (self.width(value) >> 1)
    }

    fn count(&mut self, value: i64, count: i64) -> bool {
        if value < 0 || value > self.highest {
            return false;
        }
        let index = self.index(value);
        self.counts[index] += count;
        self.total += count;
        if value != 0 {
            self.least = self.least.min(value);
        }
        self.most = self.most.max(value);
        true
    }

    fn record(&mut self, value: i64) {
        if self.count(value, 1) {
            self.recorded += 1;
        } else {
            self.exceeds += 1;
        }
    }

    fn min(&self) -> i64 {
        if self.counts[0] > 0 {
            0
        } else if self.least == i64::MAX {
            i64::MAX
        } else {
            self.lowest_equivalent(self.least)
        }
    }

    fn max(&self) -> i64 {
        if self.most == 0 {
            return 0;
        }
        self.highest_equivalent(self.most)
    }

    /// The values that were recorded, each with its count.
    fn values(&self) -> impl Iterator<Item = (i64, i64)> {
        let counts = self.counts.iter().enumerate();
        counts
            .filter(|&(_, &count)| count > 0)
            .map(|(index, &count)| (self.value_at(index), count))
    }

    fn mean(&self) -> f64 {
        let sum = self.values().fold(0_i64, |sum, (value, count)| {
            sum.wrapping_add(count.wrapping_mul(self.median_equivalent(value)))
        });
        sum as f64 / self.total as f64
    }

    fn deviation(&self) -> f64 {
        let mean = self.mean();
        let sum: f64 = self
            .values()
            .map(|(value, count)| {
                let difference = self.median_equivalent(value) as f64 - mean;
                difference * difference * count as f64
            })
            .sum();
        (sum / self.total as f64).sqrt()
    }

    fn percentile(&self, percentile: f64) -> i64 {
        let wanted = ((percentile / 100.0 * self.total as f64 + 0.5) as i64).max(1);
        let mut seen = 0;
        let found = self.values().find(|(_, count)| {
            seen += count;
            seen >= wanted
        });
        self.highest_equivalent(found.map_or(0, |(value, _)| value))
    }

    /// Percentiles that halve the distance to 100 each time, with their values.
    fn percentiles(&self) -> Vec<(f64, i64)> {
        let mut all = Vec::new();
        let mut percentile = 0.0;
        let mut seen = 0;
        let mut last = 0;
        for (value, count) in self.values() {
            seen += count;
            last = value;
            while percentile <= 100.0 * seen as f64 / self.total as f64 {
                all.push((percentile, value));
                if seen == self.total {
                    break;
                }
                let halvings = (100.0 / (100.0 - percentile)).ln() / std::f64::consts::LN_2;
                percentile += 100.0 / (halvings.trunc() + 1.0).exp2();
            }
        }
        all.push((100.0, last));
        all
    }

    fn reset(&mut self) {
        self.counts.fill(0);
        self.total = 0;
        self.least = i64::MAX;
        self.most = 0;
        self.recorded = 0;
        self.exceeds = 0;
        self.previous = 0;
    }
}

/// `histogram(lowest, highest, figures)`: a function of the name of an operation and its arguments.
/// Integers are returned as `BigInt`s. Threads can share it.
pub fn histogram(call: &Call<'_>) -> Completion {
    let figures = js::to_uint32(&call.argument(2))?.clamp(1, 5);
    let (lowest, highest) = (integer(call, 0)?, integer(call, 1)?);
    let state = Mutex::new(Histogram::new(lowest, highest, figures));
    Ok(js::shared_closure(move |call| {
        operate(
            &mut state.lock().unwrap_or_else(PoisonError::into_inner),
            call,
        )
    }))
}

fn operate(histogram: &mut Histogram, call: &Call<'_>) -> Completion {
    match &*crate::text(call, 0)?.to_string() {
        "record" => histogram.record(integer(call, 1)?),
        "recordDelta" => {
            #[expect(clippy::cast_possible_truncation, reason = "centuries")]
            let now = (js::now() * 1e6) as i64;
            if histogram.previous > 0 {
                histogram.record(now - histogram.previous);
            }
            histogram.previous = now;
        }
        // Adds a value of another histogram, and `merge` the rest.
        "add" => {
            histogram.count(integer(call, 1)?, integer(call, 2)?);
        }
        "merge" => {
            histogram.recorded += integer(call, 1)?;
            histogram.exceeds += integer(call, 2)?;
            histogram.previous = histogram.previous.max(integer(call, 3)?);
        }
        "reset" => histogram.reset(),
        "count" => return Ok(big(histogram.recorded)),
        "exceeds" => return Ok(big(histogram.exceeds)),
        "previous" => return Ok(big(histogram.previous)),
        "min" => return Ok(big(histogram.min())),
        "max" => return Ok(big(histogram.max())),
        "mean" => return Ok(histogram.mean().into()),
        "stddev" => return Ok(histogram.deviation().into()),
        "percentile" => {
            let percentile = js::to_number(&call.argument(1))?;
            return Ok(big(histogram.percentile(percentile)));
        }
        "percentiles" => {
            let all = histogram.percentiles().into_iter();
            return Ok(pairs(
                all.map(|(percentile, value)| (percentile.into(), value)),
            ));
        }
        "values" => {
            return Ok(pairs(
                histogram.values().map(|(value, count)| (big(value), count)),
            ));
        }
        name => unreachable!("histograms have no {name}"),
    }
    Ok(Value::Undefined)
}

fn big(value: i64) -> Value {
    BigInt::from(value).into()
}

fn pairs(all: impl Iterator<Item = (Value, i64)>) -> Value {
    let pairs = all.map(|(key, value)| js::create_array_from_list([key, big(value)]).into());
    js::create_array_from_list(pairs).into()
}

/// An argument that is an integer or a `BigInt`.
#[expect(clippy::cast_possible_truncation, reason = "saturates")]
fn integer(call: &Call<'_>, index: usize) -> Completion<i64> {
    match call.argument(index) {
        Value::BigInt(value) => Ok(i64::try_from(&*value).unwrap_or(i64::MAX)),
        value => Ok(js::to_number(&value)? as i64),
    }
}
