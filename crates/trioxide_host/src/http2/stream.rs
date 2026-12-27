//! `Http2Stream`: one request and its response, as a stream.

use trioxide_ecma::{self as js, Attributes, Call, Completion, JsString, Object, Symbol, Value};

use super::{
    classes, constants,
    errors::{self, check_optional_object},
    headers::{Purpose, SENSITIVE, sensitive_of, write_headers},
    server,
    state::{Session, Stream, StreamState, Waiting, bare_copy_of, later, soon},
    timeout::set_timeout,
};
use crate::{
    access::{call, get, is},
    buffer, common,
    errors::{check_boolean, check_function, check_integer, invalid_type, out_of_range},
    functions::closure,
    streams::{Class, duplex, emit, readable_of, start_duplex, writable_of},
    util::deprecate::deprecate,
};

pub(crate) const NO_ERROR: u32 = 0;
pub(crate) const INTERNAL_ERROR: u32 = 2;
pub(super) const REFUSED_STREAM: u32 = 7;
pub(crate) const CANCEL: u32 = 8;
const UINT32: f64 = 4_294_967_295.0;

/// What programs are told of streams, by functions that all of them share.
pub(super) struct Listeners {
    pause: Value,
    /// Destroys a stream that has nothing left to do.
    maybe_destroy: Value,
    resume: Value,
}

impl Listeners {
    pub(super) fn new() -> Self {
        Self {
            pause: js::native_method("", 0, |call| {
                let stream = Stream::this(call.this)?;
                if !is!(call.this, "destroyed") {
                    stream.state.is_reading.set(false);
                }
                Ok(Value::Undefined)
            }),
            maybe_destroy: js::native_method("", 0, |call| {
                Stream::this(call.this)?.maybe_destroy()?;
                Ok(Value::Undefined)
            }),
            resume: js::native_method("", 0, |call| {
                Stream::this(call.this)?.resume()?;
                Ok(Value::Undefined)
            }),
        }
    }
}

/// How to close a stream: let the protocol do it, or reset it, once it has sent what it has or now.
#[derive(Clone, Copy, PartialEq)]
enum How {
    Let,
    Reset,
    ResetNow,
}

impl Stream {
    /// A new stream of a class. Without a number it waits until the session gives it one.
    pub(crate) fn new(class: &Class, session: &Session, id: Option<u32>) -> Completion<Self> {
        let classes = classes()?;
        let object = Value::from(Object::create(Some(class.prototype.clone())));
        start_duplex(&object, &classes.stream_options)?;
        let state = StreamState::default().put_into(&object);
        state.link_value(|it| &it.session, session.object.clone());
        state.link_value(|it| &it.request, Value::Null);
        // Nothing is read before the program asks.
        if let Some(readable) = readable_of!(&object) {
            readable.reading_more.set(true);
        }
        let pause = classes.stream_listeners.pause.clone();
        call!(&object, "on", js::string!("pause"), pause);
        let stream = Self { object, state };
        if let Some(id) = id {
            stream.open(session, id);
        } else {
            // What is written waits until the stream has a number.
            call!(&stream.object, "cork");
            session.state.note(&stream.object);
            let mut pending = session.state.pending.borrow_mut();
            pending.push(stream.object.clone());
        }
        Ok(stream)
    }

    fn open(&self, session: &Session, id: u32) {
        session.state.note(&self.object);
        let mut streams = session.state.streams.borrow_mut();
        streams.insert(id, self.object.clone());
        self.state.id.set(Some(id));
        self.state.is_open.set(true);
    }

    fn leave_pending(&self, session: &Session) {
        let is_other = |it: &Value| !js::is_strictly_equal(it, &self.object);
        session.state.pending.borrow_mut().retain(is_other);
    }

    /// The stream has a number now.
    pub(crate) fn start(&self, session: &Session, id: u32) -> Completion<()> {
        self.leave_pending(session);
        self.open(session, id);
        call!(&self.object, "uncork");
        emit!(&self.object, "ready")?;
        Ok(())
    }

    pub(super) fn is_pending(&self) -> bool {
        self.state.id.get().is_none()
    }

    pub(super) fn is_destroyed(&self) -> Completion<bool> {
        Ok(is!(&self.object, "destroyed"))
    }

    pub(crate) fn is_over(&self) -> Completion<bool> {
        Ok(self.state.is_closed.get() || self.is_destroyed()?)
    }

    pub(super) fn end(&self) -> Completion<()> {
        call!(&self.object, "end");
        Ok(())
    }

    pub(super) fn push_end(&self) -> Completion<()> {
        call!(&self.object, "push", Value::Null);
        Ok(())
    }

    pub(crate) fn destroy(&self, error: Value) -> Completion<()> {
        call!(&self.object, "destroy", error);
        Ok(())
    }

    fn close_as(&self, code: u32, how: How) -> Completion<()> {
        let (stream, state) = (&self.object, &self.state);
        state.is_closed.set(true);
        state.code.set(code);
        call!(stream, "setTimeout", 0);
        call!(stream, "removeAllListeners", js::string!("timeout"));
        let is_ending = writable_of!(stream).is_some_and(|it| it.ending.get());
        if !is_ending {
            if !state.is_aborted.replace(true) {
                emit!(stream, "aborted")?;
            }
            self.end()?;
        }
        if how == How::Let {
            return Ok(());
        }
        let is_now = !is_ending || code != NO_ERROR || how == How::ResetNow;
        if is_now || is!(stream, "writableFinished") {
            return self.finish_close(code);
        }
        state.is_reset_later.set(true);
        let finish = closure([stream, &code.into()], |call| {
            let [stream, code] = call.values();
            Stream::this(stream)?.finish_close(js::to_uint32(code)?)?;
            Ok(Value::Undefined)
        });
        call!(stream, "once", js::string!("finish"), finish);
        Ok(())
    }

    fn finish_close(&self, code: u32) -> Completion<()> {
        self.state.is_reset_later.set(false);
        if !self.is_pending() {
            return self.reset(code);
        }
        self.push_end()?;
        let reset = closure([&self.object, &code.into()], |call| {
            let [stream, code] = call.values();
            Stream::this(stream)?.reset(js::to_uint32(code)?)?;
            Ok(Value::Undefined)
        });
        call!(&self.object, "once", js::string!("ready"), reset);
        Ok(())
    }

    /// `close(code)`, which has no effect the second time.
    pub(crate) fn close(&self, code: u32) -> Completion<()> {
        if self.state.is_closed.get() {
            return Ok(());
        }
        self.close_as(code, How::Reset)
    }

    /// Destroys a stream that has nothing left to do.
    pub(super) fn maybe_destroy(&self) -> Completion<()> {
        let (stream, state) = (&self.object, &self.state);
        if !is!(stream, "writableFinished") {
            return Ok(());
        }
        if state.is_closed.get() && !is!(stream, "readable") {
            return self.destroy(Value::Undefined);
        }
        // A server that answered needn't wait for a body that nobody reads.
        let is_answered = state.are_headers_sent.get()
            && !state.has_trailers.get()
            && !state.did_read.get()
            && self.session()?.is_some_and(|it| it.state.is_server.get());
        if is_answered && get!(stream, "readableFlowing").is_null() {
            let own = self.clone();
            later(move || own.close(NO_ERROR));
        }
        Ok(())
    }

    fn resume(&self) -> Completion<()> {
        if self.is_destroyed()? {
            return Ok(());
        }
        self.start_reading()
    }
}

// What the session tells
impl Stream {
    /// The protocol closed the stream.
    pub(super) fn on_close(&self, code: u32) -> Completion<()> {
        let (stream, state) = (&self.object, &self.state);
        if self.is_destroyed()? {
            if let Some(session) = self.session()? {
                session.forget(self);
            }
            return Ok(());
        }
        if !state.is_closed.get() {
            self.close_as(code, How::Let)?;
        }
        state.is_reset_later.set(false);
        if code != NO_ERROR || !is!(stream, "readable") {
            return self.destroy(Value::Undefined);
        }
        // The program may still read what arrived.
        let maybe_destroy = classes()?.stream_listeners.maybe_destroy.clone();
        call!(stream, "on", js::string!("end"), maybe_destroy);
        self.push_end()?;
        // Without anyone who reads, nobody would find the end.
        let is_server = self.session()?.is_some_and(|it| it.state.is_server.get());
        if is_server && !state.did_read.get() && get!(stream, "readableFlowing").is_null() {
            call!(stream, "resume");
        } else {
            call!(stream, "read", 0);
        }
        Ok(())
    }

    pub(super) fn on_data(&self, bytes: Vec<u8>) -> Completion<()> {
        self.refresh()?;
        if !self.is_destroyed()? {
            let has_room = call!(&self.object, "push", buffer::create(bytes));
            if !js::to_boolean(&has_room) {
                self.state.is_reading.set(false);
            }
        }
        Ok(())
    }

    pub(super) fn on_end(&self) -> Completion<()> {
        self.refresh()?;
        let stream = &self.object;
        if readable_of!(stream).is_some_and(|it| it.end_emitted.get()) {
            return self.maybe_destroy();
        }
        let maybe_destroy = classes()?.stream_listeners.maybe_destroy.clone();
        call!(stream, "on", js::string!("end"), maybe_destroy);
        self.push_end()?;
        call!(stream, "read", 0);
        Ok(())
    }

    pub(super) fn on_trailers_ready(&self) -> Completion<()> {
        self.state.are_trailers_ready.set(true);
        if self.is_over()? {
            return Ok(());
        }
        if !js::to_boolean(&emit!(&self.object, "wantTrailers")?) {
            call!(&self.object, "sendTrailers", Object::new());
        }
        Ok(())
    }

    /// Its last write is done, or never will be.
    pub(super) fn on_written(&self, error: Option<Value>) -> Completion<()> {
        if error.is_none() && !self.is_destroyed()? {
            self.refresh()?;
            self.track(-self.state.write_length.get())?;
        }
        self.finish_write(error)
    }
}

// How it writes
impl Stream {
    /// Counts what waits to be sent.
    fn track(&self, amount: f64) -> Completion<()> {
        self.state.write_queue.update(|queue| queue + amount);
        if let Some(session) = self.session()? {
            session.state.write_queue.update(|queue| queue + amount);
        }
        Ok(())
    }

    /// The same for something that the program wrote just now.
    pub(crate) fn track_write(&self, amount: f64) -> Completion<()> {
        self.track(amount)?;
        if let Some(session) = self.session()? {
            let state = &session.state;
            state.sent_count_at_write.set(state.sent_count.get());
        }
        Ok(())
    }

    /// Ends the body.
    fn shut_writable(&self) -> Completion<()> {
        if !self.state.is_open.get() || self.state.is_shutdown.replace(true) {
            return Ok(());
        }
        self.shut_down()?;
        let maybe_destroy = classes()?.stream_listeners.maybe_destroy.clone();
        call!(&self.object, "on", js::string!("finish"), maybe_destroy);
        Ok(())
    }

    /// One of the two things that a write waits for has happened.
    fn finish_write(&self, error: Option<Value>) -> Completion<()> {
        let state = &self.state;
        if let Some(error) = error
            && state.write_error.peek().is_undefined()
        {
            state.link_value(|it| &it.write_error, error);
        }
        let left = state.write_left.get().saturating_sub(1);
        state.write_left.set(left);
        if left > 0 {
            return Ok(());
        }
        let (error, callback) = (state.write_error.get(), state.write_callback.get());
        state.link_value(|it| &it.write_error, Value::Undefined);
        state.link_value(|it| &it.write_callback, Value::Undefined);
        if !error.is_undefined() {
            self.destroy(error.clone())?;
        }
        if !callback.is_undefined() {
            js::call(&callback, &Value::Undefined, &[error])?;
        }
        Ok(())
    }

    /// Whether the program ended the stream and wrote nothing that still has to be sent.
    fn is_last_write(&self) -> Completion<bool> {
        let is_last = self.state.write_error.peek().is_undefined()
            && !self.state.has_trailers.get()
            && writable_of!(&self.object)
                .is_some_and(|it| it.ending.get() && it.buffered.is_empty());
        Ok(is_last)
    }

    fn write_chunks(&self, bytes: Vec<u8>, callback: &Value) -> Completion<()> {
        let state = &self.state;
        if self.is_destroyed()? {
            return Ok(());
        }
        if !state.is_open.get() {
            let error = errors::invalid_stream().into_value();
            js::call(callback, &Value::Undefined, &[error])?;
            return Ok(());
        }
        self.refresh()?;
        if !state.are_headers_sent.get() {
            server::respond(self, &Value::Undefined, &Value::Undefined)?;
        }
        state.write_left.set(2);
        state.link_value(|it| &it.write_callback, callback.clone());
        // The stream ends with its last write if the program ends it at once.
        let own = self.clone();
        soon(move || {
            if own.is_last_write()? {
                own.shut_writable()?;
            }
            own.finish_write(None)
        });
        state.write_length.set(0.0);
        let length = self.write_bytes(bytes, Waiting::Stream(self.object.clone()))?;
        state.write_length.set(length);
        if state.is_open.get() {
            self.track_write(length)?;
        }
        Ok(())
    }
}

/// `_write(data, encoding, callback)`.
fn write(call: &Call<'_>) -> Completion {
    let (stream, data) = (Stream::this(call.this)?, call.borrowed(0));
    let (encoding, callback) = (call.borrowed(1), call.borrowed(2));
    if stream.is_pending() {
        let write = closure([call.this, data, encoding, callback], |call| {
            let [stream, data, encoding, callback] = call.values();
            let mut bytes = Vec::new();
            buffer::append(&mut bytes, data, encoding);
            Stream::this(stream)?.write_chunks(bytes, callback)?;
            Ok(Value::Undefined)
        });
        return Ok(call!(call.this, "once", js::string!("ready"), write));
    }
    let mut bytes = Vec::new();
    buffer::append(&mut bytes, data, encoding);
    stream.write_chunks(bytes, callback)?;
    Ok(Value::Undefined)
}

/// The bytes of chunks that a stream kept.
fn joined(chunks: &Value) -> Completion<Vec<u8>> {
    let mut bytes = Vec::new();
    for chunk in js::create_list_from_array_like(chunks)? {
        let (data, encoding) = (get!(&chunk, "chunk"), get!(&chunk, "encoding"));
        buffer::append(&mut bytes, &data, &encoding);
    }
    Ok(bytes)
}

/// `_writev(chunks, callback)`.
fn write_many(call: &Call<'_>) -> Completion {
    let (stream, chunks, callback) = (Stream::this(call.this)?, call.borrowed(0), call.borrowed(1));
    if stream.is_pending() {
        let write = closure([call.this, chunks, callback], |call| {
            let [stream, chunks, callback] = call.values();
            Stream::this(stream)?.write_chunks(joined(chunks)?, callback)?;
            Ok(Value::Undefined)
        });
        return Ok(call!(call.this, "once", js::string!("ready"), write));
    }
    stream.write_chunks(joined(chunks)?, callback)?;
    Ok(Value::Undefined)
}

/// `_final(callback)`.
fn finalize(call: &Call<'_>) -> Completion {
    fn finish(stream: &Value, callback: &Value) -> Completion {
        Stream::this(stream)?.shut_writable()?;
        js::call(callback, &Value::Undefined, &[])
    }
    let (stream, callback) = (call.this, call.borrowed(0));
    if Stream::this(stream)?.is_pending() {
        let finalize = closure([stream, callback], |call| {
            let [stream, callback] = call.values();
            finish(stream, callback)
        });
        return Ok(call!(stream, "once", js::string!("ready"), finalize));
    }
    finish(stream, callback)
}

/// `_read()`.
fn read(call: &Call<'_>) -> Completion {
    let stream = Stream::this(call.this)?;
    if stream.is_destroyed()? {
        stream.push_end()?;
        return Ok(Value::Undefined);
    }
    if !stream.state.did_read.replace(true)
        && let Some(readable) = readable_of!(call.this)
    {
        readable.reading_more.set(false);
    }
    if stream.is_pending() {
        let resume = classes()?.stream_listeners.resume.clone();
        call!(call.this, "once", js::string!("ready"), resume);
    } else {
        stream.resume()?;
    }
    Ok(Value::Undefined)
}

/// `sendTrailers(headers)`.
fn send_trailers(call: &Call<'_>) -> Completion {
    let (stream, headers) = (Stream::this(call.this)?, call.borrowed(0));
    if stream.is_over()? {
        return Err(errors::invalid_stream());
    }
    if !stream.state.sent_trailers.peek().is_undefined() {
        return Err(errors::trailers_sent());
    }
    if !stream.state.are_trailers_ready.get() {
        return Err(errors::trailers_not_ready());
    }
    check_optional_object(headers, "headers")?;
    let own = bare_copy_of(headers)?.into();
    stream.refresh()?;
    let headers = write_headers(&own, Purpose::Trailers)?;
    stream.state.link_value(|it| &it.sent_trailers, own);
    // The end of the body may be about to be sent.
    later(move || {
        if !stream.state.is_open.get() || stream.is_destroyed()? {
            return Ok(());
        }
        stream.state.has_trailers.set(false);
        match stream.send_last(headers)? {
            Ok(()) => stream.maybe_destroy(),
            Err(fault) => stream.destroy(errors::fault(fault)?),
        }
    });
    Ok(Value::Undefined)
}

/// `close(code, callback)`.
fn close(call: &Call<'_>) -> Completion {
    let (stream, callback) = (Stream::this(call.this)?, call.borrowed(1));
    let code = match call.borrowed(0) {
        Value::Undefined => NO_ERROR,
        code => {
            check_integer(code, "code", 0.0, UINT32)?;
            js::to_uint32(code)?
        }
    };
    if !callback.is_undefined() {
        check_function(callback, "callback")?;
    }
    if stream.state.is_closed.get() {
        return Ok(Value::Undefined);
    }
    if !callback.is_undefined() {
        call!(call.this, "once", js::string!("close"), callback.clone());
    }
    stream.close(code)?;
    Ok(Value::Undefined)
}

/// `_destroy(error, callback)`.
fn destroy(call: &Call<'_>) -> Completion {
    let (stream, callback) = (Stream::this(call.this)?, call.borrowed(1));
    let (state, mut error) = (&stream.state, call.argument(0));
    let session = stream.session()?;
    let session_code = session.as_ref().map_or(NO_ERROR, |session| {
        let code = session.state.goaway_code.get().unwrap_or(NO_ERROR);
        if code == NO_ERROR {
            session.state.destroy_code.get()
        } else {
            code
        }
    });
    let mut code = if state.is_closed.get() {
        state.code.get()
    } else {
        session_code
    };
    if !error.is_nullish() {
        code = if session_code != NO_ERROR {
            session_code
        } else if error.as_object().is_some() && js::is_text(&get!(&error, "code"), "ABORT_ERR") {
            CANCEL
        } else {
            INTERNAL_ERROR
        };
    }
    let is_open = state.is_open.get();
    if !state.is_closed.get() {
        stream.close_as(code, if is_open { How::ResetNow } else { How::Let })?;
    } else if state.is_reset_later.replace(false) {
        stream.reset(code)?;
    }
    stream.push_end()?;
    if let Some(session) = &session {
        if is_open {
            session.forget(&stream);
        } else {
            stream.leave_pending(session);
        }
        let queue = state.write_queue.take();
        session.state.write_queue.update(|own| own - queue);
    }
    if error.is_nullish() && code != NO_ERROR && code != CANCEL {
        let reason = constants::REASONS.get(code as usize);
        let reason = reason.map_or_else(|| code.to_string(), |it| (*it).to_owned());
        error = errors::stream_error(&reason).into_value();
    }
    state.link_value(|it| &it.session, Value::Undefined);
    state.is_open.set(false);
    // This may have been what a session that closes waited for.
    if let Some(session) = session {
        later(move || session.maybe_destroy());
    }
    js::call(callback, &Value::Undefined, &[error])
}

/// `state`.
fn state(call: &Call<'_>) -> Completion {
    let stream = Stream::this(call.this)?;
    if stream.is_pending() || stream.is_destroyed()? {
        return Ok(Object::new().into());
    }
    Ok(stream.numbers()?.unwrap_or_default().into())
}

/// `sentHeaders`, for which a list of headers becomes an object.
fn sent_headers(call: &Call<'_>) -> Completion {
    let state = Stream::this(call.this)?.state;
    let (own, raw) = (state.sent_headers.get(), state.raw_headers.get());
    if !own.is_undefined() || raw.is_undefined() {
        return Ok(own);
    }
    let mut all: Vec<(JsString, Vec<Value>)> = Vec::new();
    for pair in js::create_list_from_array_like(&raw)?.chunks(2) {
        let name = js::to_string(&pair[0])?;
        let value = pair.get(1).cloned().unwrap_or_default();
        match all.iter_mut().find(|(own, _)| *own == name) {
            Some((_, values)) => values.push(value),
            None => all.push((name, vec![value])),
        }
    }
    let headers = Object::create(None);
    for (name, mut values) in all {
        let value = if values.len() == 1 {
            values.remove(0)
        } else {
            js::create_array_from_list(values).into()
        };
        headers.define_value(&name, value, Attributes::ALL);
    }
    let sensitive = sensitive_of(&raw)?;
    if !sensitive.is_undefined() {
        headers.define_value(SENSITIVE.with(Clone::clone), sensitive, Attributes::ALL);
    }
    let headers = Value::from(headers);
    state.link_value(|it| &it.sent_headers, headers.clone());
    Ok(headers)
}

/// What `util.inspect` shows of a session or a stream.
pub(super) fn shown(
    call: &Call<'_>,
    name: &str,
    describe: impl FnOnce() -> Completion<Object>,
) -> Completion {
    if matches!(call.borrowed(0), Value::Number(depth) if depth.get() < 0.0) {
        return Ok(call.this.clone());
    }
    let text = js::inspect_with_options(&describe()?.into(), &Object::new().into())?;
    Ok(format!("{name} {text}").into())
}

fn show(call: &Call<'_>) -> Completion {
    let object = call.this;
    shown(call, "Http2Stream", || {
        let id = Stream::this(object)?.state.id.get();
        Ok(common::object([
            ("id", id.map_or("<pending>".into(), Value::from)),
            ("closed", get!(object, "closed")),
            ("destroyed", get!(object, "destroyed")),
            ("state", get!(object, "state")),
            ("readableState", get!(object, "_readableState")),
            ("writableState", get!(object, "_writableState")),
        ]))
    })
}

/// Getters that return something of a stream's state.
macro_rules! getters {
    ($prototype:expr, $($name:literal => |$stream:ident| $value:expr;)*) => {$(
        $prototype.define_accessor(
            $name,
            |call| {
                let $stream = Stream::this(call.this)?;
                Ok($value.into())
            },
            None,
            Attributes::CONFIGURABLE,
        );
    )*};
}

pub(super) fn make_class() -> Completion<Class> {
    let (constructor, prototype) = js::native_class("Http2Stream", 0, Some(&duplex()?), |_| {
        Err(common::illegal_constructor())
    })?;
    getters!(prototype,
        "bufferSize" => |it| it.state.write_queue.get()
            + js::to_number(&get!(&it.object, "writableLength"))?;
        "endAfterHeaders" => |it| it.state.end_after_headers.get();
        "sentTrailers" => |it| it.state.sent_trailers.get();
        "sentInfoHeaders" => |it| it.state.sent_info.get();
        "pending" => |it| it.is_pending();
        "id" => |it| it.state.id.get().map_or(Value::Undefined, Value::from);
        "session" => |it| it.state.session.get();
        "headersSent" => |it| it.state.are_headers_sent.get();
        "aborted" => |it| it.state.is_aborted.get();
        "headRequest" => |it| it.state.is_head_request.get();
        "rstCode" => |it| it.state.code.get();
        "closed" => |it| it.state.is_closed.get();
    );
    prototype.define_accessor("sentHeaders", sent_headers, None, Attributes::CONFIGURABLE);
    prototype.define_accessor("state", state, None, Attributes::CONFIGURABLE);
    prototype.define_methods(&[
        ("_write", 3, write),
        ("_writev", 2, write_many),
        ("_final", 1, finalize),
        ("_read", 0, read),
        ("sendTrailers", 1, send_trailers),
        ("close", 0, close),
        ("_destroy", 2, destroy),
    ]);
    let inspect: Symbol = js::shared_symbol("nodejs.util.inspect.custom");
    prototype.define_symbol_method(inspect, 1, show);
    prototype.define_functions(&[("setTimeout", 2, set_timeout)]);
    let priority = js::native_method("priority", 0, |call| {
        if Stream::this(call.this)?.is_destroyed()? {
            return Err(errors::invalid_stream());
        }
        Ok(Value::Undefined)
    });
    let message = "http2Stream.priority is longer supported after priority signalling was deprecated in RFC 9113";
    let priority = deprecate(&priority, &message.into(), &"DEP0194".into())?;
    prototype.define_value("priority", priority, Attributes::ALL);
    Ok(Class {
        constructor,
        prototype,
    })
}

/// Checks the options for the order of streams, which has no effect any more.
pub(crate) fn check_priority(options: &Value) -> Completion<()> {
    let parent = &get!(options, "parent");
    match parent {
        Value::Undefined => {}
        Value::Number(number) if number.get() >= 0.0 => {}
        Value::Number(_) => return Err(out_of_range("options.parent", ">= 0", parent)),
        _ => return Err(invalid_type("options.parent", "of type number", parent)),
    }
    for (name, value) in [
        ("options.exclusive", get!(options, "exclusive")),
        ("options.silent", get!(options, "silent")),
    ] {
        if !value.is_undefined() {
            check_boolean(&value, name)?;
        }
    }
    Ok(())
}
