//! The reporter for coverage, which only other runners have: compiled programs don't measure it.

use std::fmt::Write as _;

use trioxide_ecma::{self as js, Call, Completion, Object, Value};

use super::new_transform;
use crate::{access::get, common::get, path};

/// Writes a line of values with commas between them.
fn line(text: &mut String, name: &str, values: &[&dyn std::fmt::Display]) {
    let _ = write!(text, "{name}:");
    for (index, value) in values.iter().enumerate() {
        let _ = write!(text, "{}{value}", if index > 0 { "," } else { "" });
    }
    text.push('\n');
}

fn list(value: &Value, name: &str) -> Completion<Vec<Value>> {
    js::create_list_from_array_like(&get(value, name)?)
}

fn describe(text: &mut String, file: &Value, directory: &Value) -> Completion<()> {
    let shown = |value: &Value, name: &str| js::to_string(&get(value, name)?);
    line(
        text,
        "SF",
        &[&path::relative(directory, &get!(file, "path"))?],
    );
    let functions = list(file, "functions")?;
    let mut names = Vec::with_capacity(functions.len());
    for (index, function) in functions.iter().enumerate() {
        let name = get!(function, "name");
        names.push(if js::to_boolean(&name) {
            js::to_string(&name)?.to_string()
        } else {
            format!("anonymous_{index}")
        });
    }
    for (function, name) in functions.iter().zip(&names) {
        line(text, "FN", &[&shown(function, "line")?, name]);
    }
    for (function, name) in functions.iter().zip(&names) {
        line(text, "FNDA", &[&shown(function, "count")?, name]);
    }
    line(text, "FNF", &[&shown(file, "totalFunctionCount")?]);
    line(text, "FNH", &[&shown(file, "coveredFunctionCount")?]);
    for (index, branch) in list(file, "branches")?.iter().enumerate() {
        let values = [shown(branch, "line")?, shown(branch, "count")?];
        line(text, "BRDA", &[&values[0], &index, &0, &values[1]]);
    }
    line(text, "BRF", &[&shown(file, "totalBranchCount")?]);
    line(text, "BRH", &[&shown(file, "coveredBranchCount")?]);
    let mut lines = Vec::new();
    for own in list(file, "lines")? {
        let number = js::to_number(&get!(&own, "line"))?;
        lines.push((number, shown(&own, "count")?));
    }
    lines.sort_by(|(a, _), (b, _)| a.total_cmp(b));
    for (number, count) in lines {
        line(text, "DA", &[&js::number_to_string(number), &count]);
    }
    line(text, "LH", &[&shown(file, "coveredLineCount")?]);
    line(text, "LF", &[&shown(file, "totalLineCount")?]);
    text.push_str("end_of_record\n");
    Ok(())
}

fn describe_all(event: &Value) -> Completion {
    let summary = get!(&get!(event, "data"), "summary");
    let directory = get!(&summary, "workingDirectory");
    // The name of the test comes once, before the first file.
    let mut text = "TN:\n".to_owned();
    for file in list(&summary, "files")? {
        describe(&mut text, &file, &directory)?;
    }
    Ok(text.into())
}

fn transform(call: &Call<'_>) -> Completion {
    let event = call.borrowed(0);
    let arguments = if js::is_text(&get!(event, "type"), "test:coverage") {
        match describe_all(event) {
            Ok(text) => vec![Value::Null, text],
            Err(error) => vec![error.into_value()],
        }
    } else {
        vec![Value::Null]
    };
    js::call(call.borrowed(2), &Value::Undefined, &arguments)?;
    Ok(Value::Undefined)
}

fn prototype() -> Completion<Object> {
    Ok(crate::exports!({
        let parent = crate::streams::transform()?;
        let (_, prototype) = js::native_class("LcovReporter", 1, Some(&parent), |call| {
            create(call.borrowed(0))
        })?;
        prototype.define_methods(&[("_transform", 3, transform)]);
        prototype
    }))
}

/// `new LcovReporter(options)`.
pub(super) fn create(options: &Value) -> Completion {
    new_transform(&prototype()?, options)
}
