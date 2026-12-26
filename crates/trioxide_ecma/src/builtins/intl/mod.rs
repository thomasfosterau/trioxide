//! `Intl` (ECMA-402), on ICU4X, whose locale data is of the same CLDR release as Node 22's.
//!
//! Only programs that use it are built with the `intl` feature: its data takes megabytes.

mod case;
mod collator;
mod data;
#[cfg(feature = "intl-dates")]
mod dates;
mod decimal;
#[cfg(feature = "intl-names")]
mod display_names;
mod duration;
mod list;
mod locale;
mod locales;
mod number;
mod number_format;
mod plural;
mod relative_time;
mod segmenter;
mod tag;

use icu_locale::{Locale, extensions::unicode};

use self::{locales::LOCALES, tag::Tag};
use crate::{
    Attributes, Call, Completion, Object, PropertyDescriptor, PropertyKey, Symbol, Value,
    builtins::Slots,
    create_array_from_list, define_property_or_throw, error,
    function::{builtin_constructor, get_prototype_from_constructor},
    get_v, key,
    realm::{Intrinsics, intrinsics},
    to_object, to_string,
    trace::{Trace, Tracer},
};

#[cfg(feature = "intl-dates")]
pub(super) use self::dates::{Fields as DateFields, date_to_locale_string};
#[cfg(all(feature = "intl-dates", feature = "temporal"))]
pub(super) use self::dates::{temporal_to_locale_string, zoned_to_locale_string};
#[cfg(all(feature = "intl-dates", feature = "temporal"))]
pub(super) use self::duration::to_locale_string as duration_to_locale_string;
pub(super) use self::{
    case::special_case, collator::locale_compare, number_format::to_locale_string,
};

/// The internal slots of the objects this module makes.
#[derive(Debug)]
pub(crate) enum IntlSlots {
    Collator(collator::Collator),
    #[cfg(feature = "intl-dates")]
    DateTime(Box<dates::DateTimeFormat>),
    #[cfg(feature = "intl-names")]
    DisplayNames(display_names::DisplayNames),
    Duration(Box<duration::DurationFormat>),
    List(list::ListFormat),
    Locale(Tag),
    Number(number_format::NumberFormat),
    Plural(Box<plural::Rules>),
    RelativeTime(Box<relative_time::RelativeTimeFormat>),
    Segmenter(segmenter::Segmenter),
    Segments(segmenter::Segments),
    SegmentIterator(segmenter::SegmentIterator),
}

impl Trace for IntlSlots {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        match self {
            Self::Collator(collator) => collator.trace(tracer),
            Self::Number(format) => format.trace(tracer),
            #[cfg(feature = "intl-dates")]
            Self::DateTime(format) => format.trace(tracer),
            _ => {}
        }
    }
}

/// The prototypes of `Intl`'s classes in a realm.
pub(crate) struct Prototypes {
    collator: Object,
    #[cfg(feature = "intl-dates")]
    date_time: Object,
    #[cfg(feature = "intl-names")]
    display_names: Object,
    duration: Object,
    list: Object,
    locale: Object,
    number: Object,
    plural: Object,
    relative_time: Object,
    segmenter: Object,
    segments: Object,
    segment_iterator: Object,
    fallback_symbol: Symbol,
}

/// The current realm's prototypes.
fn prototypes() -> &'static Prototypes {
    prototypes_of(intrinsics())
}

/// A realm's prototypes, which are made at the first use.
pub(crate) fn prototypes_of(realm: &Intrinsics) -> &Prototypes {
    realm.intl.get_or_init(|| {
        let new = || Object::create(Some(realm.object_prototype.clone()));
        Box::new(Prototypes {
            collator: new(),
            #[cfg(feature = "intl-dates")]
            date_time: new(),
            #[cfg(feature = "intl-names")]
            display_names: new(),
            duration: new(),
            list: new(),
            locale: new(),
            number: new(),
            plural: new(),
            relative_time: new(),
            segmenter: new(),
            segments: new(),
            segment_iterator: Object::create(Some(realm.iterator_prototype.clone())),
            fallback_symbol: Symbol::new(Some("IntlLegacyConstructedSymbol".into())),
        })
    })
}

impl Prototypes {
    /// Those that constructors give their objects.
    pub(crate) fn all(&self) -> impl Iterator<Item = &Object> {
        [
            &self.collator,
            #[cfg(feature = "intl-dates")]
            &self.date_time,
            #[cfg(feature = "intl-names")]
            &self.display_names,
            &self.duration,
            &self.list,
            &self.locale,
            &self.number,
            &self.plural,
            &self.relative_time,
            &self.segmenter,
        ]
        .into_iter()
    }
}

/// A service with data of its own for only some locales.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Service {
    Collation,
    List,
    Plural,
    Segmentation,
    Any,
}

/// Whether a service has data for exactly this locale.
fn is_available(tag: &str, service: Service) -> bool {
    // The only ones without numbers or dates of their own.
    match (tag, service) {
        ("nb-NO", Service::Collation | Service::Segmentation)
        | ("nb-SJ", Service::Segmentation) => return true,
        // Some languages have only plural rules.
        ("und", _) => return false,
        (_, Service::Plural) if data::find("und", &format!("cardinal {tag}")).is_some() => {
            return true;
        }
        _ => {}
    }
    thread_local! {
        static TABLE: Vec<(&'static str, &'static str)> = LOCALES
            .split_ascii_whitespace()
            .map(|entry| entry.split_once(':').unwrap_or((entry, "")))
            .collect();
    }
    TABLE.with(|table| {
        table
            .binary_search_by(|(own, _)| (*own).cmp(tag))
            .is_ok_and(|index| match service {
                Service::Any | Service::Segmentation => true,
                Service::Collation => table[index].1.contains('c'),
                Service::List => table[index].1.contains('l'),
                Service::Plural => table[index].1.contains('p'),
            })
    })
}

/// A locale without its extensions.
fn without_extensions(locale: &Locale) -> Locale {
    Locale::from(locale.id.clone())
}

/// `BestAvailableLocale`: the longest prefix of a locale there is data for.
fn best_available(locale: &Locale, service: Service) -> Option<Locale> {
    let mut tag = without_extensions(locale).to_string();
    loop {
        if is_available(&tag, service) {
            return tag.parse().ok();
        }
        tag.truncate(tag.rfind('-')?);
    }
}

/// `DefaultLocale`: that of the environment, as ICU reads it.
fn default_locale() -> Locale {
    let name = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
        .unwrap_or_default();
    let name = name.split(['.', '@']).next().unwrap_or_default();
    name.replace('_', "-")
        .parse::<Locale>()
        .ok()
        .and_then(|locale| best_available(&locale, Service::Any))
        .unwrap_or(icu_locale::locale!("en-US"))
}

/// `CanonicalizeUnicodeLocaleId`, for a tag that has to be valid.
fn canonicalize(tag: &str) -> Completion<Tag> {
    let Ok(mut locale) = tag.parse::<Tag>() else {
        // V8 says another thing if only what follows the language, script and region is wrong.
        let id: Vec<&str> = tag.split('-').take_while(|part| part.len() > 1).collect();
        let message = if id.join("-").parse::<Tag>().is_ok() {
            format!("Invalid language tag: {tag}")
        } else {
            "Incorrect locale information provided".into()
        };
        return Err(error::range_error(&message));
    };
    locale.canonicalize();
    Ok(locale)
}

/// `CanonicalizeLocaleList`.
fn canonicalize_locale_list(locales: &Value) -> Completion<Vec<Tag>> {
    let mut seen: Vec<Tag> = Vec::new();
    let mut add = |locale: &Value| -> Completion<()> {
        if !matches!(locale, Value::String(_) | Value::Object(_)) {
            return Err(error::type_error("Language ID should be string or object."));
        }
        let locale = match slots(locale) {
            Some(IntlSlots::Locale(locale)) => locale.clone(),
            _ => canonicalize(&to_string(locale)?.to_string())?,
        };
        if !seen.contains(&locale) {
            seen.push(locale);
        }
        Ok(())
    };
    match locales {
        Value::Undefined => {}
        Value::String(_) => add(locales)?,
        _ if matches!(slots(locales), Some(IntlSlots::Locale(_))) => add(locales)?,
        _ => {
            let list = to_object(locales)?;
            let length = crate::length_of_array_like(&list)?;
            for index in 0..length {
                let key = PropertyKey::from_index(index);
                if list.has_property(&key)? {
                    add(&get_v(&(&list).into(), &key)?)?;
                }
            }
        }
    }
    Ok(seen)
}

/// `ResolveLocale`'s first half: the best locale there is data for, and what the request asked
/// for with `-u-`.
fn lookup(requested: &[Tag], service: Service) -> (Locale, unicode::Keywords) {
    for locale in requested {
        if let Some(found) = best_available(locale, service) {
            return (found, locale.extensions.unicode.keywords.clone());
        }
    }
    (default_locale(), unicode::Keywords::new())
}

/// The value of a `-u-` keyword, `true` for one without a value.
fn keyword(keywords: &unicode::Keywords, key: unicode::Key) -> Option<String> {
    keywords.get(&key).map(|value| {
        let value = value.to_string();
        if value.is_empty() {
            "true".into()
        } else {
            value
        }
    })
}

/// `ResolveLocale` for one keyword: the value that an option or the request has, if it is known.
/// The locale keeps the request's unless the option is another one.
fn resolve_keyword(
    locale: &mut Locale,
    keywords: &unicode::Keywords,
    key: unicode::Key,
    option: Option<String>,
    is_known: impl Fn(&String) -> bool,
) -> Option<String> {
    let requested = keyword(keywords, key).filter(&is_known);
    let option = option.filter(&is_known);
    if let Some(own) = &requested
        && option.as_ref().is_none_or(|option| option == own)
    {
        set_keyword(locale, key, own);
    }
    option.or(requested)
}

/// `ResolveLocale` for services that write numbers, with the `numberingSystem` option: the
/// resolved locale, it without extensions, and the numbering system.
fn resolve_numbering(requested: &[Tag], system: Option<String>) -> (Locale, Locale, String) {
    let (mut locale, keywords) = lookup(requested, Service::Any);
    let system = resolve_keyword(
        &mut locale,
        &keywords,
        unicode::key!("nu"),
        system,
        |system| data::digits(system).is_some(),
    );
    let base = without_extensions(&locale);
    let system = system
        .or_else(|| data::find(&base.to_string(), "nu").map(Into::into))
        .unwrap_or_else(|| "latn".into());
    (locale, base, system)
}

/// Adds a `-u-` keyword to a resolved locale.
fn set_keyword(locale: &mut Locale, key: unicode::Key, value: &str) {
    let value = if value == "true" { "" } else { value };
    if let Ok(value) = value.parse() {
        locale.extensions.unicode.keywords.set(key, value);
    }
}

/// `GetOptionsObject`, with V8's message.
fn options_object(options: Value) -> Completion {
    match options {
        Value::Undefined | Value::Object(_) => Ok(options),
        _ => Err(error::type_error("invalid_argument")),
    }
}

/// `GetOption` for a string that has to be one of `values`.
fn string_option<'o>(
    options: &Value,
    name: &str,
    values: &[&'o str],
    service: &str,
) -> Completion<Option<&'o str>> {
    let value = match options {
        Value::Undefined => Value::Undefined,
        options => get_v(options, &name.into())?,
    };
    if value.is_undefined() {
        return Ok(None);
    }
    let value = to_string(&value)?.to_string();
    values
        .iter()
        .find(|own| **own == value)
        .copied()
        .map(Some)
        .ok_or_else(|| {
            error::range_error(&format!(
                "Value {value} out of range for {service} options property {name}"
            ))
        })
}

/// `GetOption` for a string of the form of a `-u-` keyword's value.
fn type_option(options: &Value, name: &str) -> Completion<Option<String>> {
    let value = match options {
        Value::Undefined => return Ok(None),
        options => get_v(options, &name.into())?,
    };
    if value.is_undefined() {
        return Ok(None);
    }
    let value = to_string(&value)?.to_string();
    let is_valid = value.split('-').all(|part| {
        (3..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
    });
    if !is_valid {
        return Err(error::range_error(&format!("Invalid {name} : {value}")));
    }
    Ok(Some(value.to_ascii_lowercase()))
}

/// `GetNumberOption`.
fn number_option(options: &Value, name: &str, least: i32, most: i32) -> Completion<Option<i32>> {
    match options {
        Value::Undefined => Ok(None),
        options => decimal::in_range(&get_v(options, &name.into())?, name, least, most),
    }
}

/// `GetOption` for a boolean.
fn boolean_option(options: &Value, name: &str) -> Completion<Option<bool>> {
    Ok(match options {
        Value::Undefined => None,
        options => match get_v(options, &name.into())? {
            Value::Undefined => None,
            value => Some(crate::to_boolean(&value)),
        },
    })
}

/// Reads `localeMatcher`, which changes nothing here.
fn locale_matcher(options: &Value, service: &str) -> Completion<()> {
    string_option(options, "localeMatcher", &["lookup", "best fit"], service).map(drop)
}

/// `FilterLocales`, as `supportedLocalesOf` of a service.
fn supported_locales_of(call: &Call<'_>, service: Service, name: &str) -> Completion {
    let requested = canonicalize_locale_list(call.borrowed(0))?;
    let options = match call.argument(1) {
        Value::Undefined => Value::Undefined,
        options => to_object(&options)?.into(),
    };
    locale_matcher(&options, &format!("{name}.supportedLocalesOf"))?;
    let supported = requested
        .iter()
        .filter(|locale| best_available(locale, service).is_some())
        .map(|locale| Value::from(locale.to_string()));
    Ok(create_array_from_list(supported).into())
}

/// `%Intl%.[[FallbackSymbol]]`.
fn fallback_symbol() -> Symbol {
    prototypes().fallback_symbol.clone()
}

/// `ChainNumberFormat` and `ChainDateTimeFormat`: what a constructor that was called without
/// `new` returns. Before they were classes, they could be called on an object to set it up.
fn chain(call: &Call<'_>, prototype: &Object, format: Object) -> Completion {
    if call.new_target.is_some() || !is_instance(call.this, prototype)? {
        return Ok(format.into());
    }
    define_property_or_throw(
        call.this
            .as_object()
            .ok_or_else(|| error::type_error("invalid_argument"))?,
        &fallback_symbol().into(),
        PropertyDescriptor {
            value: Some(format.into()),
            writable: Some(false),
            enumerable: Some(false),
            configurable: Some(false),
            ..PropertyDescriptor::default()
        },
    )?;
    Ok(call.this.clone())
}

/// `OrdinaryHasInstance` of one of `Intl`'s constructors, whose `prototype` can't change.
fn is_instance(value: &Value, prototype: &Object) -> Completion<bool> {
    let Some(object) = value.as_object() else {
        return Ok(false);
    };
    let mut next = object.get_prototype_of()?;
    while let Some(own) = next {
        if own == *prototype {
            return Ok(true);
        }
        next = own.get_prototype_of()?;
    }
    Ok(false)
}

/// `UnwrapNumberFormat` and `UnwrapDateTimeFormat`: what [`chain`] set an object up with.
fn unwrap(value: &Value, prototype: &Object) -> Completion {
    if slots(value).is_none() && is_instance(value, prototype)? {
        return get_v(value, &fallback_symbol().into());
    }
    Ok(value.clone())
}

/// An object with the given properties, as `resolvedOptions` returns.
fn record(properties: &[(&str, Value)]) -> Value {
    let result = Object::new();
    for (key, value) in properties {
        result.define(*key, value.clone(), Attributes::ALL);
    }
    result.into()
}

/// Defines a class of `Intl`.
fn define_class(intl: &Object, name: &str, prototype: &Object, code: crate::Code) -> Object {
    let constructor = builtin_constructor(name, 0, code);
    constructor.define(key!("prototype"), prototype.into(), Attributes::NONE);
    prototype.define(
        key!("constructor"),
        (&constructor).into(),
        Attributes::HIDDEN,
    );
    prototype.to_string_tag(&format!("Intl.{name}"));
    intl.define(name, (&constructor).into(), Attributes::HIDDEN);
    constructor
}

/// Creates an object for a constructor that needs `new`. The prototype is read before the options.
fn construct(
    call: &Call<'_>,
    name: &str,
    default: &Object,
    slots: impl FnOnce() -> Completion<IntlSlots>,
) -> Completion {
    let Some(new_target) = call.new_target else {
        return Err(error::type_error(&format!(
            "Constructor {name} requires 'new'"
        )));
    };
    let prototype = get_prototype_from_constructor(new_target, default)?;
    let slots = Slots::Intl(Box::new(slots()?));
    Ok(Object::with_slots(Some(prototype), slots).into())
}

fn slots(value: &Value) -> Option<&IntlSlots> {
    match value.as_object()?.slots() {
        Slots::Intl(slots) => Some(slots),
        _ => None,
    }
}

pub(super) fn set_up(realm: &Intrinsics) {
    let intl = Object::create(Some(realm.object_prototype.clone()));
    intl.to_string_tag("Intl");
    intl.methods(&[
        ("getCanonicalLocales", 1, |call| {
            let locales = canonicalize_locale_list(call.borrowed(0))?;
            let tags = locales.iter().map(|locale| Value::from(locale.to_string()));
            Ok(create_array_from_list(tags).into())
        }),
        ("supportedValuesOf", 1, |call| {
            let key = to_string(call.borrowed(0))?.to_string();
            let values = data::find("und", &format!("values {key}"))
                .ok_or_else(|| error::range_error(&format!("Invalid key : {key}")))?;
            let values = values.split(data::FIELD).map(Value::from);
            Ok(create_array_from_list(values).into())
        }),
    ]);
    // In V8's order.
    #[cfg(feature = "intl-dates")]
    dates::set_up(&intl);
    number_format::set_up(&intl);
    collator::set_up(&intl);
    plural::set_up(&intl);
    relative_time::set_up(&intl);
    list::set_up(&intl);
    locale::set_up(&intl);
    #[cfg(feature = "intl-names")]
    display_names::set_up(&intl);
    segmenter::set_up(&intl);
    duration::set_up(&intl);
    realm.define_global("Intl", intl.into());
}
