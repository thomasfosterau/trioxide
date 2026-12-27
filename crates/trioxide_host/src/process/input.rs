//! `process.stdin`.

use std::cell::RefCell;

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, Value};

use crate::{
    access::{call, get, put},
    common::{closure, object},
    errors::failed_call,
    net, optional, streams, tcp, terminal,
    tty::system,
};

thread_local!(static INPUT: RefCell<Value> = const { RefCell::new(Value::Undefined) });

fn readable(options: &Object) -> Completion {
    let class = streams::readable_class()?.into();
    js::evaluate_new(&class, &[options.into()], "Readable")
}

/// The end at once, where there is no input.
fn nothing() -> Completion {
    let read = js::native_method("read", 0, |_| Ok(Value::Undefined));
    let stream = readable(&object([("read", read)]))?;
    call!(&stream, "push", Value::Null);
    Ok(stream)
}

/// What a file has: an error, some data or its end.
fn receive(call: &Call<'_>) -> Completion {
    let [stream, handle] = call.values();
    let data = call.borrowed(0);
    if js::is_array(data)? {
        let error = failed_call(data, "read", Value::Undefined, Value::Undefined)?;
        call!(stream, "destroy", error);
    } else if data.is_undefined() {
        tcp::close_handle(tcp::number(handle), Value::Undefined);
        call!(stream, "push", Value::Null);
    } else if !js::to_boolean(&call!(stream, "push", data.clone())) {
        tcp::stop_reading(tcp::number(handle));
    }
    Ok(Value::Undefined)
}

/// A file, which stays open after its end.
fn file_stream(handle: &Value) -> Completion {
    let read = closure("read", [handle], |call| {
        let [handle] = call.values();
        let own = closure("", [call.this, handle], receive);
        tcp::start_reading(tcp::number(handle), || own);
        Ok(Value::Undefined)
    });
    readable(&object([
        ("autoDestroy", false.into()),
        ("highWaterMark", 65536.into()),
        ("read", read),
    ]))
}

fn create() -> Completion {
    if system::is_terminal(0) {
        return js::evaluate_new(&terminal::input_class()?.into(), &[0.into()], "ReadStream");
    }
    let handle = tcp::open_descriptor(0);
    if !matches!(handle, Value::Number(_)) {
        return nothing();
    }
    if system::is_file(0) {
        return file_stream(&handle);
    }
    let options = object([
        ("handle", handle),
        ("readable", true.into()),
        ("writable", false.into()),
        ("pauseOnCreate", true.into()),
    ]);
    js::evaluate_new(&net::socket()?.into(), &[options.into()], "Socket")
}

/// What is paused doesn't keep the program running.
#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn on_pause(call: &Call<'_>) -> Completion {
    let input = call.this.clone();
    js::next_tick(move || {
        if !js::to_boolean(&get!(&input, "readableFlowing")) {
            put!(&get!(&input, "_readableState"), "reading", false);
            if js::instanceof_operator(&input, &net::socket()?.into())? {
                net::socket::hold_reading(&input)?;
            }
        }
        Ok(Value::Undefined)
    });
    Ok(Value::Undefined)
}

fn input(_: &Call<'_>) -> Completion {
    let known = INPUT.with_borrow(Clone::clone);
    if !known.is_undefined() {
        return Ok(known);
    }
    let input = create()?;
    put!(&input, "fd", 0);
    call!(&input, "on", "pause", js::native_method("", 0, on_pause));
    INPUT.set(input.clone());
    Ok(input)
}

/// What a worker reads, whose owner has the program's input.
fn set_input(call: &Call<'_>) -> Completion {
    let stream = match call.argument(0) {
        Value::Undefined => nothing()?,
        stream => stream,
    };
    put!(&stream, "fd", 0);
    INPUT.set(stream);
    Ok(Value::Undefined)
}

/// The part of `process` with it.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports!({
        let own = Object::new();
        own.define_value("input", js::native_method("", 0, input), Attributes::ALL);
        optional::provide_part("process/input".into(), get!(&(&own).into(), "input"));
        let set = js::native_method("", 1, set_input);
        optional::provide_part("process/set_input".into(), set);
        own
    });
    Ok(made.into())
}
