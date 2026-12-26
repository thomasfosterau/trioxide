//! `toLocaleUpperCase` and `toLocaleLowerCase` (ECMA-402 §20.1).

use icu_casemap::CaseMapper;

use super::{canonicalize_locale_list, default_locale};
use crate::{Completion, Value};

/// How to change a text's case in the first of `locales`, if its language has rules of its own.
pub(in crate::builtins) fn special_case(
    locales: &Value,
    is_upper: bool,
) -> Completion<Option<impl Fn(&str) -> Completion<String>>> {
    let requested = canonicalize_locale_list(locales)?;
    let locale = requested
        .into_iter()
        .next()
        .unwrap_or_else(|| default_locale().into());
    if !matches!(locale.id.language.as_str(), "az" | "el" | "lt" | "tr") {
        return Ok(None);
    }
    Ok(Some(move |text: &str| {
        let mapper = CaseMapper::new();
        Ok(if is_upper {
            mapper.uppercase_to_string(text, &locale.id)
        } else {
            mapper.lowercase_to_string(text, &locale.id)
        }
        .into_owned())
    }))
}
