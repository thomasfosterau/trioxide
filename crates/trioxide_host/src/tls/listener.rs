//! `tls.Server`: a server of `net` whose sockets are encrypted.

use std::{cell::RefCell, rc::Rc};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, Face, Header, Object, Value,
};

use super::{
    options::{Context, held, protocols_of},
    plain_error,
    server::Acceptance,
    socket::{Side, classes, create, secure_of},
    thrown,
};
use crate::{
    access::{call, get, is, put},
    errors::{check_function, invalid_type},
    functions::{closure, is_function},
    hidden::state,
    net,
    streams::{Class, constructed_by, emit},
};

/// What all servers listen to their sockets with, whose state names the server.
pub(super) struct Listeners {
    error: Value,
    close: Value,
    end: Value,
    secure: Value,
}

impl Listeners {
    pub(super) fn new() -> Self {
        Self {
            error: js::native_method("", 1, |call| {
                fail(call.this, call.argument(0))?;
                Ok(Value::Undefined)
            }),
            close: js::native_method("", 1, on_close),
            end: js::native_method("", 0, |call| {
                if is!(call.this, "secureConnecting") {
                    call!(call.this, "destroy");
                }
                Ok(Value::Undefined)
            }),
            secure: js::native_method("", 0, on_secure),
        }
    }
}

/// What a server keeps besides what those of `net` do.
#[derive(Default)]
pub(super) struct ListenerState {
    header: Header,
    face: Face,
    acceptance: RefCell<Option<Rc<Acceptance>>>,
    /// The contexts of hosts, which outlive a change of the default one.
    hosts: RefCell<Vec<(String, Rc<Context>)>>,
}

state!(ListenerState, LISTENER, LISTENERS, [], |_this, links| {});

macro_rules! listener_of {
    ($server:expr) => {
        js::instance_behind::<ListenerState>(&js::get_v_at(
            $server,
            js::site!(symbol LISTENER.with(Clone::clone)),
        )?)
        .ok_or_else(|| js::type_error("The value is not a tls.Server"))?
    };
}

/// What accepts connections with a context and the other options of a server or a socket.
pub(super) fn accept_with(context: &Context, options: &Value) -> Completion<Rc<Acceptance>> {
    let asks = is!(options, "requestCert");
    let is_mandatory = asks && is!(options, "rejectUnauthorized");
    let protocols = protocols_of(&get!(options, "ALPNProtocols"))?;
    Acceptance::new(context, asks, is_mandatory, protocols).map_err(|failure| thrown(&failure))
}

pub(super) fn check_callbacks(options: &Value) -> Completion<()> {
    let (sni, alpn) = (get!(options, "SNICallback"), get!(options, "ALPNCallback"));
    if js::to_boolean(&alpn) && is!(options, "ALPNProtocols") {
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_TLS_ALPN_CALLBACK_WITH_PROTOCOLS",
            "The ALPNCallback and ALPNProtocols TLS options are mutually exclusive",
        ));
    }
    if js::to_boolean(&sni) {
        check_function(&sni, "options.SNICallback")?;
    }
    if js::to_boolean(&alpn) {
        check_function(&alpn, "options.ALPNCallback")?;
    }
    Ok(())
}

/// `new Server(options, listener)`.
fn construct(call: &Call<'_>) -> Completion {
    constructed_by(call, &classes()?.server, |server, options| {
        let empty = Object::new().into();
        let (options, listener) = if is_function(options) {
            (&empty, options)
        } else if options.is_nullish() {
            (&empty, call.borrowed(1))
        } else if options.as_object().is_none() {
            return Err(invalid_type("options", "of type object", options));
        } else {
            (options, call.borrowed(1))
        };
        net::start_server(server, options, &Value::Undefined)?;
        start(server, options)?;
        if js::to_boolean(listener) {
            call!(
                server,
                "on",
                js::string!("secureConnection"),
                listener.clone()
            );
        }
        Ok(())
    })
}

/// Sets up a server of `net` for TLS.
pub(crate) fn start(server: &Value, options: &Value) -> Completion<()> {
    check_callbacks(options)?;
    let asks = js::is_strictly_equal(&get!(options, "requestCert"), true);
    put!(server, "requestCert", asks);
    let refuses = !js::is_strictly_equal(&get!(options, "rejectUnauthorized"), false);
    put!(server, "rejectUnauthorized", refuses);
    put!(server, "ALPNProtocols", get!(options, "ALPNProtocols"));
    put!(server, "ALPNCallback", get!(options, "ALPNCallback"));
    put!(server, "_SNICallback", get!(options, "SNICallback"));
    let mut timeout = get!(options, "handshakeTimeout");
    if !js::to_boolean(&timeout) {
        timeout = 120_000.into();
    }
    if !matches!(timeout, Value::Number(_)) {
        let name = "options.handshakeTimeout";
        return Err(invalid_type(name, "of type number", &timeout));
    }
    put!(server, "_handshakeTimeout", timeout);
    ListenerState::default().put_into(server);
    call!(server, "setSecureContext", options.clone());
    Ok(())
}

/// `initialize(server, options)`, for the servers of `node:http2`.
pub(super) fn initialize(call: &Call<'_>) -> Completion {
    start(call.borrowed(0), call.borrowed(1))?;
    Ok(Value::Undefined)
}

fn set_secure_context(call: &Call<'_>) -> Completion {
    let (server, options) = (call.this, call.borrowed(0));
    let state = listener_of!(server);
    let prefers_own = options.as_object().is_none() || {
        let own = get!(options, "honorCipherOrder");
        own.is_nullish() || js::to_boolean(&own)
    };
    let context = Context::new(options, prefers_own)?;
    macro_rules! take {
        ($($name:literal),*) => {$({
            let own = get!(options, $name);
            let own = if js::to_boolean(&own) { own } else { Value::Undefined };
            put!(server, $name, own);
        })*};
    }
    take!(
        "key",
        "cert",
        "ca",
        "ciphers",
        "passphrase",
        "minVersion",
        "maxVersion"
    );
    let acceptance = accept_with(&context, server)?;
    for (host, context) in &*state.hosts.borrow() {
        let added = acceptance.add(host.clone(), context);
        added.map_err(|failure| thrown(&failure))?;
    }
    *state.acceptance.borrow_mut() = Some(acceptance);
    Ok(Value::Undefined)
}

fn add_context(call: &Call<'_>) -> Completion {
    let (name, context) = (call.borrowed(0), call.borrowed(1));
    if !js::to_boolean(name) {
        return Err(js::coded_error(
            ErrorKind::Error,
            "ERR_TLS_REQUIRED_SERVER_NAME",
            "\"servername\" is required parameter for Server.addContext",
        ));
    }
    let class = (&classes()?.context.constructor).into();
    let own = if context.as_object().is_some() && js::instanceof_operator(context, &class)? {
        held(context)?
    } else {
        held(&js::evaluate_new(
            &class,
            std::slice::from_ref(context),
            "SecureContext",
        )?)?
    };
    let (state, host) = (listener_of!(call.this), js::to_string(name)?.to_string());
    if let Some(acceptance) = &*state.acceptance.borrow() {
        let added = acceptance.add(host.clone(), &own);
        added.map_err(|failure| thrown(&failure))?;
    }
    state.hosts.borrow_mut().push((host, own));
    Ok(Value::Undefined)
}

fn create_socket(call: &Call<'_>) -> Completion {
    let server = call.this;
    let Some(acceptance) = listener_of!(server).acceptance.borrow().clone() else {
        return Ok(Value::Undefined);
    };
    let options = Object::new();
    js::copy_data_properties(&options, call.borrowed(0), &[])?;
    options.define_value("ca", get!(server, "ca"), Attributes::ALL);
    let side = Side::Server {
        acceptance,
        sni: get!(server, "_SNICallback"),
        alpn: get!(server, "ALPNCallback"),
    };
    let (socket, state) = create(&Value::Undefined, &options.into(), side)?;
    let refuses = get!(server, "rejectUnauthorized");
    put!(&socket, "_rejectUnauthorized", refuses);
    state.link_value(|it| &it.server, server.clone());
    let on_timeout = closure([&socket], |call| {
        let [socket] = call.values();
        let message = "TLS handshake timeout";
        let error = js::coded_error(ErrorKind::Error, "ERR_TLS_HANDSHAKE_TIMEOUT", message);
        Ok(call!(socket, "destroy", error.into_value()))
    });
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "saturates"
    )]
    let delay = js::to_number(&get!(server, "_handshakeTimeout"))? as u64;
    let timer = js::set_host_timer(on_timeout, delay.clamp(1, i32::MAX as u64));
    state.link_value(|it| &it.timer, timer);
    let classes = classes()?;
    let own = &classes.listeners;
    call!(&socket, "on", js::string!("error"), own.error.clone());
    call!(&socket, "on", js::string!("close"), own.close.clone());
    call!(&socket, "on", js::string!("end"), own.end.clone());
    call!(&socket, "once", js::string!("secure"), own.secure.clone());
    Ok(socket)
}

/// Tells the server's program of a connection that failed before it was secure.
fn fail(socket: &Value, error: Value) -> Completion<()> {
    if let Some(state) = secure_of!(socket)
        && !state.is_told.replace(true)
    {
        emit!(&state.server.get(), "tlsClientError", error, socket.clone())?;
    }
    Ok(())
}

fn stop_timer(socket: &Value) -> Completion<()> {
    if let Some(state) = secure_of!(socket) {
        let timer = state.timer.get();
        if !timer.is_undefined() {
            js::clear_host_timer(&timer);
            state.link_value(|it| &it.timer, Value::Undefined);
        }
    }
    Ok(())
}

fn on_close(call: &Call<'_>) -> Completion {
    stop_timer(call.this)?;
    if !js::to_boolean(call.borrowed(0)) {
        let error = plain_error(&("ECONNRESET", "socket hang up".to_owned()));
        fail(call.this, error.into())?;
    }
    Ok(Value::Undefined)
}

fn on_secure(call: &Call<'_>) -> Completion {
    let socket = call.this;
    stop_timer(socket)?;
    let Some(state) = secure_of!(socket) else {
        return Ok(Value::Undefined);
    };
    let server = &state.server.get();
    if is!(server, "requestCert") {
        let problem = state.problem.get();
        put!(socket, "authorized", problem.is_undefined());
        if !problem.is_undefined() {
            put!(socket, "authorizationError", get!(&problem, "code"));
            if is!(server, "rejectUnauthorized") {
                return Ok(call!(socket, "destroy"));
            }
        }
    }
    state.is_told.set(true);
    emit!(server, "secureConnection", socket.clone())
}

/// The methods that servers with TLS add to those of `node:net`.
fn define_methods(prototype: &Object) {
    prototype.define_functions(&[
        ("setSecureContext", 1, set_secure_context),
        ("addContext", 2, add_context),
        ("_createSocket", 1, create_socket),
    ]);
}

pub(super) fn make_class() -> Completion<Class> {
    let parent = net::server()?;
    let (constructor, prototype) = js::native_class("Server", 2, Some(&parent), construct)?;
    define_methods(&prototype);
    Ok(Class {
        constructor,
        prototype,
    })
}
