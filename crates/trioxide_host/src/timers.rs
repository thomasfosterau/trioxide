//! `node:timers` and `node:timers/promises`. The timers themselves are globals of the runtime.

use std::{cell::RefCell, rc::Rc};

use trioxide_ecma::{
    self as js, Abrupt, Attributes, Call, Completion, Coroutine, Deferred, Object,
    StatementCompletion, Value,
};

use crate::{
    common::{closure, get, object},
    errors,
};

const NAMES: [&str; 6] = [
    "clearImmediate",
    "clearInterval",
    "clearTimeout",
    "setImmediate",
    "setInterval",
    "setTimeout",
];

/// Calls one of the global functions.
fn call_global(name: &str, arguments: &[Value]) -> Completion {
    let global = js::host_global();
    js::call(&get(&global, name)?, &Value::Undefined, arguments)
}

/// The options of the functions here.
struct Options {
    signal: Value,
    is_referenced: bool,
}

impl Options {
    fn read(value: &Value) -> Completion<Self> {
        if value.is_undefined() {
            return Ok(Self {
                signal: Value::Undefined,
                is_referenced: true,
            });
        }
        errors::check_object(value, "options")?;
        let signal = js::get_v_at(value, js::site!("signal"))?;
        if !signal.is_undefined() {
            let is_signal =
                signal.as_object().is_some() && js::has_property(&signal, &Value::from("aborted"))?;
            if !is_signal {
                let expected = "an instance of AbortSignal";
                return Err(errors::invalid_type("options.signal", expected, &signal));
            }
        }
        let is_referenced = match js::get_v_at(value, js::site!("ref"))? {
            Value::Undefined => true,
            own => errors::check_boolean(&own, "options.ref")?,
        };
        Ok(Self {
            signal,
            is_referenced,
        })
    }

    fn is_aborted(&self) -> Completion<bool> {
        Ok(!self.signal.is_undefined()
            && js::to_boolean(&js::get_v_at(&self.signal, js::site!("aborted"))?))
    }

    /// Does not keep the program running for a timer that it doesn't want to wait for.
    fn apply(&self, timer: &Value) -> Completion<()> {
        if !self.is_referenced {
            js::Method::member(timer, js::site!("unref"))?.call(&[], "timer.unref")?;
        }
        Ok(())
    }

    fn listen(&self, listener: &Value) -> Completion<()> {
        if self.signal.is_undefined() {
            return Ok(());
        }
        let options = object([("once", true.into())]);
        js::Method::member(&self.signal, js::site!("addEventListener"))?.call(
            &["abort".into(), listener.clone(), options.into()],
            "signal.addEventListener",
        )?;
        Ok(())
    }
}

fn stop_listening(signal: &Value, listener: &Value) -> Completion<()> {
    if signal.is_undefined() {
        return Ok(());
    }
    js::Method::member(signal, js::site!("removeEventListener"))?.call(
        &["abort".into(), listener.clone()],
        "signal.removeEventListener",
    )?;
    Ok(())
}

/// The error for what a signal aborted.
fn aborted(signal: &Value) -> Completion {
    let reason = js::get_v_at(signal, js::site!("reason"))?;
    errors::abort_error(Some(&reason))
}

fn check_delay(delay: &Value) -> Completion<()> {
    match delay {
        Value::Undefined | Value::Number(_) => Ok(()),
        delay => Err(errors::invalid_type("delay", "of type number", delay)),
    }
}

/// A promise for `value` once a timer that `start` sets fires.
fn wait(
    value: &Value,
    options: &Value,
    stop: &str,
    start: impl FnOnce(Value) -> Completion,
) -> Completion {
    let options = Options::read(options)?;
    if options.is_aborted()? {
        return Err(js::Throw::new(aborted(&options.signal)?));
    }
    let promise = Deferred::new().promise();
    // The listener, which the timer removes, stops the timer.
    let shared = Object::create(None).into();
    let done = closure("", [&promise, value, &options.signal, &shared], |call| {
        let [promise, value, signal, shared] = call.values();
        stop_listening(signal, &get(shared, "cancel")?)?;
        Deferred::of(promise).resolve(value.clone());
        Ok(Value::Undefined)
    });
    let timer = start(done)?;
    options.apply(&timer)?;
    if !options.signal.is_undefined() {
        let values = [&promise, &options.signal, &timer, &stop.into()];
        let cancel = closure("", values, |call| {
            let [promise, signal, timer, stop] = call.values();
            call_global(
                &js::to_string(stop)?.to_string(),
                std::slice::from_ref(timer),
            )?;
            Deferred::of(promise).reject(aborted(signal)?);
            Ok(Value::Undefined)
        });
        options.listen(&cancel)?;
        js::put_value(&shared, &js::key!("cancel"), cancel)?;
    }
    Ok(promise)
}

/// A promise, also for what goes wrong at once.
fn promised(outcome: Completion) -> Completion {
    match outcome {
        Err(error) => {
            let deferred = Deferred::new();
            deferred.reject(error.into_value());
            Ok(deferred.promise())
        }
        promise => promise,
    }
}

fn set_timeout(delay: &Value, value: &Value, options: &Value) -> Completion {
    promised(check_delay(delay).and_then(|()| {
        wait(value, options, "clearTimeout", |done| {
            call_global("setTimeout", &[done, delay.clone()])
        })
    }))
}

fn set_immediate(value: &Value, options: &Value) -> Completion {
    promised(wait(value, options, "clearImmediate", |done| {
        call_global("setImmediate", &[done])
    }))
}

/// How often an interval came that its iterator didn't give yet, and what waits for the next.
#[derive(Default)]
struct Due {
    count: usize,
    waiting: Option<Deferred>,
}

type SharedDue = Rc<RefCell<Due>>;

fn wake(due: &SharedDue) {
    let waiting = due.borrow_mut().waiting.take();
    if let Some(waiting) = waiting {
        waiting.resolve(Value::Undefined);
    }
}

/// `setInterval(delay, value, options)`, an async generator.
fn set_interval(call: &Call<'_>) -> Completion {
    let [delay, value, options] = [0, 1, 2].map(|index| call.argument(index));
    js::async_generator(|own| async move {
        check_delay(&delay)?;
        let options = Options::read(&options)?;
        if options.is_aborted()? {
            return Err(js::Throw::new(aborted(&options.signal)?).into());
        }
        let due = SharedDue::default();
        let counted = due.clone();
        let count = js::native_closure("", move |_| {
            counted.borrow_mut().count += 1;
            wake(&counted);
            Ok(Value::Undefined)
        });
        let timer = call_global("setInterval", &[count, delay])?;
        options.apply(&timer)?;
        let woken = due.clone();
        let own_timer = timer.clone();
        let cancel = js::native_closure("", move |_| {
            call_global("clearInterval", std::slice::from_ref(&own_timer))?;
            wake(&woken);
            Ok(Value::Undefined)
        });
        options.listen(&cancel)?;
        let result = give(&own, &due, &value, &options).await;
        call_global("clearInterval", &[timer])?;
        stop_listening(&options.signal, &cancel)?;
        result
    })
}

/// Yields a value for each time that an interval came.
async fn give(
    own: &Coroutine,
    due: &SharedDue,
    value: &Value,
    options: &Options,
) -> StatementCompletion<Value> {
    while !options.is_aborted()? {
        if due.borrow().count == 0 {
            let next = Deferred::new();
            let promise = next.promise();
            due.borrow_mut().waiting = Some(next);
            own.await_value(promise).await?;
        }
        while due.borrow().count > 0 {
            own.async_yield_value(value.clone()).await?;
            let mut due = due.borrow_mut();
            due.count = due.count.saturating_sub(1);
        }
    }
    Err(Abrupt::from(js::Throw::new(aborted(&options.signal)?)))
}

/// `node:timers/promises`.
pub(crate) fn promises_object() -> Object {
    crate::exports!({
        let own = Object::new();
        own.define_functions(&[
            ("setTimeout", 3, |call| {
                set_timeout(call.borrowed(0), call.borrowed(1), call.borrowed(2))
            }),
            ("setImmediate", 2, |call| {
                set_immediate(call.borrowed(0), call.borrowed(1))
            }),
            ("setInterval", 3, set_interval),
        ]);
        let scheduler = Object::new();
        scheduler.define_functions(&[
            ("wait", 2, |call| {
                set_timeout(call.borrowed(0), &Value::Undefined, call.borrowed(1))
            }),
            ("yield", 0, |_| {
                set_immediate(&Value::Undefined, &Value::Undefined)
            }),
        ]);
        own.define_value("scheduler", scheduler, Attributes::ALL);
        own
    })
}

/// `node:timers/promises`.
pub fn promises(_: &Call<'_>) -> Completion {
    Ok(promises_object().into())
}

/// What `node:timers` exports.
pub(crate) fn exports_object() -> Completion<Object> {
    let own = crate::exports!({
        let global = js::host_global();
        let own = Object::new();
        for name in NAMES {
            own.define_value(name, get(&global, name)?, Attributes::ALL);
        }
        own.define_value("promises", promises_object(), Attributes::ALL);
        own
    });
    Ok(own)
}

/// `node:timers`.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(exports_object()?.into())
}
