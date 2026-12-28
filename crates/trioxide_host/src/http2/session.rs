//! `Http2Session`: one side of a connection, and what both sides do with what happens on it.

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, JsString, Object, Symbol, Value,
};

use super::{
    classes,
    connection::{cancel_ping, window_size},
    errors::{self, check_optional_object},
    headers::{list_of, object_of},
    protocol::{
        frame::{Category, END_STREAM},
        hpack::Header,
    },
    server,
    settings::{self, check_settings, pairs_of},
    state::{Session, SessionState, Stream, copy_of, later, soon},
    stream::{CANCEL, INTERNAL_ERROR, NO_ERROR, REFUSED_STREAM, shown},
    timeout::set_timeout,
};
use crate::{
    access::{call, get, is},
    common::{self, is_function, is_object},
    errors::{check_function, check_integer, check_number, invalid_type, out_of_range},
    events,
    functions::closure,
    streams::{Class, emit, readable_of, writable_of},
    util::types::is_view,
};

const UINT32: f64 = 4_294_967_295.0;
const MISDIRECTED_REQUEST: i32 = 421;

thread_local! {
    /// The key under which a socket has its session.
    static OWNER: Symbol = Symbol::new(Some("kSession".into()));
}

fn session_of(socket: &Value) -> Completion<Option<Session>> {
    Session::of(&js::get_v_at(
        socket,
        js::site!(symbol OWNER.with(Clone::clone)),
    )?)
}

fn own_socket(socket: &Value, session: Value) {
    if let Value::Object(socket) = socket {
        socket.define_value(OWNER.with(Clone::clone), session, Attributes::HIDDEN);
    }
}

/// What sockets tell their sessions, by functions that all of them share.
pub(super) struct Listeners {
    error: Value,
    close: Value,
    ignore: Value,
}

impl Listeners {
    pub(super) fn new() -> Self {
        Self {
            error: js::native_method("", 1, on_socket_error),
            close: js::native_method("", 0, on_socket_close),
            ignore: js::native_method("", 0, |_| Ok(Value::Undefined)),
        }
    }
}

// What happens on a connection
impl Session {
    /// Whether a session is still there to know of something.
    fn is_alive(&self) -> bool {
        if self.state.is_destroyed.get() {
            return false;
        }
        self.refresh();
        true
    }

    /// Makes the object of a stream that the other side opened.
    fn accept(&self, id: u32, headers: &Value, is_end: bool) -> Completion<Stream> {
        #[cfg(feature = "http2_client")]
        if !self.state.is_server.get() {
            return crate::http2_client::accept(self, id, is_end);
        }
        server::accept(self, id, headers, is_end)
    }

    pub(super) fn on_headers(
        &self,
        id: u32,
        category: Category,
        flags: u8,
        headers: &[Header],
    ) -> Completion<()> {
        if !self.is_alive() {
            return Ok(());
        }
        let is_end = flags & END_STREAM != 0;
        let (object, list) = (object_of(headers)?, list_of(headers));
        let flags = u32::from(flags).into();
        if let Some(stream) = self.stream(id)? {
            let status = get!(&object, ":status");
            let status = matches!(status, Value::Number(_)).then(|| js::to_int32(&status));
            let status = status.transpose()?;
            if status == Some(MISDIRECTED_REQUEST) {
                let origin = stream.state.origin.get();
                self.with_origins(|origins| {
                    origins
                        .retain(|own| !js::is_strictly_equal(&Value::from(own.clone()), &origin));
                })?;
            }
            let name = event_of(category, status, is_end);
            let arguments = [&stream.object, &Value::from(name), &object, &flags, &list];
            let emit = closure(arguments, |call| {
                let [stream, name, headers, flags, list] = call.values().clone();
                js::next_tick(move || Ok(call!(&stream, "emit", name, headers, flags, list)));
                Ok(Value::Undefined)
            });
            let scope = stream.state.scope.get();
            if scope.is_undefined() {
                js::call(&emit, &Value::Undefined, &[])?;
            } else {
                js::call(&scope, &Value::Undefined, &[emit])?;
            }
            if is_end {
                stream.push_end()?;
            }
            return Ok(());
        }
        if self.state.is_closed.get() {
            self.refuse(id, REFUSED_STREAM);
            return Ok(());
        }
        let stream = self.accept(id, &object, is_end)?;
        stream.state.end_after_headers.set(is_end);
        let (own, object_of_stream) = (self.clone(), stream.object.clone());
        soon(move || {
            let socket = own.state.socket.get();
            if !socket.is_undefined() && is!(&socket, "destroyed") {
                // Nobody could answer any more.
                let ignore = classes()?.session_listeners.ignore.clone();
                call!(&object_of_stream, "on", js::string!("error"), ignore);
                call!(&object_of_stream, "destroy");
            } else {
                emit!(&own.object, "stream", object_of_stream, object, flags, list)?;
            }
            Ok(())
        });
        if is_end {
            stream.push_end()?;
        }
        Ok(())
    }

    pub(super) fn on_settings(&self) -> Completion<()> {
        if !self.is_alive() {
            return Ok(());
        }
        self.state
            .link_value(|it| &it.remote_settings, Value::Undefined);
        let name = js::string!("remoteSettings");
        let count = call!(&self.object, "listenerCount", name);
        if js::to_number(&count)? > 0.0 {
            let settings = get!(&self.object, "remoteSettings");
            emit!(&self.object, "remoteSettings", settings)?;
        }
        Ok(())
    }

    /// The other side knows the settings of this one now.
    pub(super) fn on_acknowledged(&self, callback: &Value, duration: f64) -> Completion<()> {
        let state = &self.state;
        state.pending_acks.update(|count| count.saturating_sub(1));
        state.link_value(|it| &it.local_settings, Value::Undefined);
        let settings = get!(&self.object, "localSettings");
        if js::to_boolean(callback) {
            let arguments = [Value::Null, settings.clone(), duration.into()];
            js::call(callback, &Value::Undefined, &arguments)?;
        }
        emit!(&self.object, "localSettings", settings)?;
        Ok(())
    }

    pub(super) fn on_ping(&self, payload: &Value) -> Completion<()> {
        if self.is_alive() {
            events::emit_at(
                &self.object,
                js::site!("ping"),
                "ping",
                std::slice::from_ref(payload),
            )?;
        }
        Ok(())
    }

    pub(super) fn on_frame_error(&self, id: u32, kind: u8, code: i32) -> Completion<()> {
        if self.state.is_destroyed.get() {
            return Ok(());
        }
        let stream = self.stream(id)?;
        let emitter = if let Some(stream) = &stream {
            stream.refresh()?;
            &stream.object
        } else {
            self.refresh();
            &self.object
        };
        let kind = u32::from(kind).into();
        emit!(emitter, "frameError", kind, code.into(), id.into())?;
        let own = self.object.clone();
        later(move || {
            if let Some(stream) = stream {
                call!(&stream.object, "close", code);
            }
            call!(&own, "close");
            Ok(())
        });
        Ok(())
    }

    pub(super) fn on_goaway(&self, code: u32, last: u32, data: Value) -> Completion<()> {
        let state = &self.state;
        if state.is_destroyed.get() {
            return Ok(());
        }
        state.goaway_code.set(Some(code));
        state.goaway_last.set(Some(last));
        emit!(&self.object, "goaway", code.into(), last.into(), data)?;
        if code == NO_ERROR {
            call!(&self.object, "close");
            return Ok(());
        }
        let error = errors::session_error(&code.to_string()).into_value();
        self.destroy(error, Some(NO_ERROR))
    }

    pub(super) fn on_alternative(&self, arguments: [Value; 3]) -> Completion<()> {
        if self.is_alive() {
            let [value, origin, id] = arguments;
            emit!(&self.object, "altsvc", value, origin, id)?;
        }
        Ok(())
    }

    pub(super) fn on_origins(&self, origins: &[JsString]) -> Completion<()> {
        if !self.is_alive() || self.state.encrypted.get() != Some(true) {
            return Ok(());
        }
        let most = self.state.most_origins.get();
        let is_too_many = self.with_origins(|known| {
            for origin in origins {
                #[expect(clippy::cast_precision_loss, reason = "there are few")]
                if known.len() as f64 >= most {
                    return true;
                }
                if !known.contains(origin) {
                    known.push(origin.clone());
                }
            }
            false
        })?;
        if is_too_many {
            let error = errors::too_many_origins(&js::to_string(&most.into())?.to_string());
            return self.destroy(error.into_value(), None);
        }
        let origins = origins.iter().cloned().map(Value::from);
        let origins = js::create_array_from_list(origins).into();
        emit!(&self.object, "origin", origins)?;
        Ok(())
    }

    /// Reads or changes the origins that the other side may answer for.
    fn with_origins<R>(&self, action: impl FnOnce(&mut Vec<JsString>) -> R) -> Completion<R> {
        if self.state.origins.borrow().is_none() {
            let socket = &self.state.socket.get();
            let mut host = get!(socket, "servername");
            if host.is_null() || js::is_strictly_equal(&host, false) {
                host = get!(socket, "remoteAddress");
                if js::is_text(&get!(socket, "remoteFamily"), "IPv6") {
                    host = format!("[{}]", js::to_string(&host)?).into();
                }
            }
            let mut address = format!("https://{}", js::to_string(&host)?);
            let port = get!(socket, "remotePort");
            if !port.is_nullish() {
                address = format!("{address}:{}", js::to_string(&port)?);
            }
            let origin = crate::url::origin_of(&address.into())?;
            *self.state.origins.borrow_mut() = Some(vec![origin]);
        }
        let mut origins = self.state.origins.borrow_mut();
        Ok(action(origins.get_or_insert_default()))
    }
}

fn event_of(category: Category, status: Option<i32>, is_end: bool) -> &'static str {
    let is_information = matches!(status, Some(100..200));
    match category {
        Category::Response if !is_end && is_information => "headers",
        Category::Response => "response",
        Category::PushResponse => "push",
        _ if status.is_some_and(|status| status >= 200) => "response",
        _ if is_end => "trailers",
        _ => "headers",
    }
}

// The connection

fn on_socket_error(call: &Call<'_>) -> Completion {
    let (Some(session), error) = (session_of(call.this)?, call.borrowed(0)) else {
        return Ok(Value::Undefined);
    };
    // The other side may go away without waiting for this one.
    let is_gone = js::is_text(&get!(error, "code"), "ECONNRESET")
        && session.state.goaway_code.get().is_some();
    if is_gone {
        session.destroy_as(NO_ERROR)?;
    } else {
        session.destroy(error.clone(), None)?;
    }
    Ok(Value::Undefined)
}

fn on_socket_close(call: &Call<'_>) -> Completion {
    let Some(session) = session_of(call.this)? else {
        return Ok(Value::Undefined);
    };
    let state = &session.state;
    let error = if state.is_ready.get() {
        Value::Null
    } else {
        let message = "Socket is closed";
        js::coded_error(ErrorKind::Error, "ERR_SOCKET_CLOSED", message).into_value()
    };
    let close_all = |streams: Vec<Value>| {
        for stream in streams {
            call!(&stream, "close", CANCEL);
        }
        Ok(())
    };
    let pending = state.pending.borrow().clone();
    close_all(pending)?;
    // Streams that have everything stay readable if the session was only waiting for them.
    let is_over = state.is_ready.get()
        && state.is_closed.get()
        && state.is_open.get()
        && !session.has_pending();
    let mut detached = Vec::new();
    if is_over {
        let streams = state.streams.borrow().clone();
        for (id, stream) in streams {
            if is_done(&stream)? {
                state.streams.borrow_mut().remove(&id);
                detached.push((id, stream));
            }
        }
    }
    let streams = state.streams.borrow().values().cloned().collect();
    close_all(streams)?;
    call!(&session.object, "close");
    session.close_with(NO_ERROR, error)?;
    for (_, stream) in detached {
        if let Some(stream) = Stream::of(&stream)? {
            session.forget(&stream);
        }
    }
    Ok(Value::Undefined)
}

/// Whether a stream has everything, and sent everything.
fn is_done(stream: &Value) -> Completion<bool> {
    let is_closed = Stream::this(stream)?.state.is_closed.get();
    Ok(is_closed
        && readable_of!(stream).is_some_and(|it| it.ended.get())
        && writable_of!(stream).is_some_and(|it| it.length.get() == 0.0))
}

impl Session {
    /// Starts the protocol, once there is a connection.
    fn start(&self) -> Completion<()> {
        let (state, own) = (&self.state, self.clone());
        let socket = state.socket.get();
        let given = socket.clone();
        let tell = move || {
            emit!(&own.object, "connect", own.object.clone(), given)?;
            Ok(())
        };
        if state.is_destroyed.get() {
            soon(tell);
            return Ok(());
        }
        state.is_ready.set(true);
        self.open()?;
        let encrypted = is!(&socket, "encrypted");
        state.encrypted.set(Some(encrypted));
        let protocol = if encrypted {
            get!(&socket, "alpnProtocol")
        } else {
            js::string!("h2c")
        };
        state.link_value(|it| &it.alpn, protocol);
        let options = &state.options.get();
        let mut settings = get!(options, "settings");
        if !is_object(&settings) && !settings.is_null() {
            settings = Object::new().into();
        }
        call!(&self.object, "settings", settings);
        let origins = get!(options, "origins");
        if state.is_server.get() && js::is_array(&origins)? {
            let origins = js::create_list_from_array_like(&origins)?;
            js::Method::member(&self.object, js::site!("origin"))?
                .call(&origins, "session.origin")?;
        }
        soon(tell);
        Ok(())
    }

    /// Lets go of the socket, whose end is that of the session.
    pub(super) fn finish_close(&self) -> Completion<()> {
        let state = &self.state;
        let (socket, error) = (state.socket.get(), state.close_error.get());
        state.link_value(|it| &it.shown_socket, Value::Undefined);
        state.link_value(|it| &it.socket, Value::Undefined);
        state.is_open.set(false);
        own_socket(&socket, Value::Undefined);
        if is!(&socket, "destroyed") {
            let own = self.object.clone();
            soon(move || emit_close(&own, &error));
            return Ok(());
        }
        let on_close = closure([&self.object, &error], |call| {
            let [session, error] = call.values();
            emit_close(session, error)?;
            Ok(Value::Undefined)
        });
        call!(&socket, "on", js::string!("close"), on_close);
        // Finds out when the other side closes the connection.
        if state.is_closed.get() {
            call!(&socket, "resume");
        }
        let on_end = closure([&self.object, &socket, &error], |call| {
            let [session, socket, error] = call.values().clone();
            if !Session::this(&session)?.state.is_closed.get() {
                later(move || {
                    call!(&socket, "destroy", error);
                    Ok(())
                });
            }
            Ok(Value::Undefined)
        });
        call!(&socket, "end", on_end);
        Ok(())
    }

    fn close_with(&self, code: u32, error: Value) -> Completion<()> {
        let state = &self.state;
        call!(&self.object, "setTimeout", 0);
        state.is_destroyed.set(true);
        state.destroy_code.set(code);
        call!(&self.object, "removeAllListeners", js::string!("timeout"));
        let pending = state.pending.borrow().clone();
        let streams: Vec<_> = state.streams.borrow().values().cloned().collect();
        if !pending.is_empty() || !streams.is_empty() {
            let cancelled = errors::stream_cancelled(&error)?;
            for stream in pending {
                call!(&stream, "destroy", cancelled.clone());
            }
            for stream in streams {
                call!(&stream, "destroy", error.clone());
            }
        }
        state.link_value(|it| &it.close_error, error);
        if state.is_open.get() {
            let is_socket_closed = is!(&state.socket.get(), "destroyed");
            return self.end(code, is_socket_closed);
        }
        self.finish_close()
    }

    /// Ends the session with an error, or without if that is `null` or `undefined`.
    pub(crate) fn destroy(&self, error: Value, code: Option<u32>) -> Completion<()> {
        if self.state.is_destroyed.get() {
            return Ok(());
        }
        let otherwise = if error.is_nullish() {
            NO_ERROR
        } else {
            INTERNAL_ERROR
        };
        self.close_with(code.unwrap_or(otherwise), error)
    }

    /// The same with only a code.
    fn destroy_as(&self, code: u32) -> Completion<()> {
        let error = if code == NO_ERROR {
            Value::Undefined
        } else {
            errors::session_error(&code.to_string()).into_value()
        };
        self.destroy(error, Some(code))
    }

    /// Destroys a session that is closed and has nothing left to do.
    pub(super) fn maybe_destroy(&self) -> Completion<()> {
        let state = &self.state;
        let is_busy = !state.pending.borrow().is_empty()
            || !state.streams.borrow().is_empty()
            || state.is_open.get() && self.has_pending();
        if !state.is_closed.get() || is_busy {
            return Ok(());
        }
        self.destroy(Value::Undefined, None)
    }

    /// Does something once there is a connection.
    fn once_connected(&self, action: fn(&Call<'_>) -> Completion, value: &Value) -> Completion<()> {
        let action = closure([&self.object, value], action);
        if self.state.is_ready.get() {
            js::call(&action, &Value::Undefined, &[])?;
        } else {
            call!(&self.object, "once", js::string!("connect"), action);
        }
        Ok(())
    }

    /// Makes the object of a class one side of the connection of a socket.
    pub(crate) fn new(
        class: &Class,
        is_server: bool,
        options: Value,
        socket: &Value,
    ) -> Completion<Self> {
        let object = Value::from(Object::create(Some(class.prototype.clone())));
        events::start(&object, &Value::Undefined)?;
        if session_of(socket)?.is_some() {
            return Err(errors::socket_bound());
        }
        own_socket(socket, object.clone());
        let listeners = &classes()?.session_listeners;
        call!(socket, "on", js::string!("error"), listeners.error.clone());
        call!(socket, "on", js::string!("close"), listeners.close.clone());
        let state = SessionState::default().put_into(&object);
        state.is_server.set(is_server);
        state.link_value(|it| &it.socket, socket.clone());
        state.link_value(|it| &it.shown_socket, Value::Null);
        state.link_value(|it| &it.options, options);
        if is_function(&get!(socket, "setNoDelay")) {
            call!(socket, "setNoDelay");
        }
        if is_function(&get!(socket, "disableRenegotiation")) {
            call!(socket, "disableRenegotiation");
        }
        let session = Self { object, state };
        if is!(socket, "connecting") || is!(socket, "secureConnecting") {
            let start = closure([&session.object, socket], |call| {
                let [session, socket] = call.values();
                if let Err(error) = Session::this(session)?.start() {
                    call!(socket, "destroy", error.into_value());
                }
                Ok(Value::Undefined)
            });
            let name = if is!(socket, "encrypted") {
                js::string!("secureConnect")
            } else {
                js::string!("connect")
            };
            call!(socket, "once", name, start);
        } else {
            session.start()?;
        }
        // The socket may have read something already.
        let (own, socket) = (session.clone(), socket.clone());
        soon(move || {
            if !js::to_boolean(&get!(&socket, "readableLength")) {
                return Ok(());
            }
            loop {
                let bytes = call!(&socket, "read");
                if bytes.is_null() {
                    return Ok(());
                }
                if own.state.is_open.get() {
                    own.receive(bytes)?;
                }
            }
        });
        Ok(session)
    }
}

fn emit_close(session: &Value, error: &Value) -> Completion<()> {
    if js::to_boolean(error) {
        emit!(session, "error", error.clone())?;
    }
    emit!(session, "close")?;
    Ok(())
}

// What programs see of the socket

fn is_forbidden(name: &Value) -> bool {
    let names = [
        "destroy",
        "emit",
        "end",
        "pause",
        "read",
        "resume",
        "write",
        "setEncoding",
        "setKeepAlive",
        "setNoDelay",
    ];
    matches!(name, Value::String(name) if name.as_ascii().is_some_and(|it| names.contains(&it)))
}

/// Whether the session does this itself.
fn is_own(name: &Value) -> bool {
    matches!(name, Value::String(name)
        if matches!(name.as_ascii(), Some("setTimeout" | "ref" | "unref")))
}

/// A property, which is bound to its object if it's a function.
pub(super) fn bound(object: &Value, name: &Value) -> Completion {
    let value = js::get_element(object, name)?;
    if !is_function(&value) {
        return Ok(value);
    }
    Ok(call!(&value, "bind", object.clone()))
}

fn socket_of(session: &Value) -> Completion {
    let socket = Session::this(session)?.state.socket.get();
    if socket.is_undefined() {
        return Err(errors::socket_unbound());
    }
    Ok(socket)
}

/// What programs may do with the socket of a session.
pub(super) fn socket_traps() -> Value {
    let traps = Object::new();
    traps.define_functions(&[
        ("get", 2, |call| {
            let (session, name) = (call.borrowed(0), call.borrowed(1));
            if is_own(name) {
                return bound(session, name);
            }
            if is_forbidden(name) {
                return Err(errors::socket_manipulation());
            }
            bound(&socket_of(session)?, name)
        }),
        ("getPrototypeOf", 1, |call| {
            prototype_of(&socket_of(call.borrowed(0))?)
        }),
        ("set", 3, |call| {
            let (session, name) = (call.borrowed(0), call.borrowed(1));
            if is_own(name) {
                js::put_element(session, name, call.argument(2))?;
            } else if is_forbidden(name) {
                return Err(errors::socket_manipulation());
            } else {
                js::put_element(&socket_of(session)?, name, call.argument(2))?;
            }
            Ok(true.into())
        }),
    ]);
    traps.into()
}

pub(super) fn prototype_of(object: &Value) -> Completion {
    let prototype = match object {
        Value::Object(object) => object.get_prototype_of()?,
        _ => None,
    };
    Ok(prototype.map_or(Value::Null, Value::from))
}

pub(super) fn proxy_of(target: &Value, traps: &Value) -> Completion {
    let class = js::host_global_at(js::site!("Proxy"))?;
    js::evaluate_new(&class, &[target.clone(), traps.clone()], "Proxy")
}

fn shown_socket(call: &Call<'_>) -> Completion {
    let state = Session::this(call.this)?.state;
    if state.shown_socket.peek().is_null() {
        let proxy = proxy_of(call.this, &classes()?.socket_traps)?;
        state.link_value(|it| &it.shown_socket, proxy);
    }
    Ok(state.shown_socket.get())
}

// The methods

/// The session of a method, unless it's destroyed.
fn usable(call: &Call<'_>) -> Completion<Session> {
    let session = Session::this(call.this)?;
    if session.state.is_destroyed.get() {
        return Err(errors::invalid_session());
    }
    Ok(session)
}

/// The bytes of a view.
fn check_bytes(value: &Value, name: &str) -> Completion<Vec<u8>> {
    let view = js::with_bytes(value, <[u8]>::to_vec);
    view.filter(|_| is_view(value)).ok_or_else(|| {
        let expected = "an instance of Buffer, TypedArray, or DataView";
        invalid_type(name, expected, value)
    })
}

fn set_next_id(call: &Call<'_>) -> Completion {
    let (session, id) = (usable(call)?, call.borrowed(0));
    let number = check_number(id, "id", f64::NEG_INFINITY, f64::INFINITY)?;
    if number <= 0.0 || number > UINT32 {
        let range = format!("> 0 and <= {UINT32}");
        return Err(out_of_range("id", &range, id));
    }
    let id = js::to_uint32(id)?;
    session.protocol(|protocol| {
        if id >= protocol.next_id && id % 2 == protocol.next_id % 2 && id < 1 << 31 {
            protocol.next_id = id;
        }
    });
    Ok(Value::Undefined)
}

fn set_window(call: &Call<'_>) -> Completion {
    let (session, size) = (usable(call)?, call.borrowed(0));
    check_integer(size, "windowSize", 0.0, f64::from(i32::MAX))?;
    let size = js::to_uint32(size)?;
    session.with(|protocol| protocol.resize_window(size));
    Ok(Value::Undefined)
}

/// `ping(payload, callback)`.
fn ping(call: &Call<'_>) -> Completion {
    let session = usable(call)?;
    let (payload, callback) = if is_function(call.borrowed(0)) {
        (&Value::Undefined, call.borrowed(0))
    } else {
        (call.borrowed(0), call.borrowed(1))
    };
    let payload = if js::to_boolean(payload) {
        let bytes = check_bytes(payload, "payload")?;
        let bytes: Result<[u8; 8], _> = bytes.try_into();
        Some(bytes.map_err(|_| errors::ping_length())?)
    } else {
        None
    };
    check_function(callback, "callback")?;
    if !session.state.is_ready.get() || session.state.is_closed.get() {
        let callback = callback.clone();
        soon(move || cancel_ping(&callback));
        return Ok(Value::Undefined);
    }
    Ok(session.ask_ping(payload, callback)?.into())
}

/// `settings(settings, callback)`.
fn send_settings(call: &Call<'_>) -> Completion {
    let (session, given, callback) = (usable(call)?, call.borrowed(0), call.borrowed(1));
    check_optional_object(given, "settings")?;
    check_settings(given)?;
    if js::to_boolean(callback) {
        check_function(callback, "callback")?;
    }
    session.state.pending_acks.update(|count| count + 1);
    let own = copy_of(given)?;
    let asked = common::object([("settings", own.into()), ("callback", callback.clone())]);
    session.once_connected(
        |call| {
            let [session, asked] = call.values();
            let session = Session::this(session)?;
            if !session.is_alive() {
                return Ok(Value::Undefined);
            }
            let pairs = pairs_of(&get!(asked, "settings"))?;
            if !session.ask_settings(pairs, get!(asked, "callback")) {
                session.destroy(errors::too_many_settings().into_value(), None)?;
            }
            Ok(Value::Undefined)
        },
        &asked.into(),
    )?;
    Ok(Value::Undefined)
}

/// `goaway(code, last, data)`. A `last` of 0 stands for the last stream there was.
fn goaway(call: &Call<'_>) -> Completion {
    let session = usable(call)?;
    let data = call.borrowed(2);
    if !data.is_undefined() {
        check_bytes(data, "opaqueData")?;
    }
    let mut numbers = [Value::from(0), Value::from(0)];
    for (index, name) in ["code", "lastStreamID"].into_iter().enumerate() {
        let given = call.borrowed(index);
        if !given.is_undefined() {
            check_number(given, name, f64::NEG_INFINITY, f64::INFINITY)?;
            numbers[index] = given.clone();
        }
    }
    let [code, last] = numbers;
    let given = js::create_array_from_list([code, last, data.clone()]);
    session.once_connected(
        |call| {
            let [session, given] = call.values();
            let session = Session::this(session)?;
            if !session.is_alive() {
                return Ok(Value::Undefined);
            }
            let code = js::to_uint32(&js::get_element_at(given, 0)?)?;
            let last = js::to_uint32(&js::get_element_at(given, 1)?)?;
            let data = js::with_bytes(&js::get_element_at(given, 2)?, <[u8]>::to_vec);
            session.with(|protocol| {
                let last = if last == 0 {
                    protocol.last_processed
                } else {
                    last
                };
                protocol.go_away(last, code, data.unwrap_or_default(), false);
            });
            Ok(Value::Undefined)
        },
        &given.into(),
    )?;
    Ok(Value::Undefined)
}

/// `destroy(error, code)`, where the error can be a code.
fn destroy(call: &Call<'_>) -> Completion {
    let (session, reason) = (Session::this(call.this)?, call.borrowed(0));
    if let Value::Number(_) | Value::Undefined = reason {
        session.destroy_as(js::to_uint32(reason)?)?;
        return Ok(Value::Undefined);
    }
    let code = match call.borrowed(1) {
        Value::Undefined => None,
        code => Some(js::to_uint32(code)?),
    };
    session.destroy(reason.clone(), code)?;
    Ok(Value::Undefined)
}

/// `close(callback)`: lets the streams that are there finish.
fn close(call: &Call<'_>) -> Completion {
    let (session, callback) = (Session::this(call.this)?, call.borrowed(0));
    let state = &session.state;
    if state.is_destroyed.get() || state.is_closed.replace(true) {
        return Ok(Value::Undefined);
    }
    if is_function(callback) {
        call!(call.this, "once", js::string!("close"), callback.clone());
    }
    call!(call.this, "goaway");
    state.is_closing.set(state.is_open.get());
    session.maybe_destroy()?;
    Ok(Value::Undefined)
}

/// What happens when a listener returns a promise that is rejected.
fn on_rejection(call: &Call<'_>) -> Completion {
    let (error, event) = (call.borrowed(0), call.borrowed(1));
    if js::is_text(event, "stream") {
        return Ok(call!(call.borrowed(2), "destroy", error.clone()));
    }
    Ok(call!(call.this, "destroy", error.clone()))
}

/// Calls a method of the socket, if it has it.
fn on_socket(call: &Call<'_>, name: &str) -> Completion {
    let socket = &Session::this(call.this)?.state.socket.get();
    if !socket.is_nullish() {
        let method = common::get(socket, name)?;
        if !method.is_nullish() {
            js::call(&method, socket, &[])?;
        }
    }
    Ok(Value::Undefined)
}

/// `state`.
fn numbers(call: &Call<'_>) -> Completion {
    let session = Session::this(call.this)?;
    let state = &session.state;
    let count = |length: usize| Value::from(length);
    let numbers = session.protocol(|protocol| {
        let (deflate, inflate) = protocol.table_sizes();
        Some([
            window_size(protocol.flow.local),
            window_size(protocol.flow.received),
            protocol.next_id.into(),
            window_size(protocol.flow.local),
            protocol.last_processed.into(),
            window_size(protocol.flow.send),
            count(protocol.queue_length()),
            count(deflate),
            count(inflate),
        ])
    });
    let is_there = state.is_ready.get() && !state.is_destroyed.get();
    let Some(numbers) = numbers.filter(|_| is_there) else {
        return Ok(Object::new().into());
    };
    let literal = js::literal![
        js::key!("effectiveLocalWindowSize"),
        js::key!("effectiveRecvDataLength"),
        js::key!("nextStreamID"),
        js::key!("localWindowSize"),
        js::key!("lastProcStreamID"),
        js::key!("remoteWindowSize"),
        js::key!("outboundQueueSize"),
        js::key!("deflateDynamicTableSize"),
        js::key!("inflateDynamicTableSize")
    ];
    Ok(js::object_literal(literal, numbers).into())
}

/// `localSettings` or `remoteSettings`.
fn settings_of(call: &Call<'_>, is_local: bool) -> Completion {
    let session = Session::this(call.this)?;
    let state = &session.state;
    let known = if is_local {
        state.local_settings.get()
    } else {
        state.remote_settings.get()
    };
    if !known.is_undefined() {
        return Ok(known);
    }
    let settings = session.protocol(|protocol| {
        Some(if is_local {
            protocol.local.clone()
        } else {
            protocol.remote.clone()
        })
    });
    let is_there = state.is_ready.get() && !state.is_destroyed.get();
    let Some(settings) = settings.filter(|_| is_there) else {
        return Ok(Object::new().into());
    };
    let object = if is_local {
        settings::object_of(&settings, None)?
    } else {
        let mut custom = get!(&state.options.get(), "remoteCustomSettings");
        if custom.is_undefined() {
            custom = js::create_array_from_list([]).into();
        }
        settings::object_of(&settings, Some(&custom))?
    };
    if is_local {
        state.link_value(|it| &it.local_settings, object.clone());
    } else {
        state.link_value(|it| &it.remote_settings, object.clone());
    }
    Ok(object)
}

fn show(call: &Call<'_>) -> Completion {
    let object = call.this;
    shown(call, "Http2Session", || {
        Ok(common::object([
            ("type", get!(object, "type")),
            ("closed", get!(object, "closed")),
            ("destroyed", get!(object, "destroyed")),
            ("state", get!(object, "state")),
            ("localSettings", get!(object, "localSettings")),
            ("remoteSettings", get!(object, "remoteSettings")),
        ]))
    })
}

/// Getters that return something of a session.
macro_rules! getters {
    ($prototype:expr, $($name:literal => |$session:ident| $value:expr;)*) => {$(
        $prototype.define_accessor(
            $name,
            |call| {
                let $session = Session::this(call.this)?;
                Ok($value.into())
            },
            None,
            Attributes::CONFIGURABLE,
        );
    )*};
}

pub(super) fn make_class() -> Completion<Class> {
    let parent = events::class()?;
    let (constructor, prototype) = js::native_class("Http2Session", 3, Some(&parent), |_| {
        Err(common::illegal_constructor())
    })?;
    getters!(prototype,
        "encrypted" => |it| it.state.encrypted.get().map_or(Value::Undefined, Value::from);
        "alpnProtocol" => |it| it.state.alpn.get();
        "connecting" => |it| !it.state.is_ready.get();
        "closed" => |it| it.state.is_closed.get();
        "destroyed" => |it| it.state.is_destroyed.get();
        "type" => |it| i32::from(!it.state.is_server.get());
        "goawayCode" => |it| it.state.goaway_code.get().unwrap_or(NO_ERROR);
        "goawayLastStreamID" => |it| it.state.goaway_last.get().unwrap_or(0);
        "pendingSettingsAck" => |it| it.state.pending_acks.get() > 0;
    );
    let more: [(&str, js::Code); 5] = [
        ("originSet", |call| {
            let session = Session::this(call.this)?;
            let state = &session.state;
            if state.encrypted.get() != Some(true) || state.is_destroyed.get() {
                return Ok(Value::Undefined);
            }
            let origins = session.with_origins(|origins| origins.clone())?;
            Ok(js::create_array_from_list(origins.iter().cloned().map(Value::from)).into())
        }),
        ("socket", shown_socket),
        ("state", numbers),
        ("localSettings", |call| settings_of(call, true)),
        ("remoteSettings", |call| settings_of(call, false)),
    ];
    for (name, get) in more {
        prototype.define_accessor(name, get, None, Attributes::CONFIGURABLE);
    }
    prototype.define_methods(&[
        ("setNextStreamID", 1, set_next_id),
        ("setLocalWindowSize", 1, set_window),
        ("ping", 0, ping),
        ("settings", 2, send_settings),
        ("goaway", 0, goaway),
        ("destroy", 0, destroy),
        ("close", 1, close),
        ("ref", 0, |call| on_socket(call, "ref")),
        ("unref", 0, |call| on_socket(call, "unref")),
    ]);
    let inspect: Symbol = js::shared_symbol("nodejs.util.inspect.custom");
    prototype.define_symbol_method(inspect, 1, show);
    prototype.define_symbol_method(js::shared_symbol("nodejs.rejection"), 2, on_rejection);
    prototype.define_functions(&[("setTimeout", 2, set_timeout)]);
    Ok(Class {
        constructor,
        prototype,
    })
}
