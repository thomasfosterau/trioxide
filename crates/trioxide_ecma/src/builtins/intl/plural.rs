//! `Intl.PluralRules` (ECMA-402 §17).

use fixed_decimal::CompactDecimal;
use icu_locale::Locale;
use icu_plurals::{
    PluralCategory, PluralOperands, PluralRuleType, PluralRules, PluralRulesOptions,
    PluralRulesPreferences,
};

use super::{
    IntlSlots, Service, canonicalize_locale_list, data,
    decimal::{Amount, DigitOptions},
    define_class, locale_matcher, lookup, prototypes, record, slots, string_option,
    supported_locales_of,
};
use crate::{
    Call, Completion, Object, Value,
    builtins::{Slots, create_from_constructor, incompatible_receiver},
    create_array_from_list, error, to_number,
};

const NAME: &str = "Intl.PluralRules";

/// The internal slots of an `Intl.PluralRules`.
#[derive(Debug)]
pub(crate) struct Rules {
    locale: String,
    kind: &'static str,
    digits: DigitOptions,
    plurals: Plurals,
}

/// The plural categories of a language's numbers.
#[derive(Debug)]
pub(super) struct Plurals {
    language: String,
    rules: Option<PluralRules>,
}

fn name(category: PluralCategory) -> &'static str {
    match category {
        PluralCategory::Zero => "zero",
        PluralCategory::One => "one",
        PluralCategory::Two => "two",
        PluralCategory::Few => "few",
        PluralCategory::Many => "many",
        PluralCategory::Other => "other",
    }
}

impl Plurals {
    pub fn new(locale: &Locale, is_ordinal: bool) -> Self {
        let kind = if is_ordinal {
            PluralRuleType::Ordinal
        } else {
            PluralRuleType::Cardinal
        };
        let options = PluralRulesOptions::default().with_type(kind);
        // Only `pt-PT` has rules of its own: `pt-AO` has those of `pt`, unlike in ICU4X.
        let mut own = Locale::from(locale.id.clone());
        if own.to_string() != "pt-PT" {
            own.id = own.id.language.into();
        }
        Self {
            language: locale.id.language.to_string(),
            rules: PluralRules::try_new(PluralRulesPreferences::from(&own), options).ok(),
        }
    }

    /// The category of a number as it is written, with the exponent of compact notation.
    pub fn select(&self, whole: &[u8], fraction: &[u8], exponent: i32) -> &'static str {
        let text = |digits: &[u8]| -> String {
            digits
                .iter()
                .map(|digit| char::from(b'0' + digit))
                .collect()
        };
        // Like ICU, looks at the last 18 digits of a large number only.
        let zeros = usize::try_from(exponent).unwrap_or(0);
        let mut number = text(&whole[whole.len().saturating_sub(18_usize.saturating_sub(zeros))..]);
        if number.is_empty() {
            number.push('0');
        }
        if !fraction.is_empty() {
            number.push('.');
            number.push_str(&text(fraction));
        }
        if exponent != 0 {
            number = format!("{number}c{exponent}");
        }
        let (Some(rules), Ok(number)) = (&self.rules, number.parse::<CompactDecimal>()) else {
            return "other";
        };
        let operands = PluralOperands::from(&number);
        name(rules.category_for(operands))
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

    /// The categories, in V8's order.
    fn categories(&self) -> Vec<&'static str> {
        let mut names: Vec<_> = self
            .rules
            .iter()
            .flat_map(PluralRules::categories)
            .map(name)
            .filter(|name| *name != "other")
            .collect();
        names.sort_unstable();
        names.push("other");
        names
    }
}

impl Rules {
    fn category(&self, number: f64) -> &'static str {
        let Amount::Finite(mut number) = Amount::from(number) else {
            return "other";
        };
        let least = self.digits.round(&mut number);
        let (whole, fraction) = self.digits.digits(&number, least);
        self.plurals.select(&whole, &fraction, 0)
    }
}

fn this_rules<'v>(call: &Call<'v>, method: &str) -> Completion<&'v Rules> {
    match slots(call.this) {
        Some(IntlSlots::Plural(rules)) => Ok(rules),
        _ => Err(incompatible_receiver(method, call.this)),
    }
}

fn create(call: &Call<'_>) -> Completion<Rules> {
    let requested = canonicalize_locale_list(&call.argument(0))?;
    let options = match call.argument(1) {
        Value::Undefined => Value::Undefined,
        options => crate::to_object(&options)?.into(),
    };
    locale_matcher(&options, NAME)?;
    let kind =
        string_option(&options, "type", &["cardinal", "ordinal"], NAME)?.unwrap_or("cardinal");
    let digits = DigitOptions::read(&options, (0, 3), false, NAME)?;
    let (locale, _) = lookup(&requested, Service::Plural);
    Ok(Rules {
        locale: locale.to_string(),
        kind,
        digits,
        plurals: Plurals::new(&locale, kind == "ordinal"),
    })
}

pub(super) fn set_up(intl: &Object) {
    let prototype = &prototypes().plural;
    let constructor = define_class(intl, "PluralRules", prototype, |call| {
        if call.new_target.is_none() {
            return create_from_constructor(call, NAME, &prototypes().plural, Slots::Ordinary)
                .map(Value::from);
        }
        let slots = Slots::Intl(Box::new(IntlSlots::Plural(create(call)?)));
        Ok(create_from_constructor(call, NAME, &prototypes().plural, slots)?.into())
    });
    constructor.methods(&[("supportedLocalesOf", 1, |call| {
        supported_locales_of(call, Service::Plural, NAME)
    })]);
    prototype.methods(&[
        ("resolvedOptions", 0, |call| {
            let own = this_rules(call, "Intl.PluralRules.prototype.resolvedOptions")?;
            let mut properties = vec![
                ("locale", own.locale.as_str().into()),
                ("type", own.kind.into()),
            ];
            own.digits.describe(&mut properties);
            let categories = own.plurals.categories().into_iter().map(Value::from);
            properties.push((
                "pluralCategories",
                create_array_from_list(categories).into(),
            ));
            own.digits.describe_rounding(&mut properties);
            Ok(record(&properties))
        }),
        ("select", 1, |call| {
            let own = this_rules(call, "Intl.PluralRules.prototype.select")?;
            Ok(own.category(to_number(&call.argument(0))?).into())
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
            let start = to_number(&call.argument(0))?;
            let end = to_number(&call.argument(1))?;
            for (value, name) in [(start, "startRange"), (end, "endRange")] {
                if value.is_nan() {
                    return Err(error::range_error(&format!("Invalid {name} : NaN")));
                }
            }
            Ok(own
                .plurals
                .range(own.category(start), own.category(end))
                .into())
        }),
    ]);
}
