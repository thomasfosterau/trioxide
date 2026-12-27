//! What the reporters share.

use trioxide_ecma::{self as js, Completion, Value};

use super::text_of;
use crate::{
    access::get,
    common::{get, object, process},
    util::colors::has_colors,
};

pub(super) const FAILED: &str = "\u{2716} ";
pub(super) const DIAGNOSTIC: &str = "\u{2139} ";
pub(super) const ARROW: &str = "\u{25B6} ";
const PASSED: &str = "\u{2714} ";
const MINUS: &str = "\u{FE63} ";

/// The codes that switch colours, which are empty where there is none.
#[derive(Clone, Copy, Default)]
pub(super) struct Colors {
    pub(super) blue: &'static str,
    pub(super) gray: &'static str,
    pub(super) green: &'static str,
    pub(super) red: &'static str,
    pub(super) white: &'static str,
    pub(super) yellow: &'static str,
    pub(super) reset: &'static str,
}

impl Colors {
    pub(super) fn get() -> Completion<Self> {
        thread_local! {
            static COLORS: std::cell::OnceCell<Colors> = const { std::cell::OnceCell::new() };
        }
        if let Some(colors) = COLORS.with(|own| own.get().copied()) {
            return Ok(colors);
        }
        let colors = if has_colors(&get!(&process()?, "stderr"))? {
            Self {
                blue: "\x1b[34m",
                gray: "\x1b[90m",
                green: "\x1b[32m",
                red: "\x1b[31m",
                white: "\x1b[39m",
                yellow: "\x1b[33m",
                reset: "\x1b[0m",
            }
        } else {
            Self::default()
        };
        Ok(COLORS.with(|own| *own.get_or_init(|| colors)))
    }

    /// The colour of an event or of the level of a diagnostic.
    pub(super) fn of(&self, kind: &str) -> Option<&'static str> {
        Some(match kind {
            "test:fail" | "error" => self.red,
            "test:pass" => self.green,
            "test:diagnostic" | "info" => self.blue,
            "warn" => self.yellow,
            _ => return None,
        })
    }
}

fn format_error(error: &Value, indentation: &str) -> Completion<String> {
    if !js::to_boolean(error) {
        return Ok(String::new());
    }
    let is_failure = js::is_text(&get!(error, "code"), "ERR_TEST_FAILURE");
    let shown = if is_failure {
        get!(error, "cause")
    } else {
        error.clone()
    };
    let options = object([
        ("colors", has_colors(&get!(&process()?, "stdout"))?.into()),
        ("breakLength", f64::INFINITY.into()),
    ]);
    let text = js::inspect_with_options(&shown, &options.into())?;
    let start = format!("\n{indentation}  ");
    let text = text.replace("\r\n", "\n").replace('\n', &start);
    Ok(format!("{start}{text}\n"))
}

/// A property of something that may be missing.
pub(super) fn get_if_any(value: &Value, name: &str) -> Completion {
    if value.is_nullish() {
        return Ok(Value::Undefined);
    }
    get(value, name)
}

/// What surrounds a test in the report.
#[derive(Default)]
pub(super) struct Place {
    pub(super) prefix: String,
    pub(super) indentation: String,
    pub(super) has_children: bool,
    pub(super) hides_error: bool,
}

/// The line of a test that ended, and its error.
pub(super) fn format_test(kind: &str, data: &Value, place: &Place) -> Completion<String> {
    let colors = Colors::get()?;
    let (gray, white) = (colors.gray, colors.white);
    let (skip, todo) = (get!(data, "skip"), get!(data, "todo"));
    let details = get!(data, "details");
    let mut color = colors.of(kind).unwrap_or(white);
    let mut symbol = match kind {
        "test:fail" => FAILED,
        "test:pass" => PASSED,
        "test:diagnostic" => DIAGNOSTIC,
        _ => " ",
    };
    let mut title = js::to_string(&get!(data, "name"))?.to_string();
    let duration = get_if_any(&details, "duration_ms")?;
    if js::to_boolean(&duration) {
        let duration = text_of(&duration)?;
        title = format!("{title} {gray}({duration}ms){white}");
    }
    let reason = [(&skip, "SKIP"), (&todo, "TODO")];
    if let Some((reason, otherwise)) = reason.into_iter().find(|(it, _)| !it.is_undefined()) {
        let reason = match reason {
            Value::String(reason) if !reason.is_empty() => reason.to_string(),
            _ => otherwise.to_owned(),
        };
        title = format!("{title} # {reason}");
    }
    let Place {
        prefix,
        indentation,
        ..
    } = place;
    let own_error = get_if_any(&details, "error")?;
    let mut error = String::new();
    if !place.hides_error {
        error = format_error(&own_error, indentation)?;
    }
    if place.has_children && !error.is_empty() {
        let kind = get_if_any(&own_error, "failureType")?;
        error = if js::is_text(&kind, "subtestsFailed") {
            String::new()
        } else {
            format!("\n{error}")
        };
    }
    if !skip.is_undefined() {
        color = gray;
        symbol = MINUS;
    }
    Ok(format!(
        "{prefix}{indentation}{color}{symbol}{title}{white}{error}"
    ))
}
