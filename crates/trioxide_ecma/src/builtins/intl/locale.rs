//! `Intl.Locale` (ECMA-402 §15), with the getters of V8 for what is common in a locale.

use icu_locale::{
    Direction, LanguageIdentifier, Locale, LocaleDirectionality,
    extensions::unicode::{Key, key},
    subtags::{Region, Script, Variant, Variants, language},
};

use super::{
    IntlSlots, Service, best_available, canonicalize, data, define_class, locales::COLLATIONS,
    prototypes, record, set_keyword, slots, string_option, tag::Tag,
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

/// `unicode_variant_subtag`s, with hyphens between them.
struct VariantList(Variants);

impl std::str::FromStr for VariantList {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let mut parts: Vec<String> = text.split('-').map(str::to_ascii_lowercase).collect();
        let is_valid = parts.iter().all(|part| match part.len() {
            4 => part.starts_with(|c: char| c.is_ascii_digit()),
            length => (5..=8).contains(&length),
        });
        let count = parts.len();
        parts.sort_unstable();
        parts.dedup();
        if !is_valid || parts.len() != count {
            return Err(());
        }
        let id: LanguageIdentifier = format!("und-{text}").parse().map_err(drop)?;
        Ok(Self(id.variants))
    }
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

fn create(call: &Call<'_>) -> Completion<Tag> {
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
    if let Some(language) = parsed_option::<String>(&options, "language")? {
        locale = locale.with_language(&language).ok_or_else(invalid)?;
    }
    if let Some(script) = parsed_option::<Script>(&options, "script")? {
        locale.id.script = Some(script);
    }
    if let Some(region) = parsed_option::<Region>(&options, "region")? {
        locale.id.region = Some(region);
    }
    if let Some(variants) = parsed_option::<VariantList>(&options, "variants")? {
        locale.id.variants = variants.0;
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
    let first_day = match &options {
        Value::Undefined => Value::Undefined,
        options => get_v(options, &"firstDayOfWeek".into())?,
    };
    if !first_day.is_undefined() {
        // `WeekdayToUValue`.
        let own = to_string(&first_day)?.to_string();
        let day = match own.as_bytes() {
            [b'0'] => Some("sun"),
            [day @ b'1'..=b'7'] => DAYS.get(usize::from(day - b'1')).copied(),
            _ => None,
        };
        let own: Type = day.unwrap_or(&own).parse().map_err(|()| invalid())?;
        set(key!("fw"), Some(&own.0));
    }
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

const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// The value of a `-u-` keyword, empty for `true`.
fn own_keyword(locale: &Locale, key: Key) -> Option<String> {
    let value = locale.extensions.unicode.keywords.get(&key)?;
    Some(value.to_string())
}

fn list(values: impl IntoIterator<Item = impl Into<Value>>) -> Value {
    create_array_from_list(values.into_iter().map(Into::into)).into()
}

/// The region that a `-u-` keyword's subdivision, such as `gbeng`, is in.
fn region_of(subdivision: &str) -> Option<String> {
    let length = if subdivision.starts_with(|c: char| c.is_ascii_digit()) {
        3
    } else {
        2
    };
    let region: Region = subdivision.get(..length)?.parse().ok()?;
    Some(region.to_string())
}

/// `RegionPreference`: the region whose customs a locale follows, which is that of `-u-rg-` if
/// there is data for it.
fn preferred_region(locale: &Locale, has_data: impl Fn(&str) -> bool) -> String {
    own_keyword(locale, key!("rg"))
        .filter(|own| own.ends_with("zzzz"))
        .and_then(|own| region_of(&own))
        .filter(|region| has_data(region))
        .or_else(|| locale.id.region.map(|region| region.to_string()))
        .or_else(|| region_of(&own_keyword(locale, key!("sd"))?))
        .or_else(|| {
            let mut full = Tag::from(locale.clone());
            full.maximize();
            full.id.region.map(|region| region.to_string())
        })
        .unwrap_or_else(|| "001".into())
}

/// The region whose customs a locale without extensions follows.
#[cfg(feature = "intl-dates")]
pub(super) fn region(locale: &Locale) -> String {
    preferred_region(locale, |_| false)
}

/// The hour cycle that people of a locale use: `h11`, `h12`, `h23` or `h24`.
pub(super) fn hour_cycle(locale: &Locale) -> &'static str {
    let find = |region: &str| {
        data::find("und", &format!("hours {}-{region}", locale.id.language))
            .or_else(|| data::find("und", &format!("hours {region}")))
    };
    let region = preferred_region(locale, |region| find(region).is_some());
    match find(&region).or_else(|| find("001")) {
        Some("h") => "h12",
        Some("K") => "h11",
        Some("k") => "h24",
        _ => "h23",
    }
}

fn hour_cycles(locale: &Locale) -> Value {
    let own = own_keyword(locale, key!("hc"));
    list([own.unwrap_or_else(|| hour_cycle(locale).into())])
}

fn calendars(locale: &Locale) -> Value {
    if let Some(own) = own_keyword(locale, key!("ca")) {
        return list([own]);
    }
    let find = |region: &str| data::find("und", &format!("calendars {region}"));
    let region = preferred_region(locale, |region| find(region).is_some());
    let own = find(&region).or_else(|| find("001")).unwrap_or("gregory");
    list(own.split(data::FIELD))
}

/// The best locale there is data for. One in another script than its language's usual one has no
/// use for the language's data.
fn data_locale(locale: &Locale, service: Service) -> Option<Locale> {
    let best = best_available(locale, service)?;
    if let Some(script) = locale.id.script
        && best.id.script.is_none()
    {
        let mut usual = Tag::from(best.clone());
        usual.maximize();
        return (usual.id.script == Some(script)).then_some(best);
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
    }
    names.sort_unstable();
    list(names)
}

/// The usual numbering system and, unless V8 gives that only, the one with the locale's own
/// digits.
fn numbering_systems(locale: &Locale, has_native: bool) -> Value {
    if let Some(own) = own_keyword(locale, key!("nu")) {
        return list([own]);
    }
    let tag = data_locale(locale, Service::Any).map(|locale| locale.to_string());
    let find = |key: &str| data::find(tag.as_ref()?, key);
    let usual = find("nu").unwrap_or("latn");
    let native = find("native").filter(|native| has_native && *native != usual);
    list([usual].into_iter().chain(native))
}

fn week_info(locale: &Locale, has_minimal_days: bool) -> Value {
    let find = |region: &str| data::find("und", &format!("week {region}"));
    let region = preferred_region(locale, |region| find(region).is_some());
    let own = find(&region).or_else(|| find("001")).unwrap_or_default();
    let numbers: Vec<i32> = own
        .split(data::FIELD)
        .filter_map(|field| field.parse().ok())
        .collect();
    let &[first, start, end, least] = numbers.as_slice() else {
        return Value::Undefined;
    };
    let first = own_keyword(locale, key!("fw"))
        .and_then(|own| DAYS.iter().position(|day| *day == own))
        .and_then(|day| i32::try_from(day + 1).ok())
        .unwrap_or(first);
    let weekend = (1..=7).filter(|day| {
        if start <= end {
            (start..=end).contains(day)
        } else {
            *day >= start || *day <= end
        }
    });
    let mut properties = vec![("firstDay", first.into()), ("weekend", list(weekend))];
    if has_minimal_days {
        properties.push(("minimalDays", least.into()));
    }
    record(&properties)
}

fn time_zones(locale: &Locale) -> Value {
    let Some(region) = locale.id.region else {
        return Value::Undefined;
    };
    let zones = data::find("und", &format!("zones {region}"));
    list(zones.into_iter().flat_map(|zones| zones.split(data::FIELD)))
}

fn text_info(locale: &Tag) -> Value {
    let mut full = locale.clone();
    full.maximize();
    // The language doesn't matter once the script is known. These are used in both directions.
    let has_direction =
        |script: &Script| !matches!(script.as_str(), "Brai" | "Zinh" | "Zyyy" | "Zzzz");
    let script = locale.id.script.or(full.id.script);
    let direction = script.filter(has_direction).and_then(|script| {
        LocaleDirectionality::new_common().get(&LanguageIdentifier::from(Some(script)))
    });
    let direction = direction.map(|direction| match direction {
        Direction::RightToLeft => "rtl",
        _ => "ltr",
    });
    record(&[("direction", direction.into())])
}

/// The locale that a method or getter is called on.
fn this_locale<'v>(call: &Call<'v>, name: &str) -> Completion<&'v Tag> {
    match slots(call.this) {
        Some(IntlSlots::Locale(locale)) => Ok(locale),
        _ => Err(incompatible_receiver(
            &format!("{NAME}.prototype.{name}"),
            call.this,
        )),
    }
}

fn new_locale(locale: Tag) -> Value {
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
            locale.maximize();
            Ok(new_locale(locale))
        }),
        ("minimize", 0, |call| {
            let mut locale = this_locale(call, "minimize")?.clone();
            locale.minimize();
            Ok(new_locale(locale))
        }),
        ("getCalendars", 0, |call| {
            Ok(calendars(this_locale(call, "getCalendars")?))
        }),
        ("getCollations", 0, |call| {
            Ok(collations(this_locale(call, "getCollations")?))
        }),
        ("getHourCycles", 0, |call| {
            Ok(hour_cycles(this_locale(call, "getHourCycles")?))
        }),
        ("getNumberingSystems", 0, |call| {
            let own = this_locale(call, "getNumberingSystems")?;
            Ok(numbering_systems(own, true))
        }),
        ("getTimeZones", 0, |call| {
            Ok(time_zones(this_locale(call, "getTimeZones")?))
        }),
        ("getTextInfo", 0, |call| {
            Ok(text_info(this_locale(call, "getTextInfo")?))
        }),
        ("getWeekInfo", 0, |call| {
            Ok(week_info(this_locale(call, "getWeekInfo")?, false))
        }),
    ]);
    prototype.getter("language", |call| {
        Ok(this_locale(call, "language")?.language().into())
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
        Ok(own.base_name().into())
    });
    prototype.getter("variants", |call| {
        let own = &this_locale(call, "variants")?.id.variants;
        Ok(optional((!own.is_empty()).then(|| {
            let variants: Vec<&str> = own.iter().map(Variant::as_str).collect();
            variants.join("-")
        })))
    });
    prototype.getter("calendar", |call| {
        let own = this_locale(call, "calendar")?;
        Ok(optional(own_keyword(own, key!("ca"))))
    });
    prototype.getter("caseFirst", |call| {
        let own = this_locale(call, "caseFirst")?;
        Ok(optional(own_keyword(own, key!("kf"))))
    });
    prototype.getter("collation", |call| {
        let own = this_locale(call, "collation")?;
        Ok(optional(own_keyword(own, key!("co"))))
    });
    prototype.getter("firstDayOfWeek", |call| {
        let own = this_locale(call, "firstDayOfWeek")?;
        Ok(optional(own_keyword(own, key!("fw"))))
    });
    prototype.getter("hourCycle", |call| {
        let own = this_locale(call, "hourCycle")?;
        Ok(optional(own_keyword(own, key!("hc"))))
    });
    prototype.getter("numeric", |call| {
        let own = own_keyword(this_locale(call, "numeric")?, key!("kn"));
        Ok((own.as_deref() == Some("")).into())
    });
    prototype.getter("numberingSystem", |call| {
        let own = this_locale(call, "numberingSystem")?;
        Ok(optional(own_keyword(own, key!("nu"))))
    });
    // What V8 had before the methods, and Node 22 still has.
    prototype.getter("calendars", |call| {
        Ok(calendars(this_locale(call, "calendars")?))
    });
    prototype.getter("collations", |call| {
        Ok(collations(this_locale(call, "collations")?))
    });
    prototype.getter("hourCycles", |call| {
        Ok(hour_cycles(this_locale(call, "hourCycles")?))
    });
    prototype.getter("numberingSystems", |call| {
        let own = this_locale(call, "numberingSystems")?;
        Ok(numbering_systems(own, false))
    });
    prototype.getter("textInfo", |call| {
        Ok(text_info(this_locale(call, "textInfo")?))
    });
    prototype.getter("timeZones", |call| {
        Ok(time_zones(this_locale(call, "timeZones")?))
    });
    prototype.getter("weekInfo", |call| {
        Ok(week_info(this_locale(call, "weekInfo")?, true))
    });
}
