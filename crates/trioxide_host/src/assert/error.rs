//! `AssertionError` of `node:assert`, and how it describes what differs.

use std::{cell::Cell, fmt::Write as _};

use trioxide_ecma::{self as js, Attributes, Call, Completion, JsString, Object, Value};

use crate::{
    common::{get, is_instance, is_object, object, process},
    errors,
    util::{
        colors::has_colors,
        diff::{Edit, shortest_edit},
    },
};

const DESCRIPTIONS: &[(&str, &str)] = &[
    (
        "deepStrictEqual",
        "Expected values to be strictly deep-equal:",
    ),
    (
        "partialDeepStrictEqual",
        "Expected values to be partially and strictly deep-equal:",
    ),
    ("strictEqual", "Expected values to be strictly equal:"),
    (
        "strictEqualObject",
        "Expected \"actual\" to be reference-equal to \"expected\":",
    ),
    ("deepEqual", "Expected values to be loosely deep-equal:"),
    (
        "notDeepStrictEqual",
        "Expected \"actual\" not to be strictly deep-equal to:",
    ),
    (
        "notStrictEqual",
        "Expected \"actual\" to be strictly unequal to:",
    ),
    (
        "notStrictEqualObject",
        "Expected \"actual\" not to be reference-equal to \"expected\":",
    ),
    (
        "notDeepEqual",
        "Expected \"actual\" not to be loosely deep-equal to:",
    ),
    (
        "notIdentical",
        "Values have same structure but are not reference-equal:",
    ),
    (
        "notDeepEqualUnequal",
        "Expected values not to be loosely deep-equal:",
    ),
];

/// The operators whose error shows what differs even with a message of the program's.
const SHOWS_DIFFERENCE: &[&str] = &["deepStrictEqual", "strictEqual", "partialDeepStrictEqual"];

/// How many equal lines in a row are shown.
const SHOWN_LINES: usize = 5;

/// How many lines of two values that look the same are shown.
const MOST_LINES: usize = 50;

thread_local! {
    /// Whether messages are in colour, as the last error without a message of its own found.
    static IS_COLORED: Cell<bool> = const { Cell::new(false) };
}

fn description(name: &str) -> &'static str {
    let found = DESCRIPTIONS.iter().find(|(own, _)| *own == name);
    found.map_or("undefined", |(_, text)| text)
}

/// The codes that messages use, which are empty without colours.
struct Palette {
    blue: &'static str,
    gray: &'static str,
    green: &'static str,
    red: &'static str,
    white: &'static str,
}

impl Palette {
    fn now() -> Self {
        if IS_COLORED.get() {
            return Self {
                blue: "\x1b[34m",
                gray: "\x1b[90m",
                green: "\x1b[32m",
                red: "\x1b[31m",
                white: "\x1b[39m",
            };
        }
        Self {
            blue: "",
            gray: "",
            green: "",
            red: "",
            white: "",
        }
    }
}

/// What an error is about.
struct Failure {
    actual: Value,
    expected: Value,
    message: Value,
    operator: String,
    /// Whether nothing is left out.
    is_full: bool,
}

fn show(value: &Value) -> Completion<String> {
    let options = object([
        ("compact", false.into()),
        ("customInspect", false.into()),
        ("depth", 1000.into()),
        ("maxArrayLength", f64::INFINITY.into()),
        ("sorted", true.into()),
        ("getters", true.into()),
    ]);
    js::inspect_with_options(value, &options.into())
}

/// The length as JavaScript counts it.
fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The first code units of a text.
fn start(text: &str, units: usize) -> String {
    let kept: Vec<u16> = text.encode_utf16().take(units).collect();
    String::from_utf16_lossy(&kept)
}

fn shorten(text: String, most: usize, is_full: bool) -> String {
    if length(&text) > most && !is_full {
        return format!("{}...", start(&text, most - 3));
    }
    text
}

/// How many columns `process.stderr` has.
fn width() -> Completion<f64> {
    let stream = get(&process()?, "stderr")?;
    if js::to_boolean(&get(&stream, "isTTY")?) {
        return js::to_number(&get(&stream, "columns")?);
    }
    Ok(80.0)
}

/// The two values above each other, with a mark where strings start to differ.
fn stacked(actual: &str, expected: &str) -> Completion<String> {
    let Palette {
        green, red, white, ..
    } = Palette::now();
    let mut text = format!("\n{green}+{white} {actual}\n{red}- {white}{expected}");
    let total = u32::try_from(length(actual) + length(expected)).unwrap_or(u32::MAX);
    if f64::from(total) <= width()? {
        let mut other = expected.encode_utf16();
        let differs = |unit| other.next() != Some(unit);
        if let Some(index @ 3..) = actual.encode_utf16().position(differs) {
            let _ = write!(text, "\n{}^", " ".repeat(index + 2));
        }
    }
    Ok(text)
}

/// The header, if it isn't the usual one, and the text for two values that take a line each.
fn describe_lines(failure: &Failure, shown: [&str; 2]) -> Completion<(Option<String>, String)> {
    let [actual, expected] = shown;
    let strings = [&failure.actual, &failure.expected].map(|it| matches!(it, Value::String(_)));
    let quotes = 2 * strings.iter().filter(|it| **it).count();
    let are_zeros = [&failure.actual, &failure.expected]
        .iter()
        .all(|it| matches!(it, Value::Number(number) if number.get() == 0.0));
    if length(actual) + length(expected) <= 12 + quotes && !are_zeros {
        return Ok((Some(String::new()), format!("{actual} !== {expected}")));
    }
    let Palette {
        green, red, white, ..
    } = Palette::now();
    if strings == [true, true] && !green.is_empty() {
        let units = |text: &str| -> Vec<JsString> {
            text.encode_utf16().map(JsString::from_unit).collect()
        };
        let mut shown = vec![u16::from(b'\n')];
        for (edit, item) in shortest_edit(&units(actual), &units(expected), false) {
            let color = match edit {
                Edit::Insert => green,
                Edit::Delete => red,
                Edit::Keep => white,
            };
            shown.extend(color.encode_utf16());
            shown.extend(item.to_units());
            shown.extend(white.encode_utf16());
        }
        let header = format!("{green}actual{white} {red}expected{white}");
        return Ok((Some(header), String::from_utf16_lossy(&shown)));
    }
    Ok((None, stacked(actual, expected)?))
}

/// The lines of a difference, and whether some are left out.
fn describe_steps(steps: &[(Edit, JsString)], operator: &str) -> (String, bool) {
    let Palette {
        blue,
        gray,
        green,
        red,
        white,
    } = Palette::now();
    let plain = |line: &&JsString| format!("{white}  {line}");
    let mut lines: Vec<String> = Vec::new();
    let mut is_cut = false;
    let mut kept: Vec<&JsString> = Vec::new();
    for (edit, line) in steps {
        if *edit == Edit::Keep {
            kept.push(line);
            continue;
        }
        let (shown, mut rest) = kept.split_at(kept.len().min(SHOWN_LINES));
        lines.extend(shown.iter().map(plain));
        if rest.len() > 2 {
            is_cut = true;
            lines.push(format!("{blue}...{white}"));
            rest = &rest[rest.len() - 1..];
        }
        lines.extend(rest.iter().map(plain));
        kept.clear();
        lines.push(if *edit == Edit::Delete {
            format!("{red}-{white} {line}")
        } else if operator == "partialDeepStrictEqual" {
            // What only `actual` has is fine if it may have more.
            let mark = if gray.is_empty() { "+" } else { " " };
            format!("{gray}{mark} {line}{white}")
        } else {
            format!("{green}+{white} {line}")
        });
    }
    // Nothing follows the last lines, so what is left out of them isn't said.
    lines.extend(kept.iter().take(SHOWN_LINES).map(plain));
    (format!("\n{}", lines.join("\n").trim_end()), is_cut)
}

/// The message of an operator that shows what differs.
fn describe_difference(failure: &Failure) -> Completion<String> {
    let Palette {
        gray,
        green,
        red,
        white,
        ..
    } = Palette::now();
    let shown = [show(&failure.actual)?, show(&failure.expected)?];
    let [actual_lines, expected_lines] = shown
        .each_ref()
        .map(|text| -> Vec<JsString> { text.split('\n').map(JsString::from).collect() });
    let mut header = format!("{green}+ actual{white} {red}- expected{white}");
    let values = [&failure.actual, &failure.expected];
    let are_objects = values.iter().all(|it| is_object(it));
    let are_functions = values.iter().all(|it| it.as_callable().is_some());
    let mut operator = failure.operator.as_str();
    if operator == "strictEqual" && (are_objects || are_functions) {
        operator = "strictEqualObject";
    }
    let (text, is_cut);
    if actual_lines.len() == 1 && expected_lines.len() == 1 && !are_objects {
        let (own, described) = describe_lines(failure, [&shown[0], &shown[1]])?;
        header = own.unwrap_or(header);
        (text, is_cut) = (described, false);
    } else if shown[0] == shown[1] {
        operator = "notIdentical";
        header.clear();
        is_cut = actual_lines.len() > MOST_LINES && !failure.is_full;
        text = if is_cut {
            let lines: Vec<&str> = shown[0].split('\n').take(MOST_LINES).collect();
            format!("{}\n...}}", lines.join("\n"))
        } else {
            shown[0].clone()
        };
    } else {
        let steps = shortest_edit(&actual_lines, &expected_lines, is_object(&failure.actual));
        (text, is_cut) = describe_steps(&steps, operator);
        if operator == "partialDeepStrictEqual" {
            let mark = if gray.is_empty() { "+ " } else { "" };
            header = format!("{gray}{mark}actual{white} {red}- expected{white}");
        }
    }
    let title = if js::to_boolean(&failure.message) {
        js::to_string(&failure.message)?.to_string()
    } else {
        description(operator).to_owned()
    };
    let cut = if is_cut { "\n... Skipped lines" } else { "" };
    Ok(format!("{title}\n{header}{cut}\n{text}\n"))
}

/// The message of an operator that fails because the values are equal.
fn describe_equal(failure: &Failure) -> Completion<String> {
    let title = if failure.operator == "notStrictEqual" && failure.actual.as_object().is_some() {
        description("notStrictEqualObject")
    } else {
        description(&failure.operator)
    };
    let shown = show(&failure.actual)?;
    let mut lines: Vec<&str> = shown.split('\n').collect();
    let Palette { blue, white, .. } = Palette::now();
    let more = format!("{blue}...{white}");
    if lines.len() > MOST_LINES && !failure.is_full {
        lines.truncate(46);
        lines.push(&more);
    }
    if lines.len() > 1 {
        return Ok(format!("{title}\n\n{}\n", lines.join("\n")));
    }
    let space = if length(&shown) > 5 { "\n\n" } else { " " };
    Ok(format!("{title}{space}{shown}"))
}

fn describe(failure: &Failure) -> Completion<String> {
    let [one, other] = [show(&failure.actual)?, show(&failure.expected)?];
    let (operator, is_full) = (failure.operator.as_str(), failure.is_full);
    if operator == "notDeepEqual" && one == other {
        let text = format!("{}\n\n{one}", description(operator));
        return Ok(shorten(text, 1024, is_full));
    }
    let [one, other] = [one, other].map(|text| shorten(text, 512, is_full));
    Ok(match operator {
        "deepEqual" => format!(
            "{}\n\n{one}\n\nshould loosely deep-equal\n\n{other}",
            description(operator)
        ),
        "notDeepEqual" => format!(
            "{}\n\n{one}\n\nshould not loosely deep-equal\n\n{other}",
            description("notDeepEqualUnequal")
        ),
        _ => format!("{one} {operator} {other}"),
    })
}

fn message_of(failure: &Failure) -> Completion {
    let operator = failure.operator.as_str();
    if SHOWS_DIFFERENCE.contains(&operator) {
        return Ok(describe_difference(failure)?.into());
    }
    if !failure.message.is_nullish() {
        return Ok(js::to_string(&failure.message)?.into());
    }
    if matches!(operator, "notDeepStrictEqual" | "notStrictEqual") {
        return Ok(describe_equal(failure)?.into());
    }
    Ok(describe(failure)?.into())
}

/// An error as it is now, whatever happens to it later.
fn copy_error(source: &Value) -> Completion {
    let Value::Object(error) = source else {
        return Ok(source.clone());
    };
    let copy = Object::create(error.get_prototype_of()?);
    js::copy_data_properties(&copy, source, &[])?;
    copy.define_value("message", get(source, "message")?, Attributes::NONE);
    if js::object_has_own(source, &Value::from("cause"))? {
        let mut cause = get(source, "cause")?;
        if is_instance(&cause, "Error")? {
            cause = copy_error(&cause)?;
        }
        copy.define_value("cause", cause, Attributes::NONE);
    }
    Ok(copy.into())
}

/// Long strings are cut when an error is shown.
fn cut(value: Value) -> Value {
    let Value::String(text) = &value else {
        return value;
    };
    let units = text.to_units();
    let mut ends = units.iter().enumerate().filter(|(_, it)| **it == 0x0a);
    let rest = if let Some((end, _)) = ends.nth(9) {
        [&units[..end], &[0x0a]].concat()
    } else if units.len() > 512 {
        // Node leaves out the start.
        units[512..].to_vec()
    } else {
        return value;
    };
    let dots = [u16::from(b'.'); 3];
    JsString::from_utf16(&[rest, dots.to_vec()].concat()).into()
}

/// `new AssertionError(options)`.
fn construct(call: &Call<'_>) -> Completion {
    if call.new_target.is_none() {
        return Err(js::type_error(
            "Class constructor AssertionError cannot be invoked without 'new'",
        ));
    }
    let options = call.borrowed(0);
    errors::check_object(options, "options")?;
    let part = |name| get(options, name);
    let (message, operator, details) = (part("message")?, part("operator")?, part("details")?);
    let diff = match part("diff")? {
        Value::Undefined => "simple".into(),
        diff => diff,
    };
    let (mut actual, mut expected) = (part("actual")?, part("expected")?);
    if message.is_nullish() {
        IS_COLORED.set(has_colors(&get(&process()?, "stderr")?)?);
        if is_instance(&actual, "Error")? && is_instance(&expected, "Error")? {
            (actual, expected) = (copy_error(&actual)?, copy_error(&expected)?);
        }
    }
    let failure = Failure {
        actual,
        expected,
        operator: js::to_string(&operator)?.to_string(),
        is_full: js::is_strictly_equal(&diff, &Value::from("full")),
        message,
    };
    let error = errors::construct_error(call, &[message_of(&failure)?])?;
    let is_generated = !js::to_boolean(&failure.message);
    error.define_value("generatedMessage", is_generated, Attributes::ALL);
    error.define_value("name", "AssertionError", Attributes::HIDDEN);
    let text = js::to_string(&get(&(&error).into(), "message")?)?;
    // Where it's from, after the name and the message.
    let own_stack = js::to_string(&get(&(&error).into(), "stack")?)?.to_string();
    let place = own_stack
        .find("\n    at ")
        .map_or("", |at| &own_stack[at..]);
    let stack = format!("AssertionError [ERR_ASSERTION]: {text}{place}");
    error.define_value("stack", stack, Attributes::HIDDEN);
    error.define_value("code", "ERR_ASSERTION", Attributes::ALL);
    let has_details = js::to_boolean(&details);
    let values = [
        ("actual", failure.actual),
        ("expected", failure.expected),
        ("operator", operator),
    ];
    for (name, value) in values {
        let value = if has_details { Value::Undefined } else { value };
        error.define_value(name, value, Attributes::ALL);
    }
    if has_details {
        for (index, detail) in js::create_list_from_array_like(&details)?
            .iter()
            .enumerate()
        {
            for (name, key) in [
                ("message", "message"),
                ("actual", "actual"),
                ("expected", "expected"),
                ("operator", "operator"),
                ("stack trace", "stack"),
            ] {
                let value = get(detail, key)?;
                error.define_value(format!("{name} {index}").as_str(), value, Attributes::ALL);
            }
        }
    }
    error.define_value("diff", diff, Attributes::ALL);
    Ok(error.into())
}

fn to_text(call: &Call<'_>) -> Completion {
    let part = |name| js::to_string(&get(call.this, name)?);
    Ok(format!(
        "{} [{}]: {}",
        part("name")?,
        part("code")?,
        part("message")?
    )
    .into())
}

fn inspect(call: &Call<'_>) -> Completion {
    let this = call.this;
    let (actual, expected) = (get(this, "actual")?, get(this, "expected")?);
    let set = |name: &str, value| js::put_value(this, &name.into(), value);
    set("actual", cut(actual.clone()))?;
    set("expected", cut(expected.clone()))?;
    let options = Object::new();
    js::copy_data_properties(&options, call.borrowed(1), &[])?;
    options.define_value("customInspect", false, Attributes::ALL);
    options.define_value("depth", 0, Attributes::ALL);
    let shown = js::inspect_with_options(this, &options.into())?;
    set("actual", actual)?;
    set("expected", expected)?;
    Ok(shown.into())
}

/// The class.
pub(crate) fn class() -> Completion<Object> {
    Ok(crate::exports!({
        let parent = js::host_global_at(js::site!("Error"))?;
        let (class, prototype) =
            js::native_class("AssertionError", 1, parent.as_object(), construct)?;
        prototype.define_methods(&[("toString", 0, to_text)]);
        let custom = js::shared_symbol("nodejs.util.inspect.custom");
        prototype.define_symbol_method(custom, 2, inspect);
        class
    }))
}
