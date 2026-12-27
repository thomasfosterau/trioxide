//! `CallTracker` of `node:assert`, which is deprecated. Programs with `node:test` use its mocks.

use std::{cell::RefCell, rc::Rc};

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Value};

use super::error;
use crate::{
    common::{get, object, process},
    errors,
    util::deprecate::deprecate,
};

/// A function whose calls are counted.
struct Tracked {
    function: Value,
    calls: RefCell<Vec<Value>>,
    expected: u32,
    name: Value,
    stack: Value,
}

type All = RefCell<Vec<Rc<Tracked>>>;

fn all<'v>(call: &Call<'v>) -> Completion<&'v All> {
    js::host_data(call.this)
        .ok_or_else(|| js::type_error("Receiver must be an instance of CallTracker"))
}

fn find(call: &Call<'_>) -> Completion<Rc<Tracked>> {
    let tracked = call.borrowed(0);
    let all = all(call)?.borrow();
    let found = all
        .iter()
        .find(|own| js::is_strictly_equal(&own.function, tracked));
    found
        .cloned()
        .ok_or_else(|| errors::invalid_value("tracked", tracked, "is not a tracked function"))
}

fn frozen(value: Object) -> Completion {
    let class = js::host_global_at(js::site!("Object"))?;
    js::Method::member(&class, js::site!("freeze"))?.call(&[value.into()], "Object.freeze")
}

/// `tracker.calls(fn, expected)`.
fn calls(call: &Call<'_>) -> Completion {
    if js::to_boolean(&get(&process()?, "_exiting")?) {
        return Err(js::coded_error(
            ErrorKind::Error,
            "ERR_UNAVAILABLE_DURING_EXIT",
            "Cannot call function in process exit handler",
        ));
    }
    let (given, count) = match (call.borrowed(0), call.borrowed(1)) {
        (count @ Value::Number(_), _) => (&Value::Undefined, count.clone()),
        (given, Value::Undefined) => (given, 1.into()),
        (given, count) => (given, count.clone()),
    };
    errors::check_integer(&count, "expected", 1.0, f64::from(u32::MAX))?;
    let expected = js::to_uint32(&count)?;
    let (original, name) = if given.is_undefined() {
        let nothing = js::native_method("", 0, |_| Ok(Value::Undefined));
        (nothing, Value::Undefined)
    } else {
        (given.clone(), get(given, "name")?)
    };
    let handler = Object::create(None);
    let proxy = js::host_global_at(js::site!("Proxy"))?;
    let function = js::evaluate_new(&proxy, &[original, (&handler).into()], "Proxy")?;
    let tracked = Rc::new(Tracked {
        function: function.clone(),
        calls: RefCell::default(),
        expected,
        name: if js::to_boolean(&name) {
            name
        } else {
            "calls".into()
        },
        stack: js::error_object(ErrorKind::Error, "").into(),
    });
    let own = Rc::downgrade(&tracked);
    let apply = js::native_closure("apply", move |call| {
        let arguments = js::create_list_from_array_like(call.borrowed(2))?;
        if let Some(own) = own.upgrade() {
            let list = js::create_array_from_list(arguments.iter().cloned());
            let values = [("thisArg", call.argument(1)), ("arguments", frozen(list)?)];
            let made = frozen(object(values))?;
            own.calls.borrow_mut().push(made);
        }
        js::call(call.borrowed(0), call.borrowed(1), &arguments)
    });
    handler.define_value("apply", apply, Attributes::ALL);
    all(call)?.borrow_mut().push(tracked);
    Ok(function)
}

fn reset(call: &Call<'_>) -> Completion {
    if !call.borrowed(0).is_undefined() {
        find(call)?.calls.take();
        return Ok(Value::Undefined);
    }
    for own in all(call)?.borrow().iter() {
        own.calls.take();
    }
    Ok(Value::Undefined)
}

fn get_calls(call: &Call<'_>) -> Completion {
    let calls = find(call)?.calls.borrow().clone();
    frozen(js::create_array_from_list(calls))
}

/// What functions weren't called as often as they should be.
fn reports(call: &Call<'_>) -> Completion<Vec<(String, Value)>> {
    let mut reports = Vec::new();
    for own in all(call)?.borrow().iter() {
        let count = u32::try_from(own.calls.borrow().len()).unwrap_or(u32::MAX);
        if count == own.expected {
            continue;
        }
        let message = format!(
            "Expected the {} function to be executed {} time(s) but was executed {count} time(s).",
            js::to_string(&own.name)?,
            own.expected
        );
        let report = object([
            ("message", message.as_str().into()),
            ("actual", count.into()),
            ("expected", own.expected.into()),
            ("operator", own.name.clone()),
            ("stack", own.stack.clone()),
        ]);
        reports.push((message, report.into()));
    }
    Ok(reports)
}

fn list(reports: Vec<(String, Value)>) -> Value {
    js::create_array_from_list(reports.into_iter().map(|(_, report)| report)).into()
}

fn verify(call: &Call<'_>) -> Completion {
    let reports = reports(call)?;
    let message = match reports.as_slice() {
        [] => return Ok(Value::Undefined),
        [(message, _)] => message.as_str().into(),
        _ => "Functions were not called the expected number of times".into(),
    };
    let options = object([("message", message), ("details", list(reports))]);
    let class = error::class()?.into();
    let error = js::evaluate_new(&class, &[options.into()], "AssertionError")?;
    Err(js::Throw::new(error))
}

fn construct(call: &Call<'_>) -> Completion {
    let Some(new_target) = call.new_target else {
        return Err(js::type_error(
            "Class constructor CallTracker cannot be invoked without 'new'",
        ));
    };
    let prototype = js::get_v_at(&new_target.into(), js::site!("prototype"))?;
    Ok(js::host_object(&prototype, Box::new(All::default())).into())
}

/// `assert.CallTracker`.
pub(super) fn class() -> Completion {
    let (class, prototype) = js::native_class("CallTracker", 0, None, construct)?;
    prototype.define_methods(&[
        ("reset", 1, reset),
        ("getCalls", 1, get_calls),
        ("calls", 1, calls),
        ("report", 0, |call| Ok(list(reports(call)?))),
        ("verify", 0, verify),
    ]);
    deprecate(
        &class.into(),
        &"assert.CallTracker is deprecated.".into(),
        &"DEP0173".into(),
    )
}
