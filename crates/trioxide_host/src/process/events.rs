//! What `process` emits: signals, and what the runtime says of the program's end and errors.

use std::cell::RefCell;

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Value};

use super::{number_of, system};
use crate::{
    access::{call, put},
    common::{closure, is_function, process},
    errors::{check_integer, invalid_type},
    optional,
};

thread_local! {
    /// What gets the errors that nothing caught, if the program gave a function for them.
    static CAPTURE: RefCell<Value> = const { RefCell::new(Value::Null) };
    static EXIT_CODE: RefCell<Value> = const { RefCell::new(Value::Undefined) };
}

/// `hasUncaughtExceptionCaptureCallback()`.
pub(super) fn has_capture(_: &Call<'_>) -> Completion {
    if !CAPTURE.with_borrow(Value::is_nullish) {
        return Ok(true.into());
    }
    let domains = optional::part(&js::text!("process/domain"));
    if domains.is_undefined() {
        return Ok(false.into());
    }
    Ok(js::to_boolean(&call!(&domains, "hears")).into())
}

/// `setUncaughtExceptionCaptureCallback(callback)`.
pub(super) fn set_capture(call: &Call<'_>) -> Completion {
    let callback = call.argument(0);
    if !matches!(callback, Value::Null) {
        if !is_function(&callback) {
            return Err(invalid_type("fn", "of type function or null", &callback));
        }
        if !CAPTURE.with_borrow(Value::is_nullish) {
            return Err(js::coded_error(
                ErrorKind::Error,
                "ERR_UNCAUGHT_EXCEPTION_CAPTURE_ALREADY_SET",
                "`process.setupUncaughtExceptionCapture()` was called while a capture callback \
                 was already active",
            ));
        }
    }
    CAPTURE.set(callback);
    Ok(Value::Undefined)
}

/// Defines `exitCode`, which the runtime reads when the program ends.
pub(super) fn define_exit_code(own: &Object, first: Value) {
    EXIT_CODE.set(first);
    let set: js::Code = |call| {
        let mut code = call.argument(0);
        if code.is_nullish() {
            code = Value::Undefined;
        } else {
            if let Value::String(text) = &code
                && !text.is_empty()
            {
                let number = js::to_number(&code)?;
                if !number.is_nan() {
                    code = number.into();
                }
            }
            let most = crate::errors::MAX_SAFE_INTEGER;
            check_integer(&code, "code", -most, most)?;
        }
        EXIT_CODE.set(code);
        Ok(Value::Undefined)
    };
    let get: js::Code = |_| Ok(EXIT_CODE.with_borrow(Clone::clone));
    own.define_accessor("exitCode", get, Some(set), Attributes::ENUMERABLE);
}

fn signal_of(event: &Value) -> Option<String> {
    let Value::String(event) = event else {
        return None;
    };
    let event = event.to_string();
    event.starts_with("SIG").then_some(event)
}

fn is_heard(own: &Value, event: &Value) -> Completion<bool> {
    let count = call!(own, "listenerCount", event.clone());
    Ok(js::to_number(&count)? > 0.0)
}

fn on_new_listener(call: &Call<'_>) -> Completion {
    let [own] = call.values();
    let event = call.borrowed(0);
    let Some(name) = signal_of(event) else {
        return Ok(Value::Undefined);
    };
    if is_heard(own, event)? {
        return Ok(Value::Undefined);
    }
    let received = closure("", [own, event], |call| {
        let [own, event] = call.values();
        let number = number_of(&js::to_string(event)?.to_string());
        let number = number.map_or(Value::Undefined, Value::from);
        Ok(call!(own, "emit", event.clone(), event.clone(), number))
    });
    if system::watch(&name, &received) {
        return Ok(Value::Undefined);
    }
    let message = "uv_signal_start EINVAL";
    Err(js::coded_error(ErrorKind::Error, "EINVAL", message))
}

fn on_removed_listener(call: &Call<'_>) -> Completion {
    let [own] = call.values();
    let event = call.borrowed(0);
    if let Some(name) = signal_of(event)
        && !is_heard(own, event)?
    {
        system::unwatch(&name);
    }
    Ok(Value::Undefined)
}

/// Emits what the runtime tells, and returns whether something listened.
fn tell(call: &Call<'_>) -> Completion {
    let own = &process()?;
    let (event, given) = (call.argument(0), call.borrowed(1));
    if js::is_text(&event, "exit") {
        put!(own, "_exiting", true);
    }
    let domains = optional::part(&js::text!("process/domain"));
    let has_domains = !domains.is_undefined();
    if js::is_text(&event, "uncaughtException") {
        let error = js::get_element_at(given, 0)?;
        let origin = Value::from("uncaughtException");
        call!(
            own,
            "emit",
            "uncaughtExceptionMonitor",
            error.clone(),
            origin.clone()
        );
        let capture = CAPTURE.with_borrow(Clone::clone);
        if !capture.is_nullish() {
            js::call(&capture, &Value::Undefined, &[error])?;
            return Ok(true.into());
        }
        if has_domains && js::to_boolean(&call!(&domains, "handle", error.clone())) {
            return Ok(true.into());
        }
        return Ok(call!(own, "emit", event, error, origin));
    }
    if js::is_text(&event, "unhandledRejection") && has_domains {
        let reason = js::get_element_at(given, 0)?;
        if js::to_boolean(&call!(&domains, "reject", reason)) {
            return Ok(true.into());
        }
    }
    let mut all = vec![event];
    all.extend(js::create_list_from_array_like(given)?);
    js::Method::member(own, js::site!("emit"))?.call(&all, "process.emit")
}

/// Starts to listen for signals once the program does, and for the runtime.
pub(super) fn listen(own: &Value) -> Completion<()> {
    call!(
        own,
        "on",
        "newListener",
        closure("", [own], on_new_listener)
    );
    call!(
        own,
        "on",
        "removeListener",
        closure("", [own], on_removed_listener)
    );
    js::set_process_events(js::native_method("", 2, tell));
    Ok(())
}
