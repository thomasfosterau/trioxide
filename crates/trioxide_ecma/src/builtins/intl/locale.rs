//! `Intl.Locale` (ECMA-402 §15), with the getters of V8 for what is common in a locale.

use icu_locale::{
    LanguageIdentifier, Locale, LocaleDirectionality, LocaleExpander,
    extensions::unicode::{Key, key},
    langid,
    subtags::{Language, Region, Script, language},
};

use super::{
    IntlSlots, Service, best_available, canonicalize, data, define_class, keyword,
    locales::COLLATIONS, prototypes, record, set_keyword, slots, string_option, without_extensions,
};
use crate::{
    Call, Completion, Object, Throw, Value,
    builtins::{Slots, create_from_constructor, incompatible_receiver},
    create_array_from_list, error, get_v, to_boolean, to_object, to_string,
};

const NAME: &str = "Intl.Locale";

fn invalid() -> Throw {
    error::range_error("Incorrect locale information provided")
}

/// An option that is a subtag or a keyword's value.
fn parsed_option<T: std::str::FromStr>(options: &Value, name: &str) -> Completion<Option<T>> {
    let value = match options {
        Value::Undefined => return Ok(None),
        options => get_v(options, &name.into())?,
    };
    if value.is_undefined() {
        return Ok(None);
    }
    let value = to_string(&value)?.to_string();
    value.parse().map(Some).map_err(|_| invalid())
}

/// The value of a `-u-` keyword: at least one part of three to eight letters and digits.
struct Type(String);

impl std::str::FromStr for Type {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let is_valid = text.split('-').all(|part| {
            (3..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
        });
        is_valid.then(|| Self(text.to_ascii_lowercase())).ok_or(())
    }
}

fn create(call: &Call<'_>) -> Completion<Locale> {
    let missing = "First argument to Intl.Locale constructor can't be empty or missing";
    let tag = call.argument(0);
    if !matches!(tag, Value::String(_) | Value::Object(_)) {
        return Err(error::type_error(missing));
    }
    let options = match call.argument(1) {
        Value::Undefined => Value::Undefined,
        Value::Null => return Err(error::type_error("Intl.Locale called on null or undefined")),
        options => to_object(&options)?.into(),
    };
    let mut locale = if let Some(IntlSlots::Locale(locale)) = slots(&tag) {
        locale.clone()
    } else {
        let tag = to_string(&tag)?.to_string();
        if tag.is_empty() {
            return Err(error::range_error(missing));
        }
        canonicalize(&tag).map_err(|_| invalid())?
    };
    if let Some(language) = parsed_option::<Language>(&options, "language")? {
        locale.id.language = language;
    }
    if let Some(script) = parsed_option::<Script>(&options, "script")? {
        locale.id.script = Some(script);
    }
    if let Some(region) = parsed_option::<Region>(&options, "region")? {
        locale.id.region = Some(region);
    }
    let mut set = |key: Key, value: Option<&str>| {
        if let Some(value) = value {
            set_keyword(&mut locale, key, value);
        }
    };
    let calendar = parsed_option::<Type>(&options, "calendar")?;
    set(key!("ca"), calendar.as_ref().map(|value| &*value.0));
    let collation = parsed_option::<Type>(&options, "collation")?;
    set(key!("co"), collation.as_ref().map(|value| &*value.0));
    let cycles = ["h11", "h12", "h23", "h24"];
    set(
        key!("hc"),
        string_option(&options, "hourCycle", &cycles, "locale")?,
    );
    let cases = ["upper", "lower", "false"];
    set(
        key!("kf"),
        string_option(&options, "caseFirst", &cases, "locale")?,
    );
    let numeric = match &options {
        Value::Undefined => Value::Undefined,
        options => get_v(options, &"numeric".into())?,
    };
    if !numeric.is_undefined() {
        let numeric = if to_boolean(&numeric) {
            "true"
        } else {
            "false"
        };
        set(key!("kn"), Some(numeric));
    }
    let system = parsed_option::<Type>(&options, "numberingSystem")?;
    set(key!("nu"), system.as_ref().map(|value| &*value.0));
    canonicalize(&locale.to_string()).map_err(|_| invalid())
}

fn own_keyword(locale: &Locale, key: Key) -> Option<String> {
    keyword(&locale.extensions.unicode.keywords, key)
}

fn list(values: impl IntoIterator<Item = impl Into<Value>>) -> Value {
    create_array_from_list(values.into_iter().map(Into::into)).into()
}

/// Adds the likely subtags.
fn maximize(id: &mut LanguageIdentifier) {
    LocaleExpander::new_extended().maximize(id);
    // ICU4X leaves this one as it is.
    if id.language.is_unknown() && id.script.is_none() && id.region.is_none() {
        *id = langid!("en-Latn-US");
    }
}

/// The region whose customs a locale follows: that of `-u-rg-`, its own, or the likely one.
pub(super) fn region(locale: &Locale) -> String {
    let override_ = own_keyword(locale, key!("rg"))
        .and_then(|value| value.strip_suffix("zzzz").map(str::to_ascii_uppercase));
    override_
        .or_else(|| {
            let mut id = locale.id.clone();
            if id.region.is_none() {
                maximize(&mut id);
            }
            id.region.map(|region| region.to_string())
        })
        .unwrap_or_else(|| "001".into())
}

/// The hour cycle that people of a locale use: `h11`, `h12`, `h23` or `h24`.
pub(super) fn hour_cycle(locale: &Locale) -> &'static str {
    let region = region(locale);
    let own = data::find("und", &format!("hours {}-{region}", locale.id.language))
        .or_else(|| data::find("und", &format!("hours {region}")));
    match own {
        Some("h") => "h12",
        Some("K") => "h11",
        Some("k") => "h24",
        _ => "h23",
    }
}

fn calendars(locale: &Locale) -> Value {
    if let Some(own) = own_keyword(locale, key!("ca")) {
        return list([own]);
    }
    let region = region(locale);
    let own = data::find("und", &format!("calendars {region}")).unwrap_or("gregory");
    list(own.split(data::FIELD))
}

/// The best locale there is data for. One in another script than its language's usual one has no
/// use for the language's data.
fn data_locale(locale: &Locale, service: Service) -> Option<Locale> {
    let best = best_available(locale, service)?;
    if let Some(script) = locale.id.script
        && best.id.script.is_none()
    {
        let mut usual = best.id.clone();
        maximize(&mut usual);
        return (usual.script == Some(script)).then_some(best);
    }
    Some(best)
}

fn collations(locale: &Locale) -> Value {
    if let Some(own) = own_keyword(locale, key!("co")) {
        return list([own]);
    }
    let mut names = vec!["emoji", "eor"];
    let mut own = locale.clone();
    match own.id.language.as_str() {
        "ars" => own.id.language = language!("ar"),
        // Cantonese has the collations of Chinese.
        "yue" => own.id.language = language!("zh"),
        _ => {}
    }
    if let Some(best) = data_locale(&own, Service::Collation) {
        let tag = best.to_string();
        if let Some((_, own)) = COLLATIONS.iter().find(|(name, _)| *name == tag) {
            names.extend(*own);
        }
        if best.id.language.as_str() == "zh" {
            let is_traditional = names.contains(&"pinyin");
            names.push(if is_traditional { "stroke" } else { "pinyin" });
        }
    }
    names.sort_unstable();
    list(names)
}

fn numbering_systems(locale: &Locale) -> Value {
    if let Some(own) = own_keyword(locale, key!("nu")) {
        return list([own]);
    }
    let own =
        data_locale(locale, Service::Any).and_then(|locale| data::find(&locale.to_string(), "nu"));
    list([own.unwrap_or("latn")])
}

fn week_info(locale: &Locale) -> Value {
    let region = region(locale);
    let own = data::find("und", &format!("week {region}"))
        .or_else(|| data::find("und", "week 001"))
        .unwrap_or_default();
    let numbers: Vec<i32> = own
        .split(data::FIELD)
        .filter_map(|field| field.parse().ok())
        .collect();
    let &[first, start, end, least] = numbers.as_slice() else {
        return Value::Undefined;
    };
    let days = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
    let first = own_keyword(locale, key!("fw"))
        .and_then(|own| days.iter().position(|day| *day == own))
        .and_then(|day| i32::try_from(day + 1).ok())
        .unwrap_or(first);
    let weekend = (1..=7).filter(|day| {
        if start <= end {
            (start..=end).contains(day)
        } else {
            *day >= start || *day <= end
        }
    });
    record(&[
        ("firstDay", first.into()),
        ("weekend", list(weekend)),
        ("minimalDays", least.into()),
    ])
}

fn time_zones(locale: &Locale) -> Value {
    let Some(region) = locale.id.region else {
        return Value::Undefined;
    };
    let zones = data::find("und", &format!("zones {region}"));
    list(zones.into_iter().flat_map(|zones| zones.split(data::FIELD)))
}

fn text_info(locale: &Locale) -> Value {
    let is_rtl = LocaleDirectionality::new_extended().is_right_to_left(&locale.id);
    let direction = if is_rtl { "rtl" } else { "ltr" };
    record(&[("direction", direction.into())])
}

/// The locale that a method or getter is called on.
fn this_locale<'v>(call: &Call<'v>, name: &str) -> Completion<&'v Locale> {
    match slots(call.this) {
        Some(IntlSlots::Locale(locale)) => Ok(locale),
        _ => Err(incompatible_receiver(
            &format!("{NAME}.prototype.{name}"),
            call.this,
        )),
    }
}

fn new_locale(locale: Locale) -> Value {
    let slots = Slots::Intl(Box::new(IntlSlots::Locale(locale)));
    Object::with_slots(Some(prototypes().locale.clone()), slots).into()
}

fn optional(value: Option<String>) -> Value {
    value.map_or(Value::Undefined, Value::from)
}

pub(super) fn set_up(intl: &Object) {
    let prototype = &prototypes().locale;
    let constructor = define_class(intl, "Locale", prototype, |call| {
        if call.new_target.is_none() {
            return create_from_constructor(call, NAME, &prototypes().locale, Slots::Ordinary)
                .map(Value::from);
        }
        let slots = Slots::Intl(Box::new(IntlSlots::Locale(create(call)?)));
        Ok(create_from_constructor(call, NAME, &prototypes().locale, slots)?.into())
    });
    constructor.define("length", Value::from(1), crate::Attributes::CONFIGURABLE);
    prototype.methods(&[
        ("toString", 0, |call| {
            Ok(this_locale(call, "toString")?.to_string().into())
        }),
        ("maximize", 0, |call| {
            let mut locale = this_locale(call, "maximize")?.clone();
            maximize(&mut locale.id);
            Ok(new_locale(locale))
        }),
        ("minimize", 0, |call| {
            let mut locale = this_locale(call, "minimize")?.clone();
            LocaleExpander::new_extended().minimize(&mut locale.id);
            // ICU4X leaves this one as it is.
            if locale.id == LanguageIdentifier::UNKNOWN {
                locale.id.language = language!("en");
            }
            Ok(new_locale(locale))
        }),
    ]);
    prototype.getter("language", |call| {
        Ok(this_locale(call, "language")?.id.language.as_str().into())
    });
    prototype.getter("script", |call| {
        let own = this_locale(call, "script")?.id.script;
        Ok(optional(own.map(|script| script.to_string())))
    });
    prototype.getter("region", |call| {
        let own = this_locale(call, "region")?.id.region;
        Ok(optional(own.map(|region| region.to_string())))
    });
    prototype.getter("baseName", |call| {
        let own = this_locale(call, "baseName")?;
        Ok(without_extensions(own).to_string().into())
    });
    prototype.getter("calendar", |call| {
        let own = this_locale(call, "calendar")?;
        Ok(optional(own_keyword(own, key!("ca"))))
    });
    prototype.getter("caseFirst", |call| {
        let own = own_keyword(this_locale(call, "caseFirst")?, key!("kf"));
        // V8 gives an empty string for a keyword without a value here.
        Ok(optional(own.map(|own| {
            if own == "true" { String::new() } else { own }
        })))
    });
    prototype.getter("collation", |call| {
        let own = this_locale(call, "collation")?;
        Ok(optional(own_keyword(own, key!("co"))))
    });
    prototype.getter("hourCycle", |call| {
        let own = this_locale(call, "hourCycle")?;
        Ok(optional(own_keyword(own, key!("hc"))))
    });
    prototype.getter("numeric", |call| {
        let own = own_keyword(this_locale(call, "numeric")?, key!("kn"));
        Ok((own.as_deref() == Some("true")).into())
    });
    prototype.getter("numberingSystem", |call| {
        let own = this_locale(call, "numberingSystem")?;
        Ok(optional(own_keyword(own, key!("nu"))))
    });
    prototype.getter("calendars", |call| {
        Ok(calendars(this_locale(call, "calendars")?))
    });
    prototype.getter("collations", |call| {
        Ok(collations(this_locale(call, "collations")?))
    });
    prototype.getter("hourCycles", |call| {
        let own = this_locale(call, "hourCycles")?;
        let cycle = own_keyword(own, key!("hc")).unwrap_or_else(|| hour_cycle(own).into());
        Ok(list([cycle]))
    });
    prototype.getter("numberingSystems", |call| {
        Ok(numbering_systems(this_locale(call, "numberingSystems")?))
    });
    prototype.getter("textInfo", |call| {
        Ok(text_info(this_locale(call, "textInfo")?))
    });
    prototype.getter("timeZones", |call| {
        Ok(time_zones(this_locale(call, "timeZones")?))
    });
    prototype.getter("weekInfo", |call| {
        Ok(week_info(this_locale(call, "weekInfo")?))
    });
}
