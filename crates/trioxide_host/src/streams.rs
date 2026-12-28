//! `native:streams`: what `node:stream` does for each chunk, and what streams keep for themselves.
//!
//! Streams are ordinary objects, as programs extend, patch and inspect them. Their states are
//! structs, which `_readableState` and `_writableState` show. As in Node, streams call their
//! own methods (`_read`, `emit`, `destroy`) by name, so that a program can replace any.

pub(crate) mod classes;
mod failures;
pub(crate) mod finished;
pub(crate) mod iterate;
mod legacy;
mod operators;
mod pipe;
pub(crate) mod pipeline;
mod readable;
mod state;
mod web;
mod writable;

use trioxide_ecma::{
    self as js, Binding, Call, Completion, FunctionKind, Instance, PropertyKey, Value,
};

#[cfg(any(
    feature = "fs_streams",
    feature = "http1",
    feature = "process_input",
    feature = "test_runner",
    feature = "worker_stdio"
))]
pub(crate) use self::classes::readable_class;
#[cfg(any(feature = "fs_streams", feature = "http1", feature = "test_runner"))]
pub(crate) use self::classes::start_readable;
#[cfg(feature = "http1")]
pub(crate) use self::classes::start_readable_with_mark;
#[cfg(any(feature = "compression", feature = "test_runner"))]
pub(crate) use self::classes::start_transform;
#[cfg(any(feature = "fs_streams", feature = "process_output"))]
pub(crate) use self::classes::start_writable_side;
#[cfg(any(feature = "http1", feature = "test_runner"))]
pub(crate) use self::classes::stream_class;
#[cfg(any(
    feature = "compression",
    feature = "crypto_streams",
    feature = "test_runner"
))]
pub(crate) use self::classes::transform;
#[cfg(any(
    feature = "crypto_streams",
    feature = "fs_streams",
    feature = "process_output"
))]
pub(crate) use self::classes::writable_class;
#[cfg(any(feature = "compression", feature = "net"))]
pub(crate) use self::classes::{Class, constructed_by};
pub use self::classes::{exports, promises as promises_exports};
#[cfg(any(feature = "compression", feature = "fs_streams"))]
pub(crate) use self::finished::finished_any;
#[cfg(not(feature = "http1"))]
use self::state::ReadableState;
#[cfg(feature = "net")]
pub(crate) use self::{
    classes::{duplex, start_duplex},
    readable::{pause, resume},
};
use crate::{
    buffer,
    functions::{function_of, is_function},
};

type Readable = Instance<ReadableState>;
type Writable = Instance<WritableState>;

/// The state of the readable side of a stream, if it has one of ours.
macro_rules! readable_of {
    ($stream:expr) => {
        js::instance_behind::<$crate::streams::ReadableState>(&js::get_v_at(
            $stream,
            js::site!("_readableState"),
        )?)
    };
}

/// The state of the writable side of a stream, if it has one of ours.
macro_rules! writable_of {
    ($stream:expr) => {
        js::instance_behind::<$crate::streams::WritableState>(&js::get_v_at(
            $stream,
            js::site!("_writableState"),
        )?)
    };
}

/// `stream.emit(name, …)`.
macro_rules! emit {
    ($stream:expr, $name:literal) => {
        $crate::events::emit_at($stream, js::site!($name), $name, &[])
    };
    ($stream:expr, $name:literal, $argument:expr $(,)?) => {
        $crate::events::emit_at(
            $stream,
            js::site!($name),
            $name,
            ::std::slice::from_ref(&$argument),
        )
    };
    ($stream:expr, $name:literal $(, $argument:expr)+ $(,)?) => {
        $crate::events::emit_at(
            $stream,
            js::site!($name),
            $name,
            &[$($argument),+],
        )
    };
}

/// Whether `stream.listenerCount(name)` is more than 0.
macro_rules! has_listeners {
    ($stream:expr, $name:literal) => {
        $crate::events::has_listener($stream, js::site!($name), $name)?
    };
}

/// `stream.on(event, listener)`, or another method that adds one.
macro_rules! listen {
    ($stream:expr, $method:literal, $event:literal, $listener:expr) => {
        js::Method::member($stream, js::site!($method))?
            .call(&[js::string!($event), $listener.clone()], $method)?
    };
}

/// `stream.removeListener(event, listener)`.
macro_rules! unlisten {
    ($stream:expr, $event:literal, $listener:expr) => {
        listen!($stream, "removeListener", $event, $listener)
    };
}

#[cfg(feature = "http1_client")]
pub(crate) use self::finished::{off_abort_of, on_abort_of};
#[cfg(not(feature = "http2"))]
use self::state::WritableState;
#[cfg(feature = "http2")]
pub(crate) use self::state::WritableState;
#[cfg(feature = "http1")]
pub(crate) use self::{
    finished::finished_once,
    state::{Flow, ReadableState},
};
pub(crate) use emit;
pub(crate) use readable_of;
#[cfg(not(feature = "http2"))]
use writable_of;
#[cfg(feature = "http2")]
pub(crate) use writable_of;
use {has_listeners, listen, unlisten};

/// What still waits to be written to a stream, as chunks and their encodings.
#[cfg(feature = "net")]
pub(crate) fn waiting_chunks(stream: &Value) -> Completion<Vec<(Value, Value)>> {
    let state = writable_of!(stream);
    Ok(state.map_or_else(Vec::new, |state| {
        let waiting = state.buffered.0.borrow();
        let own = waiting.iter();
        own.map(|it| (it.chunk.clone(), it.encoding.clone()))
            .collect()
    }))
}

/// The error for a method of a stream that is called on something else.
#[cold]
fn not_a_stream() -> js::Throw {
    js::type_error("The value is not a stream")
}

/// How much of a buffer a chunk takes.
fn length_of(chunk: &Value, object_mode: bool) -> Completion<f64> {
    if object_mode {
        return Ok(1.0);
    }
    #[expect(clippy::cast_precision_loss, reason = "no chunk is that long")]
    let count = |length: usize| length as f64;
    if let Value::String(text) = chunk {
        return Ok(count(text.len()));
    }
    match js::with_bytes(chunk, <[u8]>::len) {
        Some(length) => Ok(count(length)),
        None => js::to_number(&js::get_v_at(chunk, js::site!("length"))?),
    }
}

/// `chunk` as a `Buffer`, or nothing if it isn't an array of bytes.
fn to_buffer(chunk: &Value) -> Completion<Option<Value>> {
    if chunk.as_object().is_none() {
        return Ok(None);
    }
    if buffer::is_plain(chunk)? || buffer::is_buffer(chunk)? {
        return Ok(Some(chunk.clone()));
    }
    if !js::is_uint8_array(chunk) {
        return Ok(None);
    }
    let from = js::get_v_at(&buffer::constructor().into(), js::site!("from"))?;
    let part = |name| js::get_v(chunk, &PropertyKey::from(name));
    let view = [part("buffer")?, part("byteOffset")?, part("byteLength")?];
    js::call(&from, &buffer::constructor().into(), &view).map(Some)
}

/// Notes what went wrong first.
fn note_error(readable: Option<&Readable>, writable: Option<&Writable>, error: &Value) {
    if let Some(state) = writable
        && !js::to_boolean(state.errored.peek())
    {
        state.link_value(|it| &it.errored, error.clone());
    }
    if let Some(state) = readable
        && !js::to_boolean(state.errored.peek())
    {
        state.link_value(|it| &it.errored, error.clone());
    }
}

/// What happens when a stream has an error.
fn fail(stream: &Value, error: Value, is_sync: bool) -> Completion<()> {
    let (readable, writable) = (readable_of!(stream), writable_of!(stream));
    if readable.is_none() && writable.is_none() {
        return legacy::fail_other(stream, error, is_sync);
    }
    let (r, w) = (readable.as_ref(), writable.as_ref());
    if r.is_some_and(|it| it.destroyed.get()) || w.is_some_and(|it| it.destroyed.get()) {
        return Ok(());
    }
    if r.is_some_and(|it| it.auto_destroy.get()) || w.is_some_and(|it| it.auto_destroy.get()) {
        js::Method::member(stream, js::site!("destroy"))?.call(&[error], "stream.destroy")?;
        return Ok(());
    }
    note_error(r, w, &error);
    if is_sync {
        let stream = stream.clone();
        js::next_tick(move || {
            emit_error(&stream, readable.as_ref(), writable.as_ref(), &error)?;
            Ok(Value::Undefined)
        });
        return Ok(());
    }
    emit_error(stream, r, w, &error)
}

fn emit_error(
    stream: &Value,
    readable: Option<&Readable>,
    writable: Option<&Writable>,
    error: &Value,
) -> Completion<()> {
    let is_emitted = readable.is_some_and(|it| it.error_emitted.get())
        || writable.is_some_and(|it| it.error_emitted.get());
    if is_emitted {
        return Ok(());
    }
    if let Some(state) = readable {
        state.error_emitted.set(true);
    }
    if let Some(state) = writable {
        state.error_emitted.set(true);
    }
    crate::events::emit_at(
        stream,
        js::site!("error"),
        "error",
        std::slice::from_ref(error),
    )?;
    Ok(())
}

fn emit_close(
    stream: &Value,
    readable: Option<&Readable>,
    writable: Option<&Writable>,
) -> Completion<()> {
    if let Some(state) = readable {
        state.close_emitted.set(true);
    }
    if let Some(state) = writable {
        state.close_emitted.set(true);
    }
    if readable.is_some_and(|it| it.emit_close.get())
        || writable.is_some_and(|it| it.emit_close.get())
    {
        emit!(stream, "close")?;
    }
    Ok(())
}

/// `destroy(error, callback)` of every stream.
pub fn destroy(call: &Call<'_>) -> Completion {
    let (stream, error, callback) = (call.this, call.borrowed(0), call.borrowed(1));
    let (readable, writable) = (readable_of!(stream), writable_of!(stream));
    let (r, w) = (readable.as_ref(), writable.as_ref());
    if r.is_none() && w.is_none() {
        return Err(not_a_stream());
    }
    if let Some(state) = w
        && !state.destroyed.get()
        && (!state.buffered.is_empty() || !state.waiting.0.borrow().is_empty())
    {
        let state = state.clone();
        js::next_tick(move || writable::fail_buffered(&state).map(|()| Value::Undefined));
    }
    if r.is_some_and(|it| it.destroyed.get()) || w.is_some_and(|it| it.destroyed.get()) {
        if !is_nullish(callback) {
            js::call(callback, &Value::Undefined, &[])?;
        }
        return Ok(stream.clone());
    }
    if js::to_boolean(error) {
        note_error(r, w, error);
    }
    if let Some(state) = w {
        state.destroyed.set(true);
    }
    if let Some(state) = r {
        state.destroyed.set(true);
    }
    let is_constructed = match (w, r) {
        (Some(state), _) => state.constructed.get(),
        (None, Some(state)) => state.constructed.get(),
        (None, None) => true,
    };
    if is_constructed {
        destroy_now(stream, error, callback)?;
        return Ok(stream.clone());
    }
    let destroy = js::function_create(
        FunctionKind::Method,
        &js::key!(""),
        1,
        js::captured([], [stream, error, callback], []),
        |call| {
            let [stream, error, callback] = call.values();
            let reason = call.borrowed(0);
            let error = if is_nullish(reason) { error } else { reason };
            destroy_now(stream, error, callback)?;
            Ok(Value::Undefined)
        },
    );
    js::Method::member(stream, js::site!("once"))?
        .call(&[js::string!("constructed"), destroy.into()], "stream.once")?;
    Ok(stream.clone())
}

fn destroy_now(stream: &Value, error: &Value, callback: &Value) -> Completion<()> {
    let is_called = Binding::new(false.into());
    let done = js::function_create(
        FunctionKind::Method,
        &js::key!("onDestroy"),
        1,
        js::captured([&is_called], [stream, callback], []),
        |call| {
            let [is_called] = call.captures();
            let [stream, callback] = call.values();
            on_destroy(is_called, stream, callback, call.borrowed(0))?;
            Ok(Value::Undefined)
        },
    );
    let given = if js::to_boolean(error) {
        error.clone()
    } else {
        Value::Null
    };
    let result = js::Method::member(stream, js::site!("_destroy"))
        .and_then(|it| it.call(&[given, done.into()], "stream._destroy"));
    match result {
        Ok(_) => Ok(()),
        Err(failure) => on_destroy(&is_called, stream, callback, failure.value()),
    }
}

/// What `_destroy` calls back.
fn on_destroy(
    is_called: &Binding,
    stream: &Value,
    callback: &Value,
    failure: &Value,
) -> Completion<()> {
    if js::to_boolean(&is_called.value()) {
        return Ok(());
    }
    is_called.initialize(true.into());
    let (readable, writable) = (readable_of!(stream), writable_of!(stream));
    let is_failure = js::to_boolean(failure);
    if is_failure {
        note_error(readable.as_ref(), writable.as_ref(), failure);
    }
    if let Some(state) = &writable {
        state.closed.set(true);
    }
    if let Some(state) = &readable {
        state.closed.set(true);
    }
    if !is_nullish(callback) {
        js::call(callback, &Value::Undefined, std::slice::from_ref(failure))?;
    }
    let stream = stream.clone();
    let failure = is_failure.then(|| failure.clone());
    js::next_tick(move || {
        let (r, w) = (readable.as_ref(), writable.as_ref());
        if let Some(failure) = failure {
            emit_error(&stream, r, w, &failure)?;
        }
        emit_close(&stream, r, w)?;
        Ok(Value::Undefined)
    });
    Ok(())
}

fn is_nullish(value: &Value) -> bool {
    matches!(value, Value::Undefined | Value::Null)
}
