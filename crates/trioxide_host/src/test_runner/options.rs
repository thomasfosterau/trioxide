//! The flags for tests. Node takes them from its command line and from `NODE_OPTIONS`, and a
//! compiled program only from the latter, as its command line is its own.

use std::cell::RefCell;

use trioxide_ecma::{self as js, Completion, ErrorKind, Value};

use super::reporters;
use crate::{
    access::{call, get, is, put},
    common::{get, object, process},
    errors::invalid_value,
    optional, streams,
};

const REPORTER: &str = "--test-reporter";

/// What the flags ask for.
pub(super) struct Options {
    pub(super) only: bool,
    pub(super) updates_snapshots: bool,
    pub(super) forces_exit: bool,
    pub(super) name_patterns: Option<Vec<Value>>,
    pub(super) skip_patterns: Option<Vec<Value>>,
    /// The names of reporters and where they write.
    reporters: Vec<(String, String)>,
    /// The streams that the reporters write to.
    pub(super) destinations: RefCell<Vec<Value>>,
}

/// The words of `NODE_OPTIONS`, which may be in double quotes.
fn words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        rest = &rest[first.len_utf8()..];
        if first == '"' {
            if let Some((inner, after)) = quoted(rest) {
                word.get_or_insert_default().push_str(&inner);
                rest = after;
                continue;
            }
        } else if first != ' ' {
            word.get_or_insert_default().push(first);
            continue;
        }
        words.extend(word.take());
    }
    words.extend(word);
    words
}

/// What is in quotes before the next one, and what follows it.
fn quoted(text: &str) -> Option<(String, &str)> {
    let mut inner = String::new();
    let mut characters = text.char_indices();
    while let Some((index, character)) = characters.next() {
        match character {
            '"' => return Some((inner, &text[index + 1..])),
            '\\' => inner.push(characters.next()?.1),
            other => inner.push(other),
        }
    }
    None
}

/// A pattern as the command line has it: `/source/flags`, or only the source.
fn to_pattern(text: &str, name: &str) -> Completion {
    let parts = text
        .strip_prefix('/')
        .and_then(|inner| inner.rsplit_once('/'));
    let (source, flags) = match parts {
        Some((source, flags))
            if flags.bytes().all(|it| it.is_ascii_lowercase())
                && !source.contains(['\n', '\r', '\u{2028}', '\u{2029}']) =>
        {
            (source, flags)
        }
        _ => (text, ""),
    };
    let class = js::host_global_at(js::site!("RegExp"))?;
    js::evaluate_new(&class, &[source.into(), flags.into()], "RegExp").map_err(|error| {
        let error = error.into_value();
        let reason = match get(&error, "message") {
            Ok(Value::String(message)) => format!(" {message}"),
            _ => String::new(),
        };
        let reason = format!("is an invalid regular expression.{reason}");
        invalid_value(name, &text.into(), &reason)
    })
}

fn to_patterns(texts: &[String], name: &str) -> Completion<Option<Vec<Value>>> {
    if texts.is_empty() {
        return Ok(None);
    }
    let patterns = texts.iter().map(|text| to_pattern(text, name));
    patterns.collect::<Completion<_>>().map(Some)
}

/// A variable of the environment.
fn variable(name: &str) -> Completion<String> {
    let value = get(&get!(&process()?, "env"), name)?;
    if value.is_undefined() {
        return Ok(String::new());
    }
    Ok(js::to_string(&value)?.to_string())
}

impl Options {
    pub(super) fn read() -> Completion<Self> {
        let [mut only, mut updates_snapshots, mut forces_exit] = [false; 3];
        let [mut names, mut skips, mut reporters, mut destinations] =
            [const { Vec::<String>::new() }; 4];
        let mut rest = words(&variable("NODE_OPTIONS")?).into_iter();
        while let Some(word) = rest.next() {
            let (name, value) = match word.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (word.as_str(), None),
            };
            let list = match name {
                "--test-only" => {
                    only = true;
                    continue;
                }
                "--test-update-snapshots" => {
                    updates_snapshots = true;
                    continue;
                }
                "--test-force-exit" => {
                    forces_exit = true;
                    continue;
                }
                "--test-name-pattern" => &mut names,
                "--test-skip-pattern" => &mut skips,
                REPORTER => &mut reporters,
                "--test-reporter-destination" => &mut destinations,
                _ => continue,
            };
            let Some(value) = value.or_else(|| rest.next()) else {
                let message = format!("{name} requires an argument");
                let code = "ERR_INVALID_ARG_VALUE";
                return Err(js::coded_error(ErrorKind::Error, code, &message));
            };
            list.push(value);
        }
        if variable("NODE_TEST_CONTEXT")? == "child" {
            reporters = vec!["tap".into()];
            destinations = vec!["stdout".into()];
        } else {
            if reporters.is_empty() && destinations.is_empty() {
                let is_terminal = is!(&get!(&process()?, "stdout"), "isTTY");
                reporters.push(if is_terminal { "spec" } else { "tap" }.into());
            }
            if reporters.len() == 1 && destinations.is_empty() {
                destinations.push("stdout".into());
            }
        }
        if reporters.len() != destinations.len() {
            let given = reporters.iter().map(|it| it.as_str().into());
            let given = js::create_array_from_list(given).into();
            let reason = "must match the number of specified '--test-reporter-destination'";
            return Err(invalid_value(REPORTER, &given, reason));
        }
        Ok(Self {
            only,
            updates_snapshots,
            forces_exit,
            name_patterns: to_patterns(&names, "--test-name-pattern")?,
            skip_patterns: to_patterns(&skips, "--test-skip-pattern")?,
            reporters: reporters.into_iter().zip(destinations).collect(),
            destinations: RefCell::default(),
        })
    }

    /// Starts the reporters, which read what happens to the tests.
    pub(super) fn set_up(&self, source: &Value) -> Completion<()> {
        let mut made = Vec::with_capacity(self.reporters.len());
        for (name, destination) in &self.reporters {
            let Some(reporter) = reporters::named(name)? else {
                let reason = "is not one of Node's, which are all that compiled programs have";
                return Err(invalid_value("Reporter", &name.as_str().into(), reason));
            };
            made.push((reporter, destination_of(destination)?));
        }
        for (reporter, destination) in made {
            call!(&through(source, &reporter)?, "pipe", destination.clone());
            self.destinations.borrow_mut().push(destination);
        }
        Ok(())
    }
}

fn destination_of(name: &str) -> Completion {
    if matches!(name, "stdout" | "stderr") {
        return get(&process()?, name);
    }
    let streams = optional::part(&"streams".into());
    let class = get!(&streams, "WriteStream");
    let options = object([("flush", true.into())]);
    js::evaluate_new(&class, &[name.into(), options.into()], "WriteStream")
}

/// `stream.compose`, as far as reporters need it. Each function gets a stream of its own, as one
/// that is read twice gives each reader only some of the events.
fn through(source: &Value, reporter: &Value) -> Completion {
    if reporter.as_callable().is_none() {
        return Ok(call!(source, "pipe", reporter.clone()));
    }
    let class = get!(&streams::stream_class()?.into(), "PassThrough");
    let options = object([("objectMode", true.into())]);
    let own = js::evaluate_new(&class, &[options.into()], "PassThrough")?;
    let events = call!(source, "pipe", own);
    let text = js::call(reporter, &Value::Undefined, &[events])?;
    Ok(call!(&streams::readable_class()?.into(), "from", text))
}

/// Sets `process.exitCode`.
pub(super) fn fail_process() -> Completion<()> {
    put!(&process()?, "exitCode", 1);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::words;

    #[test]
    fn splits_words() {
        assert_eq!(
            words(r#"--a "b c" --d="e \"f\"" "g"#),
            ["--a", "b c", "--d=e \"f\"", "g"]
        );
        assert_eq!(words(r#"  "" x"#), ["", "x"]);
    }
}
