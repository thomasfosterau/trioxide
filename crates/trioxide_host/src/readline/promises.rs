//! `node:readline/promises`.

use std::cell::{Cell, RefCell};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Face, Header, Object, Value, ValueLink,
};

use super::{aborted, answering, get, interface, put, resolver, run};
use crate::{
    common::{closure, made_by, needs_new},
    cursor,
    errors::{MAX_SAFE_INTEGER, check_boolean, check_integer, invalid_type},
    events::{on_abort, waiting::check_signal},
    hidden::state,
};

/// `new Interface(input, output, completer, terminal)`.
fn construct(call: &Call<'_>) -> Completion {
    needs_new(call, "Interface")?;
    let made = made_by(call, &class()?)?;
    interface::start(&made, [0, 1, 2, 3].map(|index| call.borrowed(index)))?;
    Ok(made)
}

/// `question(query, options)`.
#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn question(call: &Call<'_>) -> Completion {
    let answer = js::Deferred::new();
    let promise = answer.promise();
    if let Err(error) = ask(call, &answer) {
        answer.reject(error.into_value());
    }
    Ok(promise)
}

fn ask(call: &Call<'_>, answer: &js::Deferred) -> Completion<()> {
    let options = call.borrowed(1);
    let signal = if options.is_nullish() {
        Value::Undefined
    } else {
        get!(options, "signal")
    };
    let mut done = resolver(answer);
    let own = answer.clone();
    let reject = js::native_closure("", move |call| {
        own.reject(call.argument(0));
        Ok(Value::Undefined)
    });
    if js::to_boolean(&signal) {
        check_signal(&signal, "options.signal")?;
        if js::to_boolean(&get!(&signal, "aborted")) {
            answer.reject(aborted(&signal)?);
            return Ok(());
        }
        let on_aborted = closure("onAbort", [call.this, &signal, &reject], |call| {
            let [reader, signal, reject] = call.values();
            run!(reader, "_questionCancel");
            js::call(reject, &Value::Undefined, &[aborted(signal)?])
        });
        done = answering(&on_abort(&signal, on_aborted)?, &done);
    }
    put!(call.this, "_questionReject", reject);
    run!(call.this, "_question", call.argument(0), done);
    Ok(())
}

fn class() -> Completion<Object> {
    Ok(crate::exports!({
        let parent = interface::class()?;
        let (class, prototype) = js::native_class("Interface", 4, Some(&parent), construct)?;
        prototype.define_methods(&[("question", 1, question)]);
        class
    }))
}

/// What a `Readline` keeps.
#[derive(Default)]
pub(crate) struct Commands {
    header: Header,
    face: Face,
    stream: ValueLink,
    is_automatic: Cell<bool>,
    waiting: RefCell<String>,
}

state!(
    Commands,
    COMMANDS,
    COMMANDS_CLASS,
    [stream],
    |_this, _links| {}
);

macro_rules! commands {
    ($object:expr) => {
        js::instance_behind::<Commands>(&js::get_v_at(
            $object,
            js::site!(symbol COMMANDS.with(Clone::clone)),
        )?)
        .ok_or_else(|| js::type_error("The value is not a Readline"))?
    };
}

/// `new Readline(stream, options)`.
fn construct_commands(call: &Call<'_>) -> Completion {
    needs_new(call, "Readline")?;
    let (stream, options) = (call.borrowed(0), call.borrowed(1));
    let is_writable =
        !stream.is_nullish() && js::is_strictly_equal(&get!(stream, "writable"), true);
    if !is_writable {
        return Err(invalid_type("stream", "an instance of Writable", stream));
    }
    let own = Commands::default();
    if !options.is_nullish() {
        let is_automatic = get!(options, "autoCommit");
        if !is_automatic.is_nullish() {
            let is_automatic = check_boolean(&is_automatic, "options.autoCommit")?;
            own.is_automatic.set(is_automatic);
        }
    }
    let made = made_by(call, &commands()?)?;
    let own = own.put_into(&made);
    own.link_value(|it| &it.stream, stream.clone());
    Ok(made)
}

fn add(call: &Call<'_>, sequence: &str) -> Completion {
    let own = commands!(call.this);
    if own.is_automatic.get() {
        let (stream, sequence) = (own.stream.get(), Value::from(sequence));
        js::next_tick(move || Ok(run!(&stream, "write", sequence)));
    } else {
        own.waiting.borrow_mut().push_str(sequence);
    }
    Ok(call.this.clone())
}

fn check_any(value: &Value, name: &str) -> Completion<f64> {
    check_integer(value, name, -MAX_SAFE_INTEGER, MAX_SAFE_INTEGER)
}

fn cursor_to(call: &Call<'_>) -> Completion {
    let x = check_any(call.borrowed(0), "x")?;
    let y = call.borrowed(1);
    if y.is_nullish() {
        return add(call, &cursor::to_column(x));
    }
    add(call, &cursor::to_position(x, check_any(y, "y")?))
}

fn move_cursor(call: &Call<'_>) -> Completion {
    let (dx, dy) = (call.borrowed(0), call.borrowed(1));
    if !js::to_boolean(dx) && !js::to_boolean(dy) {
        return Ok(call.this.clone());
    }
    let sequence = cursor::moving(check_any(dx, "dx")?, check_any(dy, "dy")?);
    add(call, &sequence)
}

fn clear_line(call: &Call<'_>) -> Completion {
    let direction = check_integer(call.borrowed(0), "dir", -1.0, 1.0)?;
    add(call, cursor::clearing_line(direction))
}

fn commit(call: &Call<'_>) -> Completion {
    let own = commands!(call.this);
    let done = js::Deferred::new();
    let promise = done.promise();
    let sequence = own.waiting.take();
    let stream = own.stream.get();
    run!(&stream, "write", sequence.into(), resolver(&done));
    Ok(promise)
}

fn commands() -> Completion<Object> {
    Ok(crate::exports!({
        let (class, prototype) = js::native_class("Readline", 1, None, construct_commands)?;
        prototype.define_methods(&[
            ("cursorTo", 1, cursor_to),
            ("moveCursor", 2, move_cursor),
            ("clearLine", 1, clear_line),
            ("clearScreenDown", 0, |call| add(call, cursor::CLEAR_DOWN)),
            ("commit", 0, commit),
            ("rollback", 0, |call| {
                commands!(call.this).waiting.take();
                Ok(call.this.clone())
            }),
        ]);
        class
    }))
}

fn create_interface(call: &Call<'_>) -> Completion {
    js::evaluate_new(&class()?.into(), call.arguments, "Interface")
}

pub(super) fn exports_object() -> Completion<Object> {
    Ok(crate::exports!({
        let exports = Object::new();
        exports.define_value("Interface", class()?, Attributes::ALL);
        exports.define_value("Readline", commands()?, Attributes::ALL);
        exports.define_functions(&[("createInterface", 4, create_interface)]);
        exports
    }))
}
