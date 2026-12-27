//! `tls.connect`.

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Value};

use super::{
    Goal,
    options::{context_of, is_view, protocols_of},
    socket::{Side, State, classes, create, secure_of},
};
use crate::{
    access::{call, get, is, put},
    errors::check_function,
    functions::closure,
    net::normalize,
    optional,
    streams::emit,
};

/// What all clients listen with.
pub(super) struct Listeners {
    secure: Value,
}

impl Listeners {
    pub(super) fn new() -> Self {
        Self {
            secure: js::native_method("", 0, on_secure),
        }
    }
}

/// The host that a client means.
fn host_of(options: &Value) -> Completion<String> {
    for own in [get!(options, "servername"), get!(options, "host")] {
        if js::to_boolean(&own) {
            return Ok(js::to_string(&own)?.to_string());
        }
    }
    let inner = get!(options, "socket");
    if !inner.is_nullish() {
        let own = get!(&inner, "_host");
        if js::to_boolean(&own) {
            return Ok(js::to_string(&own)?.to_string());
        }
    }
    Ok("localhost".to_owned())
}

/// The name of a session, as `getSession()` returns it.
pub(super) fn session_of(session: &Value) -> Completion<Option<Vec<u8>>> {
    if session.is_nullish() {
        return Ok(None);
    }
    if let Value::String(text) = session {
        // One byte for each unit.
        #[expect(clippy::cast_possible_truncation, reason = "as Latin-1 is written")]
        let bytes = text
            .to_string()
            .encode_utf16()
            .map(|unit| unit as u8)
            .collect();
        return Ok(Some(bytes));
    }
    if is_view(session) {
        return Ok(js::with_bytes(session, <[u8]>::to_vec));
    }
    Err(js::coded_error(
        ErrorKind::Type,
        "ERR_INVALID_ARG_TYPE",
        "Session must be a buffer",
    ))
}

/// What a client with these options connects to.
pub(super) fn goal(options: &Value, checks_name: bool) -> Completion<Goal> {
    Ok(Goal {
        host: host_of(options)?,
        context: context_of(options)?,
        protocols: protocols_of(&get!(options, "ALPNProtocols"))?,
        sends_name: is!(options, "servername"),
        checks_name,
    })
}

/// The function of the program that checks whose a certificate is, unless it's the library's own.
fn own_check(options: &Value) -> Completion<Option<Value>> {
    let check = get!(options, "checkServerIdentity");
    if check.is_undefined() {
        return Ok(None);
    }
    check_function(&check, "options.checkServerIdentity")?;
    let is_usual = is_usual_check(&check)?;
    Ok((!is_usual).then_some(check))
}

/// Whether an option `checkServerIdentity` changes nothing.
pub(crate) fn is_usual_check(check: &Value) -> Completion<bool> {
    if check.is_undefined() {
        return Ok(true);
    }
    let part = optional::part(&js::text!("certificates"));
    if part.is_undefined() {
        return Ok(false);
    }
    let library = get!(&part, "checkServerIdentity");
    Ok(js::is_strictly_equal(&library, check))
}

/// Whether the environment says that certificates needn't be good.
fn accepts_all() -> Completion<bool> {
    let process = js::host_global_at(js::site!("process"))?;
    let own = get!(&get!(&process, "env"), "NODE_TLS_REJECT_UNAUTHORIZED");
    Ok(js::is_text(&own, "0"))
}

/// `connect(…)`.
pub(super) fn connect(call: &Call<'_>) -> Completion {
    connect_with(call.arguments)
}

/// The same for the library.
pub(crate) fn connect_with(arguments: &[Value]) -> Completion {
    let (first, callback) = normalize(arguments)?;
    let options = Object::new();
    js::copy_data_properties(&options, &first, &[])?;
    let is_options = |it: &&Value| it.as_object().is_some_and(|it| !it.is_callable());
    if let Some(more) = arguments.iter().skip(1).find(is_options) {
        js::copy_data_properties(&options, more, &[])?;
    }
    let options = &Value::from(options);
    let check = own_check(options)?;
    let refuses = !js::is_strictly_equal(&get!(options, "rejectUnauthorized"), false);
    let rejects = refuses && !accepts_all()?;
    let inner = get!(options, "socket");
    let side = Side::Client(goal(options, check.is_none())?);
    let own = Object::new();
    for name in ["allowHalfOpen", "highWaterMark", "signal", "ca", "session"] {
        let value = js::get_element(options, &js::JsString::from(name))?;
        own.define_value(name, value, Attributes::ALL);
    }
    let (socket, state) = create(&inner, &own.into(), side)?;
    let socket = &socket;
    put!(socket, "_rejectUnauthorized", rejects);
    state.rejects.set(rejects);
    state.link_value(|it| &it.options, options.clone());
    if let Some(callback) = callback {
        call!(socket, "once", js::string!("secureConnect"), callback);
    }
    let on_secure = classes()?.client.secure.clone();
    call!(socket, "once", js::string!("secure"), on_secure);
    let on_end = closure([socket, options], on_early_end);
    call!(socket, "prependListener", js::string!("end"), on_end);
    if js::to_boolean(&inner) {
        return Ok(socket.clone());
    }
    let timeout = get!(options, "timeout");
    if js::to_boolean(&timeout) {
        call!(socket, "setTimeout", timeout);
    }
    Ok(call!(socket, "connect", options.clone()))
}

/// Whether a client that `connect` made goes on after a handshake. The server gets the end of it
/// only then.
pub(super) fn agrees(socket: &Value, state: &State) -> Completion<bool> {
    let options = &state.options.get();
    if options.is_undefined() {
        return Ok(true);
    }
    let mut error = state.problem.get();
    if error.is_undefined()
        && let Some(check) = own_check(options)?
    {
        let host = host_of(options)?.into();
        let certificate = call!(socket, "getPeerCertificate", true);
        match js::call(&check, &Value::Undefined, &[host, certificate]) {
            Ok(own) => error = own,
            Err(thrown) => {
                call!(socket, "destroy", thrown.into_value());
                return Ok(false);
            }
        }
    }
    let is_good = !js::to_boolean(&error);
    put!(socket, "authorized", is_good);
    if !is_good {
        let code = get!(&error, "code");
        let shown = if js::to_boolean(&code) {
            code
        } else {
            get!(&error, "message")
        };
        put!(socket, "authorizationError", shown);
        if state.rejects.get() {
            call!(socket, "destroy", error);
        }
    }
    Ok(!is!(socket, "destroyed"))
}

/// The listener of clients for `secure`.
fn on_secure(call: &Call<'_>) -> Completion {
    let socket = call.this;
    emit!(socket, "secureConnect")?;
    if let Some(state) = secure_of!(socket) {
        state.tells_sessions.set(true);
        let name = state.name.get();
        if !name.is_undefined() {
            emit!(socket, "session", name)?;
        }
    }
    Ok(Value::Undefined)
}

/// The listener for the end of a connection that isn't secure yet.
fn on_early_end(call: &Call<'_>) -> Completion {
    let [socket, options] = call.values();
    if !is!(socket, "secureConnecting") || is!(socket, "_hadError") {
        return Ok(Value::Undefined);
    }
    put!(socket, "_hadError", true);
    let message = "Client network socket disconnected before secure TLS connection was established";
    let error = js::error_object(ErrorKind::Error, message);
    error.define_value("code", "ECONNRESET", Attributes::ALL);
    error.define_value("path", get!(options, "path"), Attributes::ALL);
    error.define_value("host", get!(options, "host"), Attributes::ALL);
    error.define_value("port", get!(options, "port"), Attributes::ALL);
    let address = get!(options, "localAddress");
    error.define_value("localAddress", address, Attributes::ALL);
    Ok(call!(socket, "destroy", error))
}
