//! Decimal numbers of any size, and how `Intl` rounds them (ECMA-402 §16.5.8).

use std::cmp::Ordering;

use num_bigint::BigUint;

use super::{number_option, string_option};
use crate::{Boolean, Completion, Value, error, to_boolean};

/// `digits` × 10^`exponent`, without leading or trailing zeros in `digits`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Decimal {
    pub is_negative: bool,
    pub digits: Vec<u8>,
    pub exponent: i32,
}

/// An intl mathematical value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Amount {
    NaN,
    Infinite { is_negative: bool },
    Finite(Decimal),
}

impl From<f64> for Amount {
    fn from(x: f64) -> Self {
        if x.is_nan() {
            Self::NaN
        } else if x.is_infinite() {
            Self::Infinite {
                is_negative: x < 0.0,
            }
        } else {
            // The shortest decimal that is this double, as ICU uses.
            Self::Finite(Decimal::parse(&format!("{x:e}")))
        }
    }
}

impl Decimal {
    fn new(is_negative: bool, digits: &[u8], exponent: i32) -> Self {
        let start = digits.iter().take_while(|digit| **digit == 0).count();
        let end = digits.iter().rev().take_while(|digit| **digit == 0).count();
        if start == digits.len() {
            return Self {
                is_negative,
                digits: Vec::new(),
                exponent: 0,
            };
        }
        Self {
            is_negative,
            digits: digits[start..digits.len() - end].into(),
            exponent: exponent + i32::try_from(end).unwrap_or(i32::MAX),
        }
    }

    /// Parses a valid `StrDecimalLiteral`.
    pub fn parse(text: &str) -> Self {
        let (is_negative, text) = match text.as_bytes().first() {
            Some(b'-') => (true, &text[1..]),
            Some(b'+') => (false, &text[1..]),
            _ => (false, text),
        };
        let (mantissa, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let digits: Vec<u8> = whole
            .bytes()
            .chain(fraction.bytes())
            .map(|b| b - b'0')
            .collect();
        let exponent: i32 = exponent.parse().unwrap_or(0);
        let places = i32::try_from(fraction.len()).unwrap_or(i32::MAX);
        Self::new(is_negative, &digits, exponent - places)
    }

    pub fn is_zero(&self) -> bool {
        self.digits.is_empty()
    }

    /// The exponent of its first digit, 0 for zero.
    pub fn magnitude(&self) -> i32 {
        if self.is_zero() {
            0
        } else {
            self.exponent + self.length() - 1
        }
    }

    fn length(&self) -> i32 {
        i32::try_from(self.digits.len()).unwrap_or(i32::MAX)
    }

    /// Multiplies it by a power of ten.
    pub fn scale(&mut self, power: i32) {
        if !self.is_zero() {
            self.exponent += power;
        }
    }

    /// The digits before the point, none for 0.
    pub fn whole(&self) -> Vec<u8> {
        let end = usize::try_from(self.length() + self.exponent).unwrap_or(0);
        let mut digits = self.digits.clone();
        digits.resize(end, 0);
        digits
    }

    /// The digits after the point, without zeros at the end.
    pub fn fraction(&self) -> Vec<u8> {
        let places = usize::try_from(-self.exponent).unwrap_or(0);
        let mut digits = vec![0; places.saturating_sub(self.digits.len())];
        digits.extend(&self.digits[self.digits.len().saturating_sub(places)..]);
        digits
    }

    /// Rounds it to a multiple of `increment` × 10^`position`.
    fn round(&mut self, position: i32, increment: u32, mode: &str) {
        if self.is_zero() || (increment == 1 && self.exponent >= position) {
            return;
        }
        // What is kept, and what goes: whether it is below, at or above half a unit.
        let kept = usize::try_from(self.length() + self.exponent - position).unwrap_or(0);
        let mut digits = self.digits.clone();
        digits.resize(digits.len().max(kept), 0);
        let rest = if self.length() + self.exponent < position {
            // Less than a tenth of a unit.
            &[1][..]
        } else {
            &digits[kept..]
        };
        let is_whole = rest.iter().all(|digit| *digit == 0);
        let half = match rest.first() {
            _ if self.length() + self.exponent < position => Ordering::Less,
            None => Ordering::Less,
            Some(first) => first
                .cmp(&5)
                .then_with(|| rest[1..].iter().any(|digit| *digit != 0).cmp(&false)),
        };
        let kept = BigUint::from_radix_be(&digits[..kept], 10).unwrap_or_default();
        let increment = BigUint::from(increment);
        let remainder = &kept % &increment;
        let mut quotient = &kept / &increment;
        if is_whole && remainder == BigUint::ZERO {
            return;
        }
        // Compares the remainder and the rest with half an increment.
        let twice = &remainder * 2_u32;
        let half = if twice >= increment {
            if twice == increment && is_whole {
                Ordering::Equal
            } else {
                Ordering::Greater
            }
        } else if twice + 1_u32 == increment {
            half
        } else {
            Ordering::Less
        };
        let is_even = !quotient.bit(0);
        let goes_away = match mode {
            "ceil" => !self.is_negative,
            "floor" => self.is_negative,
            "expand" => true,
            "trunc" => false,
            _ if half != Ordering::Equal => half == Ordering::Greater,
            "halfCeil" => !self.is_negative,
            "halfFloor" => self.is_negative,
            "halfTrunc" => false,
            "halfEven" => !is_even,
            _ => true,
        };
        if goes_away {
            quotient += 1_u32;
        }
        let digits = (quotient * increment).to_radix_be(10);
        *self = Self::new(self.is_negative, &digits, position);
    }
}

/// Which digits decide where a number is rounded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RoundingType {
    Fraction,
    Significant,
    MorePrecision,
    LessPrecision,
}

/// The slots that `SetNumberFormatDigitOptions` sets.
#[derive(Debug, Clone)]
pub(super) struct DigitOptions {
    pub minimum_integer: i32,
    pub minimum_fraction: i32,
    pub maximum_fraction: i32,
    pub minimum_significant: i32,
    pub maximum_significant: i32,
    pub rounding: RoundingType,
    pub increment: u32,
    pub mode: &'static str,
    /// `roundingPriority`, as `resolvedOptions` gives it.
    pub priority: &'static str,
    pub trailing_zeros: &'static str,
}

const INCREMENTS: [i32; 15] = [
    1, 2, 5, 10, 20, 25, 50, 100, 200, 250, 500, 1000, 2000, 2500, 5000,
];

impl DigitOptions {
    /// `SetNumberFormatDigitOptions`.
    pub fn read(
        options: &Value,
        default_fractions: (i32, i32),
        is_compact: bool,
        service: &str,
    ) -> Completion<Self> {
        let out_of_range =
            |name: &str| error::range_error(&format!("{name} value is out of range."));
        let minimum_integer = number_option(options, "minimumIntegerDigits", 1, 21)?.unwrap_or(1);
        let raw = |name: &str| match options {
            Value::Undefined => Ok(Value::Undefined),
            options => crate::get_v(options, &name.into()),
        };
        let minimum_fraction = raw("minimumFractionDigits")?;
        let maximum_fraction = raw("maximumFractionDigits")?;
        let minimum_significant = raw("minimumSignificantDigits")?;
        let maximum_significant = raw("maximumSignificantDigits")?;
        let increment = number_option(options, "roundingIncrement", 1, 5000)?.unwrap_or(1);
        if !INCREMENTS.contains(&increment) {
            return Err(out_of_range("roundingIncrement"));
        }
        let modes = [
            "ceil",
            "floor",
            "expand",
            "trunc",
            "halfCeil",
            "halfFloor",
            "halfExpand",
            "halfTrunc",
            "halfEven",
        ];
        let mode = string_option(options, "roundingMode", &modes, service)?.unwrap_or("halfExpand");
        let priorities = ["auto", "morePrecision", "lessPrecision"];
        let priority =
            string_option(options, "roundingPriority", &priorities, service)?.unwrap_or("auto");
        let trailing_zeros = string_option(
            options,
            "trailingZeroDisplay",
            &["auto", "stripIfInteger"],
            service,
        )?
        .unwrap_or("auto");

        let has_significant =
            !minimum_significant.is_undefined() || !maximum_significant.is_undefined();
        let has_fraction = !minimum_fraction.is_undefined() || !maximum_fraction.is_undefined();
        let needs_significant = priority != "auto" || has_significant;
        let needs_fraction =
            priority != "auto" || !(needs_significant || (!has_fraction && is_compact));
        let mut own = Self {
            minimum_integer,
            minimum_fraction: 0,
            maximum_fraction: 0,
            minimum_significant: 1,
            maximum_significant: 21,
            rounding: match priority {
                "morePrecision" => RoundingType::MorePrecision,
                "lessPrecision" => RoundingType::LessPrecision,
                _ if has_significant => RoundingType::Significant,
                _ => RoundingType::Fraction,
            },
            increment: increment.unsigned_abs(),
            mode,
            priority,
            trailing_zeros,
        };
        if needs_significant && has_significant {
            let name = "minimumSignificantDigits";
            own.minimum_significant = in_range(&minimum_significant, name, 1, 21)?.unwrap_or(1);
            let least = own.minimum_significant;
            let name = "maximumSignificantDigits";
            own.maximum_significant =
                in_range(&maximum_significant, name, least, 21)?.unwrap_or(21);
        }
        if needs_fraction {
            (own.minimum_fraction, own.maximum_fraction) = default_fractions;
        }
        if needs_fraction && has_fraction {
            let minimum = in_range(&minimum_fraction, "minimumFractionDigits", 0, 100)?;
            let maximum = in_range(&maximum_fraction, "maximumFractionDigits", 0, 100)?;
            (own.minimum_fraction, own.maximum_fraction) = match (minimum, maximum) {
                (Some(minimum), Some(maximum)) if minimum > maximum => {
                    return Err(out_of_range("maximumFractionDigits"));
                }
                (Some(minimum), Some(maximum)) => (minimum, maximum),
                (None, Some(maximum)) => (default_fractions.0.min(maximum), maximum),
                (Some(minimum), None) => (minimum, default_fractions.1.max(minimum)),
                (None, None) => default_fractions,
            };
        }
        if !needs_significant && !needs_fraction {
            own.maximum_significant = 2;
            own.rounding = RoundingType::MorePrecision;
            own.priority = "morePrecision";
        }
        if own.increment != 1 {
            if own.rounding != RoundingType::Fraction {
                return Err(error::type_error("RoundingType is not fractionDigits"));
            }
            if own.minimum_fraction != own.maximum_fraction {
                return Err(out_of_range("maximumFractionDigits"));
            }
        }
        Ok(own)
    }

    /// Rounds a number and gives how many digits it has after the point at least.
    pub fn round(&self, number: &mut Decimal) -> i32 {
        let fraction = -self.maximum_fraction;
        let magnitude = number.magnitude();
        let mut significant = magnitude - self.maximum_significant + 1;
        let position = match self.rounding {
            RoundingType::Fraction => fraction,
            RoundingType::Significant => significant,
            RoundingType::MorePrecision => fraction.min(significant),
            RoundingType::LessPrecision => fraction.max(significant),
        };
        number.round(position, self.increment, self.mode);
        if !number.is_zero() && number.magnitude() != magnitude && fraction == significant {
            significant += 1;
        }
        let is_significant = match self.rounding {
            RoundingType::Fraction => false,
            RoundingType::Significant => true,
            RoundingType::MorePrecision => significant <= fraction,
            RoundingType::LessPrecision => significant > fraction,
        };
        if is_significant {
            (self.minimum_significant - 1 - number.magnitude()).max(0)
        } else {
            self.minimum_fraction
        }
    }

    /// A rounded number's digits before and after the point.
    pub fn digits(&self, number: &Decimal, minimum_fraction: i32) -> (Vec<u8>, Vec<u8>) {
        let whole = number.whole();
        let least = usize::try_from(self.minimum_integer).unwrap_or(1);
        let mut padded = vec![0; least.saturating_sub(whole.len())];
        padded.extend(whole);
        let mut fraction = number.fraction();
        if !(self.trailing_zeros == "stripIfInteger" && fraction.is_empty()) {
            let least = usize::try_from(minimum_fraction).unwrap_or(0);
            fraction.resize(fraction.len().max(least), 0);
        }
        (padded, fraction)
    }

    /// The digits' properties of `resolvedOptions`.
    pub fn describe(&self, properties: &mut Vec<(&str, Value)>) {
        properties.push(("minimumIntegerDigits", self.minimum_integer.into()));
        if self.rounding != RoundingType::Significant {
            properties.push(("minimumFractionDigits", self.minimum_fraction.into()));
            properties.push(("maximumFractionDigits", self.maximum_fraction.into()));
        }
        if self.rounding != RoundingType::Fraction {
            properties.push(("minimumSignificantDigits", self.minimum_significant.into()));
            properties.push(("maximumSignificantDigits", self.maximum_significant.into()));
        }
    }

    /// The other properties of `resolvedOptions`.
    pub fn describe_rounding(&self, properties: &mut Vec<(&str, Value)>) {
        properties.push(("roundingIncrement", f64::from(self.increment).into()));
        properties.push(("roundingMode", self.mode.into()));
        // V8 doesn't see the priority when it also has to drop zeros.
        let priority = match self.trailing_zeros {
            "auto" => self.priority,
            _ => "auto",
        };
        properties.push(("roundingPriority", priority.into()));
        properties.push(("trailingZeroDisplay", self.trailing_zeros.into()));
    }
}

/// `DefaultNumberOption`.
pub(super) fn in_range(
    value: &Value,
    name: &str,
    least: i32,
    most: i32,
) -> Completion<Option<i32>> {
    if value.is_undefined() {
        return Ok(None);
    }
    let number = crate::to_number(value)?;
    if !(f64::from(least)..=f64::from(most)).contains(&number) {
        return Err(error::range_error(&format!(
            "{name} value is out of range."
        )));
    }
    #[expect(clippy::cast_possible_truncation, reason = "it is in range")]
    Ok(Some(number.floor() as i32))
}

/// The value of `useGrouping`: `None` for false.
pub(super) fn grouping_option(
    options: &Value,
    default: &'static str,
    service: &str,
) -> Completion<Option<&'static str>> {
    let value = match options {
        Value::Undefined => Value::Undefined,
        options => crate::get_v(options, &"useGrouping".into())?,
    };
    if value.is_undefined() {
        return Ok(Some(default));
    }
    if matches!(value, Value::Boolean(Boolean::True)) {
        return Ok(Some("always"));
    }
    if !to_boolean(&value) {
        return Ok(None);
    }
    let text = crate::to_string(&value)?.to_string();
    if text == "true" || text == "false" {
        return Ok(Some(default));
    }
    ["min2", "auto", "always"]
        .into_iter()
        .find(|own| *own == text)
        .map(Some)
        .ok_or_else(|| {
            error::range_error(&format!(
                "Value {text} out of range for {service} options property useGrouping"
            ))
        })
}
