//! What Node's streams have in common with web streams: `toWeb`, `fromWeb`, and both in one
//! pipeline.

use std::cell::{Cell, RefCell};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Coroutine, Cyclic, Deferred, ErrorKind, Header,
    Instance, Link, Links, Nullable, Object, Throw, Value, ValueLink,
};

use crate::{
    access::{call, get, is},
    buffer::{self, Encoding},
    errors::{abort_error, check_boolean, check_object, invalid_type, invalid_value},
    functions::{function_of, is_function},
    optional::provide_part,
    streams::{
        classes::classes,
        finished::{Wanted, finished as finished_node, off_abort_of, on_abort_of},
        iterate::{each, run},
    },
    web_streams::{
        common::{high_water_mark, size_of},
        readable::{self, Readable, Reads, Request, Source},
        reader,
        transform::Transform,
        writable::{self, Sink, Writable},
    },
};

const NODE_READABLE: &str = "an stream.Readable";
const NODE_WRITABLE: &str = "an stream.Writable";
const WEB_READABLE: &str = "an instance of ReadableStream";
const WEB_WRITABLE: &str = "an instance of WritableStream";

pub(crate) fn is_readable(value: &Value) -> bool {
    js::instance_behind::<Readable>(value).is_some()
}

pub(crate) fn is_writable(value: &Value) -> bool {
    js::instance_behind::<Writable>(value).is_some()
}

/// Whether a value has two sides, as a `TransformStream` does.
pub(crate) fn is_transform(value: &Value) -> Completion<bool> {
    if js::instance_behind::<Transform>(value).is_some() {
        return Ok(true);
    }
    if value.as_object().is_none() || is_function(&get!(value, "on")) {
        return Ok(false);
    }
    let is_side =
        |side: &Value| side.is_null() || matches!(side, Value::Object(it) if !it.is_callable());
    Ok(is_side(&get!(value, "readable")) && is_side(&get!(value, "writable")))
}

pub(crate) fn is_any(value: &Value) -> Completion<bool> {
    Ok(is_readable(value) || is_writable(value) || is_transform(value)?)
}

/// Whether a value has a readable and a writable web stream.
#[cfg(feature = "duplexify")]
pub(crate) fn is_pair(value: &Value) -> Completion<bool> {
    Ok(!value.is_nullish()
        && is_readable(&get!(value, "readable"))
        && is_writable(&get!(value, "writable")))
}

/// The readable side of a transform, or the stream itself.
pub(crate) fn readable_side(value: &Value) -> Completion {
    if !is_readable(value) && is_transform(value)? {
        return Ok(get!(value, "readable"));
    }
    Ok(value.clone())
}

fn writable_side(value: &Value) -> Completion {
    if !is_writable(value) && is_transform(value)? {
        return Ok(get!(value, "writable"));
    }
    Ok(value.clone())
}

/// Locks the readable side of a stream, to read it.
pub(crate) fn acquire_readable(value: &Value, name: &str) -> Completion<readable::Stream> {
    let side = readable_side(value)?;
    let stream =
        js::instance_behind(&side).ok_or_else(|| invalid_type(name, WEB_READABLE, value))?;
    reader::lock(&stream, false)?;
    Ok(stream)
}

/// Locks the writable side of a stream, to write to it.
pub(crate) fn acquire_writable(value: &Value, name: &str) -> Completion<writable::Stream> {
    let side = writable_side(value)?;
    let stream =
        js::instance_behind(&side).ok_or_else(|| invalid_type(name, WEB_WRITABLE, value))?;
    writable::lock(&stream)?;
    Ok(stream)
}

/// Writes a chunk to a stream that is locked.
pub(crate) fn write(stream: &writable::Stream, chunk: Value) -> Value {
    writable::write(stream, chunk, || true)
}

/// Whether a stream of Node's can still be read.
pub(crate) fn can_read(stream: &Value) -> Completion<bool> {
    if is!(stream, "destroyed") || !is!(stream, "readable") {
        return Ok(false);
    }
    let state = get!(stream, "_readableState");
    Ok(state.is_nullish() || !is!(&state, "endEmitted"))
}

pub(crate) fn can_write(stream: &Value) -> Completion<bool> {
    Ok(!is!(stream, "destroyed") && is!(stream, "writable") && !is!(stream, "writableEnded"))
}

/// Destroys one of Node's streams, with an `AbortError` if it wasn't finished and no error is given.
pub(crate) fn destroy(stream: &Value, error: Value) -> Completion<()> {
    if stream.is_nullish() || is!(stream, "destroyed") {
        return Ok(());
    }
    let error = if error.is_nullish() && (can_read(stream)? || can_write(stream)?) {
        abort_error(None)?
    } else if error.is_nullish() {
        Value::Undefined
    } else {
        error
    };
    if is_function(&get!(stream, "destroy")) {
        call!(stream, "destroy", error);
    }
    Ok(())
}

fn premature_close() -> Throw {
    let message = "Premature close";
    js::coded_error(ErrorKind::Error, "ERR_STREAM_PREMATURE_CLOSE", message)
}

/// What a web stream fails with when one of Node's did.
fn reason_for(error: Value) -> Completion {
    if !error.is_nullish() && js::is_text(&get!(&error, "code"), "ERR_STREAM_PREMATURE_CLOSE") {
        return abort_error(Some(&error));
    }
    Ok(error)
}

/// Listens to errors that may still come, as nothing else does any more.
fn ignore_errors(stream: &Value) -> Completion<()> {
    let ignore = js::native_method("", 0, |_| Ok(Value::Undefined));
    call!(stream, "on", "error", ignore);
    Ok(())
}

/// What a web stream made by `toWeb` keeps of Node's.
#[derive(Default)]
struct IntoWeb {
    header: Header,
    node: ValueLink,
    /// Undoes `finished`.
    forget: ValueLink,
    readable: Link<Readable>,
    writable: Link<Writable>,
    is_cancelled: Cell<bool>,
    is_object_mode: bool,
    /// What a write waits for that found no room.
    drained: RefCell<Option<Deferred>>,
    closing: RefCell<Option<Deferred>>,
}

impl Cyclic for IntoWeb {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.value(&self.node);
        links.value(&self.forget);
        links.link(&self.readable);
        links.link(&self.writable);
        for own in [&self.drained, &self.closing] {
            if links.is_visiting() {
                if let Some(own) = &*own.borrow() {
                    links.any(&own.promise());
                }
            } else {
                let _old = own.take();
            }
        }
    }
}

impl IntoWeb {
    fn new(node: &Value, is_object_mode: bool) -> Instance<Self> {
        let own = Instance::new(Self {
            is_object_mode,
            ..Self::default()
        });
        own.start_link_value(|it| &it.node, node.clone());
        own
    }

    fn function(this: &Instance<Self>, code: js::Code) -> Value {
        function_of(&js::key!(""), 1, this, code)
    }

    /// Runs `code` once Node's stream is over.
    fn when_over(this: &Instance<Self>, code: js::Code) -> Completion<()> {
        let callback = Self::function(this, code);
        let forget = finished_node(&this.node.get(), &Wanted::default(), callback)?;
        this.link_value(|it| &it.forget, forget);
        Ok(())
    }

    /// What the stream was over with.
    fn end(&self, call: &Call<'_>) -> Completion {
        let error = reason_for(call.argument(0))?;
        js::call(&self.forget.get(), &Value::Undefined, &[])?;
        ignore_errors(&self.node.get())?;
        Ok(error)
    }

    fn write(this: &Instance<Self>, chunk: Value) -> Completion {
        let node = this.node.get();
        if !is!(&node, "writableNeedDrain") && js::to_boolean(&call!(&node, "write", chunk)) {
            return Ok(Value::Undefined);
        }
        let drained = Deferred::new();
        let promise = drained.promise();
        this.note(&promise);
        let _old = this.drained.replace(Some(drained));
        Ok(promise)
    }

    fn close(this: &Instance<Self>) -> Completion {
        let node = this.node.get();
        if this.closing.borrow().is_some() || is!(&node, "writableEnded") {
            return Ok(Value::Undefined);
        }
        let closing = Deferred::new();
        let promise = closing.promise();
        this.note(&promise);
        *this.closing.borrow_mut() = Some(closing);
        call!(&node, "end");
        Ok(promise)
    }

    fn on_written(this: &Instance<Self>, error: Value) -> Completion<()> {
        let stream = this.writable.get().known();
        let closing = this.closing.take();
        if !error.is_nullish() {
            for waiting in [this.drained.take(), closing].into_iter().flatten() {
                waiting.reject(error.clone());
            }
            writable::fail(&stream, error);
        } else if let Some(closing) = closing {
            closing.resolve(Value::Undefined);
        } else {
            writable::fail(&stream, abort_error(None)?);
        }
        Ok(())
    }

    fn on_data(&self, chunk: &Value) -> Completion<()> {
        let stream = self.readable.get().known();
        let bytes = if !self.is_object_mode && buffer::is_buffer(chunk)? {
            js::with_bytes(chunk, <[u8]>::to_vec)
        } else {
            None
        };
        let chunk = bytes.map_or_else(|| chunk.clone(), |it| js::create_uint8_array(it).into());
        readable::enqueue(&stream, chunk)?;
        if !stream.has_room() {
            call!(&self.node.get(), "pause");
        }
        Ok(())
    }
}

/// The instance that a function of [`IntoWeb::function`] keeps.
macro_rules! own {
    ($call:expr, $own:ident: $type:ty) => {
        let [kept] = $call.instances();
        let $own: &Instance<$type> = kept.instance();
    };
}

/// `Writable.toWeb(stream)`.
fn writable_to_web(stream: &Value) -> Completion {
    let is_writable = !stream.is_nullish()
        && is_function(&get!(stream, "write"))
        && is_function(&get!(stream, "on"));
    if !is_writable {
        return Err(invalid_type("streamWritable", NODE_WRITABLE, stream));
    }
    if !can_write(stream)? {
        let closed = writable::create(Sink::Nothing, 1.0, Value::Undefined, &Value::Undefined)?;
        writable::close_unless_closed(&closed);
        return Ok(js::face(&closed).into());
    }
    let own = IntoWeb::new(stream, false);
    let sink = Sink::Functions {
        object: Value::Undefined,
        write: Some(IntoWeb::function(&own, |call| {
            own!(call, own: IntoWeb);
            IntoWeb::write(own, call.argument(0))
        })),
        close: Some(IntoWeb::function(&own, |call| {
            own!(call, own: IntoWeb);
            IntoWeb::close(own)
        })),
        abort: Some(IntoWeb::function(&own, |call| {
            own!(call, own: IntoWeb);
            destroy(&own.node.get(), call.argument(0))?;
            Ok(Value::Undefined)
        })),
    };
    let strategy = js::object_literal(
        js::literal![js::key!("highWaterMark")],
        [get!(stream, "writableHighWaterMark")],
    );
    let mark = high_water_mark(&strategy.into(), 1.0)?;
    let web = writable::create(sink, mark, Value::Undefined, &Value::Undefined)?;
    own.link(|it| &it.writable, Nullable::of(web.clone()));
    IntoWeb::when_over(&own, |call| {
        own!(call, own: IntoWeb);
        let error = IntoWeb::end(own, call)?;
        IntoWeb::on_written(own, error)?;
        Ok(Value::Undefined)
    })?;
    let on_drain = IntoWeb::function(&own, |call| {
        own!(call, own: IntoWeb);
        let drained = own.drained.take();
        drained.inspect(|it| it.resolve(Value::Undefined));
        Ok(Value::Undefined)
    });
    call!(stream, "on", "drain", on_drain);
    Ok(js::face(&web).into())
}

/// `Readable.toWeb(stream, options)`.
fn readable_to_web(stream: &Value, options: &Value) -> Completion {
    let has_state = !stream.is_nullish() && get!(stream, "_readableState").as_object().is_some();
    if !has_state {
        return Err(invalid_type("streamReadable", NODE_READABLE, stream));
    }
    if !can_read(stream)? {
        let cancelled = readable::create(Source::Nothing, 1.0, Value::Undefined, false);
        readable::cancel(&cancelled, Value::Undefined);
        return Ok(js::face(&cancelled).into());
    }
    let is_object_mode = is!(stream, "readableObjectMode");
    let mut strategy = Value::Undefined;
    if !options.is_nullish() {
        strategy = get!(options, "strategy");
    }
    if !js::to_boolean(&strategy) {
        let size = if is_object_mode {
            Value::Undefined
        } else {
            js::native_method("size", 1, |call| Ok(get!(call.borrowed(0), "byteLength")))
        };
        let keys = js::literal![js::key!("highWaterMark"), js::key!("size")];
        strategy = js::object_literal(keys, [get!(stream, "readableHighWaterMark"), size]).into();
    }
    let size = size_of(&strategy)?;
    let mark = high_water_mark(&strategy, 1.0)?;
    let own = IntoWeb::new(stream, is_object_mode);
    let source = Source::Own {
        pull: IntoWeb::function(&own, |call| {
            own!(call, own: IntoWeb);
            call!(&own.node.get(), "resume");
            Ok(Value::Undefined)
        }),
        cancel: IntoWeb::function(&own, |call| {
            own!(call, own: IntoWeb);
            own.is_cancelled.set(true);
            destroy(&own.node.get(), call.argument(0))?;
            Ok(Value::Undefined)
        }),
    };
    call!(stream, "pause");
    let web = readable::create(source, mark, size, false);
    own.link(|it| &it.readable, Nullable::of(web.clone()));
    IntoWeb::when_over(&own, |call| {
        own!(call, own: IntoWeb);
        let error = own.end(call)?;
        let stream = own.readable.get().known();
        if js::to_boolean(&error) {
            readable::fail(&stream, error);
        } else if !own.is_cancelled.get() {
            readable::close(&stream)?;
        }
        Ok(Value::Undefined)
    })?;
    let on_data = IntoWeb::function(&own, |call| {
        own!(call, own: IntoWeb);
        IntoWeb::on_data(own, call.borrowed(0))?;
        Ok(Value::Undefined)
    });
    call!(stream, "on", "data", on_data);
    Ok(js::face(&web).into())
}

/// `Duplex.toWeb(stream)`.
fn duplex_to_web(stream: &Value) -> Completion {
    let is_duplex = !stream.is_nullish()
        && get!(stream, "_writableState").as_object().is_some()
        && get!(stream, "_readableState").as_object().is_some();
    if !is_duplex {
        return Err(invalid_type("duplex", "an stream.Duplex", stream));
    }
    let writable = writable_to_web(stream)?;
    let readable = readable_to_web(stream, &Value::Undefined)?;
    let keys = js::literal![js::key!("writable"), js::key!("readable")];
    Ok(js::object_literal(keys, [writable, readable]).into())
}

/// What one of Node's streams made by `fromWeb` keeps of the web streams.
#[derive(Default)]
struct FromWeb {
    header: Header,
    node: ValueLink,
    readable: Link<Readable>,
    writable: Link<Writable>,
    /// Whether the streams are closed, or there is none.
    is_read: Cell<bool>,
    is_written: Cell<bool>,
    /// Whether text becomes bytes.
    decodes: bool,
    /// The chunks that wait for room, and the callback for them.
    chunks: RefCell<Vec<Value>>,
    on_written: ValueLink,
    /// How many of them aren't written.
    left: Cell<usize>,
    /// What the stream is destroyed with, and the callback for that.
    failure: ValueLink,
    on_destroyed: ValueLink,
    /// How many of the web streams have to close for it.
    closing: Cell<usize>,
}

impl Cyclic for FromWeb {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        for link in [
            &self.node,
            &self.on_written,
            &self.failure,
            &self.on_destroyed,
        ] {
            links.value(link);
        }
        links.link(&self.readable);
        links.link(&self.writable);
        if links.is_visiting() {
            self.chunks.borrow().iter().for_each(|it| links.any(it));
        } else {
            let _old = self.chunks.take();
        }
    }
}

/// The options that all streams of `fromWeb` take.
struct Options {
    high_water_mark: Value,
    encoding: Value,
    signal: Value,
    is_object_mode: bool,
}

/// An option that is `usually` this.
fn option(options: &Value, name: &'static str, usually: bool) -> Completion<bool> {
    let given = js::get_v(options, &js::PropertyKey::from(name))?;
    if given.is_undefined() {
        return Ok(usually);
    }
    check_boolean(&given, &format!("options.{name}"))
}

impl Options {
    fn read(options: &Value) -> Completion<Self> {
        let encoding = get!(options, "encoding");
        Ok(Self {
            high_water_mark: get!(options, "highWaterMark"),
            encoding,
            signal: get!(options, "signal"),
            is_object_mode: option(options, "objectMode", false)?,
        })
    }

    fn check_encoding(&self) -> Completion<()> {
        if self.encoding.is_undefined() || Encoding::of_name(&self.encoding).is_some() {
            return Ok(());
        }
        // Node has both the wrong way round.
        let name = js::to_string(&self.encoding)?.to_string();
        Err(invalid_value(
            &name,
            &"options.encoding".into(),
            "is invalid",
        ))
    }

    fn object(&self) -> Object {
        let keys = js::literal![
            js::key!("highWaterMark"),
            js::key!("encoding"),
            js::key!("signal"),
            js::key!("objectMode"),
        ];
        let values = [
            self.high_water_mark.clone(),
            self.encoding.clone(),
            self.signal.clone(),
            self.is_object_mode.into(),
        ];
        js::object_literal(keys, values)
    }
}

/// `options`, or an empty object if there are none.
fn checked_options(options: &Value) -> Completion {
    if options.is_undefined() {
        return Ok(Object::new().into());
    }
    check_object(options, "options")?;
    Ok(options.clone())
}

/// What waits for the next chunk of a web stream, to give it to one of Node's.
struct Push(Instance<FromWeb>);

impl Reads for Push {
    fn chunk(&self, value: Value) {
        js::when_done(Ok(value), &self.0, Value::Undefined, |own, _, outcome| {
            FromWeb::guarded(own, |node| {
                call!(node, "push", outcome?);
                Ok(())
            });
        });
    }

    fn close(&self) {
        self.chunk(Value::Null);
    }

    fn error(&self, error: Value) {
        js::when_done(Ok(error), &self.0, Value::Undefined, |own, _, outcome| {
            FromWeb::guarded(own, |node| destroy(node, outcome?));
        });
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.instance(self.0.as_nullable());
    }
}

impl FromWeb {
    /// Runs code that a promise's job runs in Node, where what it throws is a rejection that nothing
    /// handles.
    fn guarded(this: &Instance<Self>, run: impl FnOnce(&Value) -> Completion<()>) {
        if let Err(throw) = run(&this.node.get()) {
            Deferred::new().reject(throw.into_value());
        }
    }

    /// Calls back, outside of what a promise's job catches. What the callback throws destroys the
    /// stream.
    fn call_back(this: &Instance<Self>, callback: &Value, error: Value) {
        if let Err(throw) = js::call(callback, &Value::Undefined, &[error]) {
            let node = this.node.get();
            js::next_tick(move || {
                destroy(&node, throw.into_value())?;
                Ok(Value::Undefined)
            });
        }
    }

    /// One of the chunks was written, or the stream was closed.
    fn finish_write(this: &Instance<Self>, outcome: Completion) {
        let left = this.left.get().saturating_sub(1);
        this.left.set(left);
        let error = match outcome {
            Ok(_) if left > 0 => return,
            Ok(_) => Value::Undefined,
            Err(throw) => throw.into_value(),
        };
        let callback = this.on_written.take();
        if !callback.is_undefined() {
            Self::call_back(this, &callback, error);
        }
    }

    /// Writes chunks once there is room, and calls back once they are written.
    fn write(this: &Instance<Self>, chunks: Vec<Value>, callback: Value) {
        for chunk in &chunks {
            this.note(chunk);
        }
        this.chunks.replace(chunks);
        this.link_value(|it| &it.on_written, callback);
        let stream = this.writable.get().known();
        writable::when_ready(&stream, this, |own, _, outcome| {
            let chunks = own.chunks.take();
            if let Err(throw) = outcome {
                own.left.set(1);
                Self::finish_write(own, Err(throw));
                return;
            }
            let stream = own.writable.get().known();
            own.left.set(chunks.len());
            for chunk in chunks {
                js::when_settled(
                    &write(&stream, chunk),
                    own,
                    Value::Undefined,
                    |own, _, it| {
                        Self::finish_write(own, it);
                    },
                );
            }
        });
    }

    fn write_one(this: &Instance<Self>, call: &Call<'_>) {
        let mut chunk = call.argument(0);
        if let (Value::String(text), true) = (&chunk, this.decodes) {
            let encoding = Encoding::of_name(call.borrowed(1)).unwrap_or(Encoding::Utf8);
            let bytes = buffer::encode(text, encoding);
            chunk = js::create_uint8_array(bytes).into();
        }
        Self::write(this, vec![chunk], call.argument(2));
    }

    fn write_all(this: &Instance<Self>, call: &Call<'_>) -> Completion<()> {
        let mut chunks = Vec::new();
        for item in js::iterable_to_list(call.borrowed(0), "chunks")? {
            chunks.push(get!(&item, "chunk"));
        }
        Self::write(this, chunks, call.argument(1));
        Ok(())
    }

    fn finish(this: &Instance<Self>, callback: Value) {
        if this.is_written.get() {
            return;
        }
        this.link_value(|it| &it.on_written, callback);
        this.left.set(1);
        let closed = writable::close_unless_closed(&this.writable.get().known());
        js::when_settled(&closed, this, Value::Undefined, |own, _, outcome| {
            Self::finish_write(own, outcome);
        });
    }

    /// Lets go of the web streams, and calls back once they have.
    fn destroy(this: &Instance<Self>, error: Value, callback: Value) {
        this.link_value(|it| &it.failure, error.clone());
        this.link_value(|it| &it.on_destroyed, callback);
        let is_duplex = !this.readable.get().is_nullish() && !this.writable.get().is_nullish();
        let mut closing = Vec::new();
        if !this.is_written.get() {
            let stream = this.writable.get().known();
            closing.push(if error.is_nullish() && !is_duplex {
                writable::close_unless_closed(&stream)
            } else {
                writable::abort(&stream, error.clone())
            });
        }
        if !this.is_read.get() {
            closing.push(readable::cancel(&this.readable.get().known(), error));
        }
        if closing.is_empty() {
            Self::finish_destroy(this);
            return;
        }
        // The last one calls back, or the first that fails.
        this.closing.set(closing.len());
        for promise in closing {
            js::when_settled(&promise, this, Value::Undefined, |own, _, outcome| {
                let left = own.closing.get() - 1;
                own.closing.set(left);
                if left == 0 || outcome.is_err() {
                    Self::finish_destroy(own);
                }
            });
        }
    }

    fn finish_destroy(this: &Instance<Self>) {
        let callback = this.on_destroyed.take();
        if !callback.is_undefined() {
            Self::call_back(this, &callback, this.failure.take());
        }
    }
}

impl FromWeb {
    fn new(
        readable: Option<readable::Stream>,
        writable: Option<writable::Stream>,
        decodes: bool,
    ) -> Instance<Self> {
        let own = Instance::new(Self {
            is_read: Cell::new(readable.is_none()),
            is_written: Cell::new(writable.is_none()),
            decodes,
            ..Self::default()
        });
        if let Some(readable) = readable {
            own.start_link(|it| &it.readable, Nullable::of(readable));
        }
        if let Some(writable) = writable {
            own.start_link(|it| &it.writable, Nullable::of(writable));
        }
        own
    }

    /// Makes one of Node's streams, whose methods use the web streams.
    fn construct(this: &Instance<Self>, class: &Object, options: &Object) -> Completion {
        let method = |name: &'static str, length, code: js::Code| {
            let key = js::PropertyKey::from(name);
            let function = function_of(&key, length, this, code);
            options.define_value(key, function, Attributes::ALL);
        };
        if !this.is_written.get() {
            method("write", 3, |call| {
                own!(call, own: Self);
                Self::write_one(own, call);
                Ok(Value::Undefined)
            });
            method("writev", 2, |call| {
                own!(call, own: Self);
                Self::write_all(own, call)?;
                Ok(Value::Undefined)
            });
            method("final", 1, |call| {
                own!(call, own: Self);
                Self::finish(own, call.argument(0));
                Ok(Value::Undefined)
            });
        }
        if !this.is_read.get() {
            method("read", 0, |call| {
                own!(call, own: Self);
                let next = Request::Own(Box::new(Push(own.clone())));
                readable::read(&own.readable.get().known(), next);
                Ok(Value::Undefined)
            });
        }
        method("destroy", 2, |call| {
            own!(call, own: Self);
            Self::destroy(own, call.argument(0), call.argument(1));
            Ok(Value::Undefined)
        });
        let node = js::evaluate_new(&class.into(), &[options.clone().into()], "Stream")?;
        this.link_value(|it| &it.node, node.clone());
        if !this.is_written.get() {
            let stream = this.writable.get().known();
            writable::when_released_or_closed(&stream, this, |own, _, outcome| {
                own.is_written.set(true);
                if let Err(throw) = outcome {
                    Self::fail(own, throw);
                    return;
                }
                Self::guarded(own, |node| {
                    if !is!(node, "writableEnded") {
                        destroy(node, premature_close().into_value())?;
                    }
                    Ok(())
                });
            });
        }
        if !this.is_read.get() {
            let stream = this.readable.get().known();
            reader::when_released_or_closed(&stream, this, |own, _, outcome| {
                own.is_read.set(true);
                if let Err(throw) = outcome {
                    Self::fail(own, throw);
                }
            });
        }
        Ok(node)
    }

    /// One of the web streams failed.
    fn fail(this: &Instance<Self>, throw: Throw) {
        this.is_read.set(true);
        this.is_written.set(true);
        Self::guarded(this, |node| destroy(node, throw.into_value()));
    }
}

/// `Writable.fromWeb(stream, options)`.
pub(crate) fn writable_from_web(web: &Value, options: &Value) -> Completion {
    if !is_writable(web) {
        return Err(invalid_type("writableStream", WEB_WRITABLE, web));
    }
    let options = checked_options(options)?;
    let own = Options::read(&options)?;
    let decodes = option(&options, "decodeStrings", true)?;
    let stream = acquire_writable(web, "writableStream")?;
    let given = own.object();
    given.define_value("decodeStrings", decodes, Attributes::ALL);
    let own = FromWeb::new(None, Some(stream), decodes && !own.is_object_mode);
    FromWeb::construct(&own, &classes()?.writable.constructor, &given)
}

/// `Readable.fromWeb(stream, options)`.
pub(crate) fn readable_from_web(web: &Value, options: &Value) -> Completion {
    if !is_readable(web) {
        return Err(invalid_type("readableStream", WEB_READABLE, web));
    }
    let own = Options::read(&checked_options(options)?)?;
    own.check_encoding()?;
    let stream = acquire_readable(web, "readableStream")?;
    let from = FromWeb::new(Some(stream), None, false);
    FromWeb::construct(&from, &classes()?.readable.constructor, &own.object())
}

/// `Duplex.fromWeb({ readable, writable }, options)`.
pub(crate) fn duplex_from_web(pair: &Value, options: &Value) -> Completion {
    let pair = &if pair.is_undefined() {
        Object::new().into()
    } else {
        check_object(pair, "pair")?;
        pair.clone()
    };
    let (readable, writable) = (get!(pair, "readable"), get!(pair, "writable"));
    if !is_readable(&readable) {
        return Err(invalid_type("pair.readable", WEB_READABLE, &readable));
    }
    if !is_writable(&writable) {
        return Err(invalid_type("pair.writable", WEB_WRITABLE, &writable));
    }
    let options = checked_options(options)?;
    let own = Options::read(&options)?;
    own.check_encoding()?;
    let decodes = get!(&options, "decodeStrings");
    let decodes = decodes.is_undefined() || js::to_boolean(&decodes);
    let half_open = is!(&options, "allowHalfOpen");
    let writable = acquire_writable(&writable, "pair.writable")?;
    let readable = acquire_readable(&readable, "pair.readable")?;
    let given = own.object();
    given.define_value("decodeStrings", decodes, Attributes::ALL);
    given.define_value("allowHalfOpen", half_open, Attributes::ALL);
    let own = FromWeb::new(
        Some(readable),
        Some(writable),
        decodes && !own.is_object_mode,
    );
    FromWeb::construct(&own, &classes()?.duplex.constructor, &given)
}

/// A call of `finished` for a web stream.
#[derive(Default)]
struct Watch {
    header: Header,
    stream: ValueLink,
    signal: ValueLink,
    on_abort: ValueLink,
    callback: ValueLink,
}

impl Cyclic for Watch {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        for link in [&self.stream, &self.signal, &self.on_abort, &self.callback] {
            links.value(link);
        }
    }
}

impl Watch {
    /// Calls back, unless it has.
    fn call(this: &Instance<Self>, error: Value) -> Completion {
        let callback = this.callback.take();
        if callback.is_undefined() {
            return Ok(Value::Undefined);
        }
        let (stream, signal, on_abort) =
            (this.stream.take(), this.signal.take(), this.on_abort.take());
        if !on_abort.is_undefined() {
            off_abort_of(&signal, &on_abort)?;
        }
        js::call(&callback, &stream, &[error])
    }

    fn abort(this: &Instance<Self>) -> Completion {
        let signal = this.signal.get();
        if signal.is_undefined() {
            return Ok(Value::Undefined);
        }
        Self::call(this, abort_error(Some(&get!(&signal, "reason")))?)
    }
}

/// `finished` of a web stream.
pub(crate) fn finished(stream: &Value, signal: &Value, callback: &Value) -> Completion {
    let own = Instance::new(Watch::default());
    own.start_link_value(|it| &it.stream, stream.clone());
    own.start_link_value(|it| &it.callback, callback.clone());
    if !signal.is_nullish() {
        own.start_link_value(|it| &it.signal, signal.clone());
        if is!(signal, "aborted") {
            let own = own.clone();
            js::next_tick(move || Watch::abort(&own));
        } else {
            let on_abort = function_of(&js::key!("onAbort"), 0, &own, |call| {
                own!(call, own: Watch);
                Watch::abort(own)
            });
            own.link_value(|it| &it.on_abort, on_abort.clone());
            on_abort_of(signal, &on_abort)?;
        }
    }
    let closed = js::instance_behind::<Readable>(stream)
        .map(|it| readable::when_closed(&it))
        .or_else(|| js::instance_behind::<Writable>(stream).map(|it| writable::when_closed(&it)));
    if let Some(closed) = closed {
        js::when_settled(&closed, &own, Value::Undefined, |own, _, outcome| {
            let own = own.clone();
            let error = outcome.map_or_else(Throw::into_value, |_| Value::Undefined);
            js::next_tick(move || Watch::call(&own, error));
        });
    }
    Ok(js::native_method("", 0, |_| Ok(Value::Undefined)))
}

async fn write_all(
    coroutine: &Coroutine,
    iterable: &Value,
    stream: &writable::Stream,
    does_end: bool,
) -> Completion<()> {
    let chunks = each(coroutine, iterable, async |chunk| {
        coroutine.await_value(writable::ready(stream)).await?;
        js::set_handled(&write(stream, chunk));
        Ok(())
    });
    if let Err(js::Abrupt::Throw(error)) = chunks.await {
        return Err(Throw::new(error));
    }
    coroutine.await_value(writable::ready(stream)).await?;
    if does_end {
        coroutine
            .await_value(writable::close_unless_closed(stream))
            .await?;
    }
    Ok(())
}

/// Writes what an iterable has to a web stream, and calls back.
pub(crate) fn pump(
    iterable: Value,
    target: &Value,
    does_end: bool,
    callback: Value,
) -> Completion<()> {
    let stream = acquire_writable(target, "stream")?;
    run(move |coroutine| async move {
        let written = write_all(&coroutine, &iterable, &stream, does_end);
        let kept = js::variables![iterable, stream, callback];
        let mut error = Value::Undefined;
        if let Err(throw) = js::keeping(&coroutine, written, kept).await {
            let reason = throw.into_value();
            let aborted = coroutine.await_value(writable::abort(&stream, reason.clone()));
            let kept = js::variables![stream, callback, reason];
            error = match js::keeping(&coroutine, aborted, kept).await {
                Ok(_) => reason,
                Err(throw) => throw.into_value(),
            };
        }
        js::call(&callback, &Value::Undefined, &[error])?;
        Ok(Value::Undefined)
    })
}

/// `internal/streams/adapters`: adds the static methods of `node:stream` that need both.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        exports.define_functions(&[
            ("duplexFromWeb", 2, |call| {
                duplex_from_web(call.borrowed(0), call.borrowed(1))
            }),
            ("duplexToWeb", 1, |call| duplex_to_web(call.borrowed(0))),
            ("readableFromWeb", 2, |call| {
                readable_from_web(call.borrowed(0), call.borrowed(1))
            }),
            ("readableToWeb", 2, |call| {
                readable_to_web(call.borrowed(0), call.borrowed(1))
            }),
            ("writableFromWeb", 2, |call| {
                writable_from_web(call.borrowed(0), call.borrowed(1))
            }),
            ("writableToWeb", 1, |call| writable_to_web(call.borrowed(0))),
        ]);
        exports
    });
    let exports = Value::from(exports);
    provide_part(js::text!("streams/web"), exports.clone());
    Ok(exports)
}
