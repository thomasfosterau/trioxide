//! `Intl.Collator` (ECMA-402 §10).

use std::{cell::OnceCell, cmp::Ordering, rc::Rc};

use icu_collator::{
    CollatorBorrowed, CollatorPreferences,
    options::{AlternateHandling, CaseLevel, CollatorOptions, Strength},
    preferences::{CollationCaseFirst, CollationNumericOrdering, CollationType},
};
use icu_locale::{Locale, extensions::unicode::key as unicode_key};

use super::{
    IntlSlots, Service, boolean_option, canonicalize_locale_list, define_class, locale_matcher,
    locales::COLLATIONS, lookup, prototypes, record, resolve_keyword, slots, string_option,
    supported_locales_of,
};
use crate::{
    Call, Completion, JsString, Object, Value,
    builtins::{Slots, incompatible_receiver},
    error,
    function::{closure, get_prototype_from_constructor},
    string::Units,
    to_object, to_string,
    trace::{Trace, Tracer},
};

const NAME: &str = "Intl.Collator";

/// The internal slots of an `Intl.Collator`.
#[derive(Debug)]
pub(crate) struct Collator {
    locale: String,
    is_search: bool,
    sensitivity: &'static str,
    ignores_punctuation: bool,
    collation: String,
    is_numeric: bool,
    case_first: &'static str,
    order: Rc<Order>,
    /// The function `compare` returns.
    compare: OnceCell<Object>,
}

impl Trace for Collator {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        if let Some(compare) = self.compare.get() {
            compare.trace(tracer);
        }
    }
}

/// Whether a locale has a collation besides its default one.
fn has_collation(locale: &str, collation: &str) -> bool {
    matches!(collation, "emoji" | "eor")
        || COLLATIONS
            .iter()
            .any(|(own, collations)| *own == locale && collations.contains(&collation))
}

/// How a collator orders strings.
#[derive(Debug)]
struct Order {
    collator: CollatorBorrowed<'static>,
    /// Whether it orders ASCII characters as [`WEIGHTS`] does.
    is_plain: bool,
}

/// The languages whose rules, without options, are those of the root locale for ASCII. V8 has
/// more of them.
const PLAIN: [&str; 7] = ["en", "de", "fr", "es", "it", "pt", "nl"];

/// The primary weights of ASCII characters in the root collation. Those with none are 0, which
/// are those that strings are compared without.
const WEIGHTS: [u8; 128] = {
    let order = b"\t\n\x0b\x0c\r _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$0123456789";
    let mut weights = [0; 128];
    let mut next = 1;
    let mut index = 0;
    while index < order.len() {
        weights[order[index] as usize] = next;
        next += 1;
        index += 1;
    }
    let mut letter = 0;
    while letter < 26 {
        weights[(b'a' + letter) as usize] = next + letter;
        weights[(b'A' + letter) as usize] = next + letter;
        letter += 1;
    }
    weights
};

/// How strings compare by [`WEIGHTS`], and if they are the same by those, by the case of the first
/// letter that differs. `None` if a character has no weight.
fn compare_plainly(x: &[u8], y: &[u8]) -> Option<Ordering> {
    let weight = |unit: u8| WEIGHTS.get(usize::from(unit)).copied().unwrap_or(0);
    let mut by_case = Ordering::Equal;
    let mut by_weight = Ordering::Equal;
    for (&a, &b) in x.iter().zip(y) {
        let (first, second) = (weight(a), weight(b));
        if first == 0 || second == 0 {
            return None;
        }
        // What follows a difference counts only if it is no character of these.
        if by_weight.is_eq() {
            by_weight = first.cmp(&second);
            // Lower case comes first.
            by_case = by_case.then(b.cmp(&a));
        }
    }
    let shared = x.len().min(y.len());
    let has_weights = |units: &[u8]| units[shared..].iter().all(|unit| weight(*unit) != 0);
    (has_weights(x) && has_weights(y)).then(|| by_weight.then(x.len().cmp(&y.len())).then(by_case))
}

impl Order {
    fn of(&self, x: &JsString, y: &JsString) -> i32 {
        let (first, second) = (x.units(), y.units());
        if self.is_plain
            && let (Units::Latin1(x), Units::Latin1(y)) = (first, second)
            && let Some(order) = compare_plainly(x, y)
        {
            return order as i32;
        }
        let order = match (x.as_ascii(), y.as_ascii()) {
            (Some(x), Some(y)) => self.collator.compare(x, y),
            _ => self.collator.compare_utf16(&x.to_units(), &y.to_units()),
        };
        order as i32
    }
}

/// `InitializeCollator`.
fn create(locales: &Value, options: &Value) -> Completion<Collator> {
    let requested = canonicalize_locale_list(locales)?;
    let options = match options {
        Value::Undefined => Value::Undefined,
        Value::Null => {
            return Err(error::type_error(
                "Intl.Collator called on null or undefined",
            ));
        }
        options => to_object(options)?.into(),
    };
    let usage = string_option(&options, "usage", &["sort", "search"], NAME)?;
    let is_search = usage == Some("search");
    locale_matcher(&options, NAME)?;
    let collation = super::type_option(&options, "collation")?;
    let numeric = boolean_option(&options, "numeric")?;
    let case_first = string_option(&options, "caseFirst", &["upper", "lower", "false"], NAME)?;
    let sensitivity = string_option(
        &options,
        "sensitivity",
        &["base", "accent", "case", "variant"],
        NAME,
    )?;
    let ignores_punctuation = boolean_option(&options, "ignorePunctuation")?;

    let (mut locale, keywords) = lookup(&requested, Service::Collation);
    let base = locale.to_string();
    let mut preferences = CollatorPreferences::from(&locale);
    let option_or_keyword = |locale: &mut Locale, key, option: Option<String>, known: &[&str]| {
        resolve_keyword(locale, &keywords, key, option, |value| {
            known.contains(&&**value)
        })
    };
    let requested_collation = resolve_keyword(
        &mut locale,
        &keywords,
        unicode_key!("co"),
        collation,
        |collation| !is_search && has_collation(&base, collation),
    );
    if let Some(collation) = &requested_collation {
        preferences.collation_type = collation
            .parse()
            .ok()
            .and_then(|value| CollationType::try_from(&value).ok());
    } else if is_search && (base == "de" || base.starts_with("de-")) {
        // ICU4X has no collations for searching. This is what the German one adds to the root's.
        preferences.collation_type = Some(CollationType::Phonebk);
    } else if is_search {
        preferences.collation_type = Some(CollationType::Search);
    }
    let cases = ["upper", "lower", "false"];
    let case_first = option_or_keyword(
        &mut locale,
        unicode_key!("kf"),
        case_first.map(Into::into),
        &cases,
    )
    .and_then(|own| cases.into_iter().find(|case| **case == own))
    .unwrap_or(match &*base {
        "da" | "da-DK" | "da-GL" | "mt" | "mt-MT" => "upper",
        _ => "false",
    });
    let is_numeric = option_or_keyword(
        &mut locale,
        unicode_key!("kn"),
        numeric.map(|own| own.to_string()),
        &["true", "false"],
    )
    .as_deref()
        == Some("true");
    preferences.numeric_ordering = Some(if is_numeric {
        CollationNumericOrdering::True
    } else {
        CollationNumericOrdering::False
    });
    preferences.case_first = Some(match case_first {
        "upper" => CollationCaseFirst::Upper,
        "lower" => CollationCaseFirst::Lower,
        _ => CollationCaseFirst::False,
    });

    let sensitivity = sensitivity.unwrap_or("variant");
    let ignores_punctuation =
        ignores_punctuation.unwrap_or_else(|| base == "th" || base.starts_with("th-"));
    let mut settings = CollatorOptions::default();
    settings.strength = Some(match sensitivity {
        "base" | "case" => Strength::Primary,
        "accent" => Strength::Secondary,
        _ => Strength::Tertiary,
    });
    settings.case_level = Some(if sensitivity == "case" {
        CaseLevel::On
    } else {
        CaseLevel::Off
    });
    settings.alternate_handling = Some(if ignores_punctuation {
        AlternateHandling::Shifted
    } else {
        AlternateHandling::NonIgnorable
    });
    let language = base.split('-').next().unwrap_or_default();
    let is_plain = PLAIN.contains(&language)
        && requested_collation.is_none()
        && !is_search
        && !is_numeric
        && !ignores_punctuation
        && case_first == "false"
        && sensitivity == "variant";
    let collator = icu_collator::Collator::try_new(preferences, settings)
        .map_err(|_| error::range_error("Internal error. Icu error."))?;
    Ok(Collator {
        locale: locale.to_string(),
        is_search,
        sensitivity,
        ignores_punctuation,
        collation: requested_collation.unwrap_or_else(|| "default".into()),
        is_numeric,
        case_first,
        order: Rc::new(Order { collator, is_plain }),
        compare: OnceCell::new(),
    })
}

/// `String.prototype.localeCompare`.
pub(in crate::builtins) fn locale_compare(
    x: &JsString,
    y: &JsString,
    locales: &Value,
    options: &Value,
) -> Completion {
    thread_local!(static DEFAULT: OnceCell<Rc<Order>> = const { OnceCell::new() });
    let collator = if locales.is_undefined() && options.is_undefined() {
        if let Some(collator) = DEFAULT.with(|own| own.get().cloned()) {
            collator
        } else {
            let collator = create(locales, options)?.order;
            DEFAULT.with(|own| own.get_or_init(|| collator).clone())
        }
    } else {
        create(locales, options)?.order
    };
    Ok(collator.of(x, y).into())
}

fn this_collator<'v>(call: &Call<'v>, method: &str) -> Completion<&'v Collator> {
    match slots(call.this) {
        Some(IntlSlots::Collator(collator)) => Ok(collator),
        _ => Err(incompatible_receiver(method, call.this)),
    }
}

pub(super) fn set_up(intl: &Object) {
    let prototype = &prototypes().collator;
    let constructor = define_class(intl, "Collator", prototype, |call| {
        let new_target = call.new_target.unwrap_or(call.function);
        let prototype = get_prototype_from_constructor(new_target, &prototypes().collator)?;
        let collator = create(call.borrowed(0), call.borrowed(1))?;
        let slots = Slots::Intl(Box::new(IntlSlots::Collator(collator)));
        Ok(Object::with_slots(Some(prototype), slots).into())
    });
    constructor.methods(&[("supportedLocalesOf", 1, |call| {
        supported_locales_of(call, Service::Collation, NAME)
    })]);
    prototype.methods(&[("resolvedOptions", 0, |call| {
        let own = this_collator(call, "Intl.Collator.prototype.resolvedOptions")?;
        Ok(record(&[
            ("locale", own.locale.as_str().into()),
            (
                "usage",
                if own.is_search { "search" } else { "sort" }.into(),
            ),
            ("sensitivity", own.sensitivity.into()),
            ("ignorePunctuation", own.ignores_punctuation.into()),
            ("collation", own.collation.as_str().into()),
            ("numeric", own.is_numeric.into()),
            ("caseFirst", own.case_first.into()),
        ]))
    })]);
    prototype.getter("compare", |call| {
        let own = this_collator(call, "get Intl.Collator.prototype.compare")?;
        let collator = own.order.clone();
        let compare = own.compare.get_or_init(|| {
            closure(2, move |call| {
                let x = to_string(call.borrowed(0))?;
                let y = to_string(call.borrowed(1))?;
                Ok(collator.of(&x, &y).into())
            })
        });
        Ok(compare.into())
    });
}

#[cfg(test)]
mod tests {
    use icu_collator::options::CollatorOptions;
    use icu_locale::Locale;

    use super::{PLAIN, WEIGHTS, compare_plainly};

    #[test]
    fn plain_languages_order_ascii_by_the_weights() {
        for language in PLAIN {
            let locale: Locale = language.parse().expect("a language");
            let collator =
                icu_collator::Collator::try_new((&locale).into(), CollatorOptions::default())
                    .expect("its data");
            let check = |x: &str, y: &str| {
                let order = compare_plainly(x.as_bytes(), y.as_bytes());
                assert_eq!(
                    order,
                    Some(collator.compare(x, y)),
                    "{x:?} {y:?} in {language}"
                );
            };
            let characters = || (0..128_u8).filter(|unit| WEIGHTS[usize::from(*unit)] != 0);
            let texts = || characters().map(|unit| char::from(unit).to_string());
            for x in texts() {
                for y in texts() {
                    check(&x, &y);
                    check(&format!("a{x}B"), &format!("A{y}b"));
                    check(&format!("{x}{y}"), &x);
                    check(&format!("{x}{y}"), &format!("{y}{x}"));
                }
            }
            for unit in 0..128_u8 {
                let has_none = collator.compare(&char::from(unit).to_string(), "").is_eq();
                assert_eq!(has_none, WEIGHTS[usize::from(unit)] == 0, "{unit}");
            }
        }
    }
}
