//! `process.stdout` and `process.stderr` as streams, in the programs that do more than write to
//! them.

use std::cell::OnceCell;

use trioxide_ecma::{self as js, Call, Completion, Object, Value};

use crate::{
    access::{call, get, is, put},
    common::{closure, made_by, object, process},
    optional, streams, terminal,
    tty::{system, write_data},
};

/// `new Output(fd)`: a file or a pipe, which gets each write at once.
fn construct(call: &Call<'_>) -> Completion {
    let stream = made_by(call, &class()?)?;
    let options = object([("decodeStrings", false.into())]).into();
    streams::start_writable_side(&stream, &options)?;
    put!(&stream, "_fd", call.argument(0));
    Ok(stream)
}

fn class() -> Completion<Object> {
    Ok(crate::exports!({
        let parent = streams::writable_class()?;
        let (class, prototype) = js::native_class("Output", 1, Some(&parent), construct)?;
        prototype.define_methods(&[("_write", 3, |call| {
            let descriptor = js::to_int32(&get!(call.this, "_fd"))?;
            write_data(descriptor, call.borrowed(0), call.borrowed(1));
            js::call(call.borrowed(2), &Value::Undefined, &[])?;
            Ok(Value::Undefined)
        })]);
        class
    }))
}

fn create(descriptor: i32) -> Completion {
    let class = if system::is_terminal(descriptor) {
        terminal::output_class()?
    } else {
        class()?
    };
    let stream = js::evaluate_new(&class.into(), &[descriptor.into()], "WriteStream")?;
    if is!(&stream, "isTTY") {
        let refresh = closure("", [&stream], |call| {
            let [stream] = call.values();
            Ok(call!(stream, "_refreshSize"))
        });
        call!(&process()?, "on", "SIGWINCH", refresh);
    }
    put!(&stream, "fd", descriptor);
    put!(&stream, "_isStdio", true);
    // The system closes these when the program ends.
    let keep_open = js::native_method("keepOpen", 2, |call| {
        js::call(call.borrowed(1), &Value::Undefined, &[call.argument(0)])?;
        Ok(Value::Undefined)
    });
    put!(&stream, "_destroy", keep_open);
    let destroy = get!(&stream, "destroy");
    put!(&stream, "destroySoon", destroy);
    Ok(stream)
}

/// The two streams, `name` one of them.
fn output(call: &Call<'_>) -> Completion {
    thread_local!(static STREAMS: OnceCell<[Value; 2]> = const { OnceCell::new() });
    let known = STREAMS.with(|own| own.get().cloned());
    let [out, err] = if let Some(known) = known {
        known
    } else {
        let made = [create(1)?, create(2)?];
        js::set_console_streams(&made[0], &made[1])?;
        STREAMS.with(|own| own.get_or_init(|| made).clone())
    };
    let is_error = js::is_text(call.borrowed(0), "stderr");
    Ok(if is_error { err } else { out })
}

/// The part of `process` with them.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports!({
        optional::provide_part("process/output".into(), js::native_method("", 1, output));
        Object::new()
    });
    Ok(made.into())
}
