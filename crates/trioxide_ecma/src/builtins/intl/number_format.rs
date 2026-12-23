//! `Intl.NumberFormat` (ECMA-402 §16).

use std::{cell::OnceCell, rc::Rc};

use icu_locale::extensions::unicode::key as unicode_key;

use super::{
    IntlSlots, Service, canonicalize_locale_list, data,
    decimal::{Amount, Decimal, DigitOptions, grouping_option},
    define_class, keyword, locale_matcher, lookup,
    number::{Formatter, RangeParts, Settings, Style},
    prototypes, record, set_keyword, slots, string_option, supported_locales_of, type_option,
};
use crate::{
    Call, Completion, Hint, JsString, Object, Value,
    builtins::{Slots, incompatible_receiver},
    create_array_from_list, error,
    function::{closure, get_prototype_from_constructor},
    get_v, string_to_number, to_number, to_object, to_primitive, to_string,
    trace::{Trace, Tracer},
};

const NAME: &str = "Intl.NumberFormat";

/// The internal slots of an `Intl.NumberFormat`.
#[derive(Debug)]
pub(crate) struct NumberFormat {
    base: icu_locale::Locale,
    locale: String,
    system: String,
    formatter: Rc<Formatter>,
    /// The function `format` returns.
    format: OnceCell<Object>,
}

impl Trace for NumberFormat {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        if let Some(format) = self.format.get() {
            format.trace(tracer);
        }
    }
}

impl NumberFormat {
    fn range(&self, start: &Amount, end: &Amount) -> RangeParts {
        let settings = &self.formatter.settings;
        match &settings.style {
            // ICU leaves out the second unit, but not in a range.
            Style::Unit { name, .. } if name.starts_with("percent-per-") => {
                Formatter::new(&self.base, &self.system, settings.clone(), true)
                    .format_range(start, end)
            }
            _ => self.formatter.format_range(start, end),
        }
    }
}

/// The units of ECMA-402 §6.6.2.
const UNITS: [&str; 45] = [
    "acre",
    "bit",
    "byte",
    "celsius",
    "centimeter",
    "day",
    "degree",
    "fahrenheit",
    "fluid-ounce",
    "foot",
    "gallon",
    "gigabit",
    "gigabyte",
    "gram",
    "hectare",
    "hour",
    "inch",
    "kilobit",
    "kilobyte",
    "kilogram",
    "kilometer",
    "liter",
    "megabit",
    "megabyte",
    "meter",
    "microsecond",
    "mile",
    "mile-scandinavian",
    "milliliter",
    "millimeter",
    "millisecond",
    "minute",
    "month",
    "nanosecond",
    "ounce",
    "percent",
    "petabyte",
    "pound",
    "second",
    "stone",
    "terabit",
    "terabyte",
    "week",
    "yard",
    "year",
];

/// `IsWellFormedUnitIdentifier`.
fn is_unit(name: &str) -> bool {
    UNITS.contains(&name)
        || name
            .split_once("-per-")
            .is_some_and(|(a, b)| UNITS.contains(&a) && UNITS.contains(&b))
}

/// `CurrencyDigits`.
fn currency_digits(code: &str) -> i32 {
    data::fields("und", "digits")
        .find_map(|field| field.strip_prefix(code)?.strip_prefix(':')?.parse().ok())
        .unwrap_or(2)
}

fn text_option(options: &Value, name: &str) -> Completion<Option<String>> {
    let value = match options {
        Value::Undefined => return Ok(None),
        options => get_v(options, &name.into())?,
    };
    if value.is_undefined() {
        return Ok(None);
    }
    Ok(Some(to_string(&value)?.to_string()))
}

/// `SetNumberFormatUnitOptions`.
fn style(options: &Value) -> Completion<Style> {
    let styles = ["decimal", "percent", "currency", "unit"];
    let style = string_option(options, "style", &styles, NAME)?.unwrap_or("decimal");
    let currency = text_option(options, "currency")?;
    if let Some(code) = &currency
        && !(code.len() == 3 && code.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        return Err(error::range_error(&format!(
            "Invalid currency code : {code}"
        )));
    }
    if style == "currency" && currency.is_none() {
        return Err(error::type_error(
            "Currency code is required with currency style.",
        ));
    }
    let displays = ["code", "symbol", "narrowSymbol", "name"];
    let currency_display =
        string_option(options, "currencyDisplay", &displays, NAME)?.unwrap_or("symbol");
    let sign = string_option(options, "currencySign", &["standard", "accounting"], NAME)?;
    let unit = text_option(options, "unit")?;
    let invalid = |unit: &str| format!("Invalid unit argument for Intl.NumberFormat() '{unit}'");
    if let Some(unit) = unit.as_deref().filter(|unit| !is_unit(unit)) {
        return Err(error::range_error(&invalid(unit)));
    }
    if style == "unit" && unit.is_none() {
        return Err(error::type_error(&invalid("")));
    }
    let displays = ["short", "narrow", "long"];
    let unit_display = string_option(options, "unitDisplay", &displays, NAME)?.unwrap_or("short");
    Ok(match style {
        "percent" => Style::Percent,
        "currency" => Style::Currency {
            code: currency.unwrap_or_default().to_ascii_uppercase(),
            display: currency_display,
            is_accounting: sign == Some("accounting"),
        },
        "unit" => Style::Unit {
            name: unit.unwrap_or_default(),
            display: unit_display,
        },
        _ => Style::Decimal,
    })
}

/// `InitializeNumberFormat`.
fn create(locales: &Value, options: &Value) -> Completion<NumberFormat> {
    let requested = canonicalize_locale_list(locales)?;
    let options = match options {
        Value::Undefined => Value::Undefined,
        Value::Null => {
            return Err(error::type_error(
                "Intl.NumberFormat called on null or undefined",
            ));
        }
        options => to_object(options)?.into(),
    };
    locale_matcher(&options, NAME)?;
    let system = type_option(&options, "numberingSystem")?;
    let (mut locale, keywords) = lookup(&requested, Service::Any);
    let is_known = |system: &String| data::digits(system).is_some();
    let requested_system = keyword(&keywords, unicode_key!("nu")).filter(is_known);
    let system = system.filter(is_known);
    if let Some(own) = &requested_system
        && system.as_ref().is_none_or(|system| system == own)
    {
        set_keyword(&mut locale, unicode_key!("nu"), own);
    }
    let base = icu_locale::Locale::from(locale.id.clone());
    let system = system
        .or(requested_system)
        .or_else(|| data::find(&base.to_string(), "nu").map(Into::into))
        .unwrap_or_else(|| "latn".into());

    let style = style(&options)?;
    let notations = ["standard", "scientific", "engineering", "compact"];
    let notation = string_option(&options, "notation", &notations, NAME)?.unwrap_or("standard");
    let fractions = match &style {
        Style::Currency { code, .. } => {
            let digits = currency_digits(code);
            (digits, digits)
        }
        Style::Percent => (0, 0),
        _ => (0, 3),
    };
    let digits = DigitOptions::read(&options, fractions, notation == "compact", NAME)?;
    let compact_display =
        string_option(&options, "compactDisplay", &["short", "long"], NAME)?.unwrap_or("short");
    let default = if notation == "compact" {
        "min2"
    } else {
        "auto"
    };
    let grouping = grouping_option(&options, default, NAME)?;
    let signs = ["auto", "never", "always", "exceptZero", "negative"];
    let sign_display = string_option(&options, "signDisplay", &signs, NAME)?.unwrap_or("auto");
    let settings = Settings {
        style,
        digits,
        grouping,
        notation,
        compact_display,
        sign_display,
    };
    Ok(NumberFormat {
        locale: locale.to_string(),
        formatter: Rc::new(Formatter::new(&base, &system, settings, false)),
        base,
        system,
        format: OnceCell::new(),
    })
}

/// `ToIntlMathematicalValue`.
fn amount(value: &Value) -> Completion<Amount> {
    Ok(match to_primitive(value, Hint::Number)? {
        Value::BigInt(value) => Amount::Finite(Decimal::parse(&value.to_string())),
        Value::String(text) => {
            let number = string_to_number(&text);
            let own = text.to_string();
            let own = own.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
            if !number.is_finite() || own.is_empty() {
                number.into()
            } else if own.starts_with("0x") || own.starts_with("0X") {
                integer(&own[2..], 16)
            } else if own.starts_with("0o") || own.starts_with("0O") {
                integer(&own[2..], 8)
            } else if own.starts_with("0b") || own.starts_with("0B") {
                integer(&own[2..], 2)
            } else {
                Amount::Finite(Decimal::parse(own))
            }
        }
        value => to_number(&value)?.into(),
    })
}

fn integer(digits: &str, radix: u32) -> Amount {
    let value = num_bigint::BigUint::parse_bytes(digits.as_bytes(), radix).unwrap_or_default();
    Amount::Finite(Decimal::parse(&value.to_string()))
}

fn text(formatter: &Formatter, value: &Value) -> Completion<JsString> {
    let parts = formatter.format(&amount(value)?);
    let text: String = parts.into_iter().map(|(_, text)| text).collect();
    Ok(text.as_str().into())
}

/// `toLocaleString` of a number or a bigint.
pub(in crate::builtins) fn to_locale_string(
    value: &Value,
    locales: &Value,
    options: &Value,
) -> Completion {
    thread_local!(static DEFAULT: OnceCell<Rc<Formatter>> = const { OnceCell::new() });
    let formatter = if locales.is_undefined() && options.is_undefined() {
        if let Some(formatter) = DEFAULT.with(|own| own.get().cloned()) {
            formatter
        } else {
            let formatter = create(locales, options)?.formatter;
            DEFAULT.with(|own| own.get_or_init(|| formatter).clone())
        }
    } else {
        create(locales, options)?.formatter
    };
    Ok(text(&formatter, value)?.into())
}

fn this_format<'v>(call: &Call<'v>, method: &str) -> Completion<&'v NumberFormat> {
    match slots(call.this) {
        Some(IntlSlots::Number(format)) => Ok(format),
        _ => Err(incompatible_receiver(method, call.this)),
    }
}

/// The ends of a range.
fn range(call: &Call<'_>) -> Completion<(Amount, Amount)> {
    let names = ["start", "end"];
    for (index, name) in names.iter().enumerate() {
        if call.argument(index).is_undefined() {
            return Err(error::type_error(&format!("Invalid {name} : undefined")));
        }
    }
    let read = |index: usize| {
        let value = amount(&call.argument(index))?;
        if value == Amount::NaN {
            let name = names[index];
            return Err(error::range_error(&format!("Invalid {name} : NaN")));
        }
        Ok(value)
    };
    Ok((read(0)?, read(1)?))
}

fn resolved_options(own: &NumberFormat) -> Value {
    let settings = &own.formatter.settings;
    let style = match &settings.style {
        Style::Decimal => "decimal",
        Style::Percent => "percent",
        Style::Currency { .. } => "currency",
        Style::Unit { .. } => "unit",
    };
    let mut properties: Vec<(&str, Value)> = vec![
        ("locale", own.locale.as_str().into()),
        ("numberingSystem", own.system.as_str().into()),
        ("style", style.into()),
    ];
    match &settings.style {
        Style::Currency {
            code,
            display,
            is_accounting,
        } => {
            // V8 doesn't see it without signs.
            let sign = if *is_accounting && settings.sign_display != "never" {
                "accounting"
            } else {
                "standard"
            };
            properties.push(("currency", code.as_str().into()));
            properties.push(("currencyDisplay", (*display).into()));
            properties.push(("currencySign", sign.into()));
        }
        Style::Unit { name, display } => {
            properties.push(("unit", name.as_str().into()));
            properties.push(("unitDisplay", (*display).into()));
        }
        _ => {}
    }
    settings.digits.describe(&mut properties);
    properties.push((
        "useGrouping",
        settings.grouping.map_or(Value::from(false), Value::from),
    ));
    properties.push(("notation", settings.notation.into()));
    if settings.notation == "compact" {
        properties.push(("compactDisplay", settings.compact_display.into()));
    }
    properties.push(("signDisplay", settings.sign_display.into()));
    settings.digits.describe_rounding(&mut properties);
    record(&properties)
}

pub(super) fn set_up(intl: &Object) {
    let prototype = &prototypes().number;
    let constructor = define_class(intl, "NumberFormat", prototype, |call| {
        let new_target = call.new_target.unwrap_or(call.function);
        let prototype = get_prototype_from_constructor(new_target, &prototypes().number)?;
        let format = create(&call.argument(0), &call.argument(1))?;
        let slots = Slots::Intl(Box::new(IntlSlots::Number(format)));
        Ok(Object::with_slots(Some(prototype), slots).into())
    });
    constructor.methods(&[("supportedLocalesOf", 1, |call| {
        supported_locales_of(call, Service::Any, NAME)
    })]);
    prototype.methods(&[
        ("resolvedOptions", 0, |call| {
            let own = this_format(call, "Intl.NumberFormat.prototype.resolvedOptions")?;
            Ok(resolved_options(own))
        }),
        ("formatToParts", 1, |call| {
            let own = this_format(call, "Intl.NumberFormat.prototype.formatToParts")?;
            let parts = own.formatter.format(&amount(&call.argument(0))?);
            let parts = parts.into_iter().map(|(kind, text)| {
                record(&[("type", kind.into()), ("value", text.as_str().into())])
            });
            Ok(create_array_from_list(parts).into())
        }),
    ]);
    prototype.getter("format", |call| {
        let own = this_format(call, "get Intl.NumberFormat.prototype.format")?;
        let formatter = own.formatter.clone();
        let format = own.format.get_or_init(|| {
            closure(1, move |call| {
                Ok(text(&formatter, &call.argument(0))?.into())
            })
        });
        Ok(format.into())
    });
    prototype.methods(&[
        ("formatRange", 2, |call| {
            let own = this_format(call, "Intl.NumberFormat.prototype.formatRange")?;
            let (start, end) = range(call)?;
            let parts = own.range(&start, &end);
            let text: String = parts.into_iter().map(|(_, text, _)| text).collect();
            Ok(text.as_str().into())
        }),
        ("formatRangeToParts", 2, |call| {
            let own = this_format(call, "Intl.NumberFormat.prototype.formatRangeToParts")?;
            let (start, end) = range(call)?;
            let parts = own.range(&start, &end);
            let parts = parts.into_iter().map(|(kind, text, source)| {
                record(&[
                    ("type", kind.into()),
                    ("value", text.as_str().into()),
                    ("source", source.into()),
                ])
            });
            Ok(create_array_from_list(parts).into())
        }),
    ]);
}
