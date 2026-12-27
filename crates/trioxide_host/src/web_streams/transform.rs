//! `TransformStream` (Streams Standard §6).

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use trioxide_ecma::{
    self as js, Call, Completion, Deferred, ErrorKind, Face, Header, Instance, Link, Links,
    Nullable, Throw, Value, ValueLink,
};

use super::{
    common::{
        Class, Member, Promised, Settled, check_new, construct_nothing, constructed, faces,
        function_of, high_water_mark, invalid_state, invalid_value, nullable_object,
        optional_object, record, run, show_as, size_of, this,
    },
    readable::{self, Readable, Source, State},
    writable::{self, Sink, Writable},
};
use crate::access::get;

/// What changes the chunks of a stream, in the library.
pub(crate) trait Native {
    /// Takes a chunk, and gives `stream` what it becomes.
    fn transform(&self, stream: &Instance<Transform>, chunk: Value) -> Completion<()>;
    /// Gives `stream` what is left.
    fn flush(&self, stream: &Instance<Transform>) -> Completion<()>;
}

#[derive(Clone)]
enum Transformer {
    /// The program's object, and its functions.
    Functions {
        object: Value,
        transform: Option<Value>,
        flush: Option<Value>,
        cancel: Option<Value>,
    },
    Native(Rc<dyn Native>),
}

/// What stands behind a `TransformStream`.
#[derive(Default)]
pub(crate) struct Transform {
    header: Header,
    face: Face,
    readable: Link<Readable>,
    writable: Link<Writable>,
    controller: Link<Controller>,
    has_backpressure: Cell<bool>,
    /// Settles once that changes.
    change: Promised,
    transformer: RefCell<Option<Transformer>>,
    /// The promise of whatever ends both sides first.
    finished: ValueLink,
    /// What that was given.
    given: ValueLink,
    /// The chunk that waits for the readable side.
    waiting: ValueLink,
    /// Whether it only has two streams, which were transferred.
    is_joined: bool,
}

type Stream = Instance<Transform>;

record!(
    Transform,
    |_own| &STREAM_FACES,
    [finished, given, waiting],
    |this, links| {
        links.link(&this.readable);
        links.link(&this.writable);
        links.link(&this.controller);
        if links.is_visiting() {
            this.change.trace(links);
            if let Some(transformer) = &*this.transformer.borrow() {
                transformer.trace(links);
            }
        } else {
            this.change.renew();
            let _old = this.transformer.take();
        }
    }
);

impl Transformer {
    fn trace(&self, links: &mut Links<'_, '_>) {
        if let Self::Functions {
            object,
            transform,
            flush,
            cancel,
        } = self
        {
            links.any(object);
            [transform, flush, cancel]
                .into_iter()
                .flatten()
                .for_each(|it| links.any(it));
        }
    }
}

/// What stands behind a `TransformStreamDefaultController`.
struct Controller {
    header: Header,
    face: Face,
    stream: Link<Transform>,
}

record!(Controller, |_own| &CONTROLLER_FACES, [], |this, links| {
    links.link(&this.stream);
});

const STREAM: &str = "TransformStream";
const CONTROLLER: &str = "TransformStreamDefaultController";

thread_local! {
    pub(crate) static STREAMS: Class = stream_class();
    pub(super) static CONTROLLERS: Class = Class::new(
        CONTROLLER,
        0,
        construct_nothing,
        &[
            Member::Get("desiredSize", |call| {
                let readable = controlled(call)?.readable();
                Ok(readable::desired_size_value(&readable))
            }),
            Member::Method("enqueue", 0, |call| {
                enqueue(&controlled(call)?, call.argument(0))?;
                Ok(Value::Undefined)
            }),
            Member::Method("error", 0, |call| {
                fail(&*controlled(call)?, &call.argument(0));
                Ok(Value::Undefined)
            }),
            Member::Method("terminate", 0, |call| {
                terminate(&*controlled(call)?)?;
                Ok(Value::Undefined)
            }),
        ],
        |call| {
            let stream = js::face(&controlled(call)?).into();
            show_as(call, CONTROLLER, [("stream", stream)])
        },
    )
    .tagged(CONTROLLER);
}

faces! {
    STREAMS = STREAM_FACES,
    CONTROLLERS = CONTROLLER_FACES,
}

fn stream_class() -> Class {
    let class = Class::new(
        STREAM,
        0,
        construct,
        &[
            Member::Get("readable", |call| {
                Ok(this::<Transform>(call, STREAM)?.readable_object())
            }),
            Member::Get("writable", |call| {
                Ok(this::<Transform>(call, STREAM)?.writable_object())
            }),
        ],
        |call| {
            let stream = this::<Transform>(call, STREAM)?;
            let backpressure = if stream.is_joined {
                Value::Undefined
            } else {
                stream.has_backpressure.get().into()
            };
            let properties = [
                ("readable", stream.readable_object()),
                ("writable", stream.writable_object()),
                ("backpressure", backpressure),
            ];
            show_as(call, STREAM, properties)
        },
    )
    .tagged(STREAM);
    js::set_clone_steps(&class.prototype, super::untransferable(STREAM));
    class
}

fn controlled(call: &Call<'_>) -> Completion<Stream> {
    let controller = this::<Controller>(call, CONTROLLER)?;
    Ok(controller.stream.get().known())
}

fn construct(call: &Call<'_>) -> Completion {
    check_new(call, STREAM)?;
    let transformer = optional_object(call.borrowed(0), "transformer")?;
    let writing = nullable_object(call.borrowed(1), "writableStrategy")?;
    let reading = nullable_object(call.borrowed(2), "readableStrategy")?;
    let readable_type = get!(&transformer, "readableType");
    let writable_type = get!(&transformer, "writableType");
    let start = get!(&transformer, "start");
    for (value, name) in [
        (readable_type, "readableType"),
        (writable_type, "writableType"),
    ] {
        if !value.is_undefined() {
            let what = format!("property 'transformer.{name}'");
            return Err(invalid_value(ErrorKind::Range, &what, &value, "is invalid"));
        }
    }
    let reading = (high_water_mark(&reading, 0.0)?, size_of(&reading)?);
    let writing = (high_water_mark(&writing, 1.0)?, size_of(&writing)?);
    let stream = Instance::new(Transform::default());
    let object = STREAMS.with(|class| constructed(call, &stream, &class.prototype))?;
    let started = Deferred::new();
    set_up(&stream, writing, reading, &started)?;
    let functions = Transformer::Functions {
        transform: function_of(&transformer, "transform", "transformer")?,
        flush: function_of(&transformer, "flush", "transformer")?,
        cancel: function_of(&transformer, "cancel", "transformer")?,
        object: transformer.clone(),
    };
    if let Transformer::Functions {
        object,
        transform,
        flush,
        cancel,
    } = &functions
    {
        stream.note(object);
        [transform, flush, cancel]
            .into_iter()
            .flatten()
            .for_each(|it| stream.note(it));
    }
    *stream.transformer.borrow_mut() = Some(functions);
    started.resolve(if start.is_undefined() {
        Value::Undefined
    } else {
        js::call(&start, &transformer, &[controller_of(&stream)])?
    });
    Ok(object)
}

/// Makes the two sides of a stream, with the high water marks and size functions given.
fn set_up(
    stream: &Stream,
    writing: (f64, Value),
    reading: (f64, Value),
    started: &Deferred,
) -> Completion<()> {
    stream.has_backpressure.set(true);
    let promise = started.promise();
    let sink = Sink::Transform(stream.clone());
    let writable = writable::create(sink, writing.0, writing.1, &promise)?;
    stream.link(|it| &it.writable, Nullable::of(writable));
    let source = Source::Transform(stream.clone());
    let readable = readable::create_later(source, reading.0, reading.1, promise);
    stream.link(|it| &it.readable, Nullable::of(readable));
    Ok(())
}

/// One that the library itself transforms chunks for.
pub(crate) fn native(transformer: Rc<dyn Native>) -> Completion<Stream> {
    let stream = Instance::new(Transform::default());
    let started = Deferred::new();
    let count = || Value::Undefined;
    set_up(&stream, (1.0, count()), (0.0, count()), &started)?;
    *stream.transformer.borrow_mut() = Some(Transformer::Native(transformer));
    started.resolve(Value::Undefined);
    Ok(stream)
}

/// `new TransformStream()`, which changes nothing.
#[cfg(feature = "fetch")]
pub(crate) fn identity() -> Completion<Stream> {
    struct Identity;
    impl Native for Identity {
        fn transform(&self, stream: &Stream, chunk: Value) -> Completion<()> {
            enqueue(stream, chunk)
        }

        fn flush(&self, _: &Stream) -> Completion<()> {
            Ok(())
        }
    }
    native(Rc::new(Identity))
}

/// One that only has two streams, which were transferred.
pub(crate) fn join(readable: &readable::Stream, writable: &writable::Stream) -> Stream {
    let stream = Instance::new(Transform {
        is_joined: true,
        ..Transform::default()
    });
    stream.start_link(|it| &it.readable, Nullable::of(readable.clone()));
    stream.start_link(|it| &it.writable, Nullable::of(writable.clone()));
    stream
}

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

/// Which end of a stream comes first.
#[derive(Clone, Copy)]
enum End {
    Closed,
    Aborted,
    Canceled,
}

impl Transform {
    pub(crate) fn readable(&self) -> readable::Stream {
        self.readable.get().known()
    }

    pub(crate) fn writable(&self) -> writable::Stream {
        self.writable.get().known()
    }

    pub(crate) fn readable_object(&self) -> Value {
        js::face(&self.readable()).into()
    }

    pub(crate) fn writable_object(&self) -> Value {
        js::face(&self.writable()).into()
    }

    fn set_backpressure(&self, has: bool) {
        self.change.resolve();
        self.change.renew();
        self.has_backpressure.set(has);
    }

    /// Forgets the transformer, and the controller that only it needs.
    fn end(&self) {
        let _old = (self.transformer.take(), self.controller.take());
    }

    /// What the readable side does to get a chunk.
    pub(super) fn pull(&self) -> Settled {
        self.set_backpressure(false);
        Settled::of(Ok(self.change.promise()))
    }

    /// What the writable side does with a chunk.
    pub(super) fn write(own: &Stream, chunk: Value) -> Settled {
        if !own.has_backpressure.get() {
            return transform(own, chunk);
        }
        own.link_value(|it| &it.waiting, chunk);
        let written = Deferred::new();
        let result = written.promise();
        own.change.then(own, written.promise(), |own, written, _| {
            let chunk = own.waiting.take();
            let written = Deferred::of(&written);
            match own.writable().coming_error() {
                Some(error) => written.reject(error),
                None => written.resolve(transform(own, chunk).promise()),
            }
        });
        Settled::Promise(result)
    }

    /// What the writable side does when it closes.
    pub(super) fn flush(own: &Stream) -> Settled {
        finish(own, End::Closed, Value::Undefined)
    }

    /// What the writable side does when it is aborted.
    pub(super) fn abort(own: &Stream, reason: Value) -> Settled {
        finish(own, End::Aborted, reason)
    }

    /// What the readable side does when it is canceled.
    pub(super) fn cancel(own: &Stream, reason: Value) -> Settled {
        finish(own, End::Canceled, reason)
    }
}

/// `TransformStreamErrorWritableAndUnblockWrite`.
fn fail_writable(stream: &Transform, error: Value) {
    stream.end();
    writable::fail(&stream.writable(), error);
    if stream.has_backpressure.get() {
        stream.set_backpressure(false);
    }
}

/// `TransformStreamError`.
fn fail(stream: &Transform, error: &Value) {
    readable::fail(&stream.readable(), error.clone());
    fail_writable(stream, error.clone());
}

/// `TransformStreamDefaultControllerTerminate`.
pub(crate) fn terminate(stream: &Transform) -> Completion<()> {
    readable::close(&stream.readable())?;
    let error = invalid_state("TransformStream has been terminated");
    fail_writable(stream, error.into_value());
    Ok(())
}

/// `TransformStreamDefaultControllerEnqueue`.
pub(crate) fn enqueue(stream: &Stream, chunk: Value) -> Completion<()> {
    let readable = stream.readable();
    if !readable.can_close_or_enqueue() {
        return Err(invalid_state("Unable to enqueue"));
    }
    if let Err(throw) = readable::enqueue(&readable, chunk) {
        fail_writable(stream, throw.into_value());
        return Err(Throw::new(readable.error.get()));
    }
    if readable.has_backpressure() != stream.has_backpressure.get() {
        stream.set_backpressure(true);
    }
    Ok(())
}

fn transform(stream: &Stream, chunk: Value) -> Settled {
    let transformer = stream.transformer.borrow().clone();
    let transformed = match &transformer {
        Some(Transformer::Functions {
            object,
            transform: Some(transform),
            ..
        }) => run(Some(transform), object, &[chunk, controller_of(stream)]),
        Some(Transformer::Functions { .. }) => {
            Settled::Done(enqueue(stream, chunk).map(|()| Value::Undefined))
        }
        Some(Transformer::Native(own)) => {
            Settled::Done(own.transform(stream, chunk).map(|()| Value::Undefined))
        }
        None => Settled::nothing(),
    };
    let result = Deferred::new();
    transformed.then(stream, result.promise(), |stream, result, outcome| {
        let result = Deferred::of(&result);
        match outcome {
            Ok(_) => result.resolve(Value::Undefined),
            Err(throw) => {
                let error = throw.into_value();
                fail(stream, &error);
                result.reject(error);
            }
        }
    });
    Settled::Promise(result.promise())
}

/// Ends both sides, once: calls the transformer's `flush` or `cancel`, then ends the other side.
fn finish(stream: &Stream, end: End, given: Value) -> Settled {
    let finished = stream.finished.get();
    if !finished.is_undefined() {
        return Settled::Promise(finished);
    }
    let promise = Deferred::new().promise();
    stream.link_value(|it| &it.finished, promise.clone());
    let transformer = stream.transformer.borrow().clone();
    let result = match (&transformer, end) {
        (Some(Transformer::Functions { object, flush, .. }), End::Closed) => match flush {
            Some(_) => run(flush.as_ref(), object, &[controller_of(stream)]),
            None => Settled::nothing(),
        },
        (Some(Transformer::Functions { object, cancel, .. }), _) => {
            run(cancel.as_ref(), object, std::slice::from_ref(&given))
        }
        (Some(Transformer::Native(own)), End::Closed) => {
            Settled::Done(own.flush(stream).map(|()| Value::Undefined))
        }
        _ => Settled::nothing(),
    };
    stream.end();
    stream.link_value(|it| &it.given, given);
    let code: js::StepCode<Transform> = match end {
        End::Closed => |stream, promise, outcome| {
            settle(&promise, outcome, |outcome| end_readable(stream, outcome));
        },
        End::Aborted => |stream, promise, outcome| {
            settle(&promise, outcome, |outcome| fail_readable(stream, outcome));
        },
        End::Canceled => |stream, promise, outcome| {
            settle(&promise, outcome, |outcome| fail_other(stream, outcome));
        },
    };
    result.then(stream, promise.clone(), code);
    Settled::Promise(promise)
}

/// Settles the promise of an end, after ending the other side. That can fail too.
fn settle(
    promise: &Value,
    outcome: Completion,
    end: impl FnOnce(Result<(), Value>) -> Result<(), Value>,
) {
    let outcome = outcome.map(|_| ()).map_err(Throw::into_value);
    let promise = Deferred::of(promise);
    match end(outcome.clone()).and(outcome) {
        Ok(()) => promise.resolve(Value::Undefined),
        Err(error) => promise.reject(error),
    }
}

fn end_readable(stream: &Transform, outcome: Result<(), Value>) -> Result<(), Value> {
    let readable = stream.readable();
    match outcome {
        Err(error) => readable::fail(&readable, error),
        Ok(()) if readable.state.get() == State::Errored => return Err(readable.error.get()),
        Ok(()) => readable::close(&readable).map_err(Throw::into_value)?,
    }
    Ok(())
}

fn fail_readable(stream: &Transform, outcome: Result<(), Value>) -> Result<(), Value> {
    let readable = stream.readable();
    if outcome.is_ok() && readable.state.get() == State::Errored {
        return Err(readable.error.get());
    }
    let error = outcome.err().unwrap_or_else(|| stream.given.get());
    readable::fail(&readable, error);
    Ok(())
}

fn fail_other(stream: &Transform, outcome: Result<(), Value>) -> Result<(), Value> {
    let writable = stream.writable();
    if outcome.is_ok()
        && let Some(error) = writable.stored_error()
    {
        return Err(error);
    }
    let error = outcome.err().unwrap_or_else(|| stream.given.get());
    writable::fail(&writable, error);
    if stream.has_backpressure.get() {
        stream.set_backpressure(false);
    }
    Ok(())
}
