//! `Duplex.from` and `stream.compose` of `node:stream`, which make one stream of other things.

use std::cell::{Cell, RefCell};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Cyclic, Deferred, Header, Instance, Link, Links,
    Nullable, Object, Value, ValueLink,
};

use crate::{
    access::{call, get, is},
    errors::{abort_error, invalid_return, invalid_type, invalid_value},
    functions::{closure, function_of, is_function},
    optional::provide_part,
    streams::{
        classes::classes,
        finished::{finished_any, is_stream},
        iterate::from as readable_from,
        pipeline::{connect, has_iterator},
    },
    web_adapters::{self as web, destroy},
    web_streams::{
        readable::{self, Readable, Reads, Request},
        writable::{self, Writable},
    },
};

/// The instance that a function of [`function_of`] keeps.
macro_rules! own {
    ($call:expr, $own:ident: $type:ty) => {
        let [kept] = $call.instances();
        let $own: &Instance<$type> = kept.instance();
    };
}

fn has_state(value: &Value, side: &Value) -> bool {
    !value.is_nullish() && js::to_boolean(side)
}

/// Whether a value is a stream of any library that can be read.
fn is_readable(value: &Value) -> Completion<bool> {
    if value.is_nullish() || !is_function(&get!(value, "pipe")) || !is_function(&get!(value, "on"))
    {
        return Ok(false);
    }
    if !is!(value, "_writableState") {
        return Ok(true);
    }
    let state = get!(value, "_readableState");
    Ok(js::to_boolean(&state) && !js::is_strictly_equal(&get!(&state, "readable"), false))
}

/// Whether a value is a stream of any library that can be written to.
fn is_writable(value: &Value) -> Completion<bool> {
    if value.is_nullish() || !is_function(&get!(value, "write")) || !is_function(&get!(value, "on"))
    {
        return Ok(false);
    }
    if !is!(value, "_readableState") {
        return Ok(true);
    }
    let state = get!(value, "_writableState");
    Ok(state.is_nullish() || !js::is_strictly_equal(&get!(&state, "writable"), false))
}

fn is_duplex(value: &Value) -> Completion<bool> {
    Ok(!value.is_nullish()
        && has_state(value, &get!(value, "_readableState"))
        && is_stream(value)?
        && is_function(&get!(value, "write")))
}

fn can_read(value: &Value) -> Completion<bool> {
    Ok(is_readable(value)? && web::can_read(value)?)
}

fn can_write(value: &Value) -> Completion<bool> {
    Ok(is_writable(value)? && web::can_write(value)?)
}

/// What a stream made of others has to do when it is destroyed.
#[derive(Clone, Default)]
enum Kind {
    /// Destroys both.
    #[default]
    Joined,
    /// Destroys the last one of a pipeline.
    Composed,
    /// Destroys what reads the iterable, and then tells the function that takes what is written.
    Iterable(Option<Instance<Fed>>),
}

/// How far the parts of a stream are.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Progress {
    #[default]
    Open,
    /// The stream is being destroyed, and calls back once the parts are over.
    Closing,
    Over,
}

/// What a stream keeps of those it is made of.
#[derive(Default)]
struct Parts {
    header: Header,
    kind: Kind,
    stream: ValueLink,
    /// What is read, and what is written to, of Node's streams or of web streams.
    source: ValueLink,
    target: ValueLink,
    web_source: Link<Readable>,
    web_target: Link<Writable>,
    /// Whether the stream waits for the source to have something.
    waits: Cell<bool>,
    /// The callback of a write that found no room, or of the last one.
    on_drain: ValueLink,
    on_finish: ValueLink,
    /// The chunk that waits for a web stream to have room, and the callback for it.
    chunk: ValueLink,
    on_ready: ValueLink,
    progress: Cell<Progress>,
    on_close: ValueLink,
    /// Whether a pipeline can be read, or written to.
    has_sides: Cell<bool>,
}

impl Cyclic for Parts {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        for link in [
            &self.stream,
            &self.source,
            &self.target,
            &self.on_drain,
            &self.on_finish,
            &self.chunk,
            &self.on_ready,
            &self.on_close,
        ] {
            links.value(link);
        }
        links.link(&self.web_source);
        links.link(&self.web_target);
        if let Kind::Iterable(Some(fed)) = &self.kind {
            links.instance(fed.as_nullable());
        }
    }
}

fn call_back(callback: &Value, error: Value) -> Completion {
    if callback.is_undefined() {
        return Ok(Value::Undefined);
    }
    js::call(callback, &Value::Undefined, &[error])
}

/// What a job does with an error of the code that it runs: nothing handles it.
fn report(outcome: Completion) {
    if let Err(throw) = outcome {
        Deferred::new().reject(throw.into_value());
    }
}

/// Gives a stream made of others the chunks of a web stream, until it is full.
struct Feed(Instance<Parts>);

impl Reads for Feed {
    fn chunk(&self, value: Value) {
        js::when_done(Ok(value), &self.0, Value::Undefined, |parts, _, outcome| {
            // What goes wrong ends the pipeline, which destroys the stream.
            let push = || {
                let chunk = outcome?;
                Completion::Ok(call!(&parts.stream.get(), "push", chunk))
            };
            if push().is_ok_and(|it| js::to_boolean(&it)) {
                Self::next(parts);
            }
        });
    }

    fn close(&self) {
        js::when_done(Ok(Value::Null), &self.0, Value::Undefined, |parts, _, _| {
            let push = || Ok(call!(&parts.stream.get(), "push", Value::Null));
            let _: Completion = push();
        });
    }

    fn error(&self, _: Value) {}

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.instance(self.0.as_nullable());
    }
}

impl Feed {
    fn next(parts: &Instance<Parts>) {
        let request = Request::Own(Box::new(Self(parts.clone())));
        readable::read(&parts.web_source.get().known(), request);
    }
}

impl Parts {
    fn new(kind: Kind, stream: &Value) -> Instance<Self> {
        let parts = Instance::new(Self {
            kind,
            ..Self::default()
        });
        parts.start_link_value(|it| &it.stream, stream.clone());
        parts
    }

    fn function(this: &Instance<Self>, length: u32, code: js::Code) -> Value {
        function_of(&js::key!(""), length, this, code)
    }

    /// Lets the stream read what another of Node's has.
    fn read_from(this: &Instance<Self>, source: &Value) -> Completion<()> {
        this.link_value(|it| &it.source, source.clone());
        let on_readable = Self::function(this, 0, |call| {
            own!(call, parts: Self);
            if parts.waits.replace(false) {
                Self::read(parts)?;
            }
            Ok(Value::Undefined)
        });
        call!(source, "on", "readable", on_readable);
        let on_end = Self::function(this, 0, |call| {
            own!(call, parts: Self);
            Ok(call!(&parts.stream.get(), "push", Value::Null))
        });
        call!(source, "on", "end", on_end);
        let read = Self::function(this, 0, |call| {
            own!(call, parts: Self);
            Self::read(parts)?;
            Ok(Value::Undefined)
        });
        crate::access::put!(&this.stream.get(), "_read", read);
        Ok(())
    }

    fn read(this: &Instance<Self>) -> Completion<()> {
        let (stream, source) = (this.stream.get(), this.source.get());
        loop {
            let chunk = call!(&source, "read");
            if chunk.is_null() {
                this.waits.set(true);
                return Ok(());
            }
            if !js::to_boolean(&call!(&stream, "push", chunk)) {
                return Ok(());
            }
        }
    }

    /// Lets the stream read what a web stream has.
    fn read_from_web(this: &Instance<Self>, source: &Value) -> Completion<()> {
        let source = web::acquire_readable(source, "stream")?;
        this.link(|it| &it.web_source, Nullable::of(source));
        let read = Self::function(this, 0, |call| {
            own!(call, parts: Self);
            Feed::next(parts);
            Ok(Value::Undefined)
        });
        crate::access::put!(&this.stream.get(), "_read", read);
        Ok(())
    }

    /// Lets the stream write to another of Node's.
    fn write_to(this: &Instance<Self>, target: &Value) -> Completion<()> {
        this.link_value(|it| &it.target, target.clone());
        let stream = this.stream.get();
        let write = Self::function(this, 3, |call| {
            own!(call, parts: Self);
            let callback = call.argument(2);
            let target = parts.target.get();
            let has_room = call!(&target, "write", call.argument(0), call.argument(1));
            if js::to_boolean(&has_room) {
                return call_back(&callback, Value::Undefined);
            }
            parts.link_value(|it| &it.on_drain, callback);
            Ok(Value::Undefined)
        });
        crate::access::put!(&stream, "_write", write);
        let finish = Self::function(this, 1, |call| {
            own!(call, parts: Self);
            call!(&parts.target.get(), "end");
            parts.link_value(|it| &it.on_finish, call.argument(0));
            Ok(Value::Undefined)
        });
        crate::access::put!(&stream, "_final", finish);
        let on_drain = Self::function(this, 0, |call| {
            own!(call, parts: Self);
            call_back(&parts.on_drain.take(), Value::Undefined)
        });
        call!(target, "on", "drain", on_drain);
        Ok(())
    }

    /// Lets the stream write to a web stream.
    fn write_to_web(this: &Instance<Self>, target: &Value) -> Completion<()> {
        let target = web::acquire_writable(target, "stream")?;
        this.link(|it| &it.web_target, Nullable::of(target));
        let stream = this.stream.get();
        let write = Self::function(this, 3, |call| {
            own!(call, parts: Self);
            parts.link_value(|it| &it.chunk, call.argument(0));
            parts.link_value(|it| &it.on_ready, call.argument(2));
            writable::when_ready(
                &parts.web_target.get().known(),
                parts,
                |parts, _, outcome| {
                    let (chunk, callback) = (parts.chunk.take(), parts.on_ready.take());
                    let error = match outcome {
                        Ok(_) => {
                            let target = parts.web_target.get().known();
                            js::set_handled(&web::write(&target, chunk));
                            Value::Undefined
                        }
                        Err(throw) => throw.into_value(),
                    };
                    report(call_back(&callback, error));
                },
            );
            Ok(Value::Undefined)
        });
        crate::access::put!(&stream, "_write", write);
        let finish = Self::function(this, 1, |call| {
            own!(call, parts: Self);
            parts.link_value(|it| &it.on_ready, call.argument(0));
            writable::when_ready(
                &parts.web_target.get().known(),
                parts,
                |parts, _, outcome| {
                    let callback = parts.on_ready.take();
                    if let Err(throw) = outcome {
                        report(call_back(&callback, throw.into_value()));
                        return;
                    }
                    let target = parts.web_target.get().known();
                    js::set_handled(&writable::close_unless_closed(&target));
                    parts.link_value(|it| &it.on_finish, callback);
                },
            );
            Ok(Value::Undefined)
        });
        crate::access::put!(&stream, "_final", finish);
        Ok(())
    }

    /// What tells the stream that all it wrote has arrived.
    fn on_finish(this: &Instance<Self>) -> Value {
        Self::function(this, 0, |call| {
            own!(call, parts: Self);
            call_back(&parts.on_finish.take(), Value::Undefined)
        })
    }

    /// What is called when the parts are over, with an error or without.
    fn on_over(this: &Instance<Self>) -> Value {
        Self::function(this, 1, |call| {
            own!(call, parts: Self);
            Self::over(parts, call.argument(0))?;
            Ok(Value::Undefined)
        })
    }

    fn over(this: &Instance<Self>, error: Value) -> Completion<()> {
        let has_failed = js::to_boolean(&error);
        let is_joined = matches!(this.kind, Kind::Joined);
        if has_failed && is_joined {
            destroy(&this.source.get(), error.clone())?;
        }
        if this.progress.replace(Progress::Over) == Progress::Closing {
            call_back(&this.on_close.take(), error)?;
        } else if has_failed {
            call!(&this.stream.get(), "destroy", error);
        } else if !is_joined && !this.has_sides.get() {
            call!(&this.stream.get(), "destroy");
        }
        Ok(())
    }

    /// Lets the stream destroy its parts with itself.
    fn destroy_with(this: &Instance<Self>) -> Completion<()> {
        let destroy = Self::function(this, 2, |call| {
            own!(call, parts: Self);
            Self::destroy(parts, call.argument(0), call.argument(1))?;
            Ok(Value::Undefined)
        });
        crate::access::put!(&this.stream.get(), "_destroy", destroy);
        Ok(())
    }

    fn destroy(this: &Instance<Self>, given: Value, callback: Value) -> Completion<()> {
        this.waits.set(false);
        if let Kind::Iterable(fed) = &this.kind {
            return Self::destroy_source(this, fed.as_ref(), given, &callback);
        }
        let _forgotten = (this.on_drain.take(), this.on_finish.take());
        let is_over = this.progress.get() == Progress::Over;
        let error = if js::to_boolean(&given) || is_over {
            given
        } else {
            abort_error(None)?
        };
        let is_joined = matches!(this.kind, Kind::Joined);
        if is_joined && is_over {
            call_back(&callback, error)?;
            return Ok(());
        }
        if is_joined {
            this.progress.set(Progress::Closing);
            this.link_value(|it| &it.on_close, callback);
            destroy(&this.target.get(), error.clone())?;
            return destroy(&this.source.get(), error);
        }
        let last = this.source.get();
        if is_stream(&last)? {
            destroy(&last, error.clone())?;
        }
        if is_over {
            call_back(&callback, error)?;
        } else {
            this.progress.set(Progress::Closing);
            this.link_value(|it| &it.on_close, callback);
        }
        Ok(())
    }

    /// Destroys what reads an iterable, and calls back once it has closed.
    fn destroy_source(
        this: &Instance<Self>,
        fed: Option<&Instance<Fed>>,
        error: Value,
        callback: &Value,
    ) -> Completion<()> {
        let source = this.source.get();
        if is!(&source, "destroyed") {
            return Fed::end(fed, error, callback);
        }
        let on_close = js::captured(
            [],
            [&error, callback],
            [js::Kept::of_cyclic(
                &fed.map_or(Nullable::UNDEFINED, |it| Nullable::of(it.clone())),
            )],
        );
        let on_close = js::function_create(
            js::FunctionKind::Method,
            &js::key!(""),
            0,
            on_close,
            |call| {
                let [error, callback] = call.values();
                let [fed] = call.instances();
                Fed::end(fed.nullable::<Fed>().object(), error.clone(), callback)?;
                Ok(Value::Undefined)
            },
        );
        let source = call!(&source, "on", "close", on_close);
        call!(&source, "destroy", error);
        Ok(())
    }
}

fn new_duplex(options: Object) -> Completion {
    let class = (&classes()?.duplex.constructor).into();
    js::evaluate_new(&class, &[options.into()], "Duplex")
}

/// The options of a stream with these sides, which have what the parts have.
fn sided(
    reads: Option<&Value>,
    writes: Option<&Value>,
    is_read: bool,
    is_written: bool,
) -> Completion {
    let mode = |of: Option<&Value>, name: &js::PropertyKey| match of {
        Some(of) if !of.is_nullish() => Ok(js::to_boolean(&js::get_v(of, name)?)),
        _ => Ok::<_, js::Throw>(false),
    };
    let keys = js::literal![
        js::key!("readableObjectMode"),
        js::key!("writableObjectMode"),
        js::key!("readable"),
        js::key!("writable"),
    ];
    let values = [
        mode(reads, &js::key!("readableObjectMode"))?.into(),
        mode(writes, &js::key!("writableObjectMode"))?.into(),
        is_read.into(),
        is_written.into(),
    ];
    new_duplex(js::object_literal(keys, values))
}

/// One stream of a readable and a writable one, either of which may be `undefined`.
fn join(readable: Value, writable: &Value) -> Completion {
    let source = if js::to_boolean(&readable) && !is_function(&get!(&readable, "read")) {
        let class = (&classes()?.readable.constructor).into();
        call!(&class, "wrap", readable)
    } else {
        readable
    };
    let (reads, writes) = (can_read(&source)?, can_write(writable)?);
    let stream = sided(Some(&source), Some(writable), reads, writes)?;
    let parts = Parts::new(Kind::Joined, &stream);
    parts.link_value(|it| &it.source, source.clone());
    parts.link_value(|it| &it.target, writable.clone());
    let on_over = Parts::on_over(&parts);
    if writes {
        finished_any(writable, &Value::Undefined, &on_over)?;
        Parts::write_to(&parts, writable)?;
        call!(writable, "on", "finish", Parts::on_finish(&parts));
    }
    if reads {
        finished_any(&source, &Value::Undefined, &on_over)?;
        Parts::read_from(&parts, &source)?;
    }
    Parts::destroy_with(&parts)?;
    Ok(stream)
}

/// A function that takes what is written, as an iterable.
#[derive(Default)]
struct Fed {
    header: Header,
    /// Resolved once the next chunk is here.
    next: RefCell<Deferred>,
    chunk: ValueLink,
    is_last: Cell<bool>,
    callback: ValueLink,
    signal: ValueLink,
    /// What the function returned, if that is a promise.
    result: ValueLink,
}

impl Cyclic for Fed {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        if links.is_visiting() {
            links.any(&self.next.borrow().promise());
        }
        for link in [&self.chunk, &self.callback, &self.signal, &self.result] {
            links.value(link);
        }
    }
}

impl Fed {
    /// The next chunk is only written once the callback of this one was called.
    fn send(this: &Instance<Self>, chunk: Value, is_last: bool, callback: Value) {
        this.link_value(|it| &it.chunk, chunk);
        this.link_value(|it| &it.callback, callback);
        this.is_last.set(is_last);
        let next = this.next.borrow().clone();
        next.resolve(Value::Undefined);
    }

    /// What was written, as an iterable.
    fn written(this: &Instance<Self>) -> Completion {
        let own = this.clone();
        js::async_generator(move |coroutine| async move {
            loop {
                let promise = own.next.borrow().promise();
                let next = coroutine.await_value(promise);
                js::keeping(&coroutine, next, js::variables![own]).await?;
                let next = Deferred::new();
                own.note(&next.promise());
                let _old = own.next.replace(next);
                let (chunk, callback) = (own.chunk.take(), own.callback.take());
                js::next_tick(move || js::call(&callback, &Value::Undefined, &[]));
                if own.is_last.get() {
                    return Ok(Value::Undefined);
                }
                let signal = own.signal.get();
                if is!(&signal, "aborted") {
                    return Err(js::Throw::new(abort_error(Some(&get!(&signal, "reason")))?).into());
                }
                let given = coroutine.async_yield_value(chunk);
                js::keeping(&coroutine, given, js::variables![own]).await?;
            }
        })
    }

    /// The stream was destroyed.
    fn end(this: Option<&Instance<Self>>, error: Value, callback: &Value) -> Completion<()> {
        if let Some(this) = this {
            let reason = js::dom_exception("AbortError", "This operation was aborted");
            js::abort_signal(&this.signal.get(), reason.into_value());
        }
        call_back(callback, error)?;
        Ok(())
    }

    /// The options of a stream whose chunks go to the function.
    fn options(this: &Instance<Self>) -> Object {
        let write = function_of(&js::key!("write"), 3, this, |call| {
            own!(call, fed: Self);
            Self::send(fed, call.argument(0), false, call.argument(2));
            Ok(Value::Undefined)
        });
        let finish = function_of(&js::key!("final"), 1, this, |call| {
            own!(call, fed: Self);
            Self::finish(fed, call.argument(0));
            Ok(Value::Undefined)
        });
        let destroy = function_of(&js::key!("destroy"), 2, this, |call| {
            own!(call, fed: Self);
            Self::end(Some(fed), call.argument(0), call.borrowed(1))?;
            Ok(Value::Undefined)
        });
        let keys = js::literal![
            js::key!("objectMode"),
            js::key!("write"),
            js::key!("final"),
            js::key!("destroy"),
        ];
        js::object_literal(keys, [true.into(), write, finish, destroy])
    }

    /// Nothing more is written. If the function returned a promise, the stream waits for that.
    fn finish(this: &Instance<Self>, callback: Value) {
        let result = this.result.get();
        let callback = if result.is_undefined() {
            callback
        } else {
            closure([&result, &callback], |call| {
                let [result, callback] = call.values();
                let on_value = closure([callback], |call| {
                    let [callback] = call.values();
                    let callback = callback.clone();
                    js::next_tick(move || call_back(&callback, Value::Null));
                    Ok(Value::Undefined)
                });
                let on_error = closure([callback], |call| {
                    let ([callback], error) = (call.values(), call.argument(0));
                    let callback = callback.clone();
                    js::next_tick(move || call_back(&callback, error));
                    Ok(Value::Undefined)
                });
                Ok(call!(result, "then", on_value, on_error))
            })
        };
        Self::send(this, Value::Undefined, true, callback);
    }
}

fn from_function(run: &Value, name: &str) -> Completion {
    let fed = Instance::new(Fed::default());
    let signal = js::new_abort_signal();
    fed.start_link_value(|it| &it.signal, signal.clone());
    let given = js::object_literal(js::literal![js::key!("signal")], [signal]);
    let value = js::call(run, &Value::Undefined, &[Fed::written(&fed)?, given.into()])?;
    // It may be a class of streams.
    if is_duplex(&value)? {
        return Ok(value);
    }
    if has_iterator(&value)? {
        let options = Fed::options(&fed);
        return from_iterable(&value, options, Some(fed));
    }
    if value.is_nullish() || !is_function(&get!(&value, "then")) {
        let expected = "Iterable, AsyncIterable or AsyncFunction";
        return Err(invalid_return(expected, name, &value)?);
    }
    // The stream is only there once the function has run.
    let holder = Object::new();
    let holder_value = Value::from(&holder);
    let on_value = js::native_method("", 1, |call| {
        let own = call.borrowed(0);
        if own.is_nullish() {
            return Ok(Value::Undefined);
        }
        Err(invalid_return("nully", "body", own)?)
    });
    let on_error = closure([&holder_value], |call| {
        let [holder] = call.values();
        destroy(&get!(holder, "stream"), call.argument(0))?;
        Ok(Value::Undefined)
    });
    let result = call!(&value, "then", on_value, on_error);
    fed.link_value(|it| &it.result, result);
    let options = Fed::options(&fed);
    options.define_value("readable", false, Attributes::ALL);
    let stream = new_duplex(options)?;
    holder.define_value("stream", stream.clone(), Attributes::ALL);
    Ok(stream)
}

fn from_iterable(iterable: &Value, options: Object, fed: Option<Instance<Fed>>) -> Completion {
    let object_mode = js::object_literal(js::literal![js::key!("objectMode")], [true.into()]);
    let source = readable_from(iterable, &object_mode.into())?;
    options.define_value("highWaterMark", 1.0, Attributes::ALL);
    let stream = new_duplex(options)?;
    let parts = Parts::new(Kind::Iterable(fed), &stream);
    Parts::read_from(&parts, &source)?;
    let on_error = Parts::function(&parts, 1, |call| {
        own!(call, parts: Parts);
        Ok(call!(&parts.stream.get(), "destroy", call.argument(0)))
    });
    call!(&source, "on", "error", on_error);
    Parts::destroy_with(&parts)?;
    Ok(stream)
}

fn from_promise(promise: &Value) -> Completion {
    let read = js::native_method("read", 0, |_| Ok(Value::Undefined));
    let keys = js::literal![
        js::key!("objectMode"),
        js::key!("writable"),
        js::key!("read"),
    ];
    let stream = new_duplex(js::object_literal(keys, [true.into(), false.into(), read]))?;
    let on_value = closure([&stream], |call| {
        let [stream] = call.values();
        if !call.borrowed(0).is_nullish() {
            call!(stream, "push", call.argument(0));
        }
        call!(stream, "push", Value::Null);
        Ok(Value::Undefined)
    });
    let on_error = closure([&stream], |call| {
        let [stream] = call.values();
        destroy(stream, call.argument(0))?;
        Ok(Value::Undefined)
    });
    call!(promise, "then", on_value, on_error);
    Ok(stream)
}

fn is_blob(value: &Value) -> Completion<bool> {
    Ok(!value.is_nullish()
        && is_function(&get!(value, "arrayBuffer"))
        && is_function(&get!(value, "stream")))
}

/// `Duplex.from(body)`.
fn from(body: &Value, name: &str) -> Completion {
    let nothing = Value::Undefined;
    if is_duplex(body)? {
        return Ok(body.clone());
    }
    if is_readable(body)? {
        return join(body.clone(), &nothing);
    }
    if is_writable(body)? {
        return join(nothing, body);
    }
    if is_stream(body)? {
        return join(nothing.clone(), &nothing);
    }
    if web::is_readable(body) {
        return join(web::readable_from_web(body, &nothing)?, &nothing);
    }
    if web::is_writable(body) {
        return join(nothing.clone(), &web::writable_from_web(body, &nothing)?);
    }
    if is_function(body) {
        return from_function(body, name);
    }
    if is_blob(body)? {
        return from_promise(&call!(body, "arrayBuffer"));
    }
    if has_iterator(body)? {
        let keys = js::literal![js::key!("objectMode"), js::key!("writable")];
        let options = js::object_literal(keys, [true.into(), false.into()]);
        return from_iterable(body, options, None);
    }
    if web::is_pair(body)? {
        return web::duplex_from_web(body, &nothing);
    }
    if !body.is_nullish() {
        let is_object =
            |it: &Value| it.is_null() || it.as_object().is_some_and(|it| !it.is_callable());
        let (readable, writable) = (get!(body, "readable"), get!(body, "writable"));
        if is_object(&readable) || is_object(&writable) {
            let side = |given: Value, is_side: fn(&Value) -> Completion<bool>| {
                if !js::to_boolean(&given) {
                    Ok(Value::Undefined)
                } else if is_side(&given)? {
                    Ok(given)
                } else {
                    from(&given, "body")
                }
            };
            return join(side(readable, is_readable)?, &side(writable, is_writable)?);
        }
        if is_function(&get!(body, "then")) {
            return from_promise(body);
        }
    }
    Err(invalid_type(
        name,
        "of type function or an instance of Blob, ReadableStream, WritableStream, Stream, \
         Iterable, AsyncIterable, or Promise or { readable, writable } pair",
        body,
    ))
}

/// `stream.compose(…streams)`.
fn compose(given: &[Value]) -> Completion {
    let [first, others @ ..] = given else {
        let message = "The \"streams\" argument must be specified";
        return Err(js::coded_error(
            js::ErrorKind::Type,
            "ERR_MISSING_ARGS",
            message,
        ));
    };
    if others.is_empty() {
        return from(first, "body");
    }
    let last = others.len();
    let mut streams = given.to_vec();
    for i in [0, last] {
        if is_function(&streams[i]) {
            streams[i] = from(&given[i], "body")?;
        }
    }
    let reads = |stream: &Value| {
        Ok::<_, js::Throw>(
            can_read(stream)? || web::is_readable(stream) || web::is_transform(stream)?,
        )
    };
    let writes = |stream: &Value| {
        Ok::<_, js::Throw>(
            can_write(stream)? || web::is_writable(stream) || web::is_transform(stream)?,
        )
    };
    for (i, stream) in streams.iter().enumerate() {
        if !is_stream(stream)? && !web::is_any(stream)? {
            continue;
        }
        let name = || format!("streams[{i}]");
        if i < last && !reads(stream)? {
            return Err(invalid_value(&name(), &given[i], "must be readable"));
        }
        if i > 0 && !writes(stream)? {
            return Err(invalid_value(&name(), &given[i], "must be writable"));
        }
    }
    let parts = Parts::new(Kind::Composed, &Value::Undefined);
    let head = &streams[0];
    let tail = &connect(&streams, &Value::Undefined, true, Parts::on_over(&parts))?;
    let (is_written, is_read) = (writes(head)?, reads(tail)?);
    parts.has_sides.set(is_written || is_read);
    let stream = sided(Some(tail), Some(head), is_read, is_written)?;
    parts.link_value(|it| &it.stream, stream.clone());
    parts.link_value(|it| &it.source, tail.clone());
    if is_written {
        if is_stream(head)? {
            Parts::write_to(&parts, head)?;
        } else {
            Parts::write_to_web(&parts, head)?;
        }
        let on_finish = Parts::on_finish(&parts);
        finished_any(&web::readable_side(tail)?, &Value::Undefined, &on_finish)?;
    }
    if is_read {
        if is_stream(tail)? {
            Parts::read_from(&parts, tail)?;
        } else {
            Parts::read_from_web(&parts, tail)?;
        }
    }
    Parts::destroy_with(&parts)?;
    Ok(stream)
}

/// `internal/streams/duplexify`: adds both to `node:stream`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        exports.define_functions(&[
            ("compose", 0, |call| compose(call.arguments)),
            ("from", 1, |call| match call.borrowed(1) {
                Value::Undefined => from(call.borrowed(0), "body"),
                name => from(call.borrowed(0), &js::to_string(name)?.to_string()),
            }),
        ]);
        exports
    });
    let exports = Value::from(exports);
    provide_part(js::text!("streams/duplexify"), exports.clone());
    Ok(exports)
}
