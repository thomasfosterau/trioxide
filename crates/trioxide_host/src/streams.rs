//! `native:streams`: what `node:stream` does for each chunk, and what streams keep for themselves.
//!
//! Streams are ordinary objects, as programs extend, patch and inspect them. Their states are
//! structs, which `_readableState` and `_writableState` show. As in Node, streams call their
//! own methods (`_read`, `emit`, `destroy`) by name, so that a program can replace any.
//!
//! The constructors are in `stream.ts`.

mod finished;
mod iterate;
mod operators;
mod pipe;
mod pipeline;
mod readable;
mod state;
mod writable;

use trioxide_ecma::{
    self as js, Binding, Call, Completion, Cyclic, FunctionKind, Instance, Kept, Nullable,
    PropertyKey, Value,
};

use self::state::{READABLE_STATES, ReadableState, WRITABLE_STATES, WritableState};
pub use self::{
    finished::when_finished,
    iterate::{async_iterator, iterator, readable_from},
    operators::{
        drop_chunks, every, filter, find, flat_map, for_each, map, reduce, some, take, to_array,
    },
    pipe::{pipe, unpipe},
    pipeline::{
        add_abort_signal, destroy_any, finished_promise, is_destroyed, is_writable, pipeline,
        pipeline_promise,
    },
    readable::{
        emitted_end, get_readable, get_readable_aborted, is_paused, on, pause, push, read,
        read_more, readable_state, resume, set_encoding, transform_read, transform_write, unshift,
        update_listening,
    },
    writable::{
        continue_writing, cork, end, get_need_drain, get_writable, get_writable_aborted, uncork,
        writable_state, write,
    },
};

/// What this needs of the modules around it.
struct Shared {
    /// Functions that make errors, by name.
    failures: Value,
    /// `EventEmitter.prototype.listenerCount`
    listener_count: Value,
    /// `Stream.prototype`
    parent: Value,
    /// `StringDecoder`
    decoder: Value,
    /// Makes a `Buffer` of what is one of another kind, or returns `undefined`.
    to_buffer: Value,
    /// `fail(stream, error, isSync)` for streams of other libraries.
    fail: Value,
    /// Returns `streams/web`, if the program has web streams.
    web: Value,
    /// `new AbortController()`, or `undefined` in programs without such controllers.
    controller: Value,
    /// Whether a stream is one of the process's own, which others don't end.
    is_standard: Value,
    set: Value,
    buffer: Value,
    readable: Value,
    pass_through: Value,
}

thread_local! {
    static SHARED: std::cell::RefCell<Option<std::rc::Rc<Shared>>> =
        const { std::cell::RefCell::new(None) };
}

fn shared() -> std::rc::Rc<Shared> {
    let shared = SHARED.with_borrow(Clone::clone);
    shared.expect("`stream.ts` calls `set_up` first")
}

/// `set_up({ … })`, with what [`Shared`] has.
pub fn set_up(call: &Call<'_>) -> Completion {
    let given = call.borrowed(0);
    let shared = Shared {
        failures: js::get_v_at(given, js::site!("failures"))?,
        listener_count: js::get_v_at(given, js::site!("listenerCount"))?,
        parent: js::get_v_at(given, js::site!("parent"))?,
        decoder: js::get_v_at(given, js::site!("StringDecoder"))?,
        to_buffer: js::get_v_at(given, js::site!("toBuffer"))?,
        fail: js::get_v_at(given, js::site!("fail"))?,
        web: js::get_v_at(given, js::site!("web"))?,
        is_standard: js::get_v_at(given, js::site!("isStandard"))?,
        controller: js::get_v_at(given, js::site!("controller"))?,
        set: js::get_v_at(given, js::site!("Set"))?,
        buffer: js::get_v_at(given, js::site!("Buffer"))?,
        readable: js::get_v_at(given, js::site!("Readable"))?,
        pass_through: js::get_v_at(given, js::site!("PassThrough"))?,
    };
    SHARED.set(Some(std::rc::Rc::new(shared)));
    Ok(Value::Undefined)
}

/// The class `ReadableState`.
pub fn readable_class(_: &Call<'_>) -> Completion {
    Ok(READABLE_STATES.with(js::FacedClass::class))
}

/// The class `WritableState`.
pub fn writable_class(_: &Call<'_>) -> Completion {
    Ok(WRITABLE_STATES.with(js::FacedClass::class))
}

/// `default_high_water_mark(objectMode)`.
pub fn default_high_water_mark(call: &Call<'_>) -> Completion {
    Ok(state::default_mark(js::to_boolean(call.borrowed(0))).into())
}

/// `set_default_high_water_mark(objectMode, value)`.
pub fn set_default_high_water_mark(call: &Call<'_>) -> Completion {
    let mark = js::to_number(call.borrowed(1))?;
    state::set_default_mark(js::to_boolean(call.borrowed(0)), mark);
    Ok(Value::Undefined)
}

type Readable = Instance<ReadableState>;
type Writable = Instance<WritableState>;

/// The state of the readable side of a stream, if it has one of ours.
macro_rules! readable_of {
    ($stream:expr) => {
        js::instance_behind::<$crate::streams::state::ReadableState>(&js::get_v_at(
            $stream,
            js::site!("_readableState"),
        )?)
    };
}

/// The state of the writable side of a stream, if it has one of ours.
macro_rules! writable_of {
    ($stream:expr) => {
        js::instance_behind::<$crate::streams::state::WritableState>(&js::get_v_at(
            $stream,
            js::site!("_writableState"),
        )?)
    };
}

/// `stream.emit(name, …)`.
macro_rules! emit {
    ($stream:expr, $name:literal $(, $argument:expr)*) => {
        js::Method::member($stream, js::site!("emit"))?
            .call(&[js::string!($name) $(, $argument)*], "stream.emit")
    };
}

/// Whether `stream.listenerCount(name)` is more than 0.
macro_rules! has_listeners {
    ($stream:expr, $name:literal) => {{
        let count = js::get_v_at($stream, js::site!("listenerCount"))?;
        if js::is_strictly_equal(&count, &$crate::streams::shared().listener_count) {
            let events = js::get_v_at($stream, js::site!("_events"))?;
            // An emitter has no empty lists.
            !events.is_undefined() && !js::get_v_at(&events, js::site!($name))?.is_undefined()
        } else {
            let count = js::call(&count, $stream, &[js::string!($name)])?;
            js::is_greater_than(&count, 0.0)?
        }
    }};
}

/// The error that `failures` in `stream.ts` makes, as a [`Throw`](js::Throw) in a completion.
macro_rules! failure {
    ($name:literal $(, $argument:expr)*) => {{
        let shared = $crate::streams::shared();
        let arguments = [$($argument),*];
        js::Method::member(&shared.failures, js::site!($name))
            .and_then(|it| it.call(&arguments, "failures"))
            .map(js::Throw::new)
    }};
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

use {emit, failure, has_listeners, listen, readable_of, unlisten, writable_of};

/// A function that keeps `instance` and runs `code`.
fn function_of<T: Cyclic>(
    name: &PropertyKey,
    length: u32,
    instance: &Instance<T>,
    code: fn(&Call<'_>) -> Completion,
) -> Value {
    let kept = Kept::of_cyclic(&Nullable::of(instance.clone()));
    let captured = js::captured([], [], [kept]);
    js::function_create(FunctionKind::Method, name, length, captured, code).into()
}

fn is_function(value: &Value) -> bool {
    value.as_object().is_some_and(js::Object::is_callable)
}

/// The error for a method of a stream that is called on something else.
#[cold]
fn not_a_stream() -> js::Throw {
    js::type_error("The value is not a stream")
}

/// `new StringDecoder(encoding)`.
fn decoder(encoding: &Value) -> Completion {
    js::evaluate_new(
        &shared().decoder,
        std::slice::from_ref(encoding),
        "StringDecoder",
    )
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
    if crate::buffer::is_plain(chunk)? {
        return Ok(Some(chunk.clone()));
    }
    let buffer = js::call(
        &shared().to_buffer,
        &Value::Undefined,
        std::slice::from_ref(chunk),
    )?;
    Ok((!buffer.is_undefined()).then_some(buffer))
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
        let arguments = [stream.clone(), error, is_sync.into()];
        return js::call(&shared().fail, &Value::Undefined, &arguments).map(drop);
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
            emit_error(&stream, readable.as_ref(), writable.as_ref(), error)?;
            Ok(Value::Undefined)
        });
        return Ok(());
    }
    emit_error(stream, r, w, error)
}

/// `fail(stream, error, isSync)`.
pub fn fail_stream(call: &Call<'_>) -> Completion {
    let is_sync = js::to_boolean(call.borrowed(2));
    fail(call.borrowed(0), call.argument(1), is_sync)?;
    Ok(Value::Undefined)
}

fn emit_error(
    stream: &Value,
    readable: Option<&Readable>,
    writable: Option<&Writable>,
    error: Value,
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
    emit!(stream, "error", error)?;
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
            emit_error(&stream, r, w, failure)?;
        }
        emit_close(&stream, r, w)?;
        Ok(Value::Undefined)
    });
    Ok(())
}

fn is_nullish(value: &Value) -> bool {
    matches!(value, Value::Undefined | Value::Null)
}
