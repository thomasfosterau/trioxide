//! `ReadableStream` and its controllers (Streams Standard §4), whose abstract operations have the
//! same names here.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Deferred, ErrorKind, Face, Header, Instance, Link,
    Links, Nullable, Object, Throw, Value, ValueLink,
};

use super::{
    bytes::{self, Bytes, CONTROLLERS as BYTE_CONTROLLERS},
    common::{
        Class, Member, Promised, Settled, check_new, checked_size, construct_nothing, constructed,
        faces, flag, function_of, high_water_mark, invalid_state, invalid_value, measure,
        nullable_object, optional_object, promised, record, rejected, resolved, run, show_as,
        size_of, this,
    },
    iterate::{self, Items, Loop},
    pipe::{self, Pipe, Prevented},
    reader,
    tee::{self, Tee},
    transform::Transform,
    writable::{self, Writable},
};
#[cfg(feature = "fetch")]
use crate::fetch::body::Whole;
use crate::{access::get, errors::invalid_type};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum State {
    #[default]
    Readable,
    Closed,
    Errored,
}

/// Where the chunks of a stream come from.
#[derive(Clone)]
pub(crate) enum Source {
    /// The program's object, and its functions.
    Functions {
        object: Value,
        pull: Option<Value>,
        cancel: Option<Value>,
    },
    /// The library's functions, which return promises themselves.
    Own {
        pull: Value,
        cancel: Value,
    },
    Items(Instance<Items>),
    Transform(Instance<Transform>),
    /// One of the two branches of another stream.
    Branch(Instance<Tee>, usize),
    /// Bytes that it gives at once.
    #[cfg(feature = "fetch")]
    Whole(std::rc::Rc<Whole>),
    Nothing,
}

/// Something of the library that reads a chunk.
#[cfg(any(feature = "fetch", feature = "web_adapters"))]
pub(crate) trait Reads {
    fn chunk(&self, value: Value);
    fn close(&self);
    fn error(&self, error: Value);
    fn trace(&self, links: &mut Links<'_, '_>);
}

/// Who waits for a chunk.
pub(crate) enum Request {
    Promise(Deferred),
    Loop(Instance<Loop>, Deferred),
    Pipe(Instance<Pipe>),
    Tee(Instance<Tee>),
    #[cfg(any(feature = "fetch", feature = "web_adapters"))]
    Own(Box<dyn Reads>),
}

impl Request {
    pub(super) fn chunk(self, value: Value) {
        match self {
            Self::Promise(promise) => promise.resolve(js::create_iter_result_object(value, false)),
            Self::Loop(own, promise) => iterate::chunk(&own, &promise, value),
            Self::Pipe(own) => pipe::chunk(&own, value),
            Self::Tee(own) => tee::chunk(&own, value),
            #[cfg(any(feature = "fetch", feature = "web_adapters"))]
            Self::Own(own) => own.chunk(value),
        }
    }

    pub(super) fn close(self, value: Value) {
        match self {
            Self::Promise(promise) => promise.resolve(js::create_iter_result_object(value, true)),
            Self::Loop(own, promise) => iterate::close(&own, &promise),
            Self::Pipe(own) => pipe::close(&own),
            Self::Tee(own) => tee::close(&own),
            #[cfg(any(feature = "fetch", feature = "web_adapters"))]
            Self::Own(own) => own.close(),
        }
    }

    pub(super) fn error(self, error: Value) {
        match self {
            Self::Promise(promise) => promise.reject(error),
            Self::Loop(own, promise) => iterate::error(&own, &promise, error),
            // They hear of it from the stream.
            Self::Pipe(_) => {}
            Self::Tee(own) => tee::error(&own),
            #[cfg(any(feature = "fetch", feature = "web_adapters"))]
            Self::Own(own) => own.error(error),
        }
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        match self {
            Self::Promise(promise) => links.any(&promise.promise()),
            Self::Loop(own, promise) => {
                links.instance(own.as_nullable());
                links.any(&promise.promise());
            }
            Self::Pipe(own) => links.instance(own.as_nullable()),
            Self::Tee(own) => links.instance(own.as_nullable()),
            #[cfg(any(feature = "fetch", feature = "web_adapters"))]
            Self::Own(own) => own.trace(links),
        }
    }
}

/// What a stream has while something reads it.
pub(crate) struct Lock {
    pub(super) is_byob: bool,
    pub(super) requests: VecDeque<Request>,
    /// Settles once the stream closes or fails.
    pub(super) closed: Promised,
}

/// What stands behind a `ReadableStream`, with what the standard has in its controller.
#[derive(Default)]
pub(crate) struct Readable {
    header: Header,
    face: Face,
    pub(crate) state: Cell<State>,
    pub(super) is_disturbed: Cell<bool>,
    pub(crate) error: ValueLink,
    pub(super) lock: RefCell<Option<Lock>>,
    /// Settles once the stream closes or fails, whoever reads it.
    closing: RefCell<Option<Promised>>,

    controller: Link<Controller>,
    source: RefCell<Option<Source>>,
    size: ValueLink,
    high_water_mark: Cell<f64>,
    queue: RefCell<VecDeque<(Value, f64)>>,
    pub(super) total: Cell<f64>,
    is_started: Cell<bool>,
    is_pulling: Cell<bool>,
    pulls_again: Cell<bool>,
    pub(super) is_closing: Cell<bool>,
    /// Of one that was transferred: the port it uses, and that of the original.
    pub(crate) ports: ValueLink,
    /// What one of bytes has too.
    pub(super) bytes: Option<Bytes>,
}

pub(crate) type Stream = Instance<Readable>;

record!(
    Readable,
    |_own| &STREAM_FACES,
    [error, size, ports],
    |this, links| {
        links.link(&this.controller);
        if links.is_visiting() {
            if let Some(lock) = &*this.lock.borrow() {
                lock.requests.iter().for_each(|it| it.trace(links));
                lock.closed.trace(links);
            }
            if let Some(closing) = &*this.closing.borrow() {
                closing.trace(links);
            }
            if let Some(source) = &*this.source.borrow() {
                source.trace(links);
            }
            this.queue.borrow().iter().for_each(|(it, _)| links.any(it));
        } else {
            let _old = (
                this.lock.take(),
                this.closing.take(),
                this.source.take(),
                this.queue.take(),
            );
        }
        if let Some(bytes) = &this.bytes {
            bytes.trace(links);
        }
    }
);

/// What stands behind the controller of either kind of stream.
pub(crate) struct Controller {
    header: Header,
    face: Face,
    pub(super) stream: Link<Readable>,
    is_of_bytes: bool,
}

record!(
    Controller,
    |own| if own.is_of_bytes {
        &BYTE_CONTROLLER_FACES
    } else {
        &CONTROLLER_FACES
    },
    [],
    |this, links| {
        links.link(&this.stream);
    }
);

const STREAM: &str = "ReadableStream";
const CONTROLLER: &str = "ReadableStreamDefaultController";

thread_local! {
    pub(crate) static STREAMS: Class = stream_class();
    pub(super) static CONTROLLERS: Class = Class::new(
        CONTROLLER,
        0,
        construct_nothing,
        &[
            Member::Get("desiredSize", |call| Ok(desired_size_value(&*controlled(call)?))),
            Member::Method("close", 0, |call| {
                let stream = controlled(call)?;
                check_open(&stream)?;
                close(&stream)?;
                Ok(Value::Undefined)
            }),
            Member::Method("enqueue", 0, |call| {
                let stream = controlled(call)?;
                check_open(&stream)?;
                enqueue(&stream, call.argument(0))?;
                Ok(Value::Undefined)
            }),
            Member::Method("error", 0, |call| {
                fail(&controlled(call)?, call.argument(0));
                Ok(Value::Undefined)
            }),
        ],
        |call| {
            controlled(call)?;
            show_as(call, CONTROLLER, [])
        },
    )
    .tagged(CONTROLLER);
}

faces! {
    STREAMS = STREAM_FACES,
    CONTROLLERS = CONTROLLER_FACES,
    BYTE_CONTROLLERS = BYTE_CONTROLLER_FACES,
}

fn stream_class() -> Class {
    let class = Class::new(
        STREAM,
        0,
        construct,
        &[
            Member::Get("locked", |call| Ok(this_stream(call)?.is_locked().into())),
            Member::Method("cancel", 0, |call| {
                promised(this_stream(call).and_then(|stream| {
                    if stream.is_locked() {
                        return Err(invalid_state("ReadableStream is locked"));
                    }
                    Ok(cancel(&stream, call.argument(0)))
                }))
            }),
            Member::Method("getReader", 0, reader::get_reader),
            Member::Method("pipeThrough", 1, pipe_through),
            Member::Method("pipeTo", 1, |call| promised(pipe_to(call))),
            Member::Method("tee", 0, |call| {
                let [first, second] = tee::tee(&this_stream(call)?)?;
                let branches = [js::face(&first).into(), js::face(&second).into()];
                Ok(js::create_array_from_list(branches).into())
            }),
            Member::Method("values", 0, |call| {
                let stream = this_stream(call)?;
                let options = nullable_object(call.borrowed(0), "options")?;
                iterate::values(&stream, flag(&options, "preventCancel")?)
            }),
        ],
        |call| {
            let stream = this_stream(call)?;
            let state = match stream.state.get() {
                State::Readable => "readable",
                State::Closed => "closed",
                State::Errored => "errored",
            };
            let properties = [
                ("locked", stream.is_locked().into()),
                ("state", state.into()),
                ("supportsBYOB", stream.bytes.is_some().into()),
            ];
            show_as(call, STREAM, properties)
        },
    )
    .tagged(STREAM);
    let Class {
        constructor,
        prototype,
    } = &class;
    constructor.define_functions(&[("from", 1, |call| {
        Ok(js::face(&iterate::from(call.borrowed(0))?).into())
    })]);
    if let Ok(values) = js::get_v_at(&prototype.into(), js::site!("values")) {
        let attributes = Attributes::HIDDEN;
        prototype.define_value(js::Symbol::async_iterator(), values, attributes);
    }
    js::set_clone_steps(prototype, super::untransferable(STREAM));
    class
}

fn this_stream(call: &Call<'_>) -> Completion<Stream> {
    this(call, STREAM)
}

/// The stream of the controller that is `this`.
fn controlled(call: &Call<'_>) -> Completion<Stream> {
    let controller = this::<Controller>(call, CONTROLLER)?;
    if controller.is_of_bytes {
        return Err(super::common::invalid_this(CONTROLLER));
    }
    Ok(controller.stream.get().known())
}

/// The stream of a controller that the library's functions of [`Source::Own`] get, if it still
/// has one.
#[cfg(feature = "blob")]
pub(crate) fn controlled_by(controller: &Value) -> Option<Stream> {
    let controller = js::instance_behind::<Controller>(controller)?;
    controller.stream.get().object().cloned()
}

/// The same for the controller of a stream of bytes.
pub(super) fn controlled_bytes(call: &Call<'_>, name: &str) -> Completion<Stream> {
    let controller = this::<Controller>(call, name)?;
    if !controller.is_of_bytes {
        return Err(super::common::invalid_this(name));
    }
    Ok(controller.stream.get().known())
}

fn check_open(stream: &Readable) -> Completion<()> {
    if stream.can_close_or_enqueue() {
        return Ok(());
    }
    Err(invalid_state("Controller is already closed"))
}

fn construct(call: &Call<'_>) -> Completion {
    check_new(call, STREAM)?;
    let source = optional_object(call.borrowed(0), "source")?;
    let strategy = nullable_object(call.borrowed(1), "strategy")?;
    let kind = get!(&source, "type");
    let is_of_bytes = js::to_string(&kind)?.as_ascii() == Some("bytes");
    let (mark, size, bytes);
    if is_of_bytes {
        let given = get!(&strategy, "size");
        if !given.is_undefined() {
            let what = "property 'strategy.size'";
            return Err(invalid_value(ErrorKind::Range, what, &given, "is invalid"));
        }
        size = Value::Undefined;
        mark = high_water_mark(&strategy, 0.0)?;
        let chunk_size = get!(&source, "autoAllocateChunkSize");
        if matches!(&chunk_size, Value::Number(size) if size.get() == 0.0) {
            let what = "property 'source.autoAllocateChunkSize'";
            return Err(invalid_value(
                ErrorKind::Type,
                what,
                &chunk_size,
                "is invalid",
            ));
        }
        bytes = Some(Bytes::new(chunk_size));
    } else {
        if !kind.is_undefined() {
            let what = "property 'source.type'";
            return Err(invalid_value(ErrorKind::Type, what, &kind, "is invalid"));
        }
        size = size_of(&strategy)?;
        mark = 1.0;
        bytes = None;
    }
    let start = function_of(&source, "start", "source")?;
    let functions = Source::Functions {
        pull: function_of(&source, "pull", "source")?,
        cancel: function_of(&source, "cancel", "source")?,
        object: source.clone(),
    };
    let mark = if is_of_bytes {
        mark
    } else {
        high_water_mark(&strategy, mark)?
    };
    let stream = new_stream(functions, mark, size, bytes);
    let object = STREAMS.with(|class| constructed(call, &stream, &class.prototype))?;
    let started = match start {
        Some(start) => {
            let controller = controller_of(&stream);
            Settled::of(Ok(js::call(&start, &source, &[controller])?))
        }
        None => Settled::nothing(),
    };
    started.then(&stream, Value::Undefined, on_started);
    Ok(object)
}

fn new_stream(source: Source, mark: f64, size: Value, bytes: Option<Bytes>) -> Stream {
    let stream = Instance::new(Readable {
        high_water_mark: Cell::new(mark),
        bytes,
        ..Readable::default()
    });
    stream.start_link_value(|it| &it.size, size);
    source.note(&stream);
    *stream.source.borrow_mut() = Some(source);
    stream
}

/// `CreateReadableStream` and `CreateReadableByteStream`.
pub(crate) fn create(source: Source, mark: f64, size: Value, is_of_bytes: bool) -> Stream {
    let bytes = is_of_bytes.then(|| Bytes::new(Value::Undefined));
    let stream = new_stream(source, mark, size, bytes);
    Settled::nothing().then(&stream, Value::Undefined, on_started);
    stream
}

/// The same for one that starts when a promise settles.
pub(super) fn create_later(source: Source, mark: f64, size: Value, start: Value) -> Stream {
    let stream = new_stream(source, mark, size, None);
    Settled::of(Ok(start)).then(&stream, Value::Undefined, on_started);
    stream
}

fn on_started(stream: &Stream, _: Value, outcome: Completion) {
    match outcome {
        Ok(_) => {
            stream.is_started.set(true);
            pull_if_needed(stream);
        }
        Err(throw) => fail(stream, throw.into_value()),
    }
}

/// The controller of a stream as an object. The stream only keeps it as long as it uses it, since
/// that keeps the stream.
pub(super) fn controller_of(stream: &Stream) -> Value {
    if let Some(controller) = stream.controller.get().object() {
        return js::face(controller).into();
    }
    let controller = Instance::new(Controller {
        header: Header::new(),
        face: Face::default(),
        stream: Link::default(),
        is_of_bytes: stream.bytes.is_some(),
    });
    controller.start_link(|it| &it.stream, Nullable::of(stream.clone()));
    stream.link(|it| &it.controller, Nullable::of(controller.clone()));
    js::face(&controller).into()
}

fn signal_of(options: &Value) -> Completion {
    let signal = get!(options, "signal");
    if signal.is_undefined() || js::is_abort_signal(&signal) {
        return Ok(signal);
    }
    let expected = "an instance of AbortSignal";
    Err(invalid_type("options.signal", expected, &signal))
}

/// The options of a pipe, in the order in which Node reads them.
fn pipe_options(options: &Value) -> Completion<(Prevented, Value)> {
    let options = nullable_object(options, "options")?;
    let prevented = Prevented {
        abort: flag(&options, "preventAbort")?,
        cancel: flag(&options, "preventCancel")?,
        close: flag(&options, "preventClose")?,
    };
    Ok((prevented, signal_of(&options)?))
}

fn check_unlocked(source: &Readable, destination: &Writable) -> Completion<()> {
    if source.is_locked() {
        return Err(invalid_state("The ReadableStream is locked"));
    }
    if destination.is_locked() {
        return Err(invalid_state("The WritableStream is locked"));
    }
    Ok(())
}

fn writable_of(value: &Value) -> Completion<writable::Stream> {
    js::instance_behind(value).ok_or_else(|| {
        let expected = "an instance of WritableStream";
        invalid_type("transform.writable", expected, value)
    })
}

fn pipe_through(call: &Call<'_>) -> Completion {
    let stream = this_stream(call)?;
    let transform = call.borrowed(0);
    let readable = if transform.is_nullish() {
        Value::Undefined
    } else {
        get!(transform, "readable")
    };
    if js::instance_behind::<Readable>(&readable).is_none() {
        let expected = "an instance of ReadableStream";
        return Err(invalid_type("transform.readable", expected, &readable));
    }
    let writable = writable_of(&get!(transform, "writable"))?;
    let (prevented, signal) = pipe_options(call.borrowed(1))?;
    check_unlocked(&stream, &writable)?;
    js::set_handled(&pipe::pipe(&stream, &writable, prevented, &signal)?);
    Ok(readable)
}

fn pipe_to(call: &Call<'_>) -> Completion {
    let stream = this_stream(call)?;
    let writable = writable_of(call.borrowed(0))?;
    let (prevented, signal) = pipe_options(call.borrowed(1))?;
    check_unlocked(&stream, &writable)?;
    pipe::pipe(&stream, &writable, prevented, &signal)
}

impl Source {
    fn pull(&self, stream: &Stream) -> Settled {
        match self {
            Self::Functions { object, pull, .. } => match pull {
                Some(_) => run(pull.as_ref(), object, &[controller_of(stream)]),
                None => Settled::nothing(),
            },
            Self::Own { pull, .. } => {
                Settled::of(js::call(pull, &Value::Undefined, &[controller_of(stream)]))
            }
            Self::Items(items) => iterate::pull(items, stream),
            Self::Transform(transform) => transform.pull(),
            Self::Branch(tee, _) => {
                tee::pull(tee);
                Settled::nothing()
            }
            #[cfg(feature = "fetch")]
            Self::Whole(whole) => {
                let bytes = whole.take();
                if !bytes.is_empty() {
                    let chunk = js::create_uint8_array(bytes).into();
                    if let Err(throw) = enqueue(stream, chunk) {
                        return Settled::Done(Err(throw));
                    }
                }
                js::when_done(
                    Ok(Value::Undefined),
                    stream,
                    Value::Undefined,
                    |stream, _, _| {
                        // A buffer that is only partly filled fails the stream.
                        if stream.is_readable() && close(stream).is_ok() {
                            let _ = bytes::respond_to_close(stream);
                        }
                    },
                );
                Settled::nothing()
            }
            Self::Nothing => Settled::nothing(),
        }
    }

    fn cancel(&self, reason: Value) -> Settled {
        match self {
            Self::Functions { object, cancel, .. } => run(cancel.as_ref(), object, &[reason]),
            Self::Own { cancel, .. } => run(Some(cancel), &Value::Undefined, &[reason]),
            Self::Items(items) => iterate::cancel(items, reason),
            Self::Transform(transform) => Transform::cancel(transform, reason),
            Self::Branch(tee, index) => tee::cancel(tee, *index, reason),
            #[cfg(feature = "fetch")]
            Self::Whole(_) => Settled::nothing(),
            Self::Nothing => Settled::nothing(),
        }
    }

    fn note(&self, stream: &Stream) {
        if let Self::Functions {
            object,
            pull,
            cancel,
        } = self
        {
            stream.note(object);
            pull.iter().chain(cancel).for_each(|it| stream.note(it));
        } else if let Self::Own { pull, cancel } = self {
            stream.note(pull);
            stream.note(cancel);
        }
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        match self {
            Self::Functions {
                object,
                pull,
                cancel,
            } => {
                links.any(object);
                pull.iter().chain(cancel).for_each(|it| links.any(it));
            }
            Self::Own { pull, cancel } => {
                links.any(pull);
                links.any(cancel);
            }
            Self::Items(own) => links.instance(own.as_nullable()),
            Self::Transform(own) => links.instance(own.as_nullable()),
            Self::Branch(own, _) => links.instance(own.as_nullable()),
            #[cfg(feature = "fetch")]
            Self::Whole(_) => {}
            Self::Nothing => {}
        }
    }
}

impl Readable {
    /// Whether something has read from it, or canceled it.
    #[cfg(feature = "fetch")]
    pub(crate) fn is_disturbed(&self) -> bool {
        self.is_disturbed.get()
    }

    pub(crate) fn is_locked(&self) -> bool {
        self.lock.borrow().is_some()
    }

    /// Whether its source may give it more, going by the strategy.
    #[cfg(any(feature = "fetch_client", feature = "web_adapters"))]
    pub(crate) fn has_room(&self) -> bool {
        self.is_readable() && self.high_water_mark.get() > self.total.get()
    }

    /// Whether it has chunks that nobody has read yet.
    #[cfg(feature = "blob")]
    pub(crate) fn has_unread(&self) -> bool {
        self.is_readable() && self.total.get() > 0.0
    }

    pub(super) fn has_requests(&self) -> bool {
        let lock = self.lock.borrow();
        lock.as_ref().is_some_and(|it| !it.requests.is_empty())
    }

    /// The first of who waits for a chunk.
    pub(super) fn take_request(&self) -> Option<Request> {
        self.lock.borrow_mut().as_mut()?.requests.pop_front()
    }

    pub(super) fn take_requests(&self) -> VecDeque<Request> {
        let mut lock = self.lock.borrow_mut();
        let requests = lock.as_mut().map(|it| std::mem::take(&mut it.requests));
        requests.unwrap_or_default()
    }

    pub(super) fn is_read_into(&self) -> bool {
        self.lock.borrow().as_ref().is_some_and(|it| it.is_byob)
    }

    pub(super) fn add_request(&self, request: Request) {
        if let Some(lock) = &mut *self.lock.borrow_mut() {
            lock.requests.push_back(request);
        }
    }

    pub(crate) fn is_readable(&self) -> bool {
        self.state.get() == State::Readable
    }

    /// `ReadableStreamDefaultControllerCanCloseOrEnqueue`.
    pub(super) fn can_close_or_enqueue(&self) -> bool {
        !self.is_closing.get() && self.is_readable()
    }

    fn should_pull(&self) -> bool {
        self.can_close_or_enqueue()
            && self.is_started.get()
            && (self.has_requests() || self.desired_size() > 0.0)
    }

    /// Whether the stream has no room for more.
    pub(super) fn has_backpressure(&self) -> bool {
        !self.should_pull()
    }

    fn desired_size(&self) -> f64 {
        self.high_water_mark.get() - self.total.get()
    }

    /// Forgets the source, and the controller that only it needs.
    pub(super) fn end(&self) {
        let _old = (self.source.take(), self.controller.take());
    }
}

pub(super) fn desired_size_value(stream: &Readable) -> Value {
    match stream.state.get() {
        State::Errored => Value::Null,
        State::Closed => 0.into(),
        State::Readable => stream.desired_size().into(),
    }
}

/// The promise in a cell, which is made if there is none.
pub(super) fn when_settled(closing: &RefCell<Option<Promised>>) -> Value {
    closing.borrow_mut().get_or_insert_default();
    let closing = closing.borrow();
    closing.as_ref().map(Promised::promise).unwrap_or_default()
}

/// The promise that settles once a stream is closed or fails, whoever reads it.
pub(crate) fn when_closed(stream: &Readable) -> Value {
    match stream.state.get() {
        State::Closed => resolved(Value::Undefined),
        State::Errored => rejected(Throw::new(stream.error.get())),
        State::Readable => when_settled(&stream.closing),
    }
}

/// `ReadableStreamCancel`.
pub(crate) fn cancel(stream: &Stream, reason: Value) -> Value {
    stream.is_disturbed.set(true);
    match stream.state.get() {
        State::Closed => return resolved(Value::Undefined),
        State::Errored => return rejected(Throw::new(stream.error.get())),
        State::Readable => {}
    }
    close_stream(stream);
    if stream.is_read_into() {
        for request in stream.take_requests() {
            request.close(Value::Undefined);
        }
    }
    clear_queue(stream);
    let source = stream.source.borrow().clone();
    let canceled = source.map_or_else(Settled::nothing, |it| it.cancel(reason));
    stream.end();
    let result = Deferred::new();
    canceled.then(stream, result.promise(), |_, result, outcome| {
        Deferred::of(&result).settle(outcome.map(|_| Value::Undefined));
    });
    result.promise()
}

fn clear_queue(stream: &Stream) {
    let _old = stream.queue.take();
    stream.total.set(0.0);
    if let Some(bytes) = &stream.bytes {
        bytes.clear();
    }
}

/// `ReadableStreamClose`.
pub(super) fn close_stream(stream: &Stream) {
    stream.state.set(State::Closed);
    if let Some(closing) = &*stream.closing.borrow() {
        closing.resolve();
    }
    let is_read_into = match &*stream.lock.borrow() {
        Some(lock) => {
            lock.closed.resolve();
            lock.is_byob
        }
        None => return,
    };
    if !is_read_into {
        for request in stream.take_requests() {
            request.close(Value::Undefined);
        }
    }
}

/// `ReadableStreamError`.
fn error_stream(stream: &Stream, error: Value) {
    stream.state.set(State::Errored);
    stream.link_value(|it| &it.error, error);
    let error = stream.error.get();
    if let Some(closing) = &*stream.closing.borrow() {
        closing.reject(error.clone());
    }
    if let Some(lock) = &*stream.lock.borrow() {
        lock.closed.reject(error.clone());
    }
    for request in stream.take_requests() {
        request.error(error.clone());
    }
}

/// `ReadableStreamDefaultReaderRead`.
pub(crate) fn read(stream: &Stream, request: Request) {
    stream.is_disturbed.set(true);
    match stream.state.get() {
        State::Closed => request.close(Value::Undefined),
        State::Errored => request.error(stream.error.get()),
        State::Readable if stream.bytes.is_some() => bytes::pull(stream, request),
        State::Readable => pull(stream, request),
    }
}

/// Gives the first chunk to `request`, or lets it wait.
fn pull(stream: &Stream, request: Request) {
    let first = stream.queue.borrow_mut().pop_front();
    let Some((chunk, size)) = first else {
        stream.add_request(request);
        pull_if_needed(stream);
        return;
    };
    stream.total.set((stream.total.get() - size).max(0.0));
    if stream.is_closing.get() && stream.queue.borrow().is_empty() {
        stream.end();
        close_stream(stream);
    } else {
        pull_if_needed(stream);
    }
    request.chunk(chunk);
}

/// Asks the source for more, if there is room or someone waits.
pub(super) fn pull_if_needed(stream: &Stream) {
    if !stream.should_pull() {
        return;
    }
    if stream.is_pulling.replace(true) {
        stream.pulls_again.set(true);
        return;
    }
    let source = stream.source.borrow().clone();
    let pulled = source.map_or_else(Settled::nothing, |it| it.pull(stream));
    pulled.then(
        stream,
        Value::Undefined,
        |stream, _, outcome| match outcome {
            Ok(_) => {
                stream.is_pulling.set(false);
                if stream.pulls_again.replace(false) {
                    pull_if_needed(stream);
                }
            }
            Err(throw) => fail(stream, throw.into_value()),
        },
    );
}

/// Closes a stream, if it isn't closed: what the method `close` of its controller does.
pub(crate) fn close(stream: &Stream) -> Completion<()> {
    if stream.bytes.is_some() {
        return bytes::close(stream);
    }
    if stream.can_close_or_enqueue() {
        stream.is_closing.set(true);
        if stream.queue.borrow().is_empty() {
            stream.end();
            close_stream(stream);
        }
    }
    Ok(())
}

/// Tells who reads into a buffer of its own that the stream of bytes has closed.
#[cfg(feature = "blob")]
pub(crate) fn respond_to_close(stream: &Stream) -> Completion<()> {
    bytes::respond_to_close(stream)
}

/// Gives a stream a chunk, if it isn't closed: what the method `enqueue` of its controller does.
pub(crate) fn enqueue(stream: &Stream, chunk: Value) -> Completion<()> {
    if stream.bytes.is_some() {
        return bytes::enqueue(stream, &chunk);
    }
    if !stream.can_close_or_enqueue() {
        return Ok(());
    }
    if let Some(request) = stream.take_request() {
        request.chunk(chunk);
    } else {
        let size = measure(&stream.size.get(), &chunk).and_then(|size| checked_size(&size));
        match size {
            Ok(size) => {
                stream.note(&chunk);
                stream.queue.borrow_mut().push_back((chunk, size));
                stream.total.set(stream.total.get() + size);
            }
            Err(throw) => {
                fail(stream, throw.value().clone());
                return Err(throw);
            }
        }
    }
    pull_if_needed(stream);
    Ok(())
}

/// Makes a stream fail, if it is still readable: `ReadableStreamDefaultControllerError`.
pub(crate) fn fail(stream: &Stream, error: Value) {
    if !stream.is_readable() {
        return;
    }
    clear_queue(stream);
    stream.end();
    error_stream(stream, error);
}

/// A function that has what stands behind a stream, for modules in JavaScript that ask about it.
#[expect(clippy::unnecessary_wraps, reason = "as all functions")]
fn ask(call: &Call<'_>, answer: fn(&Stream) -> Value) -> Completion {
    let stream = js::instance_behind(call.borrowed(0));
    Ok(stream.map(|it| answer(&it)).unwrap_or_default())
}

/// `internal/streams/readable`: what modules in JavaScript need besides the class.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        let class = STREAMS.with(|it| it.constructor.clone());
        exports.define_value("ReadableStream", class, Attributes::ALL);
        exports.define_functions(&[
            ("isReadableStream", 1, |call| {
                Ok(js::instance_behind::<Readable>(call.borrowed(0))
                    .is_some()
                    .into())
            }),
            ("isStillReadable", 1, |call| {
                ask(call, |it| it.is_readable().into())
            }),
            ("isLocked", 1, |call| ask(call, |it| it.is_locked().into())),
            ("isDisturbed", 1, |call| {
                ask(call, |it| it.is_disturbed.get().into())
            }),
            ("createReadableBytes", 2, |call| {
                let source = Source::Own {
                    pull: call.argument(0),
                    cancel: call.argument(1),
                };
                let stream = create(source, 0.0, Value::Undefined, true);
                Ok(js::face(&stream).into())
            }),
            ("closeBytes", 1, |call| {
                if let Some(stream) = js::instance_behind(call.borrowed(0)) {
                    close(&stream)?;
                    bytes::respond_to_close(&stream)?;
                }
                Ok(Value::Undefined)
            }),
            ("enqueue", 2, |call| {
                if let Some(stream) = js::instance_behind(call.borrowed(0)) {
                    enqueue(&stream, call.argument(1))?;
                }
                Ok(Value::Undefined)
            }),
        ]);
        exports
    });
    Ok(exports.into())
}
