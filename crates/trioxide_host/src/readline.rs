//! `node:readline` and `node:readline/promises`.
//!
//! As in Node, what an interface knows is in its properties and it calls its own methods by name,
//! so that programs can replace them.

mod edit;
mod interface;
mod keys;
mod promises;

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, Value};

use crate::{
    common::{closure, is_function, is_object, made_by},
    cursor,
    errors::abort_error,
    events::{dispose, on_abort, waiting::check_signal},
};

/// A property.
macro_rules! get {
    ($value:expr, $name:literal) => {
        js::get_v_at($value, js::site!($name))?
    };
}
/// Sets a property.
macro_rules! put {
    ($value:expr, $name:literal, $new:expr) => {
        js::put_value_at($value, js::site!($name), $new.into())?
    };
}
/// Calls a method.
macro_rules! run {
    ($value:expr, $name:literal $(, $argument:expr)*) => {{
        let given = [$($argument),*];
        js::Method::member($value, js::site!($name))?.call(&given, $name)?
    }};
}
use {get, put, run};

/// `new Interface(input, output, completer, terminal)`.
fn construct(call: &Call<'_>) -> Completion {
    let made = made_by(call, &class()?)?;
    let input = call.borrowed(0);
    if !input.is_nullish() && js::to_boolean(&get!(input, "input")) {
        let completer = get!(input, "completer");
        if is_function(&completer) {
            put!(input, "completer", calling(&completer)?);
        }
    }
    let completer = calling(call.borrowed(2))?;
    interface::start(
        &made,
        [input, call.borrowed(1), &completer, call.borrowed(3)],
    )?;
    if interface::is_dumb()? {
        let write = js::native_method("_ttyWriteDumb", 2, write_simply);
        put!(&made, "_ttyWrite", write);
    }
    Ok(made)
}

/// A completer that calls back with what it found, as one does that doesn't only take the line.
fn calling(completer: &Value) -> Completion {
    if !is_function(completer) || js::is_strictly_equal(&get!(completer, "length"), 2.0) {
        return Ok(completer.clone());
    }
    Ok(closure("", [completer], |call| {
        let [completer] = call.values();
        let found = js::call(completer, &Value::Undefined, &[call.argument(0)])?;
        js::call(call.borrowed(1), &Value::Undefined, &[Value::Null, found])
    }))
}

/// What keys do in a terminal without escape sequences.
fn write_simply(call: &Call<'_>) -> Completion {
    let (reader, text) = (call.this, call.borrowed(0));
    let (name, [has_ctrl, ..]) = edit::parts_of(call.borrowed(1))?;
    if name == "escape" {
        return Ok(Value::Undefined);
    }
    if name != "enter" {
        put!(reader, "_sawReturnAt", 0);
    }
    if has_ctrl && matches!(&*name, "c" | "d") {
        let interrupt = js::string!("SIGINT");
        if name == "c"
            && js::is_greater_than(&run!(reader, "listenerCount", interrupt.clone()), 0.0)?
        {
            run!(reader, "emit", interrupt);
        } else {
            run!(reader, "close");
        }
    } else if name == "return" {
        put!(reader, "_sawReturnAt", interface::now());
        run!(reader, "_line");
    } else if name == "enter" {
        edit::press_enter(reader)?;
    } else if let Value::String(own) = text
        && !own.is_empty()
    {
        put!(reader, "line", edit::line_of(reader)?.concat(own));
        put!(reader, "cursor", edit::cursor_of(reader)? + own.len());
        run!(reader, "_writeToOutput", text.clone());
    }
    Ok(Value::Undefined)
}

/// The signal of some options, or `undefined`.
fn signal_of(options: &Value) -> Completion {
    if is_object(options) {
        Ok(get!(options, "signal"))
    } else {
        Ok(Value::Undefined)
    }
}

/// The error of a question whose signal aborts.
fn aborted(signal: &Value) -> Completion {
    abort_error(Some(&get!(signal, "reason")))
}

/// A callback that first has nothing listen to the signal any more.
fn answering(listening: &Value, done: &Value) -> Value {
    closure("", [listening, done], |call| {
        let [listening, done] = call.values();
        dispose(listening)?;
        if done.is_nullish() {
            return Ok(Value::Undefined);
        }
        js::call(done, &Value::Undefined, &[call.argument(0)])
    })
}

/// `question(query, options, callback)`.
fn question(call: &Call<'_>) -> Completion {
    let options = call.borrowed(1);
    let mut done = if is_function(options) {
        options.clone()
    } else {
        call.argument(2)
    };
    let signal = signal_of(options)?;
    if js::to_boolean(&signal) {
        check_signal(&signal, "options.signal")?;
        if js::to_boolean(&get!(&signal, "aborted")) {
            return Ok(Value::Undefined);
        }
        let on_aborted = closure("onAbort", [call.this], |call| {
            let [reader] = call.values();
            Ok(run!(reader, "_questionCancel"))
        });
        done = answering(&on_abort(&signal, on_aborted)?, &done);
    }
    if is_function(&done) {
        run!(call.this, "_question", call.argument(0), done);
    }
    Ok(Value::Undefined)
}

/// `util.promisify(interface.question)`.
fn promised_question(call: &Call<'_>) -> Completion {
    let signal = signal_of(call.borrowed(1))?;
    let answer = js::Deferred::new();
    let promise = answer.promise();
    let has_signal = js::to_boolean(&signal);
    if has_signal && js::to_boolean(&get!(&signal, "aborted")) {
        answer.reject(aborted(&signal)?);
        return Ok(promise);
    }
    if let Err(error) = ask(call, &signal, &answer) {
        answer.reject(error.into_value());
    }
    Ok(promise)
}

fn ask(call: &Call<'_>, signal: &Value, answer: &js::Deferred) -> Completion<()> {
    let mut done = resolver(answer);
    if js::to_boolean(signal) {
        let (own, answer) = (signal.clone(), answer.clone());
        let on_aborted = js::native_closure("onAbort", move |_| {
            answer.reject(aborted(&own)?);
            Ok(Value::Undefined)
        });
        done = answering(&on_abort(signal, on_aborted)?, &done);
    }
    let options = if is_object(call.borrowed(1)) {
        call.argument(1)
    } else {
        Object::new().into()
    };
    run!(call.this, "question", call.argument(0), options, done);
    Ok(())
}

/// The function that resolves a promise.
fn resolver(answer: &js::Deferred) -> Value {
    let answer = answer.clone();
    js::native_closure("", move |call| {
        answer.resolve(call.argument(0));
        Ok(Value::Undefined)
    })
}

/// `_tabComplete(wasTab)`, with a completer that calls back.
fn complete(call: &Call<'_>) -> Completion {
    run!(call.this, "pause");
    let line = edit::line_of(call.this)?;
    let cursor = edit::cursor_of(call.this)?.min(line.len());
    let completed = closure("", [call.this, call.borrowed(0)], |call| {
        let [reader, was_tab] = call.values();
        run!(reader, "resume");
        let error = call.borrowed(0);
        if js::to_boolean(error) {
            let text = format!("Tab completion error: {}", js::inspect(error));
            run!(reader, "_writeToOutput", text.into());
        } else {
            run!(reader, "_tabCompleter", was_tab.clone(), call.argument(1));
        }
        Ok(Value::Undefined)
    });
    let head = line.substring(0, cursor);
    run!(call.this, "completer", head.into(), completed);
    Ok(Value::Undefined)
}

fn create_interface(call: &Call<'_>) -> Completion {
    js::evaluate_new(&class()?.into(), call.arguments, "Interface")
}

fn class() -> Completion<Object> {
    Ok(crate::exports!({
        let parent = interface::class()?;
        let (class, prototype) = js::native_class("Interface", 4, Some(&parent), construct)?;
        let ask = js::native_method("question", 3, question);
        if let Value::Object(ask) = &ask {
            let promised = js::native_method("question", 2, promised_question);
            let key = js::shared_symbol("nodejs.util.promisify.custom");
            ask.define_value(key, promised, Attributes::ALL);
        }
        prototype.define_value("question", ask, Attributes::ALL);
        prototype.define_functions(&[("_tabComplete", 1, complete)]);
        class
    }))
}

/// `node:readline`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        exports.define_value("Interface", class()?, Attributes::ALL);
        cursor::define(&exports);
        exports.define_functions(&[
            ("createInterface", 4, create_interface),
            ("emitKeypressEvents", 2, keys::emit_keypress_events),
        ]);
        exports.define_value("promises", promises::exports_object()?, Attributes::ALL);
        exports
    });
    Ok(exports.into())
}

/// `node:readline/promises`.
pub fn promises(_: &Call<'_>) -> Completion {
    Ok(promises::exports_object()?.into())
}
