//! The reporter for the Test Anything Protocol.

use std::fmt::Write as _;

use trioxide_ecma::{self as js, Call, Completion, Value};

use super::{Events, format::get_if_any, nesting_of, text_of};
use crate::{
    access::get,
    common::{call_built_in, get, object},
    test_runner::failure::FROM_PROGRAM,
    util::types,
};

fn indent(nesting: usize) -> String {
    "    ".repeat(nesting)
}

fn show(value: &Value) -> Completion<String> {
    let options = object([
        ("colors", false.into()),
        ("breakLength", f64::INFINITY.into()),
    ]);
    js::inspect_with_options(value, &options.into())
}

fn escape(text: &str) -> String {
    // Node escapes the backslashes of the others too.
    let escapes = [
        ("\u{8}", "\\b"),
        ("\u{c}", "\\f"),
        ("\t", "\\t"),
        ("\n", "\\n"),
        ("\r", "\\r"),
        ("\u{b}", "\\v"),
        ("\\", "\\\\"),
        ("#", "\\#"),
    ];
    let mut text = text.to_owned();
    for (from, to) in escapes {
        text = text.replace(from, to);
    }
    text
}

/// The lines of a text, whose `\r` stay, as in Node.
fn lines_of(text: &str) -> impl Iterator<Item = &str> {
    text.split('\n')
}

fn describe_test(status: &str, data: &Value) -> Completion<String> {
    let number = js::to_string(&get!(data, "testNumber"))?;
    let mut line = format!("{}{status} {number}", indent(nesting_of(data)?));
    let name = get!(data, "name");
    if js::to_boolean(&name) {
        let name = js::to_string(&name)?;
        line.push(' ');
        line.push_str(&escape(&format!("- {name}")));
    }
    for (word, reason) in [("SKIP", get!(data, "skip")), ("TODO", get!(data, "todo"))] {
        if reason.is_undefined() {
            continue;
        }
        line.push_str(" # ");
        line.push_str(word);
        if let Value::String(reason) = &reason
            && !reason.is_empty()
        {
            line.push(' ');
            line.push_str(&escape(&reason.to_string()));
        }
        break;
    }
    line.push('\n');
    Ok(line)
}

/// What was shown already, so that nothing goes on forever.
type Seen = Vec<Value>;

fn describe_details(data: &Value, is_failure: bool) -> Completion<String> {
    let own = indent(nesting_of(data)?);
    let details = get!(data, "details");
    let mut text = format!("{own}  ---\n");
    let seen = &mut Seen::new();
    for name in ["duration_ms", "type"] {
        text.push_str(&to_yaml(
            &own,
            Some(name),
            &get_if_any(&details, name)?,
            seen,
        )?);
    }
    let file = get!(data, "file");
    if is_failure && js::to_boolean(&file) {
        let [file, line, column] = [file, get!(data, "line"), get!(data, "column")];
        let [file, line, column] = [text_of(&file)?, text_of(&line)?, text_of(&column)?];
        let place = format!("{file}:{line}:{column}").into();
        text.push_str(&to_yaml(&own, Some("location"), &place, seen)?);
    }
    let error = get_if_any(&details, "error")?;
    text.push_str(&to_yaml(&own, None, &error, &mut Seen::new())?);
    text.push_str(&own);
    text.push_str("  ...\n");
    Ok(text)
}

fn is_like_assertion(value: &Value) -> Completion<bool> {
    let Value::Object(object) = value else {
        return Ok(false);
    };
    Ok(!object.is_callable()
        && object.has_property(&js::key!("expected"))?
        && object.has_property(&js::key!("actual"))?)
}

/// What a report shows of an error.
struct Shown {
    message: Value,
    name: Value,
    stack: Value,
    code: Value,
    expected: Value,
    actual: Value,
    operator: Value,
}

fn or(value: Value, other: Value) -> Value {
    if value.is_nullish() { other } else { value }
}

fn error_to_yaml(own: &str, value: &Value, seen: &mut Seen) -> Completion<String> {
    let (cause, code) = (get!(value, "cause"), get!(value, "code"));
    let mut error = Shown {
        message: or(get!(value, "message"), "<unknown error>".into()),
        name: get!(value, "name"),
        stack: get!(value, "stack"),
        code: code.clone(),
        expected: get!(value, "expected"),
        actual: get!(value, "actual"),
        operator: get!(value, "operator"),
    };
    let mut is_assertion = is_like_assertion(value)?;
    let kind = get!(value, "failureType");
    let is_from_program = FROM_PROGRAM.iter().any(|it| js::is_text(&kind, it));
    if js::is_text(&code, "ERR_TEST_FAILURE") && is_from_program {
        error.message = or(get_if_any(&cause, "message")?, error.message);
        error.name = or(get_if_any(&cause, "name")?, error.name);
        error.stack = or(get_if_any(&cause, "stack")?, error.stack);
        error.code = or(get_if_any(&cause, "code")?, code);
        if is_like_assertion(&cause)? {
            error.expected = get!(&cause, "expected");
            error.actual = get!(&cause, "actual");
            error.operator = or(get!(&cause, "operator"), error.operator);
            is_assertion = true;
        }
    }
    let mut text = to_yaml(own, Some("error"), &error.message, seen)?;
    if js::to_boolean(&error.code) {
        text.push_str(&to_yaml(own, Some("code"), &error.code, seen)?);
    }
    if js::to_boolean(&error.name) && !js::is_text(&error.name, "Error") {
        text.push_str(&to_yaml(own, Some("name"), &error.name, seen)?);
    }
    if is_assertion {
        for (name, value) in [("expected", &error.expected), ("actual", &error.actual)] {
            text.push_str(&to_yaml(own, Some(name), value, &mut seen.clone())?);
        }
        if js::to_boolean(&error.operator) {
            text.push_str(&to_yaml(own, Some("operator"), &error.operator, seen)?);
        }
    }
    if let Value::String(stack) = &error.stack {
        let stack = stack.to_string();
        let frames: Vec<_> = lines_of(&stack)
            .filter_map(|line| line.strip_prefix("    at "))
            .filter(|frame| !frame.is_empty())
            .collect();
        if !frames.is_empty() {
            let _ = writeln!(text, "{own}  stack: |-");
            for frame in frames {
                let _ = writeln!(text, "{own}    {frame}");
            }
        }
    }
    Ok(text)
}

fn to_yaml(own: &str, name: Option<&str>, value: &Value, seen: &mut Seen) -> Completion<String> {
    let prefix = format!("{own}  {}:", name.unwrap_or("null"));
    match value {
        Value::Undefined => return Ok(String::new()),
        Value::Null => return Ok(format!("{prefix} ~\n")),
        Value::Object(object) if !object.is_callable() => {}
        Value::String(text) if text.to_string().contains('\n') => {
            let mut shown = format!("{prefix} |-\n");
            for line in lines_of(&text.to_string()) {
                let _ = writeln!(shown, "{own}    {line}");
            }
            return Ok(shown);
        }
        value => return Ok(format!("{prefix} {}\n", show(value)?)),
    }
    seen.push(value.clone());
    let names = js::create_list_from_array_like(&js::object_keys(value)?)?;
    let has_error = types::is_error(value)?;
    let (mut inner, mut text) = (own.to_owned(), String::new());
    if name.is_some() {
        text = prefix;
        if js::object_kind(value) == Some("Date") {
            let shown = call_built_in("Date", "toISOString", value)?;
            text = format!("{text} {}", js::to_string(&shown)?);
        }
        text.push('\n');
        inner.push_str("  ");
    }
    let mut entries = Vec::with_capacity(names.len());
    for name in names {
        let name = js::to_string(&name)?.to_string();
        let member = get(value, &name)?;
        entries.push((name, member));
    }
    for (name, member) in entries {
        if has_error && matches!(name.as_str(), "cause" | "code") {
            continue;
        }
        if seen.iter().any(|it| js::same_value_zero(it, &member)) {
            let _ = writeln!(text, "{inner}  {name}: <Circular>");
        } else {
            text.push_str(&to_yaml(&inner, Some(&name), &member, seen)?);
        }
    }
    if has_error {
        text.push_str(&error_to_yaml(own, value, seen)?);
    }
    Ok(text)
}

/// `tap(source)`.
pub(super) fn report(call: &Call<'_>) -> Completion {
    let source = call.argument(0);
    js::async_generator(|own| async move {
        own.async_yield_value("TAP version 13\n".into()).await?;
        let mut events = Events::of(&source)?;
        while let Some(event) = events.next(&own).await? {
            let data = &event.data;
            match event.kind.as_str() {
                kind @ ("test:fail" | "test:pass") => {
                    let is_failure = kind == "test:fail";
                    let status = if is_failure { "not ok" } else { "ok" };
                    events.write(&own, describe_test(status, data)?).await?;
                    let details = describe_details(data, is_failure)?;
                    events.write(&own, details).await?;
                }
                "test:plan" => {
                    let count = js::to_string(&get!(data, "count"))?;
                    let own_indent = indent(nesting_of(data)?);
                    events
                        .write(&own, format!("{own_indent}1..{count}\n"))
                        .await?;
                }
                kind @ ("test:start" | "test:diagnostic") => {
                    let (text, before) = if kind == "test:start" {
                        (get!(data, "name"), "Subtest: ")
                    } else {
                        (get!(data, "message"), "")
                    };
                    let text = escape(&js::to_string(&text)?.to_string());
                    let own_indent = indent(nesting_of(data)?);
                    let line = format!("{own_indent}# {before}{text}\n");
                    events.write(&own, line).await?;
                }
                "test:stderr" | "test:stdout" => {
                    let text = text_of(&get!(data, "message"))?;
                    for line in lines_of(&text).filter(|line| !line.is_empty()) {
                        events.write(&own, format!("# {}\n", escape(line))).await?;
                    }
                }
                _ => {}
            }
        }
        Ok(Value::Undefined)
    })
}
