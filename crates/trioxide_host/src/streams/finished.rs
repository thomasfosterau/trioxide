//! `finished`, which says when a stream has ended, finished or failed.

use std::cell::Cell;

use trioxide_ecma::{
    self as js, Call, Completion, Cyclic, Header, Instance, Links, Throw, Value, ValueLink,
};

use super::{failures, function_of, is_function, is_nullish, listen, unlisten, web};

/// What one call of `finished` knows.
struct Watch {
    header: Header,
    /// `undefined` once nothing waits for it any more, so that the stream, whose listeners keep
    /// this, isn't kept by this in turn.
    stream: ValueLink,
    callback: ValueLink,
    is_readable: bool,
    is_writable: bool,
    is_ended: Cell<bool>,
    is_finished: Cell<bool>,
    /// Whether the stream emits `close` after all else.
    closes_after: Cell<bool>,
}

impl Cyclic for Watch {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.value(&self.stream);
        links.value(&self.callback);
    }
}

type Watching = Instance<Watch>;

fn flag(value: Completion) -> Completion<bool> {
    Ok(js::to_boolean(&value?))
}

/// A property of a stream's state, which may be one of another library or missing.
macro_rules! of_state {
    ($state:expr, $name:literal) => {{
        let state = $state;
        if js::to_boolean(state) {
            js::get_v_at(state, js::site!($name))
        } else {
            Ok(Value::Undefined)
        }
    }};
}

macro_rules! states {
    ($stream:expr) => {
        (
            js::get_v_at($stream, js::site!("_readableState"))?,
            js::get_v_at($stream, js::site!("_writableState"))?,
        )
    };
}

/// Whether a value is a stream of any library.
pub(super) fn is_stream(value: &Value) -> Completion<bool> {
    if !js::to_boolean(value) || !is_function(&js::get_v_at(value, js::site!("on"))?) {
        return Ok(false);
    }
    Ok(flag(js::get_v_at(value, js::site!("_readableState")))?
        || flag(js::get_v_at(value, js::site!("_writableState")))?
        || is_function(&js::get_v_at(value, js::site!("write"))?)
        || is_function(&js::get_v_at(value, js::site!("pipe"))?))
}

impl Watch {
    fn forget(this: &Watching) -> (Value, Value) {
        let (stream, callback) = (this.stream.peek().clone(), this.callback.peek().clone());
        this.link_value(|it| &it.stream, Value::Undefined);
        this.link_value(|it| &it.callback, Value::Undefined);
        (stream, callback)
    }

    fn call(this: &Watching, error: &Value) -> Completion {
        let (stream, callback) = Self::forget(this);
        if !callback.is_undefined() {
            // As in Node, it gets no argument if nothing went wrong.
            let arguments = std::slice::from_ref(error);
            let arguments = if error.is_undefined() { &[] } else { arguments };
            js::call(&callback, &stream, arguments)?;
        }
        Ok(Value::Undefined)
    }

    /// The end of one side, where `is_open` says whether the stream still counts as open there.
    fn on_side(
        this: &Watching,
        is_open: impl FnOnce(&Value) -> Completion,
        needs_close: bool,
        is_other_done: bool,
    ) -> Completion {
        let stream = this.stream.peek().clone();
        if stream.is_undefined() {
            return Ok(Value::Undefined);
        }
        if flag(js::get_v_at(&stream, js::site!("destroyed")))? {
            this.closes_after.set(false);
        }
        if this.closes_after.get() && (needs_close || !flag(is_open(&stream))?) || !is_other_done {
            return Ok(Value::Undefined);
        }
        Self::call(this, &Value::Undefined)
    }

    fn on_close(this: &Watching) -> Completion {
        let stream = this.stream.peek().clone();
        if stream.is_undefined() {
            return Ok(Value::Undefined);
        }
        let (r, w) = states!(&stream);
        let mut errored = of_state!(&w, "errored")?;
        if !js::to_boolean(&errored) {
            errored = of_state!(&r, "errored")?;
        }
        if js::to_boolean(&errored) && !matches!(errored, Value::Boolean(_)) {
            return Self::call(this, &errored);
        }
        // Nothing may be left in one side though it didn't say so yet.
        let is_ended = this.is_ended.get()
            || flag(of_state!(&r, "endEmitted"))?
            || flag(of_state!(&r, "ended"))?
                && js::is_strictly_equal(&of_state!(&r, "length")?, 0.0);
        if this.is_readable && !is_ended {
            return Self::call(this, failures::premature_close().value());
        }
        let is_finished = this.is_finished.get()
            || if js::to_boolean(&w) {
                flag(of_state!(&w, "finished"))?
                    || flag(of_state!(&w, "ended"))?
                        && js::is_strictly_equal(&of_state!(&w, "length")?, 0.0)
            } else {
                flag(js::get_v_at(&stream, js::site!("writableFinished")))?
            };
        if this.is_writable && !is_finished {
            return Self::call(this, failures::premature_close().value());
        }
        Self::call(this, &Value::Undefined)
    }
}

/// Whether a stream still has one of its sides, going by its state.
fn has_side(state: &Value, side: Completion) -> Completion<bool> {
    Ok(js::to_boolean(state) && !js::is_strictly_equal(&side?, false))
}

/// Which sides of a stream to wait for. Where nothing is said, what the stream has counts.
#[derive(Debug, Default)]
pub(super) struct Wanted<'v> {
    pub(super) readable: Option<bool>,
    pub(super) writable: Option<bool>,
    /// Whether errors aren't waited for.
    pub(super) ignores_errors: bool,
    pub(super) signal: Option<&'v Value>,
}

/// Calls `callback` once a stream has ended, finished or failed. Returns a function that undoes it.
pub(super) fn finished(stream: &Value, wanted: &Wanted<'_>, callback: Value) -> Completion {
    let (r, w) = states!(stream);
    let has_read = has_side(&r, of_state!(&r, "readable"))?;
    let has_write = has_side(&w, of_state!(&w, "writable"))?;
    let is_readable = match wanted.readable {
        Some(is) => is,
        None => {
            has_read
                && !js::get_v_at(stream, js::site!("readable"))?.is_undefined()
                && is_function(&js::get_v_at(stream, js::site!("read"))?)
        }
    };
    let is_writable = match wanted.writable {
        Some(is) => is,
        None => {
            has_write
                || !js::to_boolean(&w) && is_function(&js::get_v_at(stream, js::site!("write"))?)
        }
    };
    let is_ended = if js::to_boolean(&r) {
        flag(of_state!(&r, "endEmitted"))?
    } else {
        !is_readable
    };
    let finished = js::get_v_at(stream, js::site!("writableFinished"))?;
    let is_finished = if is_nullish(&finished) {
        !is_writable
    } else {
        js::to_boolean(&finished)
    };
    macro_rules! closes {
        ($state:expr) => {
            flag(of_state!($state, "autoDestroy"))?
                && flag(of_state!($state, "emitClose"))?
                && !flag(of_state!($state, "closed"))?
        };
    }
    let closes_after =
        (closes!(&r) || closes!(&w)) && is_readable == has_read && is_writable == has_write;
    let watch = Instance::new(Watch {
        header: Header::new(),
        stream: ValueLink::new(stream.clone()),
        callback: ValueLink::new(callback),
        is_readable,
        is_writable,
        is_ended: Cell::new(is_ended),
        is_finished: Cell::new(is_finished),
        closes_after: Cell::new(closes_after),
    });
    let on_end = function_of(&js::key!("onEnd"), 0, &watch, |call| {
        let [watch] = call.instances();
        let watch: &Watching = watch.instance();
        watch.is_ended.set(true);
        let is_open = |stream: &Value| js::get_v_at(stream, js::site!("readable"));
        let is_other_done = !watch.is_writable || watch.is_finished.get();
        Watch::on_side(watch, is_open, watch.is_writable, is_other_done)
    });
    let on_finish = function_of(&js::key!("onFinish"), 0, &watch, |call| {
        let [watch] = call.instances();
        let watch: &Watching = watch.instance();
        watch.is_finished.set(true);
        let is_open = |stream: &Value| js::get_v_at(stream, js::site!("writable"));
        let is_other_done = !watch.is_readable || watch.is_ended.get();
        Watch::on_side(watch, is_open, watch.is_readable, is_other_done)
    });
    let on_error = function_of(&js::key!("onError"), 1, &watch, |call| {
        let [watch] = call.instances();
        Watch::call(watch.instance(), call.borrowed(0))
    });
    let on_close = function_of(&js::key!("onClose"), 0, &watch, |call| {
        let [watch] = call.instances();
        Watch::on_close(watch.instance())
    });
    listen!(stream, "on", "end", &on_end);
    listen!(stream, "on", "finish", &on_finish);
    if !wanted.ignores_errors {
        listen!(stream, "on", "error", &on_error);
    }
    listen!(stream, "on", "close", &on_close);
    let is_closed = flag(of_state!(&r, "closed"))?
        || flag(of_state!(&w, "closed"))?
        || js::is_strictly_equal(&js::get_v_at(stream, js::site!("closed"))?, true);
    let is_over = || {
        if flag(of_state!(&w, "errorEmitted"))? || flag(of_state!(&r, "errorEmitted"))? {
            return Ok(!closes_after);
        }
        Ok::<_, Throw>((!is_readable || is_ended) && (!is_writable || is_finished) && !closes_after)
    };
    if is_closed || is_over()? {
        let watch = watch.clone();
        js::next_tick(move || Watch::on_close(&watch));
    }
    if let Some(signal) = wanted.signal {
        abort_with(&watch, signal)?;
    }
    Ok(js::function_create(
        js::FunctionKind::Method,
        &js::key!("forget"),
        0,
        js::captured(
            [],
            [stream, &on_end, &on_finish, &on_error, &on_close],
            [js::Kept::of_cyclic(&js::Nullable::of(watch))],
        ),
        |call| {
            let [stream, on_end, on_finish, on_error, on_close] = call.values();
            let [watch] = call.instances();
            Watch::forget(watch.instance());
            unlisten!(stream, "end", on_end);
            unlisten!(stream, "finish", on_finish);
            unlisten!(stream, "error", on_error);
            unlisten!(stream, "close", on_close);
            Ok(Value::Undefined)
        },
    )
    .into())
}

/// Ends the wait when `signal` aborts.
fn abort_with(watch: &Watching, signal: &Value) -> Completion<()> {
    if flag(js::get_v_at(signal, js::site!("aborted")))? {
        let (watch, signal) = (watch.clone(), signal.clone());
        js::next_tick(move || Watch::call(&watch, failures::aborted(&signal).value()));
        return Ok(());
    }
    let on_abort = js::function_create(
        js::FunctionKind::Method,
        &js::key!("onAbort"),
        0,
        js::captured(
            [],
            [signal],
            [js::Kept::of_cyclic(&js::Nullable::of(watch.clone()))],
        ),
        |call| {
            let [signal] = call.values();
            let [watch] = call.instances();
            Watch::call(watch.instance(), failures::aborted(signal).value())
        },
    );
    on_abort_of(signal, &on_abort.into())
}

/// `signal.addEventListener('abort', listener, { once: true })`.
pub(crate) fn on_abort_of(signal: &Value, listener: &Value) -> Completion<()> {
    let once = js::object_literal(js::literal![js::key!("once")], [true.into()]);
    js::Method::member(signal, js::site!("addEventListener"))?.call(
        &[js::string!("abort"), listener.clone(), once.into()],
        "signal.addEventListener",
    )?;
    Ok(())
}

/// `signal.removeEventListener('abort', listener)`.
pub(crate) fn off_abort_of(signal: &Value, listener: &Value) -> Completion<()> {
    js::Method::member(signal, js::site!("removeEventListener"))?.call(
        &[js::string!("abort"), listener.clone()],
        "signal.removeEventListener",
    )?;
    Ok(())
}

/// `finished(stream, options, callback)`.
pub(super) fn when_finished(call: &Call<'_>) -> Completion {
    let (stream, options) = (call.borrowed(0), call.borrowed(1));
    if is_function(options) || call.arguments.len() == 2 {
        finished_any(stream, &Value::Undefined, options)
    } else {
        finished_any(stream, options, call.borrowed(2))
    }
}

/// Calls `callback` once a stream has ended, failed or closed.
#[cfg(feature = "http1")]
pub(crate) fn finished_once(stream: &Value, callback: &Value) -> Completion<()> {
    finished_any(stream, &Value::Undefined, callback)?;
    Ok(())
}

/// [`finished`] for any value, which may be a web stream or no stream at all.
pub(crate) fn finished_any(stream: &Value, options: &Value, callback: &Value) -> Completion {
    if !is_function(callback) {
        return Err(crate::errors::invalid_type(
            "callback",
            "of type function",
            callback,
        ));
    }
    let web = web();
    if !web.is_undefined() {
        let is_web = |method: Completion<js::Method<'_>>| {
            flag(method?.call(std::slice::from_ref(stream), "isReadableStream"))
        };
        if is_web(js::Method::member(&web, js::site!("isReadableStream")))?
            || is_web(js::Method::member(&web, js::site!("isWritableStream")))?
        {
            let options = if is_nullish(options) {
                js::object_literal(js::literal![], []).into()
            } else {
                options.clone()
            };
            let arguments = [stream.clone(), options, callback.clone()];
            return js::Method::member(&web, js::site!("finished"))?.call(&arguments, "finished");
        }
    }
    if !is_stream(stream)? {
        return Err(failures::not_a_stream(stream));
    }
    if is_nullish(options) {
        return finished(stream, &Wanted::default(), callback.clone());
    }
    let side = |value: Completion| {
        let value = value?;
        Ok((!is_nullish(&value)).then(|| js::to_boolean(&value)))
    };
    let signal = js::get_v_at(options, js::site!("signal"))?;
    let wanted = Wanted {
        readable: side(js::get_v_at(options, js::site!("readable")))?,
        writable: side(js::get_v_at(options, js::site!("writable")))?,
        ignores_errors: js::is_strictly_equal(&js::get_v_at(options, js::site!("error"))?, false),
        signal: js::to_boolean(&signal).then_some(&signal),
    };
    finished(stream, &wanted, callback.clone())
}
