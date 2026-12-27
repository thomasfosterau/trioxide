//! `tls.TLSSocket`: a socket whose data goes through a filter that encrypts and decrypts it. What
//! it encrypts goes to a connection of its own, or to another stream.

use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Rc,
};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, Face, Header, Instance, Object, Value,
    ValueLink,
};

use super::{
    Exchanged, Failure, Goal, Session,
    connect::{self, session_of},
    listener,
    options::{self, Context, SUITES, context_of, held, is_view, unsupported},
    plain_error,
    server::{Acceptance, Greeting, Wish},
    thrown,
};
use crate::{
    access::{call, get, is, put},
    buffer,
    errors::{check_function, check_string, invalid_type},
    functions::{closure, is_function},
    hidden::state,
    net::{self, socket as plain_socket},
    streams::{Class, constructed_by, emit},
};

/// What nobody's protocol is, so that a client which asks for any is turned away.
const NO_PROTOCOL: &str = "\0";

/// The classes, and the listeners that all sockets share.
pub(super) struct Classes {
    pub(super) context: Class,
    pub(super) socket: Class,
    pub(super) server: Class,
    receive: Value,
    start: Value,
    send_waiting: Value,
    pub(super) listeners: listener::Listeners,
    pub(super) client: connect::Listeners,
}

pub(super) fn classes() -> Completion<Rc<Classes>> {
    thread_local!(static CLASSES: OnceCell<Rc<Classes>> = const { OnceCell::new() });
    if let Some(classes) = CLASSES.with(|own| own.get().cloned()) {
        return Ok(classes);
    }
    let made = Rc::new(Classes {
        context: options::make_class()?,
        socket: make_class()?,
        server: listener::make_class()?,
        receive: js::native_method("onRead", 1, |call| {
            receive(call.this, call.borrowed(0))?;
            Ok(Value::Undefined)
        }),
        start: js::native_method("", 0, |call| {
            receive(call.this, &Value::Undefined)?;
            Ok(Value::Undefined)
        }),
        send_waiting: js::native_method("", 0, send_waiting),
        listeners: listener::Listeners::new(),
        client: connect::Listeners::new(),
    });
    Ok(CLASSES.with(|own| own.get_or_init(|| made).clone()))
}

/// What waits for a client to say what it asks for.
pub(super) struct Hello {
    greeting: Greeting,
    acceptance: Rc<Acceptance>,
    /// What it sent so far.
    chunks: Vec<Value>,
    /// Once a callback of the program chooses the certificates and the protocol.
    wish: Option<Wish>,
}

/// What a socket keeps besides what those of `net` do.
#[derive(Default)]
pub(super) struct SecureState {
    header: Header,
    face: Face,
    /// The filter, once there is one.
    session: RefCell<Option<Rc<Session>>>,
    hello: RefCell<Option<Hello>>,
    /// The callbacks of a server that choose for a connection.
    sni: ValueLink,
    alpn: ValueLink,
    /// What it trusts, for what certificates say: the option `ca` or a secure context.
    authorities: ValueLink,
    is_answered: Cell<bool>,
    /// What to connect to, until the handshake starts.
    goal: RefCell<Option<Goal>>,
    /// The stream that it's on top of.
    inner: ValueLink,
    /// What takes the data that arrives, if the stream doesn't.
    plain: ValueLink,
    is_server: Cell<bool>,
    version: Cell<Option<&'static str>>,
    /// The name that `sessions.rs` has for the session.
    pub(super) name: ValueLink,
    pub(super) tells_sessions: Cell<bool>,
    /// What is wrong with the other side's certificate.
    pub(super) problem: ValueLink,
    /// What a client made by `connect` was given.
    pub(super) options: ValueLink,
    pub(super) rejects: Cell<bool>,
    /// What was written before the connection was secure, whether it's the last, and its callback.
    waiting: RefCell<Vec<(Vec<u8>, bool, Value)>>,
    /// The server, for the sockets of one, and the timer of the handshake.
    pub(super) server: ValueLink,
    pub(super) timer: ValueLink,
    /// Whether the server's program knows of the socket or of its failure.
    pub(super) is_told: Cell<bool>,
}

state!(
    SecureState,
    SECURE,
    SECURES,
    [
        sni,
        alpn,
        authorities,
        inner,
        plain,
        name,
        problem,
        options,
        server,
        timer
    ],
    |this, links| {
        // Chunks are buffers of the library.
        if links.is_visiting() {
            let waiting = this.waiting.borrow();
            waiting
                .iter()
                .for_each(|(.., callback)| links.any(callback));
        } else {
            let _old = this.waiting.take();
        }
    }
);

pub(super) type State = Instance<SecureState>;

/// The state of a socket, if it is one.
macro_rules! secure_of {
    ($socket:expr) => {
        js::instance_behind::<$crate::tls::socket::SecureState>(&js::get_v_at(
            $socket,
            js::site!(symbol $crate::tls::socket::SECURE.with(Clone::clone)),
        )?)
    };
}
pub(super) use secure_of;

macro_rules! own_state {
    ($call:expr) => {
        secure_of!($call.this).ok_or_else(|| js::type_error("The value is not a tls.TLSSocket"))?
    };
}

/// The side that a new socket is on.
pub(super) enum Side {
    Client(Goal),
    Server {
        acceptance: Rc<Acceptance>,
        sni: Value,
        alpn: Value,
    },
}

/// `new TLSSocket(socket, options)`.
fn construct(call: &Call<'_>) -> Completion {
    constructed_by(call, &classes()?.socket, |socket, inner| {
        let empty = Object::new().into();
        let options = match call.borrowed(1) {
            Value::Undefined => &empty,
            options => options,
        };
        let side = if is!(options, "isServer") {
            listener::check_callbacks(options)?;
            let context = context_of(options)?;
            Side::Server {
                acceptance: listener::accept_with(&context, options)?,
                sni: get!(options, "SNICallback"),
                alpn: get!(options, "ALPNCallback"),
            }
        } else {
            Side::Client(connect::goal(options, true)?)
        };
        start(socket, inner, options, side)?;
        Ok(())
    })
}

/// Makes a socket for the code of the module.
pub(super) fn create(inner: &Value, options: &Value, side: Side) -> Completion<(Value, State)> {
    let prototype = classes()?.socket.prototype.clone();
    let made = Object::create(Some(prototype)).into();
    let state = start(&made, inner, options, side)?;
    Ok((made, state))
}

fn start(socket: &Value, inner: &Value, options: &Value, side: Side) -> Completion<State> {
    let mut state = SecureState::default();
    let is_server = matches!(side, Side::Server { .. });
    match side {
        Side::Client(goal) => {
            let name = session_of(&get!(options, "session"))?;
            let session = goal.open(name.as_deref());
            *state.session.borrow_mut() = Some(session.map_err(|it| thrown(&it))?);
            *state.goal.borrow_mut() = Some(goal);
        }
        Side::Server {
            acceptance,
            sni,
            alpn,
        } => {
            if js::to_boolean(&sni) || js::to_boolean(&alpn) {
                state.sni = ValueLink::new(sni);
                state.alpn = ValueLink::new(alpn);
                *state.hello.borrow_mut() = Some(Hello {
                    greeting: Greeting::default(),
                    acceptance,
                    chunks: Vec::new(),
                    wish: None,
                });
            } else {
                let session = acceptance.accept(None, None);
                *state.session.borrow_mut() = Some(session.map_err(|it| thrown(&it))?);
            }
        }
    }
    state.is_server.set(is_server);
    let has_inner = js::to_boolean(inner);
    let half_open = if has_inner {
        get!(inner, "allowHalfOpen")
    } else {
        get!(options, "allowHalfOpen")
    };
    let own = Object::new();
    own.define_value("allowHalfOpen", half_open, Attributes::ALL);
    let mark = get!(options, "highWaterMark");
    own.define_value("highWaterMark", mark, Attributes::ALL);
    own.define_value("signal", get!(options, "signal"), Attributes::ALL);
    let handle = get!(options, "handle");
    if !handle.is_undefined() {
        own.define_value("handle", handle, Attributes::ALL);
        let is_paused = get!(options, "pauseOnCreate");
        own.define_value("pauseOnCreate", is_paused, Attributes::ALL);
    }
    plain_socket::start(socket, &own.into())?;
    let classes = classes()?;
    plain_socket::receive_with(socket, classes.receive.clone())?;
    let state = state.put_into(socket);
    js::put_values_at(
        socket,
        js::run!(
            "encrypted",
            "authorized",
            "authorizationError",
            "alpnProtocol",
            "servername",
            "secureConnecting"
        ),
        [
            true.into(),
            false.into(),
            Value::Null,
            Value::Null,
            Value::Null,
            true.into(),
        ],
    )?;
    let mut authorities = get!(options, "ca");
    if authorities.is_nullish() {
        authorities = get!(options, "secureContext");
    }
    state.link_value(|it| &it.authorities, authorities);
    if has_inner {
        adopt(socket, &state, inner)?;
    } else if !is_server {
        call!(
            socket,
            "once",
            js::string!("connect"),
            classes.start.clone()
        );
    }
    Ok(state)
}

/// Puts a socket on top of another stream.
fn adopt(socket: &Value, state: &State, inner: &Value) -> Completion<()> {
    state.link_value(|it| &it.inner, inner.clone());
    let is_connecting = js::is_strictly_equal(&get!(inner, "connecting"), true);
    put!(socket, "connecting", is_connecting);
    plain_socket::put_on(socket, inner.clone())?;
    let on_error = closure([socket], |call| {
        let [socket] = call.values();
        Ok(call!(socket, "destroy", call.argument(0)))
    });
    call!(inner, "on", js::string!("error"), on_error);
    let on_close = closure([socket], |call| {
        let [socket] = call.values();
        Ok(call!(socket, "destroy"))
    });
    call!(inner, "on", js::string!("close"), on_close);
    if is_connecting {
        let on_connect = closure([socket], |call| {
            let [socket] = call.values();
            put!(socket, "connecting", false);
            emit!(socket, "connect")?;
            listen(socket)?;
            Ok(Value::Undefined)
        });
        call!(inner, "once", js::string!("connect"), on_connect);
        return Ok(());
    }
    // The program can still add its listeners.
    let socket = socket.clone();
    js::next_tick(move || {
        listen(&socket)?;
        Ok(Value::Undefined)
    });
    Ok(())
}

/// Takes the data of the stream below.
fn listen(socket: &Value) -> Completion<()> {
    let Some(state) = secure_of!(socket) else {
        return Ok(());
    };
    if is!(socket, "destroyed") {
        return Ok(());
    }
    let inner = state.inner.get();
    let on_data = closure([socket], |call| {
        let [socket] = call.values();
        plain_socket::refresh_timeout(socket)?;
        receive(socket, call.borrowed(0))?;
        Ok(Value::Undefined)
    });
    call!(&inner, "on", js::string!("data"), on_data);
    let on_end = closure([socket], |call| {
        let [socket] = call.values();
        finish(socket)
    });
    call!(&inner, "on", js::string!("end"), on_end);
    call!(&inner, "resume");
    if !state.is_server.get() {
        receive(socket, &Value::Undefined)?;
    }
    Ok(())
}

/// Nothing more arrives.
fn finish(socket: &Value) -> Completion {
    if !is!(socket, "destroyed") {
        call!(socket, "push", Value::Null);
        call!(socket, "read", 0);
    }
    Ok(Value::Undefined)
}

/// Sends what is encrypted already.
fn deliver(socket: &Value, state: &State, output: Vec<u8>, callback: &Value) -> Completion<()> {
    let inner = state.inner.get();
    if inner.is_undefined() {
        plain_socket::write_bytes(socket, output, callback)?;
    } else {
        plain_socket::refresh_timeout(socket)?;
        call!(&inner, "write", buffer::create(output), callback.clone());
    }
    Ok(())
}

fn stop_reading(socket: &Value, state: &State) -> Completion<()> {
    let inner = state.inner.get();
    if inner.is_undefined() {
        return plain_socket::hold_reading(socket);
    }
    call!(&inner, "pause");
    Ok(())
}

fn encrypt(
    socket: &Value,
    state: &State,
    data: Vec<u8>,
    is_last: bool,
    callback: &Value,
) -> Completion<()> {
    // A socket that was refused is destroyed before it could send anything.
    if is!(socket, "destroyed") {
        js::call(callback, &Value::Undefined, &[])?;
        return Ok(());
    }
    if is!(socket, "secureConnecting") {
        state.note(callback);
        let is_first = {
            let mut waiting = state.waiting.borrow_mut();
            waiting.push((data, is_last, callback.clone()));
            waiting.len() == 1
        };
        if is_first {
            let send = classes()?.send_waiting.clone();
            call!(socket, "once", js::string!("secure"), send);
        }
        return Ok(());
    }
    let session = state.session.borrow().clone();
    let output = session.map(|it| it.exchange(&Value::Undefined, &data, is_last).output);
    match output.filter(|it| !it.is_empty()) {
        Some(output) => deliver(socket, state, output, callback),
        None => js::call(callback, &Value::Undefined, &[]).map(drop),
    }
}

/// The listener for `secure` of a socket that something was written to before.
fn send_waiting(call: &Call<'_>) -> Completion {
    if let Some(state) = secure_of!(call.this) {
        for (data, is_last, callback) in state.waiting.take() {
            encrypt(call.this, &state, data, is_last, &callback)?;
        }
    }
    Ok(Value::Undefined)
}

/// The error of a handshake or a connection that failed.
fn failure_of(socket: &Value, state: &State, (code, message): Failure, data: &Value) -> Completion {
    if !code.starts_with("ERR_SSL_") {
        put!(socket, "authorizationError", code);
        return Ok(plain_error(&(code, message)).into());
    }
    let (mut code, mut reason) = (code, message);
    let is_http = state.is_server.get()
        && js::with_bytes(data, |bytes| {
            [&b"GET "[..], b"POST", b"HEAD", b"PUT "]
                .iter()
                .any(|it| bytes.starts_with(it))
        }) == Some(true);
    if is_http {
        (code, reason) = ("ERR_SSL_HTTP_REQUEST", "http request".to_owned());
    }
    if js::to_number(&get!(socket, "writableLength"))? > 0.0 {
        // What fails is what the program wrote.
        let error = js::error_object(ErrorKind::Error, &format!("write EPROTO {reason}\n"));
        error.define_value("errno", -71, Attributes::ALL);
        error.define_value("code", "EPROTO", Attributes::ALL);
        error.define_value("syscall", "write", Attributes::ALL);
        return Ok(error.into());
    }
    let error = js::error_object(ErrorKind::Error, &reason);
    error.define_value("library", "SSL routines", Attributes::ALL);
    error.define_value("reason", &*reason, Attributes::ALL);
    error.define_value("code", code, Attributes::ALL);
    Ok(error.into())
}

/// Takes data from the other side, or starts the handshake if there is none.
fn receive(socket: &Value, data: &Value) -> Completion<()> {
    let Some(state) = secure_of!(socket) else {
        return Ok(());
    };
    if is!(socket, "destroyed") {
        return Ok(());
    }
    if state.hello.borrow().is_some() {
        return greet(socket, &state, data);
    }
    decrypt(socket, &state, data)
}

/// Waits until it's known what a client asks for, and then for a callback of the program that
/// chooses the certificates and the protocol.
fn greet(socket: &Value, state: &State, data: &Value) -> Completion<()> {
    let wish = {
        let mut hello = state.hello.borrow_mut();
        let Some(hello) = &mut *hello else {
            return Ok(());
        };
        hello.chunks.push(data.clone());
        if hello.wish.is_some() {
            return Ok(());
        }
        let wish = js::with_bytes(data, |bytes| hello.greeting.read(bytes)).flatten();
        hello.wish.clone_from(&wish);
        wish
    };
    let Some(Wish { name, .. }) = wish else {
        return Ok(());
    };
    stop_reading(socket, state)?;
    let sni = state.sni.get();
    let name = name.filter(|name| !name.is_empty() && js::to_boolean(&sni));
    let result = match name {
        None => choose_protocol(socket, state, None),
        Some(name) => {
            let answer = closure([socket], on_answer);
            js::call(&sni, socket, &[name.into(), answer]).map(drop)
        }
    };
    destroy_on_error(socket, result)
}

fn destroy_on_error(socket: &Value, result: Completion<()>) -> Completion<()> {
    if let Err(error) = result {
        call!(socket, "destroy", error.into_value());
    }
    Ok(())
}

/// The callback of `SNICallback`.
fn on_answer(call: &Call<'_>) -> Completion {
    let [socket] = call.values();
    let Some(state) = secure_of!(socket) else {
        return Ok(Value::Undefined);
    };
    let (error, context) = (call.borrowed(0), call.borrowed(1));
    if state.is_answered.replace(true) {
        let message = "Callback called multiple times";
        let error = js::coded_error(ErrorKind::Error, "ERR_MULTIPLE_CALLBACK", message);
        call!(socket, "destroy", error.into_value());
    } else if js::to_boolean(error) {
        call!(socket, "destroy", error.clone());
    } else if !is!(socket, "destroyed") {
        let context = if js::to_boolean(context) {
            held(context).map(Some)
        } else {
            Ok(None)
        };
        let result = context.and_then(|it| choose_protocol(socket, &state, it.as_deref()));
        destroy_on_error(socket, result)?;
    }
    Ok(Value::Undefined)
}

/// Asks the program for the protocol of a connection, and accepts it.
fn choose_protocol(socket: &Value, state: &State, context: Option<&Context>) -> Completion<()> {
    let wish = {
        let hello = state.hello.borrow();
        hello.as_ref().and_then(|it| it.wish.clone())
    };
    let Wish { name, protocols } = wish.unwrap_or_default();
    let alpn = state.alpn.get();
    let mut chosen = None;
    if let Some(protocols) = protocols.filter(|_| js::to_boolean(&alpn)) {
        let list = protocols.iter().map(|it| Value::from(&**it));
        let list = js::create_array_from_list(list).into();
        let name = name.map_or(Value::from(false), Value::from);
        let keys = js::literal![js::key!("servername"), js::key!("protocols")];
        let wish = js::object_literal(keys, [name, list]);
        let protocol = js::call(&alpn, socket, &[wish.into()])?;
        chosen = Some(if protocol.is_undefined() {
            NO_PROTOCOL.to_owned()
        } else {
            let own = js::to_string(&protocol)?.to_string();
            let is_text = matches!(protocol, Value::String(_));
            if !is_text || !protocols.contains(&own) {
                let message = format!(
                    "ALPN callback returned a value ({own}) that did not match any of the \
                     client's offered protocols ({})",
                    protocols.join(", ")
                );
                return Err(js::coded_error(
                    ErrorKind::Type,
                    "ERR_TLS_ALPN_CALLBACK_INVALID_RESULT",
                    &message,
                ));
            }
            own
        });
    }
    let Some(hello) = state.hello.take() else {
        return Ok(());
    };
    let session = hello.acceptance.accept(context, chosen);
    *state.session.borrow_mut() = Some(session.map_err(|it| thrown(&it))?);
    for chunk in hello.chunks {
        receive(socket, &chunk)?;
    }
    if !is!(socket, "destroyed") {
        call!(socket, "_read");
    }
    Ok(())
}

fn decrypt(socket: &Value, state: &State, data: &Value) -> Completion<()> {
    let _started = state.goal.take();
    let Some(session) = state.session.borrow().clone() else {
        return Ok(());
    };
    let Exchanged {
        output,
        plain,
        is_secure: _,
        failure,
        has_ended,
        resumable,
        opened,
    } = session.exchange(data, &[], false);
    let has_name = resumable.is_some();
    if let Some(name) = resumable {
        state.link_value(|it| &it.name, buffer::create(name.to_vec()));
    }
    let is_new = opened.is_some();
    if let Some(opened) = opened {
        state.version.set(Some(opened.version));
        let protocol = opened.protocol.map_or(Value::from(false), Value::from);
        put!(socket, "alpnProtocol", protocol);
        let name = if state.is_server.get() {
            opened.name.map_or(Value::Undefined, Value::from)
        } else {
            let options = state.options.get();
            if options.is_undefined() {
                options
            } else {
                get!(&options, "servername")
            }
        };
        let name = if js::to_boolean(&name) {
            name
        } else {
            false.into()
        };
        put!(socket, "servername", name);
        if let Some(problem) = opened.problem {
            state.link_value(|it| &it.problem, plain_error(&problem).into());
        }
        if !connect::agrees(socket, state)? {
            return Ok(());
        }
        put!(socket, "secureConnecting", false);
    }
    if !output.is_empty() {
        let on_sent = closure([socket], |call| {
            let [socket] = call.values();
            if js::to_boolean(call.borrowed(0)) {
                call!(socket, "destroy", call.argument(0));
            }
            Ok(Value::Undefined)
        });
        deliver(socket, state, output, &on_sent)?;
    }
    if let Some(failure) = failure {
        let error = failure_of(socket, state, failure, data)?;
        call!(socket, "destroy", error);
        return Ok(());
    }
    if is_new {
        emit!(socket, "secure")?;
    } else if has_name && state.tells_sessions.get() {
        emit!(socket, "session", state.name.get())?;
    }
    if is!(socket, "destroyed") {
        return Ok(());
    }
    let has_data = !plain.is_empty();
    if has_data {
        let chunk = buffer::create(plain);
        let consume = state.plain.get();
        if !consume.is_nullish() {
            js::call(&consume, socket, &[chunk])?;
        } else if !js::to_boolean(&call!(socket, "push", chunk)) {
            stop_reading(socket, state)?;
        }
    }
    if !has_ended {
        return Ok(());
    }
    // As in Node, what waits for the data runs before anything knows of the end.
    if has_data {
        let socket = socket.clone();
        js::set_immediate(move || finish(&socket));
    } else {
        finish(socket)?;
    }
    Ok(())
}

// Methods

fn read(call: &Call<'_>) -> Completion {
    // The constructor of a socket reads before there is anything else.
    let inner = secure_of!(call.this).map(|state| state.inner.get());
    match inner {
        Some(inner) if !inner.is_undefined() => Ok(call!(&inner, "resume")),
        _ => plain_socket::read(call),
    }
}

fn resume(call: &Call<'_>) -> Completion {
    // Something may have taken what arrived before, and then no `_read` was answered.
    if own_state!(call).plain.get().is_nullish() && !is!(call.this, "connecting") {
        call!(call.this, "_read");
    }
    plain_socket::resume_socket(call)
}

fn write(call: &Call<'_>) -> Completion {
    let state = own_state!(call);
    let mut data = Vec::new();
    buffer::append(&mut data, call.borrowed(0), call.borrowed(1));
    encrypt(call.this, &state, data, false, call.borrowed(2))?;
    Ok(Value::Undefined)
}

fn write_all(call: &Call<'_>) -> Completion {
    let state = own_state!(call);
    let mut data = Vec::new();
    for entry in js::create_list_from_array_like(call.borrowed(0))? {
        buffer::append(&mut data, &get!(&entry, "chunk"), &get!(&entry, "encoding"));
    }
    encrypt(call.this, &state, data, false, call.borrowed(1))?;
    Ok(Value::Undefined)
}

fn end(call: &Call<'_>) -> Completion {
    let state = own_state!(call);
    let on_sent = closure([call.this, call.borrowed(0)], |call| {
        let ([socket, callback], error) = (call.values(), call.borrowed(0));
        if js::to_boolean(error) || is!(socket, "destroyed") {
            return js::call(callback, &Value::Undefined, std::slice::from_ref(error));
        }
        let inner = secure_of!(socket).map_or(Value::Undefined, |state| state.inner.get());
        if inner.is_undefined() {
            return plain_socket::finish_writing(socket, callback);
        }
        call!(&inner, "end");
        js::call(callback, &Value::Undefined, &[])
    });
    encrypt(call.this, &state, Vec::new(), true, &on_sent)?;
    Ok(Value::Undefined)
}

fn destroy(call: &Call<'_>) -> Completion {
    let inner = own_state!(call).inner.get();
    if !inner.is_undefined() {
        call!(&inner, "destroy");
    }
    plain_socket::destroy(call)
}

fn get_pending(call: &Call<'_>) -> Completion {
    match secure_of!(call.this) {
        Some(state) if !state.inner.peek().is_undefined() => Ok(get!(call.this, "connecting")),
        _ => plain_socket::get_pending(call),
    }
}

/// The connection of a socket that isn't destroyed.
fn session(call: &Call<'_>) -> Completion<Option<Rc<Session>>> {
    if is!(call.this, "destroyed") {
        return Ok(None);
    }
    let state = secure_of!(call.this);
    Ok(state.and_then(|state| state.session.borrow().clone()))
}

fn is_destroyed(call: &Call<'_>) -> Completion<bool> {
    Ok(is!(call.this, "destroyed"))
}

fn get_protocol(call: &Call<'_>) -> Completion {
    if is_destroyed(call)? {
        return Ok(Value::Null);
    }
    let version = own_state!(call).version.get();
    Ok(version.map_or(Value::Null, Value::from))
}

fn get_cipher(call: &Call<'_>) -> Completion {
    if is_destroyed(call)? {
        return Ok(Value::Null);
    }
    let Some(standard) = session(call)?.and_then(|session| session.suite()) else {
        return Ok(Object::new().into());
    };
    let name = SUITES.iter().find(|(_, own)| *own == standard);
    let version = if standard.contains("_WITH_") {
        "TLSv1.2"
    } else {
        "TLSv1.3"
    };
    let keys = js::literal![
        js::key!("name"),
        js::key!("standardName"),
        js::key!("version")
    ];
    let name = name.map_or(Value::Undefined, |(name, _)| (*name).into());
    Ok(js::object_literal(keys, [name, standard.into(), version.into()]).into())
}

fn get_key_info(call: &Call<'_>) -> Completion {
    if is_destroyed(call)? || own_state!(call).is_server.get() {
        return Ok(Value::Null);
    }
    let group = session(call)?.and_then(|session| session.group());
    let (name, size) = match group {
        Some("X25519") => ("X25519", 253),
        Some("secp256r1") => ("prime256v1", 256),
        Some("secp384r1") => ("secp384r1", 384),
        _ => return Ok(Object::new().into()),
    };
    let keys = js::literal![js::key!("type"), js::key!("name"), js::key!("size")];
    Ok(js::object_literal(keys, [js::string!("ECDH"), name.into(), size.into()]).into())
}

/// A certificate of the other side or of this one as an object.
#[cfg(feature = "tls_certificates")]
fn describe(call: &Call<'_>, _api: &str, is_own: bool, is_detailed: bool) -> Completion {
    if is_destroyed(call)? {
        return Ok(Value::Null);
    }
    let state = own_state!(call);
    let chain = session(call)?.map(|it| it.certificates(is_own));
    let chain = chain.unwrap_or_default();
    let known = state.authorities.get();
    Ok(super::certificates::describe(&chain, &known, is_detailed)?.into())
}

#[cfg(not(feature = "tls_certificates"))]
fn describe(call: &Call<'_>, api: &str, _is_own: bool, _is_detailed: bool) -> Completion {
    if is_destroyed(call)? {
        return Ok(Value::Null);
    }
    Err(crate::optional::missing(api))
}

/// The same as an `X509Certificate`.
fn certificate(call: &Call<'_>, is_own: bool) -> Completion {
    if is_destroyed(call)? {
        return Ok(Value::Undefined);
    }
    let chain = session(call)?.map(|it| it.certificates(is_own));
    let Some(der) = chain.and_then(|chain| chain.into_iter().next()) else {
        return Ok(Value::Undefined);
    };
    #[cfg(feature = "certificate")]
    return crate::certificate::create(&der);
    #[cfg(not(feature = "certificate"))]
    {
        drop(der);
        Err(crate::optional::missing("X509Certificate of node:crypto"))
    }
}

fn is_session_reused(call: &Call<'_>) -> Completion {
    if is_destroyed(call)? {
        return Ok(Value::Null);
    }
    Ok(session(call)?.is_some_and(|it| it.is_resumed()).into())
}

/// The name that `sessions.rs` has for the session, or one that it doesn't know as long as the
/// session can't be resumed.
fn get_session(call: &Call<'_>) -> Completion {
    if is_destroyed(call)? {
        return Ok(Value::Null);
    }
    if is!(call.this, "secureConnecting") {
        return Ok(Value::Undefined);
    }
    let name = own_state!(call).name.get();
    Ok(if name.is_undefined() {
        buffer::create(vec![0; 32])
    } else {
        name
    })
}

fn get_ticket(call: &Call<'_>) -> Completion {
    Ok(if is_destroyed(call)? {
        Value::Null
    } else {
        Value::Undefined
    })
}

fn set_session(call: &Call<'_>) -> Completion {
    let state = own_state!(call);
    let goal = state.goal.borrow();
    if let Some(goal) = &*goal {
        let name = session_of(call.borrowed(0))?;
        let session = goal.open(name.as_deref()).map_err(|it| thrown(&it))?;
        *state.session.borrow_mut() = Some(session);
    }
    Ok(Value::Undefined)
}

fn export_material(call: &Call<'_>) -> Completion {
    let (length, label, context) = (call.borrowed(0), call.borrowed(1), call.borrowed(2));
    if !matches!(length, Value::Number(_)) {
        return Err(invalid_type("length", "of type number", length));
    }
    let label = check_string(label, "label")?.to_string();
    if !context.is_undefined() && !is_view(context) {
        let expected = "an instance of Buffer, TypedArray, or DataView";
        return Err(invalid_type("context", expected, context));
    }
    let is_connecting = is!(call.this, "secureConnecting");
    let Some(session) = session(call)?.filter(|_| !is_connecting) else {
        return Err(js::coded_error(
            ErrorKind::Error,
            "ERR_TLS_INVALID_STATE",
            "TLS socket connection must be securely established",
        ));
    };
    let length = crate::size(call, 0, 0)?;
    let context = js::with_bytes(context, <[u8]>::to_vec);
    let material = session.material(length, label.as_bytes(), context.as_deref());
    Ok(material.map_or(Value::Undefined, buffer::create))
}

/// A method that isn't there yet.
macro_rules! missing {
    ($name:literal) => {
        |_: &Call<'_>| Err(unsupported(concat!("tlsSocket.", $name, "()")))
    };
}

fn set_server_name(call: &Call<'_>) -> Completion {
    check_string(call.borrowed(0), "name")?;
    if own_state!(call).is_server.get() {
        return Err(js::coded_error(
            ErrorKind::Error,
            "ERR_TLS_SNI_FROM_SERVER",
            "Cannot issue SNI from a TLS server-side socket",
        ));
    }
    Err(unsupported("tlsSocket.setServername()"))
}

fn renegotiate(call: &Call<'_>) -> Completion {
    let callback = call.argument(1);
    if js::to_boolean(&callback) {
        check_function(&callback, "callback")?;
        let error = unsupported("Renegotiation").into_value();
        js::next_tick(move || js::call(&callback, &Value::Undefined, &[error]));
    }
    Ok(false.into())
}

/// A method of the stream below, or of the socket itself without one.
macro_rules! passed_on {
    ($name:literal, $own:expr) => {
        |call: &Call<'_>| {
            let inner = own_state!(call).inner.get();
            if inner.is_undefined() {
                return $own(call);
            }
            let method = get!(&inner, $name);
            if is_function(&method) {
                js::call(&method, &inner, call.arguments)?;
            }
            Ok(call.this.clone())
        }
    };
}

// `net` gives what arrives to `receive`, and `node:http` sets the one that gets the rest.
fn get_consume(call: &Call<'_>) -> Completion {
    let consume = secure_of!(call.this).map(|state| state.plain.get());
    Ok(consume
        .filter(|it| !it.is_undefined())
        .unwrap_or(Value::Null))
}

fn set_consume(call: &Call<'_>) -> Completion {
    if let Some(state) = secure_of!(call.this) {
        state.link_value(|it| &it.plain, call.argument(0));
    }
    Ok(Value::Undefined)
}

fn make_class() -> Completion<Class> {
    let parent = net::socket()?;
    let (constructor, prototype) = js::native_class("TLSSocket", 2, Some(&parent), construct)?;
    prototype.define_functions(&[
        ("_read", 1, read),
        ("resume", 0, resume),
        ("_write", 3, write),
        ("_writev", 2, write_all),
        ("_final", 1, end),
        ("_destroy", 2, destroy),
        ("getProtocol", 0, get_protocol),
        ("getCipher", 0, get_cipher),
        ("getEphemeralKeyInfo", 0, get_key_info),
        ("getPeerCertificate", 1, |call| {
            let is_detailed = js::to_boolean(call.borrowed(0));
            let api = "getPeerCertificate() of tls.TLSSocket";
            describe(call, api, false, is_detailed)
        }),
        ("getCertificate", 0, |call| {
            describe(call, "getCertificate() of tls.TLSSocket", true, true)
        }),
        ("getPeerX509Certificate", 0, |call| certificate(call, false)),
        ("getX509Certificate", 0, |call| certificate(call, true)),
        ("isSessionReused", 0, is_session_reused),
        ("getSession", 0, get_session),
        ("getTLSTicket", 0, get_ticket),
        ("setSession", 1, set_session),
        ("exportKeyingMaterial", 3, export_material),
        ("getFinished", 0, missing!("getFinished")),
        ("getPeerFinished", 0, missing!("getPeerFinished")),
        ("getSharedSigalgs", 0, missing!("getSharedSigalgs")),
        ("setKeyCert", 1, missing!("setKeyCert")),
        ("setServername", 1, set_server_name),
        // Whether the size is used only matters for how soon data arrives.
        ("setMaxSendFragment", 1, |_| Ok(false.into())),
        ("renegotiate", 2, renegotiate),
        // Nobody can renegotiate.
        ("disableRenegotiation", 0, |_| Ok(Value::Undefined)),
        (
            "ref",
            0,
            passed_on!("ref", |call| plain_socket::refer(call, true)),
        ),
        (
            "unref",
            0,
            passed_on!("unref", |call| plain_socket::refer(call, false)),
        ),
        (
            "setNoDelay",
            1,
            passed_on!("setNoDelay", plain_socket::set_no_delay),
        ),
        (
            "setKeepAlive",
            2,
            passed_on!("setKeepAlive", plain_socket::set_keep_alive),
        ),
    ]);
    prototype.define_accessor("pending", get_pending, None, Attributes::CONFIGURABLE);
    let consume = plain_socket::CONSUME.with(Clone::clone);
    prototype.define_accessor(consume, get_consume, Some(set_consume), Attributes::HIDDEN);
    Ok(Class {
        constructor,
        prototype,
    })
}
