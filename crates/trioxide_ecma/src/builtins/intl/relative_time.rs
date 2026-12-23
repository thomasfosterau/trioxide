//! `Intl.RelativeTimeFormat` (ECMA-402 §18).

use super::{
    IntlSlots, Service, canonicalize_locale_list,
    data::{self, FIELD},
    decimal::DigitOptions,
    define_class, locale_matcher,
    number::{Formatter, Kind, Settings, Style, plural, plural_fields},
    prototypes, record, resolve_numbering, slots, string_option, supported_locales_of, type_option,
};
use crate::{
    Call, Completion, Object, Value,
    builtins::{Slots, create_from_constructor, incompatible_receiver},
    create_array_from_list, error, to_number, to_object, to_string,
};

const NAME: &str = "Intl.RelativeTimeFormat";

/// The internal slots of an `Intl.RelativeTimeFormat`.
#[derive(Debug)]
pub(crate) struct RelativeTimeFormat {
    base: String,
    locale: String,
    style: &'static str,
    numeric: &'static str,
    system: String,
    formatter: Formatter,
}

const UNITS: [&str; 8] = [
    "second", "minute", "hour", "day", "week", "month", "quarter", "year",
];

/// A text, and what it is if it is part of the number.
type Part = (Option<Kind>, String);

impl RelativeTimeFormat {
    /// A text such as "yesterday".
    fn special(&self, value: f64, unit: &str) -> Option<&'static str> {
        // As ICU does, looks at two decimal places only.
        if self.numeric == "always" || !(value > -2.1 && value < 2.1) {
            return None;
        }
        let hundredths = value * 100.0;
        let rounded = if hundredths < 0.0 {
            (hundredths - 0.5).trunc()
        } else {
            (hundredths + 0.5).trunc()
        };
        let count = rounded / 100.0;
        if count.fract() != 0.0 {
            return None;
        }
        // `-0` has a text too: that of `0`.
        let count = format!("{}:", count + 0.0);
        data::find(&self.base, &format!("relative {unit} {}", self.style))?
            .split(FIELD)
            .find_map(|field| field.strip_prefix(&count))
    }

    /// `PartitionRelativeTimePattern`.
    fn parts(&self, value: f64, unit: &str) -> Vec<Part> {
        if let Some(text) = self.special(value, unit) {
            return vec![(None, text.into())];
        }
        let direction = if value.is_sign_negative() {
            "past"
        } else {
            "future"
        };
        let patterns = plural_fields(data::fields(
            &self.base,
            &format!("{direction} {unit} {}", self.style),
        ));
        let (number, category) = self.formatter.format_with_category(&value.abs().into());
        let pattern = plural(&patterns, category);
        let Some((before, after)) = pattern.split_once("{0}") else {
            return vec![(None, pattern.into())];
        };
        let mut parts: Vec<Part> = vec![(None, before.into())];
        parts.extend(number.into_iter().map(|(kind, text)| (Some(kind), text)));
        parts.push((None, after.into()));
        parts.retain(|(_, text)| !text.is_empty());
        parts
    }
}

/// The format that a method is called on, and its arguments' parts and unit.
fn read(call: &Call<'_>, method: &str) -> Completion<(Vec<Part>, &'static str)> {
    let method = format!("{NAME}.prototype.{method}");
    let Some(IntlSlots::RelativeTime(own)) = slots(call.this) else {
        return Err(incompatible_receiver(&method, call.this));
    };
    let value = to_number(&call.argument(0))?;
    let unit = to_string(&call.argument(1))?.to_string();
    if !value.is_finite() {
        return Err(error::range_error(&format!(
            "Value need to be finite number for {method}()"
        )));
    }
    let singular = unit.strip_suffix('s').unwrap_or(&unit);
    let known = UNITS.iter().find(|own| **own == singular).ok_or_else(|| {
        error::range_error(&format!("Invalid unit argument for {method}() '{unit}'"))
    })?;
    Ok((own.parts(value, known), known))
}

fn create(call: &Call<'_>) -> Completion<RelativeTimeFormat> {
    let requested = canonicalize_locale_list(&call.argument(0))?;
    let options = match call.argument(1) {
        Value::Undefined => Value::Undefined,
        Value::Null => {
            return Err(error::type_error(&format!(
                "{NAME} called on null or undefined"
            )));
        }
        options => to_object(&options)?.into(),
    };
    locale_matcher(&options, NAME)?;
    let system = type_option(&options, "numberingSystem")?;
    let (locale, base, system) = resolve_numbering(&requested, system);
    let styles = ["long", "short", "narrow"];
    let style = string_option(&options, "style", &styles, NAME)?.unwrap_or("long");
    let numeric =
        string_option(&options, "numeric", &["always", "auto"], NAME)?.unwrap_or("always");
    let settings = Settings {
        style: Style::Decimal,
        digits: DigitOptions::read(&Value::Undefined, (0, 3), false, NAME)?,
        grouping: Some("auto"),
        notation: "standard",
        compact_display: "short",
        sign_display: "auto",
    };
    Ok(RelativeTimeFormat {
        locale: locale.to_string(),
        style,
        numeric,
        formatter: Formatter::new(&base, &system, settings, false),
        system,
        base: base.to_string(),
    })
}

pub(super) fn set_up(intl: &Object) {
    let prototype = &prototypes().relative_time;
    let constructor = define_class(intl, "RelativeTimeFormat", prototype, |call| {
        if call.new_target.is_none() {
            return create_from_constructor(
                call,
                NAME,
                &prototypes().relative_time,
                Slots::Ordinary,
            )
            .map(Value::from);
        }
        let slots = Slots::Intl(Box::new(IntlSlots::RelativeTime(Box::new(create(call)?))));
        Ok(create_from_constructor(call, NAME, &prototypes().relative_time, slots)?.into())
    });
    constructor.methods(&[("supportedLocalesOf", 1, |call| {
        supported_locales_of(call, Service::Any, NAME)
    })]);
    prototype.methods(&[
        ("resolvedOptions", 0, |call| {
            let Some(IntlSlots::RelativeTime(own)) = slots(call.this) else {
                let method = "Intl.RelativeTimeFormat.prototype.resolvedOptions";
                return Err(incompatible_receiver(method, call.this));
            };
            Ok(record(&[
                ("locale", own.locale.as_str().into()),
                ("style", own.style.into()),
                ("numeric", own.numeric.into()),
                ("numberingSystem", own.system.as_str().into()),
            ]))
        }),
        ("format", 2, |call| {
            let (parts, _) = read(call, "format")?;
            let text: String = parts.into_iter().map(|(_, text)| text).collect();
            Ok(text.into())
        }),
        ("formatToParts", 2, |call| {
            let (parts, unit) = read(call, "formatToParts")?;
            let parts = parts.into_iter().map(|(kind, text)| match kind {
                None => record(&[("type", "literal".into()), ("value", text.into())]),
                Some(kind) => record(&[
                    ("type", kind.into()),
                    ("value", text.into()),
                    ("unit", unit.into()),
                ]),
            });
            Ok(create_array_from_list(parts).into())
        }),
    ]);
}
