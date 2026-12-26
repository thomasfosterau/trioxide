//! `String` (ECMA-262 §22.1).

use unicode_normalization::UnicodeNormalization as _;

use crate::{
    Attributes, Call, Completion, JsString, PropertyKey, StringBuilder, Symbol, Value,
    builtins::{Slots, create_from_constructor, iterator},
    call, check_length, create_array_from_list, error, get_method, get_v, get_v_at, is_regexp, key,
    length_of_array_like,
    operations::get_method_at,
    realm::{Intrinsics, intrinsics},
    relative_index, site,
    site::symbol_site,
    string::Units,
    to_integer_or_infinity, to_number, to_object, to_string, to_uint32, trim_string,
};

pub(super) fn set_up(realm: &Intrinsics) {
    let prototype = &realm.string_prototype;
    set_up_html(prototype);
    let constructor = realm.constructor("String", 1, prototype, |call| {
        let value = match call.arguments.first() {
            None => JsString::empty(),
            Some(Value::Symbol(symbol)) if call.new_target.is_none() => {
                return Ok(symbol.descriptive_string().into());
            }
            Some(value) => to_string(value)?,
        };
        if call.new_target.is_none() {
            return Ok(value.into());
        }
        let slots = Slots::String(value);
        Ok(create_from_constructor(call, "String", &intrinsics().string_prototype, slots)?.into())
    });
    constructor.methods(&[
        ("fromCharCode", 1, |call| {
            let mut text = StringBuilder::default();
            for unit in call.arguments {
                let unit = to_uint32(unit)? & 0xFFFF;
                text.push_unit(u16::try_from(unit).unwrap_or_default());
            }
            Ok(text.finish().into())
        }),
        ("fromCodePoint", 1, |call| {
            let mut text = StringBuilder::default();
            for point in call.arguments {
                let number = to_number(point)?;
                if number.fract() != 0.0 || !(0.0..=1_114_111.0).contains(&number) {
                    return Err(error::range_error(&format!(
                        "Invalid code point {}",
                        to_string(point)?
                    )));
                }
                text.push_code_point(crate::number_to_uint32(number));
            }
            Ok(text.finish().into())
        }),
        ("raw", 1, |call| {
            let raw = to_object(&get_v_at(
                &to_object(call.borrowed(0))?.into(),
                site!("raw"),
            )?)?;
            let length = length_of_array_like(&raw)?;
            let mut text = StringBuilder::default();
            for index in 0..length {
                text.push(&to_string(
                    &raw.get(&PropertyKey::from_index(index), &(&raw).into())?,
                )?);
                if index + 1 < length
                    && let Some(substitution) = call.arguments.get(index + 1)
                {
                    text.push(&to_string(substitution)?);
                }
            }
            Ok(text.finish().into())
        }),
    ]);
    prototype.methods(&[
        ("at", 1, |call| {
            let text = this_string(call, "at")?;
            let relative = to_integer_or_infinity(call.borrowed(0))?;
            let length = crate::value::length_to_number(text.len());
            let index = if relative < 0.0 {
                length + relative
            } else {
                relative
            };
            Ok(unit_string(&text, index).into())
        }),
        ("charAt", 1, |call| {
            let text = this_string(call, "charAt")?;
            let position = to_integer_or_infinity(call.borrowed(0))?;
            Ok(unit_string(&text, position)
                .unwrap_or_else(JsString::empty)
                .into())
        }),
        ("charCodeAt", 1, |call| {
            let text = this_string(call, "charCodeAt")?;
            let position = to_integer_or_infinity(call.borrowed(0))?;
            let unit = index_in(&text, position).and_then(|index| text.code_unit_at(index));
            Ok(unit.map_or(f64::NAN, f64::from).into())
        }),
        ("codePointAt", 1, |call| {
            let text = this_string(call, "codePointAt")?;
            let position = to_integer_or_infinity(call.borrowed(0))?;
            let point = index_in(&text, position).and_then(|index| text.code_point_at(index));
            Ok(point.map(|(point, _)| point).into())
        }),
        ("concat", 1, |call| {
            let mut text = this_string(call, "concat")?;
            for argument in call.arguments {
                let argument = to_string(argument)?;
                check_length(text.len() + argument.len())?;
                text = text.concat(&argument);
            }
            Ok(text.into())
        }),
        ("endsWith", 1, |call| {
            let text = this_string(call, "endsWith")?;
            let search = not_a_regexp(call, "endsWith")?;
            let end = relative_end(call.borrowed(1), text.len(), text.len())?;
            Ok(end
                .checked_sub(search.len())
                .is_some_and(|start| text.has_at(&search, start))
                .into())
        }),
        ("includes", 1, |call| {
            let text = this_string(call, "includes")?;
            let search = not_a_regexp(call, "includes")?;
            let start = relative_end(call.borrowed(1), text.len(), 0)?;
            Ok(text.index_of(&search, start).is_some().into())
        }),
        ("indexOf", 1, |call| {
            let text = this_string(call, "indexOf")?;
            let search = to_string(call.borrowed(0))?;
            let start = relative_end(call.borrowed(1), text.len(), 0)?;
            Ok(text
                .index_of(&search, start)
                .map_or(Value::from(-1), Value::from))
        }),
        ("isWellFormed", 0, |call| {
            Ok(this_string(call, "isWellFormed")?.is_well_formed().into())
        }),
        ("lastIndexOf", 1, |call| {
            let text = this_string(call, "lastIndexOf")?;
            let search = to_string(call.borrowed(0))?;
            let position = to_number(call.borrowed(1))?;
            let start = if position.is_nan() {
                text.len()
            } else {
                relative_end(&position.into(), text.len(), 0)?
            };
            Ok(text
                .last_index_of(&search, start)
                .map_or(Value::from(-1), Value::from))
        }),
        ("localeCompare", 1, |call| {
            let text = this_string(call, "localeCompare")?;
            let other = to_string(call.borrowed(0))?;
            #[cfg(feature = "intl")]
            return super::intl::locale_compare(&text, &other, call.borrowed(1), call.borrowed(2));
            #[cfg(not(feature = "intl"))]
            Ok(locale_compare(&text, &other).into())
        }),
        ("match", 1, |call| {
            match_with(call, &Symbol::match_(), "match")
        }),
        ("matchAll", 1, |call| {
            let pattern = call.argument(0);
            if is_regexp(&pattern)? {
                let flags = to_string(&get_v_at(&pattern, site!("flags"))?)?;
                if flags.index_of(&"g".into(), 0).is_none() {
                    return Err(error::type_error(
                        "String.prototype.matchAll called with a non-global RegExp argument",
                    ));
                }
            }
            match_with(call, &Symbol::match_all(), "matchAll")
        }),
        ("normalize", 0, |call| {
            let text = this_string(call, "normalize")?;
            let form = match call.argument(0) {
                Value::Undefined => "NFC".into(),
                form => to_string(&form)?,
            };
            let form = form.to_string();
            map_well_formed(&text, |part| {
                Ok(match form.as_str() {
                    "NFC" => part.nfc().collect(),
                    "NFD" => part.nfd().collect(),
                    "NFKC" => part.nfkc().collect(),
                    "NFKD" => part.nfkd().collect(),
                    _ => {
                        return Err(error::range_error(
                            "The normalization form should be one of NFC, NFD, NFKC, NFKD.",
                        ));
                    }
                })
            })
        }),
        ("padEnd", 1, |call| {
            let text = this_string(call, "padEnd")?;
            let (length, filler) = pad_arguments(call)?;
            Ok(text.pad_end(length, filler.as_ref())?.into())
        }),
        ("padStart", 1, |call| {
            let text = this_string(call, "padStart")?;
            let (length, filler) = pad_arguments(call)?;
            Ok(text.pad_start(length, filler.as_ref())?.into())
        }),
        ("repeat", 1, |call| {
            let text = this_string(call, "repeat")?;
            Ok(text.repeat(to_number(call.borrowed(0))?)?.into())
        }),
        ("replace", 2, |call| replace(call, false)),
        ("replaceAll", 2, |call| replace(call, true)),
        ("search", 1, |call| {
            match_with(call, &Symbol::search(), "search")
        }),
        ("slice", 2, |call| {
            let text = this_string(call, "slice")?;
            let start = relative_index(call.borrowed(0), text.len(), 0)?;
            let end = relative_index(call.borrowed(1), text.len(), text.len())?;
            Ok(text.substring(start, end.max(start)).into())
        }),
        ("split", 2, split),
        ("startsWith", 1, |call| {
            let text = this_string(call, "startsWith")?;
            let search = not_a_regexp(call, "startsWith")?;
            let start = relative_end(call.borrowed(1), text.len(), 0)?;
            Ok(text.has_at(&search, start).into())
        }),
        ("substr", 2, |call| {
            let text = this_string(call, "substr")?;
            let start = relative_index(call.borrowed(0), text.len(), 0)?;
            let length = relative_end(call.borrowed(1), text.len(), text.len())?;
            Ok(text
                .substring(start, (start + length).min(text.len()))
                .into())
        }),
        ("substring", 2, |call| {
            let text = this_string(call, "substring")?;
            let start = relative_end(call.borrowed(0), text.len(), 0)?;
            let end = relative_end(call.borrowed(1), text.len(), text.len())?;
            Ok(text.substring(start.min(end), start.max(end)).into())
        }),
        ("toLocaleLowerCase", 0, |call| {
            #[cfg(feature = "intl")]
            if let Some(change) = super::intl::special_case(call.borrowed(0), false)? {
                return map_well_formed(&this_string(call, "toLocaleLowerCase")?, change);
            }
            Ok(this_string(call, "toLocaleLowerCase")?
                .to_lower_case()
                .into())
        }),
        ("toLocaleUpperCase", 0, |call| {
            #[cfg(feature = "intl")]
            if let Some(change) = super::intl::special_case(call.borrowed(0), true)? {
                return map_well_formed(&this_string(call, "toLocaleUpperCase")?, change);
            }
            Ok(this_string(call, "toLocaleUpperCase")?
                .to_upper_case()
                .into())
        }),
        ("toLowerCase", 0, |call| {
            Ok(this_string(call, "toLowerCase")?.to_lower_case().into())
        }),
        ("toString", 0, this_string_value),
        ("toUpperCase", 0, |call| {
            Ok(this_string(call, "toUpperCase")?.to_upper_case().into())
        }),
        ("toWellFormed", 0, |call| {
            let text = this_string(call, "toWellFormed")?;
            Ok(if text.is_well_formed() {
                text
            } else {
                text.to_string().into()
            }
            .into())
        }),
        ("trim", 0, |call| {
            Ok(trim_string(&this_string(call, "trim")?, true, true).into())
        }),
        ("trimEnd", 0, |call| {
            Ok(trim_string(&this_string(call, "trimEnd")?, false, true).into())
        }),
        ("trimStart", 0, |call| {
            Ok(trim_string(&this_string(call, "trimStart")?, true, false).into())
        }),
        ("valueOf", 0, this_string_value),
    ]);
    for (alias, name) in [
        ("trimLeft", key!("trimStart")),
        ("trimRight", key!("trimEnd")),
    ] {
        let method = prototype
            .get(&name, &prototype.into())
            .expect("just defined");
        prototype.define(alias, method, Attributes::HIDDEN);
    }
    prototype.symbol_method(Symbol::iterator(), 0, |call| {
        let text = this_string(call, "[Symbol.iterator]")?;
        let mut position = 0;
        Ok(iterator::create(iterator::Brand::String, move || {
            Ok(text.code_point_at(position).map(|(_, width)| {
                position += width;
                text.substring(position - width, position).into()
            }))
        }))
    });
}

/// `RequireObjectCoercible` and `ToString` of `this`.
fn this_string(call: &Call<'_>, method: &str) -> Completion<JsString> {
    if call.this.is_nullish() {
        return Err(error::type_error(&format!(
            "String.prototype.{method} called on null or undefined"
        )));
    }
    to_string(call.this)
}

fn this_string_value(call: &Call<'_>) -> Completion {
    match call.this {
        Value::String(_) => Ok(call.this.clone()),
        Value::Object(object) if let Slots::String(text) = object.slots() => {
            Ok(text.clone().into())
        }
        this => Err(super::incompatible_receiver(
            "String.prototype.valueOf",
            this,
        )),
    }
}

fn index_in(text: &JsString, position: f64) -> Option<usize> {
    (position >= 0.0 && position < crate::value::length_to_number(text.len()))
        .then(|| crate::number_to_index(position))
}

fn unit_string(text: &JsString, position: f64) -> Option<JsString> {
    index_in(text, position).map(|index| text.substring(index, index + 1))
}

/// An absolute position argument, clamped to `0..=length`.
fn relative_end(value: &Value, length: usize, default: usize) -> Completion<usize> {
    if value.is_undefined() {
        return Ok(default);
    }
    let position = to_integer_or_infinity(value)?;
    Ok(crate::number_to_index(
        position.clamp(0.0, crate::value::length_to_number(length)),
    ))
}

/// `CreateHTML`, of Annex B.
fn create_html(call: &Call<'_>, method: &str, tag: &str, attribute: &str) -> Completion {
    let text = this_string(call, method)?;
    let mut out = StringBuilder::default();
    out.push_str("<");
    out.push_str(tag);
    if !attribute.is_empty() {
        out.push_str(&format!(" {attribute}=\""));
        for unit in to_string(call.borrowed(0))?.to_units() {
            if unit == u16::from(b'"') {
                out.push_str("&quot;");
            } else {
                out.push_unit(unit);
            }
        }
        out.push_str("\"");
    }
    out.push_str(">");
    out.push(&text);
    out.push_str(&format!("</{tag}>"));
    Ok(out.finish().into())
}

fn set_up_html(prototype: &crate::Object) {
    prototype.methods(&[
        ("anchor", 1, |call| create_html(call, "anchor", "a", "name")),
        ("big", 0, |call| create_html(call, "big", "big", "")),
        ("blink", 0, |call| create_html(call, "blink", "blink", "")),
        ("bold", 0, |call| create_html(call, "bold", "b", "")),
        ("fixed", 0, |call| create_html(call, "fixed", "tt", "")),
        ("fontcolor", 1, |call| {
            create_html(call, "fontcolor", "font", "color")
        }),
        ("fontsize", 1, |call| {
            create_html(call, "fontsize", "font", "size")
        }),
        ("italics", 0, |call| create_html(call, "italics", "i", "")),
        ("link", 1, |call| create_html(call, "link", "a", "href")),
        ("small", 0, |call| create_html(call, "small", "small", "")),
        ("strike", 0, |call| {
            create_html(call, "strike", "strike", "")
        }),
        ("sub", 0, |call| create_html(call, "sub", "sub", "")),
        ("sup", 0, |call| create_html(call, "sup", "sup", "")),
    ]);
}

fn not_a_regexp(call: &Call<'_>, method: &str) -> Completion<JsString> {
    let search = call.argument(0);
    if is_regexp(&search)? {
        return Err(error::type_error(&format!(
            "First argument to String.prototype.{method} must not be a regular expression"
        )));
    }
    to_string(&search)
}

/// The arguments of `padStart` and `padEnd`.
fn pad_arguments(call: &Call<'_>) -> Completion<(f64, Option<JsString>)> {
    let length = to_number(call.borrowed(0))?;
    let filler = match call.borrowed(1) {
        Value::Undefined => None,
        filler => Some(to_string(filler)?),
    };
    Ok((length, filler))
}

/// Applies a change of text to the parts between unpaired surrogates.
fn map_well_formed(text: &JsString, change: impl Fn(&str) -> Completion<String>) -> Completion {
    if let Some(ascii) = text.as_ascii() {
        return Ok(change(ascii)?.into());
    }
    let mut out = StringBuilder::default();
    let mut part = String::new();
    for unit in char::decode_utf16(text.to_units()) {
        match unit {
            Ok(c) => part.push(c),
            Err(surrogate) => {
                out.push_str(&change(&part)?);
                part.clear();
                out.push_unit(surrogate.unpaired_surrogate());
            }
        }
    }
    out.push_str(&change(&part)?);
    Ok(out.finish().into())
}

/// `text.toLowerCase()`.
pub(crate) fn lower_case(text: &JsString) -> JsString {
    match text.units() {
        Units::Latin1(units) => {
            let is_upper = |unit: u8| {
                unit.is_ascii_uppercase() || (0xC0..=0xDE).contains(&unit) && unit != 0xD7
            };
            change_latin1(text, units, is_upper, |unit| unit + 0x20)
        }
        // Whether a sigma is the last letter of its word matters.
        Units::Utf16(units) if units.contains(&0x3A3) => change_case(text, str::to_lowercase),
        Units::Utf16(units) => change_letters(
            units,
            |unit| match unit {
                0x41..=0x5A | 0x410..=0x42F => Some(unit + 0x20),
                0x400..=0x40F => Some(unit + 0x50),
                0..=0x7F | 0x430..=0x45F | 0x3000..=0x9FFF | 0xAC00..=0xD7A3 => Some(unit),
                _ => None,
            },
            |c, out| out.extend(c.to_lowercase()),
        ),
    }
}

/// `text.toUpperCase()`.
pub(crate) fn upper_case(text: &JsString) -> JsString {
    match text.units() {
        // Those of `µ`, `ß` and `ÿ` are two letters or above U+00FF.
        Units::Latin1(units) if units.iter().all(|it| !matches!(it, 0xB5 | 0xDF | 0xFF)) => {
            let is_lower = |unit: u8| unit.is_ascii_lowercase() || unit >= 0xE0 && unit != 0xF7;
            change_latin1(text, units, is_lower, |unit| unit - 0x20)
        }
        Units::Latin1(_) => change_case(text, str::to_uppercase),
        Units::Utf16(units) => change_letters(
            units,
            |unit| match unit {
                0x61..=0x7A | 0x430..=0x44F => Some(unit - 0x20),
                0x450..=0x45F => Some(unit - 0x50),
                0..=0x7F | 0x400..=0x42F | 0x3000..=0x9FFF | 0xAC00..=0xD7A3 => Some(unit),
                _ => None,
            },
            |c, out| out.extend(c.to_uppercase()),
        ),
    }
}

/// `text` with those of its `units` changed that are `other`.
fn change_latin1(
    text: &JsString,
    units: &[u8],
    is_other: impl Fn(u8) -> bool,
    change: impl Fn(u8) -> u8,
) -> JsString {
    if units.iter().any(|unit| is_other(*unit)) {
        JsString::from_changed(
            units,
            |unit| if is_other(unit) { change(unit) } else { unit },
        )
    } else {
        text.clone()
    }
}

/// The string of letters that `change` changes, or knows not to change, and of what `rest` makes
/// of the others.
fn change_letters(
    units: &[u16],
    change: impl Fn(u16) -> Option<u16>,
    rest: impl Fn(char, &mut String),
) -> JsString {
    let mut out: Vec<u16> = Vec::with_capacity(units.len());
    let mut changed = String::new();
    let mut index = 0;
    while let Some(unit) = units.get(index) {
        index += 1;
        if let Some(unit) = change(*unit) {
            out.push(unit);
            continue;
        }
        let end = units.len().min(index + 1);
        match char::decode_utf16(units[index - 1..end].iter().copied()).next() {
            Some(Ok(c)) => {
                index += c.len_utf16() - 1;
                changed.clear();
                rest(c, &mut changed);
                out.extend(changed.encode_utf16());
            }
            _ => out.push(*unit),
        }
    }
    JsString::from_utf16(&out)
}

/// A string with its letters changed.
fn change_case(text: &JsString, change: impl Fn(&str) -> String) -> JsString {
    match map_well_formed(text, |part| Ok(change(part))) {
        Ok(Value::String(text)) => text,
        _ => unreachable!("changing letters doesn't throw"),
    }
}

/// `a.localeCompare(b)`.
pub(crate) fn compare_in_locale(a: &JsString, b: &JsString) -> Completion<f64> {
    #[cfg(feature = "intl")]
    return to_number(&super::intl::locale_compare(
        a,
        b,
        &Value::Undefined,
        &Value::Undefined,
    )?);
    #[cfg(not(feature = "intl"))]
    Ok(locale_compare(a, b).into())
}

/// Compares roughly as the root locale's collation does: letters by base letter, then by
/// accents, then lower case first; punctuation before digits before letters. Only for programs
/// without the `intl` feature.
#[cfg(not(feature = "intl"))]
fn locale_compare(a: &JsString, b: &JsString) -> i32 {
    fn base(c: char) -> (u8, char) {
        let rank = if c.is_whitespace() {
            0
        } else if c.is_alphabetic() {
            3
        } else if c.is_numeric() {
            2
        } else {
            1
        };
        (rank, c.to_lowercase().next().unwrap_or(c))
    }
    if let (Some(a), Some(b)) = (a.as_ascii(), b.as_ascii()) {
        return compare_ascii(a.as_bytes(), b.as_bytes()) as i32;
    }
    let decompose = |text: &JsString| -> Vec<char> { text.to_string().nfd().collect() };
    let (a, b) = (decompose(a), decompose(b));
    let is_mark = |c: &&char| ('\u{300}'..='\u{36F}').contains(*c);
    let letters = |text: &[char]| -> Vec<(u8, char)> {
        text.iter()
            .filter(|c| !is_mark(c))
            .map(|&c| base(c))
            .collect()
    };
    let marks = |text: &[char]| -> Vec<char> { text.iter().filter(is_mark).copied().collect() };
    let cases = |text: &[char]| -> Vec<bool> { text.iter().map(|c| c.is_uppercase()).collect() };
    letters(&a)
        .cmp(&letters(&b))
        .then_with(|| marks(&a).cmp(&marks(&b)))
        .then_with(|| cases(&a).cmp(&cases(&b))) as i32
}

/// [`locale_compare`] of ASCII strings, which have no accents.
#[cfg(not(feature = "intl"))]
fn compare_ascii(a: &[u8], b: &[u8]) -> std::cmp::Ordering {
    /// How each character's base letter sorts: white space, punctuation, digits, letters.
    const BASES: [u8; 128] = {
        let mut bases = [0; 128];
        let mut next = 0;
        let mut rank = 0;
        while rank < 4 {
            let mut c = 0;
            while c < 128 {
                let of = match c {
                    b'\t'..=b'\r' | b' ' => 0,
                    b'0'..=b'9' => 2,
                    b'a'..=b'z' => 3,
                    b'A'..=b'Z' => 4,
                    _ => 1,
                };
                if of == rank {
                    bases[c as usize] = next;
                    next += 1;
                }
                c += 1;
            }
            rank += 1;
        }
        let mut c = b'A';
        while c <= b'Z' {
            bases[c as usize] = bases[c.to_ascii_lowercase() as usize];
            c += 1;
        }
        bases
    };
    let base = |c: &u8| BASES[usize::from(c & 127)];
    let letters = a.iter().map(base).cmp(b.iter().map(base));
    letters.then_with(|| {
        // They have the same letters, so as many characters.
        let differs = a.iter().zip(b).find(|(a, b)| a != b);
        differs.map_or(std::cmp::Ordering::Equal, |(a, b)| {
            a.is_ascii_uppercase().cmp(&b.is_ascii_uppercase())
        })
    })
}

/// `match`, `matchAll` and `search`: the pattern's own method, or a new `RegExp`'s.
fn match_with(call: &Call<'_>, symbol: &Symbol, method: &str) -> Completion {
    if call.this.is_nullish() {
        this_string(call, method)?;
    }
    let pattern = call.argument(0);
    if matches!(pattern, Value::Object(_)) {
        let matcher = get_method(&pattern, &symbol.clone().into())?;
        if !matcher.is_undefined() {
            return self::call(&matcher, &pattern, std::slice::from_ref(call.this));
        }
    }
    let text = to_string(call.this)?;
    let flags = if *symbol == Symbol::match_all() {
        "g"
    } else {
        ""
    };
    let constructor = crate::get_global(&key!("RegExp"))?;
    let regexp = crate::evaluate_new(&constructor, &[pattern, flags.into()], "RegExp")?;
    crate::invoke(&regexp, &symbol.clone().into(), &[text.into()])
}

fn replace(call: &Call<'_>, all: bool) -> Completion {
    let name = if all { "replaceAll" } else { "replace" };
    if call.this.is_nullish() {
        this_string(call, name)?;
    }
    let search = call.argument(0);
    let replacement = call.argument(1);
    if matches!(search, Value::Object(_)) {
        if all && is_regexp(&search)? {
            let flags = to_string(&get_v_at(&search, site!("flags"))?)?;
            if flags.index_of(&"g".into(), 0).is_none() {
                return Err(error::type_error(
                    "String.prototype.replaceAll called with a non-global RegExp argument",
                ));
            }
        }
        let replacer = get_method_at(&search, symbol_site!(replace))?;
        if !replacer.is_undefined() {
            return self::call(&replacer, &search, &[call.this.clone(), replacement]);
        }
    }
    let text = to_string(call.this)?;
    let search = to_string(&search)?;
    let functional = replacement.as_callable().is_some();
    let template = if functional {
        JsString::empty()
    } else {
        to_string(&replacement)?
    };
    let mut positions = Vec::new();
    let mut from = 0;
    while let Some(position) = text.index_of(&search, from) {
        positions.push(position);
        if !all {
            break;
        }
        from = position + search.len().max(1);
    }
    if positions.is_empty() {
        return Ok(text.into());
    }
    let mut out = StringBuilder::default();
    let mut end = 0;
    for position in positions {
        out.push(&text.substring(end, position));
        if functional {
            let arguments = [search.clone().into(), position.into(), text.clone().into()];
            out.push(&to_string(&self::call(
                &replacement,
                &Value::Undefined,
                &arguments,
            )?)?);
        } else {
            get_substitution(
                &mut out,
                &Substitution {
                    matched: &search,
                    text: &text,
                    position,
                    captures: &[],
                    groups: &Value::Undefined,
                },
                &template,
            )?;
        }
        end = position + search.len();
        check_length(out.len())?;
    }
    out.push(&text.substring(end, text.len()));
    check_length(out.len())?;
    Ok(out.finish().into())
}

/// What `$` patterns in a replacement refer to.
pub(crate) struct Substitution<'a> {
    pub(crate) matched: &'a JsString,
    pub(crate) text: &'a JsString,
    pub(crate) position: usize,
    pub(crate) captures: &'a [Value],
    pub(crate) groups: &'a Value,
}

/// `GetSubstitution`, appended to `out`.
pub(crate) fn get_substitution(
    out: &mut StringBuilder,
    of: &Substitution<'_>,
    template: &JsString,
) -> Completion<()> {
    let unit = |index: usize| template.code_unit_at(index);
    let digit = |index: usize| {
        unit(index)
            .filter(|unit| (0x30..0x3A).contains(unit))
            .map(|unit| usize::from(unit - 0x30))
    };
    let mut index = 0;
    while let Some(current) = unit(index) {
        index += 1;
        if current != u16::from(b'$') {
            out.push_unit(current);
            continue;
        }
        check_length(out.len())?;
        let next = unit(index).and_then(|unit| u8::try_from(unit).ok());
        match next {
            Some(b'$') => out.push_str("$"),
            Some(b'&') => out.push(of.matched),
            Some(b'`') => out.push(&of.text.substring(0, of.position)),
            Some(b'\'') => {
                let end = (of.position + of.matched.len()).min(of.text.len());
                out.push(&of.text.substring(end, of.text.len()));
            }
            Some(b'0'..=b'9') => {
                let first = digit(index).unwrap_or(0);
                let two = digit(index + 1).map(|second| first * 10 + second);
                let count = of.captures.len();
                let (number, width) = match two {
                    Some(number) if (1..=count).contains(&number) => (number, 2),
                    _ if (1..=count).contains(&first) => (first, 1),
                    _ => {
                        out.push_str("$");
                        continue;
                    }
                };
                let capture = &of.captures[number - 1];
                if !capture.is_undefined() {
                    out.push(&to_string(capture)?);
                }
                index += width;
                continue;
            }
            Some(b'<') if !of.groups.is_undefined() => {
                let Some(end) = template.index_of(&">".into(), index + 1) else {
                    out.push_str("$");
                    continue;
                };
                let name = template.substring(index + 1, end);
                let capture = get_v(of.groups, &(&name).into())?;
                if !capture.is_undefined() {
                    out.push(&to_string(&capture)?);
                }
                index = end + 1;
                continue;
            }
            _ => {
                out.push_str("$");
                continue;
            }
        }
        index += 1;
    }
    Ok(())
}

fn split(call: &Call<'_>) -> Completion {
    if call.this.is_nullish() {
        this_string(call, "split")?;
    }
    let (separator, limit) = (call.argument(0), call.argument(1));
    if matches!(separator, Value::Object(_)) {
        let splitter = get_method_at(&separator, symbol_site!(split))?;
        if !splitter.is_undefined() {
            return self::call(&splitter, &separator, &[call.this.clone(), limit]);
        }
    }
    let text = to_string(call.this)?;
    let limit = if limit.is_undefined() {
        u32::MAX
    } else {
        to_uint32(&limit)?
    } as usize;
    let separator_text = to_string(&separator)?;
    let mut parts: Vec<Value> = Vec::new();
    if limit == 0 {
        return Ok(create_array_from_list(parts).into());
    }
    if separator.is_undefined() {
        return Ok(create_array_from_list([text.into()]).into());
    }
    if separator_text.is_empty() {
        let count = text.len().min(limit);
        let units = (0..count).map(|index| text.substring(index, index + 1).into());
        return Ok(create_array_from_list(units).into());
    }
    let mut start = 0;
    while let Some(position) = text.index_of(&separator_text, start) {
        parts.push(text.substring(start, position).into());
        if parts.len() == limit {
            return Ok(create_array_from_list(parts).into());
        }
        start = position + separator_text.len();
    }
    parts.push(text.substring(start, text.len()).into());
    Ok(create_array_from_list(parts).into())
}

#[cfg(test)]
mod tests {
    use super::{change_case, lower_case, upper_case};
    use crate::JsString;

    #[test]
    fn letters_change_as_those_of_rust_do() {
        let check = |text: &JsString| {
            assert_eq!(
                lower_case(text),
                change_case(text, str::to_lowercase),
                "{text}"
            );
            assert_eq!(
                upper_case(text),
                change_case(text, str::to_uppercase),
                "{text}"
            );
        };
        for unit in 0..=u16::MAX {
            check(&JsString::from_utf16(&[unit]));
        }
        let rest: String = ('\u{10000}'..='\u{1FFFF}').collect();
        for text in ["", "aBc \u{e9}\u{c9}", "ΑΣ ΣΑ", "\u{416}ß\u{130}i", &rest] {
            check(&text.into());
        }
        check(&JsString::from_utf16(&[
            0x61, 0xD800, 0x416, 0xDC00, 0xD83D,
        ]));
    }
}
