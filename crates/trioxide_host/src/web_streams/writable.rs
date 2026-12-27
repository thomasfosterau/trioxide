//! `WritableStream` and what belongs to it (Streams Standard §5), whose abstract operations have the
//! same names here.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
};

use trioxide_ecma::{
    self as js, Call, Completion, Cyclic, Deferred, ErrorKind, Face, Header, Instance, Link, Links,
    Nullable, StepCode, Value, ValueLink,
};

use super::{
    common::{
        Class, Member, Promised, Settled, check_new, checked_size, construct_nothing, constructed,
        faces, function_of, high_water_mark, invalid_state, invalid_value, measure,
        nullable_object, optional_object, promised, record, rejected, resolved, run, show_as,
        size_of, this,
    },
    readable::when_settled,
    transform::Transform,
};
use crate::{access::get, errors::invalid_type};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum State {
    #[default]
    Writable,
    Erroring,
    Closed,
    Errored,
}

/// Where the chunks of a stream go.
#[derive(Clone)]
pub(crate) enum Sink {
    /// The program's object, and its functions.
    Functions {
        object: Value,
        write: Option<Value>,
        close: Option<Value>,
        abort: Option<Value>,
    },
    Transform(Instance<Transform>),
    Nothing,
}

/// What a stream has while something writes to it.
pub(super) struct Lock {
    closed: Promised,
    /// Settles once there is room.
    ready: Promised,
}

/// `[[pendingAbortRequest]]`.
struct Abort {
    promise: Deferred,
    reason: Value,
    was_erroring: bool,
}

/// What stands behind a `WritableStream`, with what the standard has in its controller.
#[derive(Default)]
pub(crate) struct Writable {
    header: Header,
    face: Face,
    state: Cell<State>,
    error: ValueLink,
    lock: RefCell<Option<Lock>>,
    has_backpressure: Cell<bool>,
    requests: RefCell<VecDeque<Deferred>>,
    write: RefCell<Option<Deferred>>,
    close_request: RefCell<Option<Deferred>>,
    close: RefCell<Option<Deferred>>,
    pending_abort: RefCell<Option<Abort>>,
    /// Settles once the stream closes or fails, whoever writes to it.
    closing: RefCell<Option<Promised>>,

    controller: Link<Controller>,
    /// The `AbortSignal` for the sink, once it asks for it.
    signal: ValueLink,
    /// What the stream was aborted with.
    aborted: RefCell<Option<Value>>,
    sink: RefCell<Option<Sink>>,
    size: ValueLink,
    high_water_mark: Cell<f64>,
    /// The chunks with their sizes. A close has none.
    queue: RefCell<VecDeque<(Option<Value>, f64)>>,
    total: Cell<f64>,
    is_started: Cell<bool>,
    /// Of one that was transferred: the port it uses, and that of the original.
    pub(crate) ports: ValueLink,
}

pub(crate) type Stream = Instance<Writable>;

record!(
    Writable,
    |_own| &STREAM_FACES,
    [error, size, signal, ports],
    |this, links| {
        links.link(&this.controller);
        if links.is_visiting() {
            if let Some(lock) = &*this.lock.borrow() {
                lock.closed.trace(links);
                lock.ready.trace(links);
            }
            if let Some(closing) = &*this.closing.borrow() {
                closing.trace(links);
            }
            for request in this.requests.borrow().iter() {
                links.any(&request.promise());
            }
            for own in [&this.write, &this.close_request, &this.close] {
                if let Some(own) = &*own.borrow() {
                    links.any(&own.promise());
                }
            }
            if let Some(abort) = &*this.pending_abort.borrow() {
                links.any(&abort.promise.promise());
                links.any(&abort.reason);
            }
            if let Some(reason) = &*this.aborted.borrow() {
                links.any(reason);
            }
            if let Some(sink) = &*this.sink.borrow() {
                sink.trace(links);
            }
            for chunk in this.queue.borrow().iter().filter_map(|(it, _)| it.as_ref()) {
                links.any(chunk);
            }
        } else {
            let _old = (
                (this.lock.take(), this.closing.take(), this.requests.take()),
                (this.write.take(), this.close_request.take()),
                (this.close.take(), this.pending_abort.take()),
                (this.aborted.take(), this.sink.take(), this.queue.take()),
            );
        }
    }
);

impl Sink {
    fn trace(&self, links: &mut Links<'_, '_>) {
        match self {
            Self::Functions {
                object,
                write,
                close,
                abort,
            } => {
                links.any(object);
                [write, close, abort]
                    .into_iter()
                    .flatten()
                    .for_each(|it| links.any(it));
            }
            Self::Transform(own) => links.instance(own.as_nullable()),
            Self::Nothing => {}
        }
    }

    fn note(&self, stream: &Stream) {
        if let Self::Functions {
            object,
            write,
            close,
            abort,
        } = self
        {
            stream.note(object);
            [write, close, abort]
                .into_iter()
                .flatten()
                .for_each(|it| stream.note(it));
        }
    }

    fn write(&self, stream: &Stream, chunk: Value) -> Settled {
        match self {
            Self::Functions { object, write, .. } if write.is_some() => {
                run(write.as_ref(), object, &[chunk, controller_of(stream)])
            }
            Self::Transform(transform) => Transform::write(transform, chunk),
            _ => Settled::nothing(),
        }
    }

    fn close(&self) -> Settled {
        match self {
            Self::Functions { object, close, .. } => run(close.as_ref(), object, &[]),
            Self::Transform(transform) => Transform::flush(transform),
            Self::Nothing => Settled::nothing(),
        }
    }

    fn abort(&self, reason: Value) -> Settled {
        match self {
            Self::Functions { object, abort, .. } => run(abort.as_ref(), object, &[reason]),
            Self::Transform(transform) => Transform::abort(transform, reason),
            Self::Nothing => Settled::nothing(),
        }
    }
}

/// What stands behind a `WritableStreamDefaultController`.
struct Controller {
    header: Header,
    face: Face,
    stream: Link<Writable>,
}

record!(Controller, |_own| &CONTROLLER_FACES, [], |this, links| {
    links.link(&this.stream);
});

/// What stands behind a `WritableStreamDefaultWriter`.
struct Writer {
    header: Header,
    face: Face,
    /// The stream, until the writer releases it.
    stream: Link<Writable>,
    /// What the promises are once the stream is released.
    released: RefCell<Option<Lock>>,
}

record!(Writer, |_own| &WRITER_FACES, [], |this, links| {
    links.link(&this.stream);
    if let Some(lock) = &*this.released.borrow() {
        lock.closed.trace(links);
        lock.ready.trace(links);
    }
});

const STREAM: &str = "WritableStream";
const CONTROLLER: &str = "WritableStreamDefaultController";
const WRITER: &str = "WritableStreamDefaultWriter";

thread_local! {
    pub(crate) static STREAMS: Class = stream_class();
    pub(super) static CONTROLLERS: Class = Class::new(
        CONTROLLER,
        0,
        construct_nothing,
        &[
            Member::Get("signal", |call| Ok(signal_of(&controlled(call)?))),
            Member::Method("error", 0, |call| {
                fail(&controlled(call)?, call.argument(0));
                Ok(Value::Undefined)
            }),
        ],
        |call| {
            let stream = js::face(&controlled(call)?).into();
            show_as(call, CONTROLLER, [("stream", stream)])
        },
    )
    .tagged(CONTROLLER);
    pub(super) static WRITERS: Class = Class::new(
        WRITER,
        1,
        construct_writer,
        &[
            Member::Get("closed", |call| {
                promised(this_writer(call).map(|it| it.promise(|lock| &lock.closed)))
            }),
            Member::Get("desiredSize", |call| {
                Ok(desired_size_value(&*this_writer(call)?.stream()?))
            }),
            Member::Get("ready", |call| {
                promised(this_writer(call).map(|it| it.promise(|lock| &lock.ready)))
            }),
            Member::Method("abort", 0, |call| {
                let stream = this_writer(call).and_then(|it| it.stream());
                promised(stream.map(|it| abort(&it, call.argument(0))))
            }),
            Member::Method("close", 0, |call| {
                promised(this_writer(call).and_then(|it| {
                    let stream = it.stream()?;
                    if stream.is_closing() {
                        return Err(invalid_state("Failure to close WritableStream"));
                    }
                    Ok(close(&stream))
                }))
            }),
            Member::Method("releaseLock", 0, |call| {
                let writer = this_writer(call)?;
                if let Some(stream) = writer.stream.get().object() {
                    *writer.released.borrow_mut() = release(stream);
                    writer.link(|it| &it.stream, Nullable::default());
                }
                Ok(Value::Undefined)
            }),
            Member::Method("write", 0, |call| {
                promised(this_writer(call).and_then(|writer| {
                    let stream = writer.stream()?;
                    let still_writes = || writer.stream.get().object().is_some();
                    Ok(write(&stream, call.argument(0), still_writes))
                }))
            }),
        ],
        show_writer,
    )
    .tagged(WRITER);
}

faces! {
    STREAMS = STREAM_FACES,
    CONTROLLERS = CONTROLLER_FACES,
    WRITERS = WRITER_FACES,
}

fn stream_class() -> Class {
    let class = Class::new(
        STREAM,
        0,
        construct,
        &[
            Member::Get("locked", |call| Ok(this_stream(call)?.is_locked().into())),
            Member::Method("abort", 0, |call| {
                let stream = this_unlocked(call);
                promised(stream.map(|it| abort(&it, call.argument(0))))
            }),
            Member::Method("close", 0, |call| {
                promised(this_unlocked(call).and_then(|stream| {
                    if stream.is_closing() {
                        return Err(invalid_state("Failure closing WritableStream"));
                    }
                    Ok(close(&stream))
                }))
            }),
            Member::Method("getWriter", 0, |call| {
                Ok(js::face(&acquire(&this_stream(call)?)?).into())
            }),
        ],
        |call| {
            let stream = this_stream(call)?;
            let state = match stream.state.get() {
                State::Writable => "writable",
                State::Erroring => "erroring",
                State::Closed => "closed",
                State::Errored => "errored",
            };
            let properties = [
                ("locked", stream.is_locked().into()),
                ("state", state.into()),
            ];
            show_as(call, STREAM, properties)
        },
    )
    .tagged(STREAM);
    js::set_clone_steps(&class.prototype, super::untransferable(STREAM));
    class
}

fn this_stream(call: &Call<'_>) -> Completion<Stream> {
    this(call, STREAM)
}

fn this_unlocked(call: &Call<'_>) -> Completion<Stream> {
    let stream = this_stream(call)?;
    if stream.is_locked() {
        return Err(invalid_state("WritableStream is locked"));
    }
    Ok(stream)
}

fn controlled(call: &Call<'_>) -> Completion<Stream> {
    let controller = this::<Controller>(call, CONTROLLER)?;
    Ok(controller.stream.get().known())
}

fn construct(call: &Call<'_>) -> Completion {
    check_new(call, STREAM)?;
    let sink = optional_object(call.borrowed(0), "sink")?;
    let strategy = nullable_object(call.borrowed(1), "strategy")?;
    let kind = get!(&sink, "type");
    if !kind.is_undefined() {
        let what = "argument 'type'";
        return Err(invalid_value(ErrorKind::Range, what, &kind, "is invalid"));
    }
    let size = size_of(&strategy)?;
    let mark = high_water_mark(&strategy, 1.0)?;
    let start = function_of(&sink, "start", "sink")?;
    let functions = Sink::Functions {
        write: function_of(&sink, "write", "sink")?,
        close: function_of(&sink, "close", "sink")?,
        abort: function_of(&sink, "abort", "sink")?,
        object: sink.clone(),
    };
    let stream = new_stream(functions, mark, size);
    let object = STREAMS.with(|class| constructed(call, &stream, &class.prototype))?;
    let started = match start {
        Some(start) => js::call(&start, &sink, &[controller_of(&stream)])?,
        None => Value::Undefined,
    };
    start_with(&stream, &started)?;
    Ok(object)
}

fn new_stream(sink: Sink, mark: f64, size: Value) -> Stream {
    let stream = Instance::new(Writable {
        high_water_mark: Cell::new(mark),
        has_backpressure: Cell::new(mark <= 0.0),
        ..Writable::default()
    });
    stream.start_link_value(|it| &it.size, size);
    sink.note(&stream);
    *stream.sink.borrow_mut() = Some(sink);
    stream
}

/// `CreateWritableStream`. It starts once `start` settles, if that is a promise.
pub(crate) fn create(sink: Sink, mark: f64, size: Value, start: &Value) -> Completion<Stream> {
    let stream = new_stream(sink, mark, size);
    start_with(&stream, start)?;
    Ok(stream)
}

fn start_with(stream: &Stream, started: &Value) -> Completion<()> {
    let code: StepCode<Writable> = |stream, _, outcome| {
        stream.is_started.set(true);
        match outcome {
            Ok(_) => advance(stream),
            Err(throw) => deal_with_rejection(stream, throw.into_value()),
        }
    };
    if matches!(started, Value::Object(_)) {
        js::when_settled(&js::promise_of(started)?, stream, Value::Undefined, code);
    } else {
        js::when_done(Ok(Value::Undefined), stream, Value::Undefined, code);
    }
    Ok(())
}

/// The controller of a stream as an object. The stream only keeps it as long as it uses it, since
/// that keeps the stream.
fn controller_of(stream: &Stream) -> Value {
    if let Some(controller) = stream.controller.get().object() {
        return js::face(controller).into();
    }
    let controller = Instance::new(Controller {
        header: Header::new(),
        face: Face::default(),
        stream: Link::default(),
    });
    controller.start_link(|it| &it.stream, Nullable::of(stream.clone()));
    stream.link(|it| &it.controller, Nullable::of(controller.clone()));
    js::face(&controller).into()
}

fn signal_of(stream: &Stream) -> Value {
    let signal = stream.signal.get();
    if !signal.is_undefined() {
        return signal;
    }
    let signal = js::new_abort_signal();
    let reason = stream.aborted.borrow().clone();
    if let Some(reason) = reason {
        js::abort_signal(&signal, reason);
    }
    stream.link_value(|it| &it.signal, signal.clone());
    signal
}

impl Writable {
    pub(crate) fn is_locked(&self) -> bool {
        self.lock.borrow().is_some()
    }

    pub(crate) fn is_writable(&self) -> bool {
        self.state.get() == State::Writable
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.state.get() == State::Closed
    }

    /// What the stream failed with, if it did.
    pub(crate) fn stored_error(&self) -> Option<Value> {
        (self.state.get() == State::Errored).then(|| self.error.get())
    }

    /// What it failed with, or is about to.
    pub(crate) fn any_error(&self) -> Value {
        self.error.get()
    }

    /// The same if it is only about to fail.
    pub(super) fn coming_error(&self) -> Option<Value> {
        (self.state.get() == State::Erroring).then(|| self.error.get())
    }

    /// `WritableStreamCloseQueuedOrInFlight`.
    pub(crate) fn is_closing(&self) -> bool {
        self.close_request.borrow().is_some() || self.close.borrow().is_some()
    }

    fn has_ended(&self) -> bool {
        matches!(self.state.get(), State::Closed | State::Errored)
    }

    fn desired_size(&self) -> f64 {
        self.high_water_mark.get() - self.total.get()
    }

    /// Changes the promises of the writer, if there is one.
    fn with_lock(&self, change: impl FnOnce(&Lock)) {
        if let Some(lock) = &*self.lock.borrow() {
            change(lock);
        }
    }

    fn end(&self) {
        let _old = (self.sink.take(), self.controller.take(), self.size.take());
    }

    fn shift(&self) {
        let first = self.queue.borrow_mut().pop_front();
        if let Some((_, size)) = first {
            self.total.set((self.total.get() - size).max(0.0));
        }
    }

    fn update_backpressure(&self) {
        let has = self.desired_size() <= 0.0;
        if has != self.has_backpressure.replace(has) {
            self.with_lock(|lock| {
                if has {
                    lock.ready.renew();
                } else {
                    lock.ready.resolve();
                }
            });
        }
    }
}

/// The promise that settles once a stream is closed or fails, whoever writes to it.
pub(crate) fn when_closed(stream: &Writable) -> Value {
    match stream.state.get() {
        State::Closed => resolved(Value::Undefined),
        State::Errored => rejected(js::Throw::new(stream.error.get())),
        _ => when_settled(&stream.closing),
    }
}

/// `WritableStreamAbort`.
pub(crate) fn abort(stream: &Stream, reason: Value) -> Value {
    if stream.has_ended() {
        return resolved(Value::Undefined);
    }
    if stream.aborted.borrow().is_none() {
        stream.note(&reason);
        *stream.aborted.borrow_mut() = Some(reason.clone());
        let signal = stream.signal.get();
        if !signal.is_undefined() {
            js::abort_signal(&signal, reason.clone());
        }
    }
    if stream.has_ended() {
        return resolved(Value::Undefined);
    }
    if let Some(abort) = &*stream.pending_abort.borrow() {
        return abort.promise.promise();
    }
    let was_erroring = stream.state.get() == State::Erroring;
    let promise = Deferred::new();
    let result = promise.promise();
    *stream.pending_abort.borrow_mut() = Some(Abort {
        promise,
        reason: if was_erroring {
            Value::Undefined
        } else {
            reason.clone()
        },
        was_erroring,
    });
    if !was_erroring {
        start_erroring(stream, reason);
    }
    result
}

/// `WritableStreamClose`.
fn close(stream: &Stream) -> Value {
    if stream.has_ended() {
        return rejected(invalid_state("WritableStream is closed"));
    }
    let promise = Deferred::new();
    let result = promise.promise();
    *stream.close_request.borrow_mut() = Some(promise);
    if stream.has_backpressure.get() && stream.is_writable() {
        stream.with_lock(|lock| lock.ready.resolve());
    }
    stream.queue.borrow_mut().push_back((None, 0.0));
    advance(stream);
    result
}

/// `WritableStreamDefaultWriterCloseWithErrorPropagation`.
pub(crate) fn close_unless_closed(stream: &Stream) -> Value {
    if let Some(error) = stream.stored_error() {
        return rejected(js::Throw::new(error));
    }
    if stream.is_closing() || stream.is_closed() {
        return resolved(Value::Undefined);
    }
    close(stream)
}

fn deal_with_rejection(stream: &Stream, error: Value) {
    if stream.is_writable() {
        start_erroring(stream, error);
    } else {
        finish_erroring(stream);
    }
}

fn start_erroring(stream: &Stream, reason: Value) {
    stream.state.set(State::Erroring);
    stream.link_value(|it| &it.error, reason.clone());
    stream.with_lock(|lock| lock.ready.fail(reason));
    let is_busy = stream.write.borrow().is_some() || stream.close.borrow().is_some();
    if !is_busy && stream.is_started.get() {
        finish_erroring(stream);
    }
}

fn finish_erroring(stream: &Stream) {
    stream.state.set(State::Errored);
    let _queue = stream.queue.take();
    stream.total.set(0.0);
    let error = stream.error.get();
    for request in stream.requests.take() {
        request.reject(error.clone());
    }
    let Some(abort) = stream.pending_abort.take() else {
        reject_close_and_closed(stream);
        stream.end();
        return;
    };
    if abort.was_erroring {
        abort.promise.reject(error);
        reject_close_and_closed(stream);
        stream.end();
        return;
    }
    let sink = stream.sink.borrow().clone();
    let aborted = sink.map_or_else(Settled::nothing, |sink| sink.abort(abort.reason));
    stream.end();
    aborted.then(
        stream,
        abort.promise.promise(),
        |stream, promise, outcome| {
            Deferred::of(&promise).settle(outcome.map(|_| Value::Undefined));
            reject_close_and_closed(stream);
        },
    );
}

fn reject_close_and_closed(stream: &Stream) {
    let error = stream.error.get();
    if let Some(request) = stream.close_request.take() {
        request.reject(error.clone());
    }
    if let Some(closing) = &*stream.closing.borrow() {
        closing.reject(error.clone());
    }
    stream.with_lock(|lock| lock.closed.reject(error));
}

/// Locks a stream for a writer, or for the library itself.
pub(crate) fn lock(stream: &Stream) -> Completion<()> {
    if stream.is_locked() {
        return Err(invalid_state("WritableStream is locked"));
    }
    let error = stream.error.get();
    let (closed, ready) = match stream.state.get() {
        State::Writable if !stream.is_closing() && stream.has_backpressure.get() => {
            (Promised::default(), Promised::default())
        }
        State::Writable => (Promised::default(), Promised::resolved()),
        State::Erroring => (Promised::default(), Promised::rejected(error)),
        State::Closed => (Promised::resolved(), Promised::resolved()),
        State::Errored => (Promised::rejected(error.clone()), Promised::rejected(error)),
    };
    *stream.lock.borrow_mut() = Some(Lock { closed, ready });
    Ok(())
}

/// `WritableStreamDefaultWriterRelease`. The result is what the promises of the writer are from now
/// on.
pub(super) fn release(stream: &Stream) -> Option<Lock> {
    let lock = stream.lock.take()?;
    let error = invalid_state("Writer has been released").into_value();
    lock.ready.fail(error.clone());
    lock.closed.fail(error);
    Some(lock)
}

/// The promise that settles once a stream that is locked has room, or fails.
#[cfg(feature = "web_adapters")]
pub(crate) fn ready(stream: &Stream) -> Value {
    let lock = stream.lock.borrow();
    lock.as_ref()
        .map(|it| it.ready.promise())
        .unwrap_or_default()
}

/// Runs `code` once a stream that is locked has room, or fails.
pub(crate) fn when_ready<T: Cyclic>(stream: &Stream, own: &Instance<T>, code: StepCode<T>) {
    stream.with_lock(|lock| lock.ready.then(own, Value::Undefined, code));
}

/// Runs `code` once a stream that is locked closes, fails or is released.
pub(crate) fn when_released_or_closed<T: Cyclic>(
    stream: &Stream,
    own: &Instance<T>,
    code: StepCode<T>,
) {
    stream.with_lock(|lock| lock.closed.then(own, Value::Undefined, code));
}

/// `WritableStreamDefaultWriterWrite`. The function of the strategy can release the stream, which
/// `still_writes` tells.
pub(crate) fn write(stream: &Stream, chunk: Value, still_writes: impl Fn() -> bool) -> Value {
    let size = measure(&stream.size.get(), &chunk).unwrap_or_else(|throw| {
        fail(stream, throw.into_value());
        1.into()
    });
    if !still_writes() {
        return rejected(invalid_state("Mismatched WritableStreams"));
    }
    if let Some(error) = stream.stored_error() {
        return rejected(js::Throw::new(error));
    }
    if stream.is_closing() || stream.is_closed() {
        return rejected(invalid_state("WritableStream is closed"));
    }
    if let Some(error) = stream.coming_error() {
        return rejected(js::Throw::new(error));
    }
    let promise = Deferred::new();
    let result = promise.promise();
    stream.requests.borrow_mut().push_back(promise);
    match checked_size(&size) {
        Ok(size) => {
            stream.note(&chunk);
            stream.queue.borrow_mut().push_back((Some(chunk), size));
            stream.total.set(stream.total.get() + size);
            if !stream.is_closing() && stream.is_writable() {
                stream.update_backpressure();
            }
            advance(stream);
        }
        Err(throw) => fail(stream, throw.into_value()),
    }
    result
}

/// `WritableStreamDefaultControllerAdvanceQueueIfNeeded`.
fn advance(stream: &Stream) {
    if !stream.is_started.get() || stream.write.borrow().is_some() {
        return;
    }
    if stream.state.get() == State::Erroring {
        finish_erroring(stream);
        return;
    }
    let first = stream.queue.borrow().front().map(|(it, _)| it.clone());
    match first {
        Some(Some(chunk)) => process_write(stream, chunk),
        Some(None) => process_close(stream),
        None => {}
    }
}

fn process_close(stream: &Stream) {
    *stream.close.borrow_mut() = stream.close_request.take();
    stream.shift();
    let sink = stream.sink.borrow().clone();
    let closed = sink.map_or_else(Settled::nothing, |sink| sink.close());
    stream.end();
    closed.then(stream, Value::Undefined, |stream, _, outcome| {
        let request = stream.close.take();
        let abort = stream.pending_abort.take();
        match outcome {
            Ok(_) => {
                request.inspect(|it| it.resolve(Value::Undefined));
                if stream.state.get() == State::Erroring {
                    stream.link_value(|it| &it.error, Value::Undefined);
                    abort.inspect(|it| it.promise.resolve(Value::Undefined));
                }
                stream.state.set(State::Closed);
                if let Some(closing) = &*stream.closing.borrow() {
                    closing.resolve();
                }
                stream.with_lock(|lock| lock.closed.resolve());
            }
            Err(throw) => {
                let error = throw.into_value();
                request.inspect(|it| it.reject(error.clone()));
                abort.inspect(|it| it.promise.reject(error.clone()));
                deal_with_rejection(stream, error);
            }
        }
    });
}

fn process_write(stream: &Stream, chunk: Value) {
    let request = stream.requests.borrow_mut().pop_front();
    *stream.write.borrow_mut() = request;
    let sink = stream.sink.borrow().clone();
    let written = sink.map_or_else(Settled::nothing, |sink| sink.write(stream, chunk));
    written.then(stream, Value::Undefined, |stream, _, outcome| {
        let request = stream.write.take();
        match outcome {
            Ok(_) => {
                request.inspect(|it| it.resolve(Value::Undefined));
                stream.shift();
                if !stream.is_closing() && stream.is_writable() {
                    stream.update_backpressure();
                }
                advance(stream);
            }
            Err(throw) => {
                let error = throw.into_value();
                if stream.is_writable() {
                    stream.end();
                }
                request.inspect(|it| it.reject(error.clone()));
                deal_with_rejection(stream, error);
            }
        }
    });
}

/// Makes a stream fail, if it is still writable: `WritableStreamDefaultControllerErrorIfNeeded`.
pub(crate) fn fail(stream: &Stream, error: Value) {
    if stream.is_writable() {
        stream.end();
        start_erroring(stream, error);
    }
}

fn acquire(stream: &Stream) -> Completion<Instance<Writer>> {
    lock(stream)?;
    let writer = Instance::new(Writer {
        header: Header::new(),
        face: Face::default(),
        stream: Link::default(),
        released: RefCell::default(),
    });
    writer.start_link(|it| &it.stream, Nullable::of(stream.clone()));
    Ok(writer)
}

fn construct_writer(call: &Call<'_>) -> Completion {
    check_new(call, WRITER)?;
    let stream = js::instance_behind::<Writable>(call.borrowed(0)).ok_or_else(|| {
        let expected = "an instance of WritableStream";
        invalid_type("stream", expected, call.borrowed(0))
    })?;
    let writer = acquire(&stream)?;
    WRITERS.with(|class| constructed(call, &writer, &class.prototype))
}

fn this_writer(call: &Call<'_>) -> Completion<Instance<Writer>> {
    this(call, WRITER)
}

impl Writer {
    fn stream(&self) -> Completion<Stream> {
        let unbound = || invalid_state("Writer is not bound to a WritableStream");
        self.stream.get().object().cloned().ok_or_else(unbound)
    }

    /// One of its two promises.
    fn promise(&self, of: fn(&Lock) -> &Promised) -> Value {
        let stream = self.stream.get();
        let lock = stream.object().map_or(&self.released, |it| &it.lock);
        let lock = lock.borrow();
        lock.as_ref().map(|it| of(it).promise()).unwrap_or_default()
    }
}

fn desired_size_value(stream: &Writable) -> Value {
    match stream.state.get() {
        State::Errored | State::Erroring => Value::Null,
        State::Closed => 0.into(),
        State::Writable => stream.desired_size().into(),
    }
}

fn show_writer(call: &Call<'_>) -> Completion {
    let writer = this_writer(call)?;
    let stream = writer.stream()?;
    let properties = [
        ("stream", js::face(&stream).into()),
        ("close", writer.promise(|lock| &lock.closed)),
        ("ready", writer.promise(|lock| &lock.ready)),
        ("desiredSize", desired_size_value(&stream)),
    ];
    show_as(call, WRITER, properties)
}

/// `internal/streams/writable`: what modules in JavaScript need besides the class.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = js::Object::new();
        let class = STREAMS.with(|it| it.constructor.clone());
        exports.define_value("WritableStream", class, js::Attributes::ALL);
        exports
    });
    Ok(exports.into())
}
