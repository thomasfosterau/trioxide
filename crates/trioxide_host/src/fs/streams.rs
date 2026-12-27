//! `fs.ReadStream` and `fs.WriteStream`, in the programs that name them.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Symbol, Value};

use super::{arguments, path::FilePath};
use crate::{
    access::{call, get, is, put},
    buffer,
    common::{closure, is_function, is_object, made_by, object},
    errors::{
        MAX_SAFE_INTEGER, check_boolean, check_function, check_integer, invalid_type, out_of_range,
    },
    optional, streams,
};

thread_local! {
    /// Of a stream: the functions of `node:fs` that it calls.
    static FS: Symbol = Symbol::new(Some("kFs".into()));
    /// Whether it reads or writes now, and the event for the end of that.
    static IS_BUSY: Symbol = Symbol::new(Some("kIsPerformingIO".into()));
    static IDLE: Symbol = Symbol::new(Some("kIoDone".into()));
}

/// The place in the source of a property under one of these Symbols.
macro_rules! under {
    ($key:ident) => {
        js::site!(symbol $key.with(Clone::clone))
    };
}

const READ_SIZE: f64 = 65536.0;

/// Calls a function of the file system of a stream.
macro_rules! call_system {
    ($stream:expr, $name:literal, $($argument:expr),*) => {{
        let system = js::get_v_at($stream, under!(FS))?;
        call!(&system, $name, $($argument),*)
    }};
}

fn is_handle(value: &Value) -> Completion<bool> {
    Ok(is_object(value) && is_function(&get!(value, "createReadStream")))
}

/// Calls back with what comes of a promise: `callback(error, result[name], other)`.
fn call_back(promise: &Value, callback: &Value, name: &str, other: &Value) -> Completion {
    let done = closure("", [callback, &name.into(), other], |call| {
        let [callback, name, other] = call.values();
        let mut result = name.clone();
        if js::to_boolean(name) {
            result = js::get_v(call.borrowed(0), &js::to_property_key(name)?)?;
        }
        js::call(
            callback,
            &Value::Undefined,
            &[Value::Null, result, other.clone()],
        )
    });
    let failed = closure("", [callback, other], |call| {
        let [callback, other] = call.values();
        js::call(
            callback,
            &Value::Undefined,
            &[call.argument(0), 0.into(), other.clone()],
        )
    });
    call!(promise, "then", done, failed);
    Ok(Value::Undefined)
}

/// A `FileHandle` as the functions of `node:fs` that a stream calls.
fn functions_of(handle: &Value, release: &Value) -> Object {
    let values = [handle, release];
    object([
        ("open", js::native_method("open", 0, nothing)),
        (
            "close",
            closure("close", values, |call| {
                let [handle, release] = call.values();
                js::call(release, &Value::Undefined, &[])?;
                let closed = call!(handle, "close");
                call_back(&closed, call.borrowed(1), "", &Value::Undefined)
            }),
        ),
        (
            "fsync",
            closure("fsync", values, |call| {
                let [handle, _] = call.values();
                let synced = call!(handle, "sync");
                call_back(&synced, call.borrowed(1), "", &Value::Undefined)
            }),
        ),
        (
            "read",
            closure("read", values, |call| {
                let [handle, _] = call.values();
                let [view, offset, length, position] = [1, 2, 3, 4].map(|it| call.argument(it));
                let read = call!(handle, "read", view.clone(), offset, length, position);
                call_back(&read, call.borrowed(5), "bytesRead", &view)
            }),
        ),
        (
            "write",
            closure("write", values, |call| {
                let [handle, _] = call.values();
                let [view, offset, length, position] = [1, 2, 3, 4].map(|it| call.argument(it));
                let written = call!(handle, "write", view.clone(), offset, length, position);
                call_back(&written, call.borrowed(5), "bytesWritten", &view)
            }),
        ),
        (
            "writev",
            closure("writev", values, |call| {
                let [handle, _] = call.values();
                let [views, position] = [1, 2].map(|it| call.argument(it));
                let written = call!(handle, "writev", views.clone(), position);
                call_back(&written, call.borrowed(3), "bytesWritten", &views)
            }),
        ),
    ])
}

#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn nothing(_: &Call<'_>) -> Completion {
    Ok(Value::Undefined)
}

/// What both kinds have before they are streams: where they read or write.
fn set_up(stream: &Value, path: &Value, options: &Value, flags: &'static str) -> Completion<()> {
    let descriptor = get!(options, "fd");
    let own_system = |options: &Value| -> Completion {
        let given = get!(options, "fs");
        Ok(if js::to_boolean(&given) {
            given
        } else {
            super::exports_object().into()
        })
    };
    let or = |value: Value, other: Value| if value.is_undefined() { other } else { value };
    if descriptor.is_nullish() {
        put!(stream, "fd", Value::Null);
        let system = own_system(options)?;
        js::put_value_at(stream, under!(FS), system.clone())?;
        check_function(&get!(&system, "open"), "options.fs.open")?;
        put!(stream, "path", FilePath::check(path, "path")?.value);
        put!(stream, "flags", or(get!(options, "flags"), flags.into()));
        put!(stream, "mode", or(get!(options, "mode"), 0o666.into()));
    } else if matches!(descriptor, Value::Number(_)) {
        js::put_value_at(stream, under!(FS), own_system(options)?)?;
        put!(stream, "fd", arguments::descriptor(&descriptor, "fd")?);
    } else if is_handle(&descriptor)? {
        if is!(options, "fs") {
            return Err(js::coded_error(
                ErrorKind::Error,
                "ERR_METHOD_NOT_IMPLEMENTED",
                "The FileHandle with fs method is not implemented",
            ));
        }
        let release = call!(&descriptor, "hold");
        let functions = functions_of(&descriptor, &release);
        js::put_value_at(stream, under!(FS), functions.into())?;
        let close = closure("bound close", [&get!(stream, "close"), stream], |call| {
            let [close, stream] = call.values();
            js::call(close, stream, call.arguments)
        });
        call!(&descriptor, "on", "close", close);
        let number = arguments::descriptor(&get!(&descriptor, "fd"), "fd")?;
        put!(stream, "fd", number);
    } else {
        let expected = "of type number or an instance of FileHandle";
        return Err(invalid_type("options.fd", expected, &descriptor));
    }
    let start = get!(options, "start");
    put!(stream, "start", start.clone());
    put!(stream, "pos", Value::Undefined);
    js::put_value_at(stream, under!(IS_BUSY), false.into())?;
    if !start.is_undefined() {
        check_integer(&start, "start", 0.0, MAX_SAFE_INTEGER)?;
        put!(stream, "pos", start);
    }
    Ok(())
}

/// The options of a stream, and whether it closes its file by itself.
fn own_options(given: &Value) -> Completion {
    let options = Object::new();
    js::copy_data_properties(&options, &arguments::options_object(given)?, &[])?;
    Ok(options.into())
}

fn set_auto_destroy(options: &Value) -> Completion<()> {
    let closes = match get!(options, "autoClose") {
        Value::Undefined => true.into(),
        closes => closes,
    };
    put!(options, "autoDestroy", closes);
    Ok(())
}

/// `_construct` of both.
fn open_file(call: &Call<'_>) -> Completion {
    let stream = call.this;
    let callback = call.borrowed(0);
    if matches!(get!(stream, "fd"), Value::Number(_)) {
        return js::call(callback, &Value::Undefined, &[]);
    }
    let opened = closure("", [stream, callback], |call| {
        let [stream, callback] = call.values();
        let [error, descriptor] = [call.argument(0), call.argument(1)];
        if js::to_boolean(&error) {
            js::call(callback, &Value::Undefined, &[error])?;
            return Ok(Value::Undefined);
        }
        put!(stream, "fd", descriptor.clone());
        js::call(callback, &Value::Undefined, &[])?;
        call!(stream, "emit", "open", descriptor);
        call!(stream, "emit", "ready");
        Ok(Value::Undefined)
    });
    let [path, flags, mode] = [
        get!(stream, "path"),
        get!(stream, "flags"),
        get!(stream, "mode"),
    ];
    call_system!(stream, "open", path, flags, mode, opened);
    Ok(Value::Undefined)
}

fn or(first: &Value, second: &Value) -> Value {
    if js::to_boolean(first) {
        first.clone()
    } else {
        second.clone()
    }
}

fn close_file(stream: &Value, error: &Value, callback: &Value) -> Completion<()> {
    fn close(stream: &Value, reason: &Value, callback: &Value) -> Completion<()> {
        let closed = closure("", [reason, callback], |call| {
            let [reason, callback] = call.values();
            js::call(callback, &Value::Undefined, &[or(call.borrowed(0), reason)])
        });
        call_system!(stream, "close", get!(stream, "fd"), closed);
        put!(stream, "fd", Value::Null);
        Ok(())
    }
    let descriptor = get!(stream, "fd");
    // A descriptor of 0 stays open too, as in Node.
    if !js::to_boolean(&descriptor) {
        js::call(callback, &Value::Undefined, std::slice::from_ref(error))?;
        return Ok(());
    }
    if !is!(stream, "flush") {
        return close(stream, error, callback);
    }
    let synced = closure("", [stream, error, callback], |call| {
        let [stream, error, callback] = call.values();
        close(stream, &or(error, call.borrowed(0)), callback)?;
        Ok(Value::Undefined)
    });
    call_system!(stream, "fsync", descriptor, synced);
    Ok(())
}

/// `_destroy` of both: closes a file once nothing reads or writes it.
fn destroy(call: &Call<'_>) -> Completion {
    let stream = call.this;
    let [error, callback] = [call.borrowed(0), call.borrowed(1)];
    if !js::to_boolean(&js::get_v_at(stream, under!(IS_BUSY))?) {
        close_file(stream, error, callback)?;
        return Ok(Value::Undefined);
    }
    let idle = closure("", [stream, error, callback], |call| {
        let [stream, error, callback] = call.values();
        close_file(stream, &or(error, call.borrowed(0)), callback)?;
        Ok(Value::Undefined)
    });
    call!(stream, "once", IDLE.with(Clone::clone), idle);
    Ok(Value::Undefined)
}

/// `ReadStream(path, options)`, which older code also calls on objects of its own.
fn construct_reader(call: &Call<'_>) -> Completion {
    let stream = made_by(call, call.function)?;
    let options = own_options(call.borrowed(1))?;
    if get!(&options, "highWaterMark").is_nullish() {
        put!(&options, "highWaterMark", READ_SIZE);
    }
    set_up(&stream, call.borrowed(0), &options, "r")?;
    set_auto_destroy(&options)?;
    let end = get!(&options, "end");
    put!(&stream, "end", end.clone());
    put!(&stream, "bytesRead", 0);
    if end.is_undefined() {
        put!(&stream, "end", f64::INFINITY);
    } else if !js::is_strictly_equal(&end, f64::INFINITY) {
        let last = check_integer(&end, "end", 0.0, MAX_SAFE_INTEGER)?;
        let start = get!(&stream, "start");
        if !start.is_undefined() && js::to_number(&start)? > last {
            let range = format!("<= \"end\" (here: {})", js::to_string(&end)?);
            return Err(out_of_range("start", &range, &start));
        }
    }
    streams::start_readable(&stream, &options)?;
    Ok(stream)
}

/// `_read` of a `ReadStream`.
fn read(call: &Call<'_>) -> Completion {
    let stream = call.this;
    let position = get!(stream, "pos");
    let at = match &position {
        Value::Undefined => js::to_number(&get!(stream, "bytesRead"))?,
        position => js::to_number(position)?,
    };
    let left = js::to_number(&get!(stream, "end"))? - at + 1.0;
    let length = left.min(js::to_number(call.borrowed(0))?);
    if length <= 0.0 {
        call!(stream, "push", Value::Null);
        return Ok(Value::Undefined);
    }
    js::put_value_at(stream, under!(IS_BUSY), true.into())?;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it is above 0"
    )]
    let chunk = buffer::create(vec![0; length as usize]);
    let done = closure("", [stream, &chunk], end_reading);
    let descriptor = get!(stream, "fd");
    call_system!(stream, "read", descriptor, chunk, 0, length, position, done);
    Ok(Value::Undefined)
}

fn end_reading(call: &Call<'_>) -> Completion {
    let [stream, chunk] = call.values();
    let error = call.borrowed(0);
    js::put_value_at(stream, under!(IS_BUSY), false.into())?;
    if is!(stream, "destroyed") {
        call!(stream, "emit", IDLE.with(Clone::clone), error.clone());
        return Ok(Value::Undefined);
    }
    if js::to_boolean(error) {
        if is!(stream, "autoClose") {
            call!(stream, "destroy", error.clone());
        } else {
            call!(stream, "emit", "error", error.clone());
        }
        return Ok(Value::Undefined);
    }
    let count = js::to_integer_or_infinity(call.borrowed(1))?;
    if count == 0.0 {
        call!(stream, "push", Value::Null);
        return Ok(Value::Undefined);
    }
    let position = get!(stream, "pos");
    if !position.is_undefined() {
        put!(stream, "pos", js::to_number(&position)? + count);
    }
    let read = js::to_number(&get!(stream, "bytesRead"))? + count;
    put!(stream, "bytesRead", read);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a count of bytes"
    )]
    let taken = js::with_bytes(chunk, |bytes| {
        let count = count as usize;
        (count < bytes.len()).then(|| bytes[..count].to_vec())
    });
    let chunk = match taken.flatten() {
        Some(bytes) => buffer::create(bytes),
        None => chunk.clone(),
    };
    call!(stream, "push", chunk);
    Ok(Value::Undefined)
}

/// `WriteStream(path, options)`, which older code also calls on objects of its own.
fn construct_writer(call: &Call<'_>) -> Completion {
    let stream = made_by(call, call.function)?;
    let options = own_options(call.borrowed(1))?;
    put!(&options, "decodeStrings", true);
    set_up(&stream, call.borrowed(0), &options, "w")?;
    set_auto_destroy(&options)?;
    let system = js::get_v_at(&stream, under!(FS))?;
    let (write, writes_many) = (get!(&system, "write"), is!(&system, "writev"));
    let writes_one = js::to_boolean(&write);
    if !writes_one && !writes_many {
        return Err(invalid_type("options.fs.write", "of type function", &write));
    }
    let flush = match get!(&options, "flush") {
        flush if flush.is_nullish() => false.into(),
        flush => flush,
    };
    put!(&stream, "flush", flush.clone());
    check_boolean(&flush, "options.flush")?;
    if !writes_one {
        put!(&stream, "_write", Value::Null);
    }
    if !writes_many {
        put!(&stream, "_writev", Value::Null);
    }
    put!(&stream, "bytesWritten", 0);
    streams::start_writable_side(&stream, &options)?;
    let encoding = get!(&options, "encoding");
    if js::to_boolean(&encoding) {
        call!(&stream, "setDefaultEncoding", encoding);
    }
    Ok(stream)
}

/// What is left of a write, since a file may take a part at a time.
struct Writing {
    stream: Value,
    callback: Value,
    rest: RefCell<Vec<Value>>,
    /// Where the first byte goes, unless that is where the file is.
    start: Option<f64>,
    size: f64,
    left: Cell<f64>,
    /// How often nothing was written, one after the other.
    stalls: Cell<u32>,
}

impl Writing {
    fn end(&self, error: Value) -> Completion {
        let stream = &self.stream;
        js::put_value_at(stream, under!(IS_BUSY), false.into())?;
        js::call(
            &self.callback,
            &Value::Undefined,
            std::slice::from_ref(&error),
        )?;
        if is!(stream, "destroyed") {
            call!(stream, "emit", IDLE.with(Clone::clone), error);
        }
        Ok(Value::Undefined)
    }

    fn fail(&self, code: &str, message: &str) -> Completion {
        self.end(js::coded_error(ErrorKind::Error, code, message).into_value())
    }

    fn has_written(self: &Rc<Self>, call: &Call<'_>) -> Completion {
        let error = call.borrowed(0);
        let has_failed = js::to_boolean(error);
        if has_failed && !js::is_text(&get!(error, "code"), "EAGAIN") {
            return self.end(error.clone());
        }
        let count = if has_failed {
            0.0
        } else {
            js::to_number(call.borrowed(1))?
        };
        let stream = &self.stream;
        if is!(stream, "destroyed") {
            let message = "Cannot call write after a stream was destroyed";
            return self.fail("ERR_STREAM_DESTROYED", message);
        }
        let written = js::to_number(&get!(stream, "bytesWritten"))? + count;
        put!(stream, "bytesWritten", written);
        self.left.update(|left| left - count);
        self.stalls
            .update(|stalls| if count > 0.0 { 0 } else { stalls + 1 });
        if self.left.get() == 0.0 {
            return self.end(Value::Undefined);
        }
        if self.stalls.get() > 5 {
            return self.fail("ERR_SYSTEM_ERROR", "A system error occurred: write failed");
        }
        let rest = self.rest.take();
        let whole = match &rest[..] {
            [only] => only.clone(),
            many => buffer::create(
                many.iter()
                    .flat_map(|it| js::with_bytes(it, <[u8]>::to_vec).unwrap_or_default())
                    .collect(),
            ),
        };
        self.rest.replace(vec![call!(&whole, "subarray", count)]);
        self.go_on()
    }

    fn go_on(self: &Rc<Self>) -> Completion {
        let stream = &self.stream;
        let own = self.clone();
        let done = js::native_closure("", move |call| own.has_written(call));
        let left = self.left.get();
        let position = self.start.map(|start| start + self.size - left);
        let position = position.map_or(Value::Undefined, Value::from);
        let descriptor = get!(stream, "fd");
        let rest = self.rest.borrow().clone();
        let system = js::get_v_at(stream, under!(FS))?;
        match &rest[..] {
            [only] if is!(&system, "write") => {
                call!(
                    &system,
                    "write",
                    descriptor,
                    only.clone(),
                    0,
                    left,
                    position,
                    done
                );
            }
            _ => {
                let rest = js::create_array_from_list(rest);
                call!(&system, "writev", descriptor, rest, position, done);
            }
        }
        Ok(Value::Undefined)
    }
}

fn write_all(stream: &Value, chunks: Vec<Value>, callback: Value) -> Completion {
    let mut size = 0.0;
    for chunk in &chunks {
        size += js::to_number(&get!(chunk, "length"))?;
    }
    let start = match get!(stream, "pos") {
        Value::Undefined => None,
        start => Some(js::to_number(&start)?),
    };
    if let Some(start) = start {
        put!(stream, "pos", start + size);
    }
    js::put_value_at(stream, under!(IS_BUSY), true.into())?;
    let writing = Writing {
        stream: stream.clone(),
        callback,
        rest: RefCell::new(chunks),
        start,
        size,
        left: Cell::new(size),
        stalls: Cell::new(0),
    };
    Rc::new(writing).go_on()
}

fn write_many(call: &Call<'_>) -> Completion {
    let mut chunks = Vec::new();
    for entry in js::create_list_from_array_like(call.borrowed(0))? {
        chunks.push(get!(&entry, "chunk"));
    }
    write_all(call.this, chunks, call.argument(1))
}

fn close_reader(call: &Call<'_>) -> Completion {
    if is_function(call.borrowed(0)) {
        streams::finished_any(call.this, &Value::Undefined, call.borrowed(0))?;
    }
    call!(call.this, "destroy");
    Ok(Value::Undefined)
}

fn close_writer(call: &Call<'_>) -> Completion {
    let stream = call.this;
    let callback = call.borrowed(0);
    if js::to_boolean(callback) {
        if is!(stream, "closed") {
            let callback = callback.clone();
            js::next_tick(move || js::call(&callback, &Value::Undefined, &[]));
            return Ok(Value::Undefined);
        }
        call!(stream, "on", "close", callback.clone());
    }
    if !is!(stream, "autoClose") {
        call!(stream, "on", "finish", get!(stream, "destroy"));
    }
    call!(stream, "end");
    Ok(Value::Undefined)
}

/// `autoClose` and `pending`, of which the first is in the state of the stream.
macro_rules! define_getters {
    ($prototype:expr, $state:literal) => {
        $prototype.define_accessor(
            "autoClose",
            |call| Ok(get!(&get!(call.this, $state), "autoDestroy")),
            Some(|call| {
                put!(&get!(call.this, $state), "autoDestroy", call.argument(0));
                Ok(Value::Undefined)
            }),
            Attributes::NONE,
        );
        $prototype.define_accessor(
            "pending",
            |call| Ok(js::is_strictly_equal(&get!(call.this, "fd"), &Value::Null).into()),
            None,
            Attributes::CONFIGURABLE,
        );
    };
}

fn make_classes() -> Completion<Object> {
    let parent = streams::readable_class()?;
    let made = js::native_class("ReadStream", 2, Some(&parent), construct_reader)?;
    let (reader, prototype) = made;
    prototype.define_functions(&[
        ("_construct", 1, open_file),
        ("_read", 1, read),
        ("_destroy", 2, destroy),
        ("close", 1, close_reader),
    ]);
    define_getters!(prototype, "_readableState");
    let parent = streams::writable_class()?;
    let made = js::native_class("WriteStream", 2, Some(&parent), construct_writer)?;
    let (writer, prototype) = made;
    prototype.define_functions(&[
        ("_construct", 1, open_file),
        ("_write", 3, |call| {
            write_all(call.this, vec![call.argument(0)], call.argument(2))
        }),
        ("_writev", 2, write_many),
        ("_destroy", 2, destroy),
        ("close", 1, close_writer),
    ]);
    let end = get!(&(&prototype).into(), "end");
    prototype.define_value("destroySoon", end, Attributes::ALL);
    define_getters!(prototype, "_writableState");
    Ok(object([
        ("ReadStream", reader.into()),
        ("WriteStream", writer.into()),
    ]))
}

/// Adds the classes to `node:fs`.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports!({
        optional::provide_part("streams".into(), make_classes()?.into());
        Object::new()
    });
    Ok(made.into())
}
