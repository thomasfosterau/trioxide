//! `Intl.DisplayNames` (ECMA-402 §12).

use super::{
    IntlSlots, Service, canonicalize, canonicalize_locale_list,
    data::{self, Pack},
    define_class, locale_matcher, lookup, prototypes, record, slots, string_option,
    supported_locales_of,
    tag::Tag,
};
use crate::{
    Call, Completion, Object, Value,
    builtins::{Slots, create_from_constructor, incompatible_receiver},
    error, to_string,
};

const NAME: &str = "Intl.DisplayNames";

/// The internal slots of an `Intl.DisplayNames`.
#[derive(Debug)]
pub(crate) struct DisplayNames {
    locale: String,
    style: &'static str,
    kind: &'static str,
    fallback: &'static str,
    language_display: &'static str,
}

const FIELDS: [&str; 12] = [
    "era",
    "year",
    "quarter",
    "month",
    "weekOfYear",
    "weekday",
    "day",
    "dayPeriod",
    "hour",
    "minute",
    "second",
    "timeZoneName",
];

impl DisplayNames {
    fn find(&self, key: &str) -> Option<&'static str> {
        data::find_in(Pack::Names, &self.locale, key)
    }

    /// A name, in its short form if there is one and the style asks for it.
    fn name(&self, kind: &str, code: &str) -> Option<&'static str> {
        let short = (self.style != "long")
            .then(|| self.find(&format!("{kind}-short {code}")))
            .flatten();
        short.or_else(|| self.find(&format!("{kind} {code}")))
    }

    /// A name, or the code itself. `None` for that if there is no fallback.
    fn part(&self, kind: &str, code: &str) -> Option<String> {
        match self.name(kind, code) {
            Some(name) => Some(name.into()),
            None => (self.fallback == "code").then(|| code.into()),
        }
    }

    /// The name of a language: with a name for as much of it as there is one for, and the rest
    /// in parentheses.
    fn language(&self, tag: &Tag) -> Option<String> {
        let id = &tag.id;
        let mut script = id.script;
        let mut region = id.region;
        let mut name = None;
        if self.language_display == "dialect" {
            let language = id.language;
            if let (Some(own), Some(place)) = (script, region) {
                name = self.name("language", &format!("{language}-{own}-{place}"));
                if name.is_some() {
                    (script, region) = (None, None);
                }
            }
            if let (Some(own), None) = (script, region) {
                name = self.name("language", &format!("{language}-{own}"));
                if name.is_some() {
                    script = None;
                }
            }
            if let (None, Some(place)) = (script, region) {
                name = self.name("language", &format!("{language}-{place}"));
                if name.is_some() {
                    region = None;
                }
            }
        }
        let name = match name {
            Some(name) => name.into(),
            None => match &*tag.language() {
                // ICU's name for it.
                "und" => self.part("language", "root")?,
                language => self.part("language", language)?,
            },
        };
        let mut rest: Vec<String> = Vec::new();
        if let Some(script) = script {
            rest.push(self.part("script", script.as_str())?);
        }
        if let Some(region) = region {
            rest.push(self.part("region", region.as_str())?);
        }
        for variant in id.variants.iter() {
            rest.push(self.part("variant", &variant.as_str().to_ascii_uppercase())?);
        }
        let separator = self.find("separator").unwrap_or("{0}, {1}");
        let Some(rest) = rest
            .into_iter()
            .reduce(|before, next| separator.replace("{1}", &next).replace("{0}", &before))
        else {
            return Some(name);
        };
        // Parentheses in parentheses are square ones.
        let pattern = self.find("pattern").unwrap_or("{0} ({1})");
        let rest = if pattern.contains('（') {
            rest.replace('（', "［").replace('）', "］")
        } else {
            rest.replace('(', "[").replace(')', "]")
        };
        Some(pattern.replace("{1}", &rest).replace("{0}", &name))
    }

    /// `CanonicalCodeForDisplayNames` and the lookup.
    fn of(&self, code: &str) -> Completion {
        let invalid = || error::range_error("invalid_argument");
        let is_alphanumeric = |text: &str| text.bytes().all(|b| b.is_ascii_alphanumeric());
        let mut code = code.to_string();
        let name = match self.kind {
            "language" => {
                let mut tag: Tag = code.parse().map_err(|()| invalid())?;
                // Extensions aren't allowed.
                if !tag.extensions.is_empty() {
                    return Err(invalid());
                }
                tag.canonicalize();
                code = tag.to_string();
                self.language(&tag)
            }
            "region" => {
                let is_letters = code.len() == 2 && code.bytes().all(|b| b.is_ascii_alphabetic());
                let is_digits = code.len() == 3 && code.bytes().all(|b| b.is_ascii_digit());
                if !is_letters && !is_digits {
                    return Err(invalid());
                }
                let own = self.name("region", &code).or_else(|| {
                    // Such as `MM` for `BU`, by its long name only.
                    let locale = canonicalize(&format!("und-{code}")).ok()?;
                    let region = locale.id.region?.to_string();
                    (!region.eq_ignore_ascii_case(&code))
                        .then(|| self.find(&format!("region {region}")))
                        .flatten()
                });
                own.map(Into::into)
            }
            "script" => {
                if code.len() != 4 || !code.bytes().all(|b| b.is_ascii_alphabetic()) {
                    return Err(invalid());
                }
                self.name("script", &code).map(Into::into)
            }
            "currency" => {
                if code.len() != 3 || !code.bytes().all(|b| b.is_ascii_alphabetic()) {
                    return Err(invalid());
                }
                code.make_ascii_uppercase();
                self.currency(&code).map(Into::into)
            }
            "calendar" => {
                let is_valid = code
                    .split('-')
                    .all(|part| (3..=8).contains(&part.len()) && is_alphanumeric(part));
                if !is_valid {
                    return Err(invalid());
                }
                let name = if code == "ethiopic-amete-alem" {
                    "ethioaa"
                } else {
                    &code
                };
                let name = self.find(&format!("calendar {name}")).map(Into::into);
                // ICU has other names for these.
                match &*code {
                    "gregory" => code = "gregorian".into(),
                    "ethioaa" => code = "ethiopic-amete-alem".into(),
                    _ => {}
                }
                name
            }
            _ => {
                if !FIELDS.contains(&code.as_str()) {
                    return Err(invalid());
                }
                self.find(&format!("field-{} {code}", self.style))
                    .map(Into::into)
            }
        };
        Ok(match name {
            Some(name) => name.into(),
            None if self.fallback == "code" => code.into(),
            _ => Value::Undefined,
        })
    }

    fn currency(&self, code: &str) -> Option<&'static str> {
        let mut fields = data::find(&self.locale, &format!("${code}"))?.split(data::FIELD);
        // The symbols, the name, and the names by plural category.
        let name = fields.nth(2)?;
        if !name.is_empty() {
            return Some(name);
        }
        fields.find_map(|field| field.strip_prefix("other:"))
    }
}

fn create(call: &Call<'_>) -> Completion<DisplayNames> {
    let requested = canonicalize_locale_list(call.borrowed(0))?;
    let options = call.argument(1);
    if options.as_object().is_none() {
        return Err(error::type_error("invalid_argument"));
    }
    locale_matcher(&options, NAME)?;
    let (locale, _) = lookup(&requested, Service::Any);
    let styles = ["long", "short", "narrow"];
    let style = string_option(&options, "style", &styles, NAME)?.unwrap_or("long");
    let kinds = [
        "language",
        "region",
        "script",
        "currency",
        "calendar",
        "dateTimeField",
    ];
    let kind = string_option(&options, "type", &kinds, NAME)?
        .ok_or_else(|| error::type_error("invalid_argument"))?;
    let fallback = string_option(&options, "fallback", &["code", "none"], NAME)?.unwrap_or("code");
    let displays = ["dialect", "standard"];
    let language_display =
        string_option(&options, "languageDisplay", &displays, NAME)?.unwrap_or("dialect");
    Ok(DisplayNames {
        locale: locale.to_string(),
        style,
        kind,
        fallback,
        language_display,
    })
}

fn this_names<'v>(call: &Call<'v>, method: &str) -> Completion<&'v DisplayNames> {
    match slots(call.this) {
        Some(IntlSlots::DisplayNames(names)) => Ok(names),
        _ => Err(incompatible_receiver(method, call.this)),
    }
}

pub(super) fn set_up(intl: &Object) {
    let prototype = &prototypes().display_names;
    let constructor = define_class(intl, "DisplayNames", prototype, |call| {
        if call.new_target.is_none() {
            return create_from_constructor(
                call,
                NAME,
                &prototypes().display_names,
                Slots::Ordinary,
            )
            .map(Value::from);
        }
        let slots = Slots::Intl(Box::new(IntlSlots::DisplayNames(create(call)?)));
        Ok(create_from_constructor(call, NAME, &prototypes().display_names, slots)?.into())
    });
    constructor.define("length", Value::from(2), crate::Attributes::CONFIGURABLE);
    constructor.methods(&[("supportedLocalesOf", 1, |call| {
        supported_locales_of(call, Service::Any, NAME)
    })]);
    prototype.methods(&[
        ("resolvedOptions", 0, |call| {
            let own = this_names(call, "Intl.DisplayNames.prototype.resolvedOptions")?;
            let mut properties = vec![
                ("locale", own.locale.as_str().into()),
                ("style", own.style.into()),
                ("type", own.kind.into()),
                ("fallback", own.fallback.into()),
            ];
            if own.kind == "language" {
                properties.push(("languageDisplay", own.language_display.into()));
            }
            Ok(record(&properties))
        }),
        ("of", 1, |call| {
            let own = this_names(call, "Intl.DisplayNames.prototype.of")?;
            own.of(&to_string(call.borrowed(0))?.to_string())
        }),
    ]);
}
