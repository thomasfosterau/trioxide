//! `Intl.ListFormat` (ECMA-402 §14).

use std::{fmt, mem};

use icu_list::{
    ListFormatter, ListFormatterPreferences,
    options::{ListFormatterOptions, ListLength},
    parts::ELEMENT,
};
use writeable::{Part, PartsWrite, Writeable};

use super::{
    IntlSlots, Service, canonicalize_locale_list, define_class, locale_matcher, lookup,
    options_object, prototypes, record, slots, string_option, supported_locales_of, tag::Tag,
};
use crate::{
    Call, Completion, JsString, Object, StringBuilder, Value,
    builtins::{Slots, create_from_constructor, incompatible_receiver},
    create_array_from_list, error, get_iterator,
};

const NAME: &str = "Intl.ListFormat";

/// The internal slots of an `Intl.ListFormat`.
#[derive(Debug)]
pub(crate) struct ListFormat {
    locale: String,
    kind: &'static str,
    style: &'static str,
    formatter: ListFormatter,
}

/// The texts between a list's elements, before the first one and after the last one included.
#[derive(Default)]
struct Separators {
    texts: Vec<String>,
    is_in_element: bool,
}

impl fmt::Write for Separators {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if !self.is_in_element {
            if self.texts.is_empty() {
                self.texts.push(String::new());
            }
            if let Some(last) = self.texts.last_mut() {
                last.push_str(text);
            }
        }
        Ok(())
    }
}

impl PartsWrite for Separators {
    type SubPartsWrite = Self;

    fn with_part(
        &mut self,
        part: Part,
        mut write: impl FnMut(&mut Self) -> fmt::Result,
    ) -> fmt::Result {
        if part != ELEMENT {
            return write(self);
        }
        if self.texts.is_empty() {
            self.texts.push(String::new());
        }
        self.is_in_element = true;
        write(self)?;
        self.is_in_element = false;
        self.texts.push(String::new());
        Ok(())
    }
}

impl ListFormat {
    pub fn new(requested: &[Tag], kind: &'static str, style: &'static str) -> Completion<Self> {
        let (locale, _) = lookup(requested, Service::List);
        let preferences = ListFormatterPreferences::from(&locale);
        let settings = ListFormatterOptions::default().with_length(match style {
            "short" => ListLength::Short,
            "narrow" => ListLength::Narrow,
            _ => ListLength::Wide,
        });
        let formatter = match kind {
            "disjunction" => ListFormatter::try_new_or(preferences, settings),
            "unit" => ListFormatter::try_new_unit(preferences, settings),
            _ => ListFormatter::try_new_and(preferences, settings),
        };
        Ok(Self {
            locale: locale.to_string(),
            kind,
            style,
            formatter: formatter.map_err(|_| error::range_error("Internal error. Icu error."))?,
        })
    }

    /// The elements and the texts between them, each with whether it is an element.
    pub fn parts(&self, elements: &[JsString]) -> Vec<(bool, JsString)> {
        // Some locales choose the text between elements by how the next one is written.
        let texts = elements.iter().map(ToString::to_string);
        let texts: Vec<String> = texts.collect();
        let mut separators = Separators::default();
        // Writing to memory doesn't fail.
        let _ = self
            .formatter
            .format(texts.iter())
            .write_to_parts(&mut separators);
        let mut parts = Vec::new();
        // As in ICU, an empty element is no part, so the texts around it are one.
        let mut literal = String::new();
        for (index, text) in separators.texts.iter().enumerate() {
            // CLDR has a hyphen that doesn't break here for Hebrew, and ICU a plain one.
            literal.push_str(&text.replace('\u{2011}', "-"));
            if let Some(element) = elements.get(index).filter(|element| !element.is_empty()) {
                if !literal.is_empty() {
                    parts.push((false, mem::take(&mut literal).as_str().into()));
                }
                parts.push((true, element.clone()));
            }
        }
        if !literal.is_empty() {
            parts.push((false, literal.as_str().into()));
        }
        parts
    }
}

/// `StringListFromIterable`.
fn strings(list: &Value) -> Completion<Vec<JsString>> {
    if list.is_undefined() {
        return Ok(Vec::new());
    }
    let mut iterator = get_iterator(list, "")?;
    let mut strings = Vec::new();
    while let Some(element) = iterator.step_value()? {
        let Value::String(text) = element else {
            return Err(iterator.close_after_throw(error::type_error(&format!(
                "Iterable yielded {} which is not a string",
                error::describe(&element)
            ))));
        };
        strings.push(text);
    }
    Ok(strings)
}

fn this_format<'v>(call: &Call<'v>, method: &str) -> Completion<&'v ListFormat> {
    match slots(call.this) {
        Some(IntlSlots::List(format)) => Ok(format),
        _ => Err(incompatible_receiver(method, call.this)),
    }
}

fn create(call: &Call<'_>) -> Completion<ListFormat> {
    let requested = canonicalize_locale_list(call.borrowed(0))?;
    let options = options_object(call.argument(1))?;
    locale_matcher(&options, NAME)?;
    let kinds = ["conjunction", "disjunction", "unit"];
    let kind = string_option(&options, "type", &kinds, NAME)?.unwrap_or("conjunction");
    let styles = ["long", "short", "narrow"];
    let style = string_option(&options, "style", &styles, NAME)?.unwrap_or("long");
    ListFormat::new(&requested, kind, style)
}

pub(super) fn set_up(intl: &Object) {
    let prototype = &prototypes().list;
    let constructor = define_class(intl, "ListFormat", prototype, |call| {
        if call.new_target.is_none() {
            return create_from_constructor(call, NAME, &prototypes().list, Slots::Ordinary)
                .map(Value::from);
        }
        let slots = Slots::Intl(Box::new(IntlSlots::List(create(call)?)));
        Ok(create_from_constructor(call, NAME, &prototypes().list, slots)?.into())
    });
    constructor.methods(&[("supportedLocalesOf", 1, |call| {
        supported_locales_of(call, Service::List, NAME)
    })]);
    prototype.methods(&[
        ("resolvedOptions", 0, |call| {
            let own = this_format(call, "Intl.ListFormat.prototype.resolvedOptions")?;
            Ok(record(&[
                ("locale", own.locale.as_str().into()),
                ("type", own.kind.into()),
                ("style", own.style.into()),
            ]))
        }),
        ("format", 1, |call| {
            let own = this_format(call, "Intl.ListFormat.prototype.format")?;
            let mut text = StringBuilder::default();
            for (_, part) in own.parts(&strings(call.borrowed(0))?) {
                text.push(&part);
            }
            Ok(text.finish().into())
        }),
        ("formatToParts", 1, |call| {
            let own = this_format(call, "Intl.ListFormat.prototype.formatToParts")?;
            let parts = own.parts(&strings(call.borrowed(0))?);
            let parts = parts.into_iter().map(|(is_element, text)| {
                let kind = if is_element { "element" } else { "literal" };
                record(&[("type", kind.into()), ("value", text.into())])
            });
            Ok(create_array_from_list(parts).into())
        }),
    ]);
}
