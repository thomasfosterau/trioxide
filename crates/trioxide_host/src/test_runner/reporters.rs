//! `node:test/reporters`: what makes text of the events of tests.

mod dot;
mod format;
mod junit;
mod lcov;
mod spec;
mod tap;

use trioxide_ecma::{
    self as js, Attributes, Call, Code, Completion, Coroutine, Object, StatementCompletion, Value,
};

use crate::{access::get, common::object, streams};

/// Reads the events of the tests, one after another.
struct Events(js::Iterator);

/// An event: its type and what it says.
struct Event {
    kind: String,
    data: Value,
}

impl Event {
    fn of(event: &Value) -> Completion<Self> {
        let kind = match get!(event, "type") {
            Value::String(kind) => kind.to_string(),
            _ => String::new(),
        };
        let data = get!(event, "data");
        Ok(Self { kind, data })
    }
}

impl Events {
    fn of(source: &Value) -> Completion<Self> {
        Ok(Self(js::get_async_iterator(source, "source")?))
    }

    async fn next(&mut self, own: &Coroutine) -> Completion<Option<Event>> {
        let next = own.await_value(self.0.start_next()?).await?;
        let event = self.0.complete_next(&next)?;
        event.as_ref().map(Event::of).transpose()
    }

    /// Writes text, and ends the events if nobody reads on.
    async fn write(&self, own: &Coroutine, text: String) -> StatementCompletion {
        match own.async_yield_value(text.into()).await {
            Ok(_) => Ok(()),
            Err(abrupt) => self.0.close_after_async(own, Err(abrupt)).await,
        }
    }
}

/// A property as text, or empty if there is none.
fn text_of(value: &Value) -> Completion<String> {
    Ok(match value {
        Value::Undefined | Value::Null => String::new(),
        value => js::to_string(value)?.to_string(),
    })
}

/// How deep a test is in others.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "tests aren't as deep"
)]
fn nesting_of(data: &Value) -> Completion<usize> {
    Ok(js::to_number(&get!(data, "nesting"))?.max(0.0) as usize)
}

/// A new stream of a class that turns events into text.
fn new_transform(prototype: &Object, options: &Value) -> Completion {
    let all = Object::new();
    js::copy_data_properties(&all, options, &[])?;
    all.define_value("writableObjectMode", true, Attributes::ALL);
    let stream = Object::create(Some(prototype.clone())).into();
    streams::start_transform(&stream, &all.into())?;
    Ok(stream)
}

/// A reporter of Node's, by its name.
pub(super) fn named(name: &str) -> Completion<Option<Value>> {
    let generator = |name: &str, code: Code| js::native_method(name, 1, code);
    Ok(Some(match name {
        "spec" => spec::create()?,
        "dot" => generator("dot", dot::report),
        "tap" => generator("tap", tap::report),
        "junit" => generator("junit", junit::report),
        "lcov" => lcov::create(&Value::Undefined)?,
        _ => return Ok(None),
    }))
}

/// `node:test/reporters`.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports!({
        // It can be called with and without `new`.
        let (spec, _) = js::native_class("spec", 0, None, |_| spec::create())?;
        object([
            ("dot", js::native_method("dot", 1, dot::report)),
            ("junit", js::native_method("junit", 1, junit::report)),
            ("spec", spec.into()),
            ("tap", js::native_method("tap", 1, tap::report)),
            ("lcov", lcov::create(&Value::Undefined)?),
        ])
    });
    Ok(made.into())
}
