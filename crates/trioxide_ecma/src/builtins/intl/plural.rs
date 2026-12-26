//! `Intl.PluralRules` (ECMA-402 §17).

use icu_locale::Locale;

use super::{
    IntlSlots, Service, canonicalize_locale_list, data,
    decimal::{Amount, DigitOptions},
    define_class, locale_matcher, lookup,
    number::{Formatter, Settings, Style},
    number_format::amount,
    prototypes, record, slots, string_option, supported_locales_of,
};
use crate::{
    Call, Completion, Object, Value,
    builtins::{Slots, create_from_constructor, incompatible_receiver},
    create_array_from_list, error,
};

const NAME: &str = "Intl.PluralRules";

/// The internal slots of an `Intl.PluralRules`.
#[derive(Debug)]
pub(crate) struct Rules {
    locale: String,
    kind: &'static str,
    /// Writes the numbers whose categories these are the rules for.
    formatter: Formatter,
}

/// The plural categories of a language's numbers.
#[derive(Debug)]
pub(super) struct Plurals {
    language: String,
    /// The rules for the categories but `other`, in order.
    rules: Vec<(&'static str, &'static str)>,
}

/// The operands of plural rules (UTS #35, part 3, §5.1.1).
struct Operands {
    /// The digits before the point.
    i: u64,
    /// How many digits are after the point, with and without zeros at the end.
    v: u64,
    w: u64,
    /// Those digits.
    f: u64,
    t: u64,
    /// The exponent of compact notation.
    e: u64,
}

fn value(digits: &[u8]) -> u64 {
    // Like ICU, looks at the last 18 digits of a large number only.
    digits[digits.len().saturating_sub(18)..]
        .iter()
        .fold(0, |value, digit| value * 10 + u64::from(*digit))
}

impl Operands {
    fn new(whole: &[u8], fraction: &[u8], exponent: usize) -> Self {
        // Compact notation's `1.5` with an exponent of 6 is 1500000.
        let mut whole = whole.to_vec();
        let moved = exponent.min(fraction.len());
        whole.extend(&fraction[..moved]);
        whole.extend(std::iter::repeat_n(0, exponent - moved));
        let fraction = &fraction[moved..];
        let length = fraction
            .iter()
            .rposition(|digit| *digit != 0)
            .map_or(0, |last| last + 1);
        Self {
            i: value(&whole),
            v: fraction.len() as u64,
            w: length as u64,
            f: value(fraction),
            t: value(&fraction[..length]),
            e: exponent as u64,
        }
    }

    /// Whether a rule such as `v = 0 and i % 10 = 2..4` holds.
    fn matches(&self, rule: &str) -> bool {
        rule.split(" or ")
            .any(|rule| rule.split(" and ").all(|relation| self.holds(relation)))
    }

    fn holds(&self, relation: &str) -> bool {
        let (left, right, is_equal) = match relation.split_once(" != ") {
            Some((left, right)) => (left, right, false),
            None => match relation.split_once(" = ") {
                Some((left, right)) => (left, right, true),
                None => return false,
            },
        };
        let (operand, modulus) = match left.split_once(" % ") {
            Some((operand, modulus)) => (operand, modulus.trim().parse().ok()),
            None => (left, None),
        };
        let value = match operand.trim() {
            // A number with a fraction isn't any of the integers of a rule.
            "n" if self.t != 0 => return !is_equal,
            "n" | "i" => self.i,
            "v" => self.v,
            "w" => self.w,
            "f" => self.f,
            "t" => self.t,
            _ => self.e,
        };
        let value = modulus.map_or(value, |modulus: u64| value % modulus);
        let is_in = right.trim().split(',').any(|range| {
            let (start, end) = range.split_once("..").unwrap_or((range, range));
            match (start.parse::<u64>(), end.parse::<u64>()) {
                (Ok(start), Ok(end)) => (start..=end).contains(&value),
                _ => false,
            }
        });
        is_in == is_equal
    }
}

impl Plurals {
    pub fn new(locale: &Locale, is_ordinal: bool) -> Self {
        let kind = if is_ordinal { "ordinal" } else { "cardinal" };
        let language = locale.id.language.to_string();
        let own = match locale.id.region {
            // Only this region has rules of its own.
            Some(region) if language == "pt" && region.as_str() == "PT" => "pt-PT",
            _ => &language,
        };
        let rules = data::find("und", &format!("{kind} {own}"))
            .or_else(|| data::find("und", &format!("{kind} {language}")))
            .unwrap_or_default();
        Self {
            rules: rules
                .split(data::FIELD)
                .filter_map(|rule| rule.split_once(':'))
                .collect(),
            language,
        }
    }

    /// The category of a number as it is written, with the exponent of compact notation.
    pub fn select(&self, whole: &[u8], fraction: &[u8], exponent: i32) -> &'static str {
        let operands = Operands::new(whole, fraction, usize::try_from(exponent).unwrap_or(0));
        self.rules
            .iter()
            .find(|(_, rule)| operands.matches(rule))
            .map_or("other", |(category, _)| category)
    }

    /// The category of a range between numbers of these ones.
    pub fn range(&self, start: &str, end: &'static str) -> &'static str {
        data::fields(&self.language, "ranges")
            .find_map(|field| {
                field
                    .strip_prefix(start)?
                    .strip_prefix(':')?
                    .strip_prefix(end)?
                    .strip_prefix(':')
            })
            .unwrap_or("other")
    }

    /// The categories, in ECMA-402's order.
    fn categories(&self) -> Vec<&'static str> {
        let has = |name: &str| self.rules.iter().any(|(category, _)| *category == name);
        ["zero", "one", "two", "few", "many"]
            .into_iter()
            .filter(|name| has(name))
            .chain(["other"])
            .collect()
    }
}

fn this_rules<'v>(call: &Call<'v>, method: &str) -> Completion<&'v Rules> {
    match slots(call.this) {
        Some(IntlSlots::Plural(rules)) => Ok(rules),
        _ => Err(incompatible_receiver(method, call.this)),
    }
}

fn create(call: &Call<'_>) -> Completion<Rules> {
    let requested = canonicalize_locale_list(call.borrowed(0))?;
    let options = match call.argument(1) {
        Value::Undefined => Value::Undefined,
        options => crate::to_object(&options)?.into(),
    };
    locale_matcher(&options, NAME)?;
    let kind =
        string_option(&options, "type", &["cardinal", "ordinal"], NAME)?.unwrap_or("cardinal");
    let notations = ["standard", "compact", "scientific", "engineering"];
    let notation = string_option(&options, "notation", &notations, NAME)?.unwrap_or("standard");
    let compact_display =
        string_option(&options, "compactDisplay", &["short", "long"], NAME)?.unwrap_or("short");
    let digits = DigitOptions::read(&options, (0, 3), notation == "compact", NAME)?;
    let (locale, _) = lookup(&requested, Service::Plural);
    let settings = Settings {
        style: Style::Decimal,
        digits,
        grouping: Some("auto"),
        notation,
        compact_display,
        sign_display: "auto",
    };
    Ok(Rules {
        locale: locale.to_string(),
        kind,
        formatter: Formatter::new(&locale, "latn", settings, false)
            .with_plurals(Plurals::new(&locale, kind == "ordinal")),
    })
}

pub(super) fn set_up(intl: &Object) {
    let prototype = &prototypes().plural;
    let constructor = define_class(intl, "PluralRules", prototype, |call| {
        if call.new_target.is_none() {
            return create_from_constructor(call, NAME, &prototypes().plural, Slots::Ordinary)
                .map(Value::from);
        }
        let slots = Slots::Intl(Box::new(IntlSlots::Plural(Box::new(create(call)?))));
        Ok(create_from_constructor(call, NAME, &prototypes().plural, slots)?.into())
    });
    constructor.methods(&[("supportedLocalesOf", 1, |call| {
        supported_locales_of(call, Service::Plural, NAME)
    })]);
    prototype.methods(&[
        ("resolvedOptions", 0, |call| {
            let own = this_rules(call, "Intl.PluralRules.prototype.resolvedOptions")?;
            let settings = &own.formatter.settings;
            let mut properties = vec![
                ("locale", own.locale.as_str().into()),
                ("type", own.kind.into()),
                ("notation", settings.notation.into()),
            ];
            if settings.notation == "compact" {
                properties.push(("compactDisplay", settings.compact_display.into()));
            }
            settings.digits.describe(&mut properties);
            let categories = own
                .formatter
                .plurals
                .categories()
                .into_iter()
                .map(Value::from);
            properties.push((
                "pluralCategories",
                create_array_from_list(categories).into(),
            ));
            settings.digits.describe_rounding(&mut properties);
            Ok(record(&properties))
        }),
        ("select", 1, |call| {
            let own = this_rules(call, "Intl.PluralRules.prototype.select")?;
            Ok(own.formatter.category(&amount(call.borrowed(0))?).into())
        }),
        ("selectRange", 2, |call| {
            let own = this_rules(call, "Intl.PluralRules.prototype.selectRange")?;
            let read = |index: usize, name: &str| -> Completion<()> {
                if call.argument(index).is_undefined() {
                    return Err(error::type_error(&format!("Invalid {name} : undefined")));
                }
                Ok(())
            };
            read(0, "startRange")?;
            read(1, "endRange")?;
            let start = amount(call.borrowed(0))?;
            let end = amount(call.borrowed(1))?;
            for (value, name) in [(&start, "startRange"), (&end, "endRange")] {
                if *value == Amount::NaN {
                    return Err(error::range_error(&format!("Invalid {name} : NaN")));
                }
            }
            let own = &own.formatter;
            Ok(own
                .plurals
                .range(own.category(&start), own.category(&end))
                .into())
        }),
    ]);
}
