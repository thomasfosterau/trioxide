//! `Intl.Collator` (ECMA-402 §10).

use std::{cell::OnceCell, rc::Rc};

use icu_collator::{
    CollatorBorrowed, CollatorPreferences,
    options::{AlternateHandling, CaseLevel, CollatorOptions, Strength},
    preferences::{CollationCaseFirst, CollationNumericOrdering, CollationType},
};
use icu_locale::extensions::unicode::key as unicode_key;

use super::{
    IntlSlots, Service, boolean_option, canonicalize_locale_list, define_class, keyword,
    locale_matcher, locales::COLLATIONS, lookup, prototypes, record, set_keyword, slots,
    string_option, supported_locales_of,
};
use crate::{
    Call, Completion, JsString, Object, Value,
    builtins::{Slots, incompatible_receiver},
    error,
    function::{closure, get_prototype_from_constructor},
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
    order: Rc<CollatorBorrowed<'static>>,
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

fn order(collator: &CollatorBorrowed<'static>, x: &JsString, y: &JsString) -> i32 {
    let order = match (x.as_ascii(), y.as_ascii()) {
        (Some(x), Some(y)) => collator.compare(x, y),
        _ => collator.compare_utf16(&x.to_units(), &y.to_units()),
    };
    order as i32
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
    // An option wins over the locale's keyword, which V8 keeps in the locale all the same.
    let requested_collation = keyword(&keywords, unicode_key!("co"))
        .filter(|collation| !is_search && has_collation(&base, collation));
    // V8 reads the `collation` option but doesn't use it.
    drop(collation);
    if let Some(collation) = &requested_collation {
        set_keyword(&mut locale, unicode_key!("co"), collation);
        preferences.collation_type = collation
            .parse()
            .ok()
            .and_then(|value| CollationType::try_from(&value).ok());
    } else if is_search {
        preferences.collation_type = Some(CollationType::Search);
    }
    let requested_case = keyword(&keywords, unicode_key!("kf")).and_then(|value| {
        ["upper", "lower", "false"]
            .into_iter()
            .find(|own| *own == value)
    });
    if let Some(value) = requested_case {
        set_keyword(&mut locale, unicode_key!("kf"), value);
    }
    let requested_numeric = keyword(&keywords, unicode_key!("kn"))
        .and_then(|value| ["true", "false"].into_iter().find(|own| *own == value));
    if let Some(value) = requested_numeric {
        set_keyword(&mut locale, unicode_key!("kn"), value);
    }
    let is_numeric = numeric.unwrap_or(requested_numeric == Some("true"));
    let case_first = case_first.or(requested_case).unwrap_or(match &*base {
        "da" | "da-DK" | "da-GL" | "mt" | "mt-MT" => "upper",
        _ => "false",
    });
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
        order: Rc::new(collator),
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
    thread_local!(static DEFAULT: OnceCell<Rc<CollatorBorrowed<'static>>> = const { OnceCell::new() });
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
    Ok(order(&collator, x, y).into())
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
        let collator = create(&call.argument(0), &call.argument(1))?;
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
                let x = to_string(&call.argument(0))?;
                let y = to_string(&call.argument(1))?;
                Ok(order(&collator, &x, &y).into())
            })
        });
        Ok(compare.into())
    });
}
