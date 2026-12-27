//! `pipeline`, which connects streams, iterables and functions between them.

use std::cell::{Cell, RefCell};

use trioxide_ecma::{
    self as js, Abrupt, Call, Completion, Coroutine, Cyclic, Deferred, Header, Instance, Kept,
    Links, Nullable, Throw, Value, ValueLink,
};

use super::{
    classes::classes,
    emit, failures,
    finished::{Wanted, finished, finished_any, is_stream, off_abort_of, on_abort_of},
    function_of, is_function, is_nullish,
    iterate::{Wait, each, iterate, run},
    listen, web,
};
use crate::{errors::invalid_type, events::waiting::check_signal};

fn flag(value: Completion) -> Completion<bool> {
    Ok(js::to_boolean(&value?))
}

/// A pipeline that is under way.
#[derive(Default)]
struct Pipeline {
    header: Header,
    callback: ValueLink,
    signal: ValueLink,
    on_abort: ValueLink,
    error: ValueLink,
    /// What the last function returned.
    value: ValueLink,
    streams: RefCell<Vec<Value>>,
    /// How many parts aren't finished.
    count: Cell<i32>,
    is_done: Cell<bool>,
}

impl Cyclic for Pipeline {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        for link in [
            &self.callback,
            &self.signal,
            &self.on_abort,
            &self.error,
            &self.value,
        ] {
            links.value(link);
        }
        if links.is_visiting() {
            self.streams.borrow().iter().for_each(|it| links.any(it));
        } else {
            let _old = self.streams.take();
        }
    }
}

/// Whether an error says that a stream was closed too early, which another error explains better.
fn is_premature_close(error: &Value) -> Completion<bool> {
    Ok(!is_nullish(error)
        && js::is_text(
            &js::get_v_at(error, js::site!("code"))?,
            "ERR_STREAM_PREMATURE_CLOSE",
        ))
}

impl Pipeline {
    fn start_one(&self) {
        self.count.update(|count| count + 1);
    }

    /// One part finished or failed. The last one ends the pipeline.
    fn finish_one(this: &Instance<Self>, reason: &Value) -> Completion<()> {
        this.count.update(|count| count - 1);
        if js::to_boolean(reason) {
            let error = this.error.get();
            if !js::to_boolean(&error) || is_premature_close(&error)? {
                this.link_value(|it| &it.error, reason.clone());
            }
            let streams = this.streams.borrow().clone();
            for stream in &streams {
                let is_over = flag(js::get_v_at(stream, js::site!("writableFinished")))?
                    && !flag(js::get_v_at(stream, js::site!("readable")))?;
                if !is_over && !flag(js::get_v_at(stream, js::site!("destroyed")))? {
                    js::Method::member(stream, js::site!("destroy"))?
                        .call(std::slice::from_ref(reason), "stream.destroy")?;
                }
            }
        }
        if this.count.get() > 0 || this.is_done.replace(true) {
            return Ok(());
        }
        let signal = this.signal.get();
        if !is_nullish(&signal) && !this.on_abort.peek().is_undefined() {
            off_abort_of(&signal, &this.on_abort.get())?;
        }
        let this = this.clone();
        js::next_tick(move || {
            let arguments = [this.error.get(), this.value.get()];
            js::call(&this.callback.get(), &Value::Undefined, &arguments)
        });
        Ok(())
    }

    fn finish_later(this: &Instance<Self>, reason: Value) {
        let this = this.clone();
        js::next_tick(move || Self::finish_one(&this, &reason).map(|()| Value::Undefined));
    }

    fn abort(this: &Instance<Self>) -> Completion {
        this.start_one();
        let error = failures::aborted(&this.signal.get());
        Self::finish_one(this, error.value())?;
        Ok(Value::Undefined)
    }

    /// Counts a stream as one more part.
    fn watch(this: &Instance<Self>, stream: &Value, reads: bool, writes: bool) -> Completion<()> {
        this.streams.borrow_mut().push(stream.clone());
        this.note(stream);
        this.start_one();
        let kept = Kept::of_cyclic(&Nullable::of(this.clone()));
        let on_finished = js::function_create(
            js::FunctionKind::Method,
            &js::key!("onFinished"),
            1,
            js::captured([], [stream, &reads.into()], [kept]),
            |call| {
                let [stream, reads] = call.values();
                let [pipeline] = call.instances();
                let pipeline = pipeline.instance();
                let reason = call.argument(0);
                if js::to_boolean(reads) && is_premature_close(&reason)? {
                    // Its last chunks may still be on their way.
                    let state = js::get_v_at(stream, js::site!("_readableState"))?;
                    if js::to_boolean(&state)
                        && flag(js::get_v_at(&state, js::site!("ended")))?
                        && !flag(js::get_v_at(&state, js::site!("errored")))?
                    {
                        let finish = function_of(&js::key!("finish"), 1, pipeline, |call| {
                            let [pipeline] = call.instances();
                            Self::finish_one(pipeline.instance(), call.borrowed(0))?;
                            Ok(Value::Undefined)
                        });
                        listen!(stream, "once", "end", &finish);
                        listen!(stream, "once", "error", &finish);
                        return Ok(Value::Undefined);
                    }
                }
                Self::finish_one(pipeline, &reason)?;
                Ok(Value::Undefined)
            },
        );
        let wanted = Wanted {
            readable: Some(reads),
            writable: Some(writes),
            ..Wanted::default()
        };
        finished(stream, &wanted, on_finished.into())?;
        Ok(())
    }

    /// Writes what an iterable has to a stream, as one more part.
    fn pump(this: &Instance<Self>, iterable: Value, target: Value, ends: bool) -> Completion<()> {
        this.start_one();
        let this = this.clone();
        run(move |coroutine| async move {
            let wait = Instance::new(Wait::default());
            let on_drain = Wait::listener(&wait);
            listen!(&target, "on", "drain", &on_drain);
            let wanted = Wanted {
                readable: Some(false),
                ..Wanted::default()
            };
            let forget = Wait::until_over(&wait, &target, &wanted)?;
            let pumped = write_all(&coroutine, &wait, &iterable, &target, ends);
            let kept = js::variables![this, wait, iterable, target, on_drain, forget];
            let result = js::keeping(&coroutine, pumped, kept).await;
            let reason = match result {
                Ok(()) => Value::Undefined,
                Err(_) if !is_nullish(wait.error.peek()) => wait.error.get(),
                Err(reason) => reason.into_value(),
            };
            let told = Self::finish_one(&this, &reason);
            js::call(&forget, &Value::Undefined, &[])?;
            listen!(&target, "off", "drain", &on_drain);
            told?;
            Ok(Value::Undefined)
        })
    }
}

/// Waits until the target of a [`pump`](Pipeline::pump) has room.
async fn room(coroutine: &Coroutine, wait: &Instance<Wait>) -> Completion<()> {
    if !js::to_boolean(wait.error.peek()) {
        coroutine.await_value(Wait::next(wait)).await?;
    }
    if js::to_boolean(wait.error.peek()) {
        return Err(Throw::new(wait.error.get()));
    }
    Ok(())
}

async fn write_all(
    coroutine: &Coroutine,
    wait: &Instance<Wait>,
    iterable: &Value,
    target: &Value,
    ends: bool,
) -> Completion<()> {
    if flag(js::get_v_at(target, js::site!("writableNeedDrain")))? {
        room(coroutine, wait).await?;
    }
    let chunks = each(coroutine, iterable, async |chunk| {
        let has_room =
            js::Method::member(target, js::site!("write"))?.call(&[chunk], "target.write")?;
        if !js::to_boolean(&has_room) {
            room(coroutine, wait).await?;
        }
        Ok(())
    });
    if let Err(Abrupt::Throw(error)) = chunks.await {
        return Err(Throw::new(error));
    }
    if !ends {
        return Ok(());
    }
    js::Method::member(target, js::site!("end"))?.call(&[], "target.end")?;
    if !flag(js::get_v_at(target, js::site!("writableFinished")))? {
        let wanted = Wanted {
            readable: Some(false),
            ..Wanted::default()
        };
        let over = Instance::new(Wait::default());
        let promise = Wait::next(&over);
        Wait::until_over(&over, target, &wanted)?;
        coroutine.await_value(promise).await?;
        if js::to_boolean(over.error.peek()) {
            return Err(Throw::new(over.error.get()));
        }
    }
    Ok(())
}

/// What the parts of a pipeline need to know of web streams.
struct Web(Value);

impl Web {
    fn is(&self, method: &js::PropertyKey, value: &Value) -> Completion<bool> {
        if self.0.is_undefined() {
            return Ok(false);
        }
        flag(js::call(
            &js::get_v(&self.0, method)?,
            &self.0,
            std::slice::from_ref(value),
        ))
    }

    /// What to read of a part.
    fn readable_part(&self, source: &Value) -> Completion {
        if is_stream(source)? {
            return iterate(source.clone(), true);
        }
        self.readable_side(source)
    }

    fn readable_side(&self, source: &Value) -> Completion {
        if self.is(&js::key!("isTransformStream"), source)? {
            js::get_v_at(source, js::site!("readable"))
        } else {
            Ok(source.clone())
        }
    }
}

fn has_iterator(value: &Value) -> Completion<bool> {
    Ok(!is_nullish(value)
        && (flag(js::get_v(value, &js::Symbol::async_iterator().into()))?
            || flag(js::get_v(value, &js::Symbol::iterator().into()))?))
}

/// The end of a pipeline whose last part is a function, with what that returned.
fn output_of(pipeline: &Instance<Pipeline>, result: &Value) -> Completion {
    let options = js::object_literal(js::literal![js::key!("objectMode")], [true.into()]);
    let output = js::evaluate_new(
        &(&classes()?.pass_through.constructor).into(),
        &[options.into()],
        "PassThrough",
    )?;
    if !is_nullish(result) && is_function(&js::get_v_at(result, js::site!("then"))?) {
        pipeline.start_one();
        let kept = || Kept::of_cyclic(&Nullable::of(pipeline.clone()));
        let on_value = js::function_create(
            js::FunctionKind::Method,
            &js::key!(""),
            1,
            js::captured([], [&output], [kept()]),
            |call| {
                let [output] = call.values();
                let [pipeline] = call.instances();
                let pipeline: &Instance<Pipeline> = pipeline.instance();
                let value = call.argument(0);
                pipeline.link_value(|it| &it.value, value.clone());
                if !is_nullish(&value) {
                    js::Method::member(output, js::site!("write"))?
                        .call(&[value], "output.write")?;
                }
                js::Method::member(output, js::site!("end"))?.call(&[], "output.end")?;
                Pipeline::finish_later(pipeline, Value::Undefined);
                Ok(Value::Undefined)
            },
        );
        let on_error = js::function_create(
            js::FunctionKind::Method,
            &js::key!(""),
            1,
            js::captured([], [&output], [kept()]),
            |call| {
                let [output] = call.values();
                let [pipeline] = call.instances();
                let reason = call.argument(0);
                js::Method::member(output, js::site!("destroy"))?
                    .call(std::slice::from_ref(&reason), "output.destroy")?;
                Pipeline::finish_later(pipeline.instance(), reason);
                Ok(Value::Undefined)
            },
        );
        js::Method::member(result, js::site!("then"))?
            .call(&[on_value.into(), on_error.into()], "result.then")?;
    } else if has_iterator(result)? {
        Pipeline::pump(pipeline, result.clone(), output.clone(), true)?;
    }
    Ok(output)
}

/// Connects the parts, and calls back once all are finished. Returns the last one.
fn connect(parts: &[Value], signal: &Value, ends: bool, callback: Value) -> Completion {
    if parts.len() < 2 {
        return Err(failures::missing_streams());
    }
    let pipeline = &Instance::new(Pipeline {
        callback: ValueLink::new(callback),
        signal: ValueLink::new(signal.clone()),
        ..Pipeline::default()
    });
    // Held until everything is connected.
    pipeline.start_one();
    let web = Web(web());
    let mut source = Value::Undefined;
    for (i, part) in parts.iter().enumerate() {
        let is_last = i + 1 == parts.len();
        let does_end = !is_last || ends;
        if is_stream(part)? {
            if does_end {
                Pipeline::watch(pipeline, part, !is_last, i > 0)?;
            }
            if i > 0 {
                pass_on(pipeline, &web, &source, part, does_end)?;
            }
            source = part.clone();
        } else if web.is(&js::key!("isWebStream"), part)?
            && (i > 0 || web.is(&js::key!("isTransformStream"), part)?)
        {
            if i > 0 {
                pipeline.start_one();
                let finish = function_of(&js::key!("finish"), 1, pipeline, |call| {
                    let [pipeline] = call.instances();
                    Pipeline::finish_one(pipeline.instance(), call.borrowed(0))?;
                    Ok(Value::Undefined)
                });
                let from = web.readable_part(&source)?;
                js::Method::member(&web.0, js::site!("pumpToWeb"))?
                    .call(&[from, part.clone(), does_end.into(), finish], "pumpToWeb")?;
            }
            source = part.clone();
        } else if is_function(part) {
            let options: Value =
                js::object_literal(js::literal![js::key!("signal")], [signal.clone()]).into();
            let result = if i == 0 {
                js::call(part, &Value::Undefined, &[options])?
            } else {
                js::call(
                    part,
                    &Value::Undefined,
                    &[web.readable_part(&source)?, options],
                )?
            };
            source = if is_last {
                output_of(pipeline, &result)?
            } else {
                result
            };
        } else if i > 0 || !has_iterator(part)? {
            return Err(failures::wrong_part(part));
        } else {
            source = part.clone();
        }
    }
    if !is_nullish(signal) {
        if flag(js::get_v_at(signal, js::site!("aborted")))? {
            let pipeline = pipeline.clone();
            js::next_tick(move || Pipeline::abort(&pipeline));
        } else {
            let on_abort = function_of(&js::key!("onAbort"), 0, pipeline, |call| {
                let [pipeline] = call.instances();
                Pipeline::abort(pipeline.instance())
            });
            pipeline.link_value(|it| &it.on_abort, on_abort.clone());
            on_abort_of(signal, &on_abort)?;
        }
    }
    Pipeline::finish_later(pipeline, Value::Undefined);
    Ok(source)
}

/// Lets a stream get what the part before it has.
fn pass_on(
    pipeline: &Instance<Pipeline>,
    web: &Web,
    source: &Value,
    target: &Value,
    ends: bool,
) -> Completion<()> {
    if !is_stream(source)? || !is_function(&js::get_v_at(source, js::site!("pipe"))?) {
        return Pipeline::pump(pipeline, web.readable_side(source)?, target.clone(), ends);
    }
    let options = js::object_literal(js::literal![js::key!("end")], [false.into()]);
    js::Method::member(source, js::site!("pipe"))?
        .call(&[target.clone(), options.into()], "source.pipe")?;
    if !ends {
        return Ok(());
    }
    if flag(js::get_v_at(source, js::site!("readableEnded")))? {
        let target = target.clone();
        js::next_tick(move || {
            js::Method::member(&target, js::site!("end"))?.call(&[], "target.end")
        });
        return Ok(());
    }
    let end = js::function_create(
        js::FunctionKind::Method,
        &js::key!("end"),
        0,
        js::captured([], [target], []),
        |call| {
            let [target] = call.values();
            js::Method::member(target, js::site!("end"))?.call(&[], "target.end")
        },
    );
    listen!(source, "once", "end", &Value::from(end));
    Ok(())
}

/// The parts that `pipeline` got, side by side or in one array.
fn parts_of(arguments: &[Value]) -> Completion<Vec<Value>> {
    match arguments {
        [only] if js::is_array(only)? => js::iterable_to_list(only, "streams"),
        _ => Ok(arguments.to_vec()),
    }
}

/// `pipeline(…streams, callback)`.
pub(super) fn pipeline(call: &Call<'_>) -> Completion {
    let (callback, parts) = match call.arguments.split_last() {
        Some((callback, parts)) if is_function(callback) => (callback.clone(), parts),
        given => {
            let callback = given
                .map(|(callback, _)| callback.clone())
                .unwrap_or_default();
            let name = "streams[stream.length - 1]";
            return Err(invalid_type(name, "of type function", &callback));
        }
    };
    connect(&parts_of(parts)?, &Value::Undefined, true, callback)
}

/// A promise of `stream/promises`, settled by what a function is called back with.
struct Settling {
    header: Header,
    promise: Deferred,
    /// Undoes `finished`, if the program wants that.
    forget: ValueLink,
}

impl Cyclic for Settling {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        if links.is_visiting() {
            links.any(&self.promise.promise());
        }
        links.value(&self.forget);
    }
}

impl Settling {
    /// The callback, which gets an error or a value.
    fn new() -> (Instance<Self>, Value) {
        let this = Instance::new(Self {
            header: Header::new(),
            promise: Deferred::default(),
            forget: ValueLink::default(),
        });
        let callback = function_of(&js::key!("settle"), 2, &this, |call| {
            let [settling] = call.instances();
            let settling: &Instance<Self> = settling.instance();
            let forget = settling.forget.get();
            if !forget.is_undefined() {
                js::call(&forget, &Value::Undefined, &[])?;
            }
            let error = call.argument(0);
            if js::to_boolean(&error) {
                settling.promise.reject(error);
            } else {
                settling.promise.resolve(call.argument(1));
            }
            Ok(Value::Undefined)
        });
        (this, callback)
    }

    /// The promise, rejected if `started` failed.
    fn after(this: &Instance<Self>, started: Completion<()>) -> Value {
        if let Err(error) = started {
            this.promise.reject(error.into_value());
        }
        this.promise.promise()
    }
}

/// `finished(stream, options)` of `stream/promises`.
#[expect(clippy::unnecessary_wraps, reason = "as all functions")]
pub(super) fn finished_promise(call: &Call<'_>) -> Completion {
    let (stream, options) = (call.borrowed(0), call.borrowed(1));
    let (settling, callback) = Settling::new();
    let start = || {
        let cleans_up = !is_nullish(options) && flag(js::get_v_at(options, js::site!("cleanup")))?;
        let forget = finished_any(stream, options, &callback)?;
        if cleans_up {
            settling.link_value(|it| &it.forget, forget);
        }
        Ok(())
    };
    let started = start();
    Ok(Settling::after(&settling, started))
}

/// `pipeline(…streams, options)` of `stream/promises`.
pub(super) fn pipeline_promise(call: &Call<'_>) -> Completion {
    let web = Web(web());
    let (mut parts, mut signal, mut ends) = (call.arguments, Value::Undefined, true);
    if let Some((options, others)) = parts.split_last()
        && options.as_object().is_some_and(|it| !it.is_callable())
        && !is_stream(options)?
        && !has_iterator(options)?
        && !web.is(&js::key!("isWebStream"), options)?
    {
        parts = others;
        signal = js::get_v_at(options, js::site!("signal"))?;
        ends = !js::is_strictly_equal(&js::get_v_at(options, js::site!("end"))?, false);
    }
    let (settling, callback) = Settling::new();
    let started =
        parts_of(parts).and_then(|parts| connect(&parts, &signal, ends, callback).map(drop));
    Ok(Settling::after(&settling, started))
}

/// `addAbortSignal(signal, stream)`.
pub(super) fn add_abort_signal(call: &Call<'_>) -> Completion {
    let (signal, stream) = (call.borrowed(0), call.borrowed(1));
    check_signal(signal, "signal")?;
    if !is_stream(stream)? && !Web(web()).is(&js::key!("isWebStream"), stream)? {
        return Err(failures::not_a_stream(stream));
    }
    abort_with(signal, stream)
}

/// Destroys a stream once a signal aborts.
pub(super) fn abort_with(signal: &Value, stream: &Value) -> Completion {
    if flag(js::get_v_at(signal, js::site!("aborted")))? {
        let error = failures::aborted(signal).into_value();
        js::Method::member(stream, js::site!("destroy"))?.call(&[error], "stream.destroy")?;
        return Ok(stream.clone());
    }
    let abort = js::function_create(
        js::FunctionKind::Method,
        &js::key!("abort"),
        0,
        js::captured([], [signal, stream], []),
        |call| {
            let [signal, stream] = call.values();
            let error = failures::aborted(signal).into_value();
            js::Method::member(stream, js::site!("destroy"))?.call(&[error], "stream.destroy")
        },
    );
    let abort = Value::from(abort);
    on_abort_of(signal, &abort)?;
    let forget = js::function_create(
        js::FunctionKind::Method,
        &js::key!("forget"),
        0,
        js::captured([], [signal, &abort], []),
        |call| {
            let [signal, abort] = call.values();
            off_abort_of(signal, abort)?;
            Ok(Value::Undefined)
        },
    );
    finished_any(stream, &Value::Undefined, &forget.into())?;
    Ok(stream.clone())
}

/// Whether a stream of any kind is destroyed, or nothing if it is none.
fn is_destroyed_stream(stream: &Value) -> Completion<Option<bool>> {
    if !is_stream(stream)? {
        return Ok(None);
    }
    if flag(js::get_v_at(stream, js::site!("destroyed")))? {
        return Ok(Some(true));
    }
    let mut state = js::get_v_at(stream, js::site!("_writableState"))?;
    if is_nullish(&state) {
        state = js::get_v_at(stream, js::site!("_readableState"))?;
    }
    let is = !is_nullish(&state) && flag(js::get_v_at(&state, js::site!("destroyed")))?;
    Ok(Some(is))
}

/// `isDestroyed(stream)`.
pub(super) fn is_destroyed(call: &Call<'_>) -> Completion {
    Ok(is_destroyed_stream(call.borrowed(0))?.map_or(Value::Null, Value::from))
}

/// `isWritable(stream)`.
pub(super) fn is_writable(call: &Call<'_>) -> Completion {
    let stream = call.borrowed(0);
    if is_nullish(stream) {
        return Ok(Value::Null);
    }
    let is = js::get_v_at(stream, js::site!("writable"))?;
    if !matches!(is, Value::Boolean(_)) {
        return Ok(Value::Null);
    }
    let is = is_destroyed_stream(stream)? != Some(true)
        && js::to_boolean(&is)
        && !flag(js::get_v_at(stream, js::site!("writableEnded")))?;
    Ok(is.into())
}

/// `destroy(stream, error)`.
pub(super) fn destroy_any(call: &Call<'_>) -> Completion {
    destroy_with(call.borrowed(0), call.borrowed(1))
}

/// Destroys a stream of any kind, which gets an `AbortError` if it wasn't finished.
pub(super) fn destroy_with(stream: &Value, given: &Value) -> Completion {
    if !js::to_boolean(stream) || is_destroyed_stream(stream)? == Some(true) {
        return Ok(Value::Undefined);
    }
    let mut error = given.clone();
    if !js::to_boolean(given)
        && (js::is_strictly_equal(&js::get_v_at(stream, js::site!("writableFinished"))?, false)
            || js::is_strictly_equal(&js::get_v_at(stream, js::site!("readableEnded"))?, false))
    {
        error = failures::aborted(&Value::Undefined).into_value();
    }
    if is_function(&js::get_v_at(stream, js::site!("destroy"))?) {
        js::Method::member(stream, js::site!("destroy"))?.call(&[error], "stream.destroy")?;
    } else if is_function(&js::get_v_at(stream, js::site!("close"))?) {
        js::Method::member(stream, js::site!("close"))?.call(&[], "stream.close")?;
    } else {
        let stream = stream.clone();
        js::next_tick(move || {
            if js::to_boolean(&error) {
                emit!(&stream, "error", error)?;
            }
            emit!(&stream, "close")
        });
    }
    Ok(Value::Undefined)
}
