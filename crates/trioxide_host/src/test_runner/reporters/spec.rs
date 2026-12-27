//! The reporter for people: a tree of the tests, and the failures again at the end.

use std::{cell::RefCell, collections::VecDeque};

use trioxide_ecma::{self as js, Call, Completion, Face, Header, Object, Value};

use super::{
    Event,
    format::{ARROW, Colors, DIAGNOSTIC, FAILED, Place, format_test, get_if_any},
    nesting_of, new_transform, text_of,
};
use crate::{
    access::{call, get},
    common::process,
    hidden::state,
    path,
    test_runner::failure::SUBTESTS_FAILED,
};

#[derive(Default)]
struct Spec {
    header: Header,
    face: Face,
    /// The tests that started, the last one first.
    started: RefCell<VecDeque<Value>>,
    reported: RefCell<VecDeque<Value>>,
    failed: RefCell<Vec<Value>>,
    directory: RefCell<Value>,
}

state!(Spec, SPEC, SPECS, [], |_this, _links| {});

fn state(stream: &Value) -> Completion<js::Instance<Spec>> {
    let state = js::get_v_at(stream, js::site!(symbol SPEC.with(Clone::clone)))?;
    js::instance_behind::<Spec>(&state).ok_or_else(|| js::type_error("Not a reporter"))
}

fn indent(nesting: usize) -> String {
    "  ".repeat(nesting)
}

impl Spec {
    fn describe_failures(&self) -> Completion<String> {
        let failed = self.failed.take();
        if failed.is_empty() {
            return Ok(String::new());
        }
        let colors = Colors::get()?;
        let title = format!("\n{}{FAILED}failing tests:{}\n", colors.red, colors.white);
        let mut results = vec![title];
        for test in failed {
            let file = get!(&test, "file");
            if js::to_boolean(&file) {
                let file = path::relative(&self.directory.borrow(), &file)?;
                let line = text_of(&get!(&test, "line"))?;
                let column = text_of(&get!(&test, "column"))?;
                results.push(format!("test at {file}:{line}:{column}"));
            }
            results.push(format_test("test:fail", &test, &Place::default())?);
        }
        Ok(results.join("\n"))
    }

    fn describe_result(&self, kind: &str, data: &Value) -> Completion<String> {
        self.started.borrow_mut().pop_front();
        let mut prefix = String::new();
        loop {
            let parent = self.started.borrow_mut().pop_back();
            let Some(parent) = parent else { break };
            prefix.push_str(&indent(nesting_of(&parent)?));
            prefix.push_str(ARROW);
            prefix.push_str(js::to_string(&get!(&parent, "name"))?.to_string().as_str());
            prefix.push('\n');
            self.reported.borrow_mut().push_front(parent);
        }
        let last = self.reported.borrow().front().cloned();
        let has_children = match last {
            Some(last) => {
                js::is_strictly_equal(&get!(&last, "nesting"), &get!(data, "nesting"))
                    && js::is_strictly_equal(&get!(&last, "name"), &get!(data, "name"))
            }
            None => false,
        };
        if has_children {
            self.reported.borrow_mut().pop_front();
        }
        let place = Place {
            prefix,
            indentation: indent(nesting_of(data)?),
            has_children,
            hides_error: true,
        };
        Ok(format!("{}\n", format_test(kind, data, &place)?))
    }

    fn describe(&self, event: Event) -> Completion {
        let Event { kind, data } = event;
        Ok(match kind.as_str() {
            "test:fail" => {
                let error = get_if_any(&get!(&data, "details"), "error")?;
                if !js::is_text(&get_if_any(&error, "failureType")?, SUBTESTS_FAILED) {
                    self.failed.borrow_mut().push(data.clone());
                }
                self.describe_result(&kind, &data)?.into()
            }
            "test:pass" => self.describe_result(&kind, &data)?.into(),
            "test:start" => {
                self.started.borrow_mut().push_front(data);
                Value::Undefined
            }
            "test:stderr" | "test:stdout" => get!(&data, "message"),
            "test:diagnostic" => {
                let colors = Colors::get()?;
                let level = text_of(&get!(&data, "level"))?;
                let color = colors.of(&level).unwrap_or(colors.blue);
                let indentation = indent(nesting_of(&data)?);
                let message = js::to_string(&get!(&data, "message"))?;
                let white = colors.white;
                format!("{color}{indentation}{DIAGNOSTIC}{message}{white}\n").into()
            }
            "test:summary" if get!(&data, "file").is_undefined() => {
                self.describe_failures()?.into()
            }
            _ => Value::Undefined,
        })
    }
}

fn transform(call: &Call<'_>) -> Completion {
    let text = state(call.this)?.describe(Event::of(call.borrowed(0))?)?;
    js::call(call.borrowed(2), &Value::Undefined, &[Value::Null, text])?;
    Ok(Value::Undefined)
}

fn flush(call: &Call<'_>) -> Completion {
    let text = state(call.this)?.describe_failures()?.into();
    js::call(call.borrowed(0), &Value::Undefined, &[Value::Null, text])?;
    Ok(Value::Undefined)
}

fn prototype() -> Completion<Object> {
    Ok(crate::exports!({
        let parent = crate::streams::transform()?;
        let (_, prototype) = js::native_class("SpecReporter", 0, Some(&parent), |_| create())?;
        prototype.define_methods(&[("_transform", 3, transform), ("_flush", 1, flush)]);
        prototype
    }))
}

/// `new SpecReporter()`.
pub(super) fn create() -> Completion {
    let stream = new_transform(&prototype()?, &Value::Undefined)?;
    let state = Spec {
        directory: RefCell::new(call!(&process()?, "cwd")),
        ..Spec::default()
    };
    state.put_into(&stream);
    Ok(stream)
}
