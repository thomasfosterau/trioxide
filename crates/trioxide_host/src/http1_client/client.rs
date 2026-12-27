//! `http.ClientRequest`: a request and the response to it, on a connection of an `http.Agent`.

use std::cell::RefCell;

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, Face, Header, Instance, Object, Value,
};

use super::agent;
use crate::{
    access::{call, get, is, put},
    buffer,
    errors::{
        MAX_SAFE_INTEGER, abort_error, check_boolean, check_integer, check_string, invalid_type,
        out_of_range,
    },
    functions::{closure, is_function},
    hidden::state,
    http::{Event, Parser, ResponseHead, is_name},
    http1::{
        MAX_HEADER_SIZE, connection_reset, detail, entries,
        head::{Given, store_head},
        new_incoming,
        outgoing::{self, all_headers, flush, header, headers_sent},
        state::{OutgoingState, outgoing_of, own_outgoing},
        timeline,
    },
    net, optional,
    streams::{self, Class, Flow, constructed_by, emit, readable_of},
};

/// What a client keeps of a connection.
#[derive(Default)]
pub(super) struct Receiving {
    header: Header,
    face: Face,
    /// None between two requests.
    parser: RefCell<Option<Parser>>,
}

state!(Receiving, RECEIVING, RECEIVINGS, [], |_this, links| {});

macro_rules! receiving_of {
    ($socket:expr) => {
        js::instance_behind::<Receiving>(&js::get_v_at(
            $socket,
            js::site!(symbol RECEIVING.with(Clone::clone)),
        )?)
    };
}

/// The class, the listeners that all requests share, and the default agents.
struct Shared {
    request: Class,
    /// By name, `https` adds its own. Programs can replace them.
    agents: Value,
    data: Value,
    error: Value,
    end: Value,
    close: Value,
    drain: Value,
    request_timeout: Value,
    response_timeout: Value,
    response_end: Value,
    request_finish: Value,
}

thread_local! {
    static SHARED: std::cell::OnceCell<std::rc::Rc<Shared>> = const { std::cell::OnceCell::new() };
}

fn shared() -> Completion<std::rc::Rc<Shared>> {
    if let Some(shared) = SHARED.with(|own| own.get().cloned()) {
        return Ok(shared);
    }
    let options = js::object_literal(
        js::literal![
            js::key!("keepAlive"),
            js::key!("scheduling"),
            js::key!("timeout"),
            js::key!("proxyEnv")
        ],
        [
            true.into(),
            js::string!("lifo"),
            5000.into(),
            Value::Undefined,
        ],
    );
    let class = (&agent::class()?.constructor).into();
    let agent = js::evaluate_new(&class, &[options.into()], "Agent")?;
    let agents = Object::create(None);
    agents.define_value("http", agent, Attributes::ALL);
    let made = std::rc::Rc::new(Shared {
        request: make_class()?,
        agents: agents.into(),
        data: js::native_method("onData", 1, on_data),
        error: js::native_method("onError", 1, on_error),
        end: js::native_method("onEnd", 0, on_end),
        close: js::native_method("onClose", 0, on_close),
        drain: js::native_method("onDrain", 0, outgoing::on_drain),
        request_timeout: js::native_method("onRequestTimeout", 0, on_request_timeout),
        response_timeout: js::native_method("onResponseTimeout", 0, on_response_timeout),
        response_end: js::native_method("onResponseEnd", 0, on_response_end),
        request_finish: js::native_method("onRequestFinish", 0, on_request_finish),
    });
    Ok(SHARED.with(|own| own.get_or_init(|| made).clone()))
}

// Options

fn check_host(options: &Value, name: &str) -> Completion {
    let host = js::get_element(options, &js::JsString::from(name))?;
    if host.is_nullish() || matches!(host, Value::String(_)) {
        return Ok(host);
    }
    let expected = "of type string or one of undefined or null";
    Err(invalid_type(&format!("options.{name}"), expected, &host))
}

fn check_timeout(delay: &Value, name: &str) -> Completion<f64> {
    let Value::Number(number) = delay else {
        return Err(invalid_type(name, "of type number", delay));
    };
    let number = number.get();
    if number < 0.0 || !number.is_finite() {
        return Err(out_of_range(name, "a non-negative finite number", delay));
    }
    Ok(number.min(f64::from(i32::MAX)))
}

/// Sorts out the arguments: a URL, options and a callback, any of which can be missing.
pub(crate) fn normalize(call: &Call<'_>) -> Completion<(Value, Value)> {
    let input = call.borrowed(0);
    let exports = crate::url::exports(call)?;
    let class = get!(&exports, "URL");
    let url = if let Value::String(_) = input {
        js::evaluate_new(&class, std::slice::from_ref(input), "URL")?
    } else if input.as_object().is_some() && js::instanceof_operator(input, &class)? {
        input.clone()
    } else {
        return merge(Object::new().into(), input, call.borrowed(1));
    };
    let options = call!(&exports, "urlToHttpOptions", url);
    merge(options, call.borrowed(1), call.borrowed(2))
}

fn merge(own: Value, options: &Value, callback: &Value) -> Completion<(Value, Value)> {
    if is_function(options) {
        return Ok((own, options.clone()));
    }
    for (name, value) in entries(options)? {
        js::put_element(&own, &Value::from(name), value)?;
    }
    Ok((own, callback.clone()))
}

fn choose_agent(options: &Value, default_agent: &Value) -> Completion {
    let agent = get!(options, "agent");
    if js::is_strictly_equal(&agent, false) {
        let class = get!(default_agent, "constructor");
        return js::evaluate_new(&class, &[], "defaultAgent.constructor");
    }
    if agent.is_nullish() {
        let is_own = is_function(&get!(options, "createConnection"));
        return Ok(if is_own { agent } else { default_agent.clone() });
    }
    if is_function(&get!(&agent, "addRequest")) {
        return Ok(agent);
    }
    let expected = "one of Agent-like Object, undefined, or false";
    Err(invalid_type("options.agent", expected, &agent))
}

/// The value of the header `Host`.
fn host_header(host: &Value, port: &Value, default_port: &Value) -> Completion {
    let host = js::to_string(host)?.to_string();
    let is_address = host.matches(':').count() > 1 && !host.starts_with('[');
    let name = if is_address {
        format!("[{host}]")
    } else {
        host
    };
    if js::to_boolean(port) {
        let number = js::to_number(port)?;
        if !js::is_strictly_equal(number, default_port) {
            return Ok(format!("{name}:{}", js::to_string(port)?).into());
        }
    }
    Ok(name.into())
}

fn listen_for_abort(request: &Value, signal: &Value) -> Completion<()> {
    if signal.as_object().is_none_or(Object::is_callable)
        || !js::has_property_at(signal, js::site!("aborted"))?
    {
        return Err(invalid_type("signal", "an instance of AbortSignal", signal));
    }
    if is!(signal, "aborted") {
        call!(
            request,
            "destroy",
            abort_error(Some(&get!(signal, "reason")))?
        );
        return Ok(());
    }
    let abort = closure([request, signal], |call| {
        let [request, signal] = call.values();
        let error = abort_error(Some(&get!(signal, "reason")))?;
        Ok(call!(request, "destroy", error))
    });
    streams::on_abort_of(signal, &abort)?;
    let forget = closure([signal, &abort], |call| {
        let [signal, abort] = call.values();
        streams::off_abort_of(signal, abort)?;
        Ok(Value::Undefined)
    });
    call!(request, "once", js::string!("close"), forget);
    Ok(())
}

/// `new ClientRequest(url, options, callback)`.
fn construct(call: &Call<'_>) -> Completion {
    constructed_by(call, &shared()?.request, |request, _| start(request, call))
}

/// The first of some values that is true, or the last.
fn first_of<const N: usize>(values: [Value; N]) -> Value {
    let mut last = Value::Undefined;
    for value in values {
        last = value;
        if js::to_boolean(&last) {
            break;
        }
    }
    last
}

fn start(request: &Value, call: &Call<'_>) -> Completion<()> {
    let state = outgoing::start(request, &Value::Undefined)?;
    let (own, on_response) = &normalize(call)?;
    let default_agent = &first_of([get!(own, "_defaultAgent"), get!(&shared()?.agents, "http")]);
    let agent = &choose_agent(own, default_agent)?;
    put!(request, "agent", agent.clone());
    let has_agent = js::to_boolean(agent);
    let default_protocol = get!(default_agent, "protocol");
    let protocol = first_of([get!(own, "protocol"), default_protocol.clone()]);
    let agent_protocol = if has_agent {
        get!(agent, "protocol")
    } else {
        Value::Undefined
    };
    let expected = first_of([agent_protocol, default_protocol]);
    let path = first_of([get!(own, "path"), js::string!("/")]);
    let is_plain = |unit: u16| (0x21..=0xff).contains(&unit);
    if !js::to_string(&path)?
        .to_string()
        .encode_utf16()
        .all(is_plain)
    {
        let (code, text) = (
            "ERR_UNESCAPED_CHARACTERS",
            "Request path contains unescaped characters",
        );
        return Err(js::coded_error(ErrorKind::Type, code, text));
    }
    if !js::is_strictly_equal(&protocol, &expected) {
        let (protocol, expected) = (js::to_string(&protocol)?, js::to_string(&expected)?);
        let text = format!("Protocol \"{protocol}\" not supported. Expected \"{expected}\"");
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_INVALID_PROTOCOL",
            &text,
        ));
    }
    let agent_port = if has_agent {
        get!(agent, "defaultPort")
    } else {
        Value::Undefined
    };
    let default_port = first_of([get!(own, "defaultPort"), agent_port]);
    let given = Object::create(None);
    js::copy_data_properties(&given, own, &[js::key!("signal").clone()])?;
    let given = &Value::from(given);
    let port = first_of([get!(own, "port"), default_port.clone(), 80.into()]);
    put!(given, "port", port);
    let host = first_of([
        check_host(own, "hostname")?,
        check_host(own, "host")?,
        js::string!("localhost"),
    ]);
    put!(given, "host", host.clone());
    let has_defaults = !js::is_strictly_equal(&get!(own, "setDefaultHeaders"), false);
    state.is_connection_removed.set(!has_defaults);
    state.is_length_removed.set(!has_defaults);
    state.is_coding_removed.set(!has_defaults);
    put!(request, "socketPath", get!(own, "socketPath"));
    let timeout = get!(own, "timeout");
    if !timeout.is_undefined() {
        put!(request, "timeout", check_timeout(&timeout, "timeout")?);
    }
    let signal = get!(own, "signal");
    if js::to_boolean(&signal) {
        listen_for_abort(request, &signal)?;
    }
    let method = method_of(&get!(own, "method"))?;
    let has_body = !matches!(
        &*method,
        "GET" | "HEAD" | "DELETE" | "OPTIONS" | "TRACE" | "CONNECT"
    );
    put!(request, "method", method);
    take_checked(request, own)?;
    put!(request, "path", path);
    if js::to_boolean(on_response) {
        call!(
            request,
            "once",
            js::string!("response"),
            on_response.clone()
        );
    }
    js::put_values_at(
        request,
        js::run!(
            "useChunkedEncodingByDefault",
            "_isResponseEnded",
            "res",
            "aborted",
            "timeoutCb",
            "upgradeOrConnect",
            "maxHeadersCount",
            "reusedSocket",
            "host",
            "protocol"
        ),
        [
            has_body.into(),
            false.into(),
            Value::Null,
            false.into(),
            Value::Null,
            false.into(),
            Value::Null,
            false.into(),
            host,
            protocol,
        ],
    )?;
    if has_agent {
        // A connection that the agent won't use again needn't stay open.
        let has_most =
            matches!(get!(agent, "maxSockets"), Value::Number(it) if it.get().is_finite());
        let keeps_alive = is!(agent, "keepAlive") || has_most;
        put!(request, "shouldKeepAlive", keeps_alive);
        state.is_last.set(!keeps_alive);
    }
    set_headers(request, &state, own, given, &default_port)?;
    if has_agent {
        call!(agent, "addRequest", request.clone(), given.clone());
        return Ok(());
    }
    connect(request, &state, given)
}

fn method_of(method: &Value) -> Completion<String> {
    if method.is_nullish() {
        return Ok("GET".into());
    }
    let own = check_string(method, "options.method")?;
    if own.is_empty() {
        return Ok("GET".into());
    }
    if !is_name(own) {
        let text = format!("Method must be a valid HTTP token [\"{own}\"]");
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_INVALID_HTTP_TOKEN",
            &text,
        ));
    }
    Ok(own.to_string().to_ascii_uppercase())
}

/// Takes over the options that are only for reading the response.
fn take_checked(request: &Value, own: &Value) -> Completion<()> {
    let most = get!(own, "maxHeaderSize");
    if !most.is_undefined() {
        check_integer(&most, "maxHeaderSize", 0.0, MAX_SAFE_INTEGER)?;
    }
    put!(request, "maxHeaderSize", most);
    let is_lenient = get!(own, "insecureHTTPParser");
    if !is_lenient.is_undefined() {
        check_boolean(&is_lenient, "options.insecureHTTPParser")?;
    }
    put!(request, "insecureHTTPParser", is_lenient);
    let joins = get!(own, "joinDuplicateHeaders");
    if !joins.is_undefined() {
        check_boolean(&joins, "options.joinDuplicateHeaders")?;
    }
    put!(request, "joinDuplicateHeaders", joins);
    Ok(())
}

fn set_headers(
    request: &Value,
    state: &Instance<OutgoingState>,
    own: &Value,
    given: &Value,
    default_port: &Value,
) -> Completion<()> {
    let headers = get!(own, "headers");
    if js::is_array(&headers)? {
        return write_head(request, state, &Given::Others(&headers));
    }
    if js::to_boolean(&headers) {
        for (name, value) in entries(&headers)? {
            call!(request, "setHeader", name, value);
        }
    }
    let mut sets_host = get!(own, "setHost");
    if sets_host.is_undefined() {
        let has_defaults = !js::is_strictly_equal(&get!(own, "setDefaultHeaders"), false);
        sets_host = has_defaults.into();
    }
    let has = |name| header(state, name).is_some_and(|value| js::to_boolean(&value));
    if js::to_boolean(&sets_host) && !has("host") {
        let host = host_header(&get!(given, "host"), &get!(given, "port"), default_port)?;
        call!(request, "setHeader", js::string!("Host"), host);
    }
    let auth = get!(own, "auth");
    if js::to_boolean(&auth) && !has("authorization") {
        let text = js::to_string(&auth)?.to_string();
        let value = format!(
            "Basic {}",
            buffer::encode_base64(text.as_bytes(), buffer::BASE64, true)
        );
        call!(request, "setHeader", js::string!("Authorization"), value);
    }
    if has("expect") {
        write_head(request, state, &Given::Own)?;
    }
    Ok(())
}

fn write_head(
    request: &Value,
    state: &Instance<OutgoingState>,
    headers: &Given<'_>,
) -> Completion<()> {
    let method = js::to_string(&get!(request, "method"))?;
    let path = js::to_string(&get!(request, "path"))?;
    store_head(
        request,
        state,
        format!("{method} {path} HTTP/1.1\r\n"),
        headers,
    )
}

/// Connects without an agent.
fn connect(request: &Value, state: &OutgoingState, given: &Value) -> Completion<()> {
    state.is_last.set(true);
    put!(request, "shouldKeepAlive", false);
    let options = Object::new();
    js::copy_data_properties(&options, given, &[])?;
    let options = &Value::from(options);
    put!(options, "path", get!(given, "socketPath"));
    let create = get!(options, "createConnection");
    if !is_function(&create) {
        let socket = net::connect_by(std::slice::from_ref(options))?;
        call!(request, "onSocket", socket);
        return Ok(());
    }
    // The socket is returned, or this is called with it, or both.
    let once = Value::from(js::create_array_from_list([request.clone()]));
    let on_create = closure([&once], |call| {
        let [once] = call.values();
        let request = call!(once, "pop");
        if request.is_undefined() {
            return Ok(Value::Undefined);
        }
        let error = call.argument(0);
        if js::to_boolean(&error) {
            js::next_tick(move || emit!(&request, "error", error));
        } else {
            call!(&request, "onSocket", call.argument(1));
        }
        Ok(Value::Undefined)
    });
    match js::call(&create, options, &[options.clone(), on_create.clone()]) {
        Ok(socket) if js::to_boolean(&socket) => {
            js::call(&on_create, &Value::Undefined, &[Value::Null, socket])?;
        }
        Ok(_) => {}
        Err(error) => {
            js::call(&on_create, &Value::Undefined, &[error.into_value()])?;
        }
    }
    Ok(())
}

// Methods

fn finish(call: &Call<'_>) -> Completion {
    let request = call.this;
    emit!(request, "prefinish")?;
    if timeline("http")?.is_some() {
        let state = own_outgoing!(request);
        let part = |value: Value| Ok(js::to_string(&value)?.to_string());
        let url = format!(
            "{}//{}{}",
            part(get!(request, "protocol"))?,
            part(get!(request, "host"))?,
            part(get!(request, "path"))?
        );
        let keys = js::literal![js::key!("method"), js::key!("url"), js::key!("headers")];
        let parts = [get!(request, "method"), url.into(), all_headers(&state)];
        state.link_value(|it| &it.described, js::object_literal(keys, parts).into());
        state.started_at.set(Some(js::now()));
    }
    Ok(Value::Undefined)
}

fn implicit_header(call: &Call<'_>) -> Completion {
    if is!(call.this, "_header") {
        return Err(headers_sent("render"));
    }
    write_head(call.this, &own_outgoing!(call.this), &Given::Own)?;
    Ok(Value::Undefined)
}

fn abort(call: &Call<'_>) -> Completion {
    let request = call.this;
    if is!(request, "aborted") {
        return Ok(Value::Undefined);
    }
    put!(request, "aborted", true);
    let own = request.clone();
    js::next_tick(move || emit!(&own, "abort"));
    call!(request, "destroy");
    Ok(Value::Undefined)
}

fn destroy(call: &Call<'_>) -> Completion {
    let (request, error) = (call.this, call.argument(0));
    if is!(request, "destroyed") {
        return Ok(request.clone());
    }
    put!(request, "destroyed", true);
    let response = get!(request, "res");
    if !response.is_nullish() {
        call!(&response, "_dump");
    }
    own_outgoing!(request).link_value(|it| &it.errored, error.clone());
    let socket = get!(request, "socket");
    if !socket.is_nullish() {
        call!(&socket, "destroy", error);
    }
    Ok(request.clone())
}

fn set_timeout(call: &Call<'_>) -> Completion {
    let (request, callback) = (call.this, call.borrowed(1));
    if is!(request, "_isResponseEnded") {
        return Ok(request.clone());
    }
    listen_for_timeout(request)?;
    let delay = check_timeout(call.borrowed(0), "msecs")?.into();
    if js::to_boolean(callback) {
        call!(request, "once", js::string!("timeout"), callback.clone());
    }
    let set = closure([&delay], |call| {
        let [delay] = call.values();
        let socket = call.borrowed(0);
        if is!(socket, "connecting") {
            let later = closure([socket, delay], |call| {
                let [socket, delay] = call.values();
                Ok(call!(socket, "setTimeout", delay.clone()))
            });
            call!(socket, "once", js::string!("connect"), later);
        } else {
            call!(socket, "setTimeout", delay.clone());
        }
        Ok(Value::Undefined)
    });
    with_socket(request, &set)?;
    Ok(request.clone())
}

/// Calls a function with the socket of a request, as soon as it has one.
fn with_socket(request: &Value, act: &Value) -> Completion<()> {
    let socket = get!(request, "socket");
    if js::to_boolean(&socket) {
        js::call(act, &Value::Undefined, &[socket])?;
    } else {
        call!(request, "once", js::string!("socket"), act.clone());
    }
    Ok(())
}

/// Calls a method of the socket with some arguments, once it is connected.
fn when_connected(call: &Call<'_>, method: &Value, count: usize) -> Completion {
    let arguments = (0..count).map(|index| call.argument(index));
    let arguments = js::create_array_from_list(arguments).into();
    let act = closure([method, &arguments], |call| {
        let [method, arguments] = call.values();
        let socket = call.borrowed(0);
        let run = closure([socket, method, arguments], |call| {
            let [socket, method, arguments] = call.values();
            let own = js::get_element(socket, method)?;
            js::call(&own, socket, &js::create_list_from_array_like(arguments)?)
        });
        if is!(socket, "writable") {
            js::call(&run, &Value::Undefined, &[])?;
        } else {
            call!(socket, "once", js::string!("connect"), run);
        }
        Ok(Value::Undefined)
    });
    with_socket(call.this, &act)?;
    Ok(Value::Undefined)
}

fn on_request_timeout(call: &Call<'_>) -> Completion {
    let request = get!(call.this, "_httpMessage");
    if !request.is_nullish() {
        emit!(&request, "timeout")?;
    }
    Ok(Value::Undefined)
}

fn on_response_timeout(call: &Call<'_>) -> Completion {
    let request = get!(call.this, "_httpMessage");
    if !request.is_nullish() {
        let response = get!(&request, "res");
        if !response.is_nullish() {
            emit!(&response, "timeout")?;
        }
    }
    Ok(Value::Undefined)
}

fn listen_for_timeout(request: &Value) -> Completion<()> {
    if is!(request, "timeoutCb") {
        return Ok(());
    }
    // An agent takes it off again.
    let listener = shared()?.request_timeout.clone();
    put!(request, "timeoutCb", listener.clone());
    let socket = get!(request, "socket");
    if js::to_boolean(&socket) {
        call!(&socket, "once", js::string!("timeout"), listener);
    } else {
        let listen = closure([&listener], |call| {
            let [listener] = call.values();
            let event = js::string!("timeout");
            Ok(call!(call.borrowed(0), "once", event, listener.clone()))
        });
        call!(request, "on", js::string!("socket"), listen);
    }
    Ok(())
}

// The connection of a request

/// `onSocket(socket, error)`.
#[expect(clippy::unnecessary_wraps, reason = "as all functions")]
fn take_socket(call: &Call<'_>) -> Completion {
    let (request, socket, error) = (call.this.clone(), call.argument(0), call.argument(1));
    js::next_tick(move || {
        on_socket(&request, &socket, &error)?;
        Ok(Value::Undefined)
    });
    Ok(Value::Undefined)
}

fn on_socket(request: &Value, socket: &Value, error: &Value) -> Completion<()> {
    let has_error = js::to_boolean(error);
    if !is!(request, "destroyed") && !has_error {
        attach(request, socket)?;
        return flush(request);
    }
    put!(request, "destroyed", true);
    let reason = if has_error {
        error.clone()
    } else {
        own_outgoing!(request).errored.get()
    };
    if !js::to_boolean(socket) {
        return fail(request, reason);
    }
    if !has_error && is!(request, "agent") && !is!(socket, "destroyed") {
        emit!(socket, "free")?;
        return fail(request, reason);
    }
    call!(socket, "destroy", reason);
    let done = closure([request, error], |call| {
        let [request, error] = call.values();
        let mut reason = call.argument(0);
        if !reason.is_nullish() && js::is_text(&get!(&reason, "code"), "ERR_STREAM_PREMATURE_CLOSE")
        {
            reason = Value::Undefined;
        }
        fail(request, first_of([reason, error.clone()]))?;
        Ok(Value::Undefined)
    });
    streams::finished_once(socket, &done)
}

/// Ends a request that has no connection.
fn fail(request: &Value, mut reason: Value) -> Completion<()> {
    if !js::to_boolean(&reason) && !is!(request, "aborted") {
        reason = connection_reset("socket hang up");
    }
    if js::to_boolean(&reason) {
        emit!(request, "error", reason)?;
    }
    close(request)
}

fn close(request: &Value) -> Completion<()> {
    if let Some(state) = outgoing_of!(request) {
        state.is_closed.set(true);
    }
    emit!(request, "close")?;
    Ok(())
}

fn attach(request: &Value, socket: &Value) -> Completion<()> {
    put!(request, "socket", socket.clone());
    put!(socket, "_httpMessage", request.clone());
    let own = match receiving_of!(socket) {
        Some(own) => own,
        None => Receiving::default().put_into(socket),
    };
    let mut most = js::to_number(&get!(request, "maxHeaderSize"))?;
    if most.is_nan() || most <= 0.0 {
        most = MAX_HEADER_SIZE;
    }
    let method = js::to_string(&get!(request, "method"))?.to_string();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "saturates"
    )]
    let parser = Parser::of_response(most as usize, &method);
    *own.parser.borrow_mut() = Some(parser);
    let shared = shared()?;
    let consumes = net::can_consume(socket)?;
    if consumes {
        net::consume_with(socket, shared.data.clone())?;
    } else {
        call!(socket, "on", js::string!("data"), shared.data.clone());
    }
    call!(socket, "on", js::string!("error"), shared.error.clone());
    call!(socket, "on", js::string!("end"), shared.end.clone());
    call!(socket, "on", js::string!("close"), shared.close.clone());
    call!(socket, "on", js::string!("drain"), shared.drain.clone());
    if consumes && !is!(socket, "connecting") {
        net::read_on(socket)?;
    }
    let mut has_timeout = !get!(request, "timeout").is_undefined();
    let agent = get!(request, "agent");
    if !has_timeout && !agent.is_nullish() {
        let options = get!(&agent, "options");
        has_timeout = !options.is_nullish() && is!(&options, "timeout");
    }
    if has_timeout {
        listen_for_timeout(request)?;
    }
    emit!(request, "socket", socket.clone())?;
    Ok(())
}

/// Nothing more on the connection is for the request. Returns whether something was.
fn stop_parsing(socket: &Value) -> Completion<Option<Parser>> {
    let own = receiving_of!(socket);
    let Some(parser) = own.and_then(|own| own.parser.take()) else {
        return Ok(None);
    };
    let shared = shared()?;
    if net::can_consume(socket)? {
        net::consume_with(socket, Value::Null)?;
    } else {
        call!(
            socket,
            "removeListener",
            js::string!("data"),
            shared.data.clone()
        );
    }
    call!(
        socket,
        "removeListener",
        js::string!("end"),
        shared.end.clone()
    );
    call!(
        socket,
        "removeListener",
        js::string!("drain"),
        shared.drain.clone()
    );
    Ok(Some(parser))
}

fn stop_listening(socket: &Value) -> Completion<()> {
    let shared = shared()?;
    call!(
        socket,
        "removeListener",
        js::string!("close"),
        shared.close.clone()
    );
    call!(
        socket,
        "removeListener",
        js::string!("error"),
        shared.error.clone()
    );
    Ok(())
}

fn on_close(call: &Call<'_>) -> Completion {
    let socket = call.this;
    let request = &get!(socket, "_httpMessage");
    if request.is_nullish() {
        return Ok(Value::Undefined);
    }
    let response = get!(request, "res");
    put!(request, "destroyed", true);
    if js::to_boolean(&response) {
        if !is!(&response, "complete") {
            call!(&response, "destroy", connection_reset("aborted"));
        }
        close(request)?;
        if !is!(&response, "aborted") && is!(&response, "readable") {
            call!(&response, "push", Value::Null);
        }
    } else {
        hang_up(socket, request)?;
        close(request)?;
    }
    if let Some(state) = outgoing_of!(request) {
        drop(state.waiting.take());
    }
    finish_parsing(socket, request)?;
    Ok(Value::Undefined)
}

/// The connection ended without a response.
fn hang_up(socket: &Value, request: &Value) -> Completion<()> {
    if !is!(socket, "_hadError") {
        put!(socket, "_hadError", true);
        emit!(request, "error", connection_reset("socket hang up"))?;
    }
    Ok(())
}

fn on_error(call: &Call<'_>) -> Completion {
    let socket = call.this;
    let request = &get!(socket, "_httpMessage");
    if js::to_boolean(request) {
        put!(socket, "_hadError", true);
        emit!(request, "error", call.argument(0))?;
    }
    finish_parsing(socket, request)?;
    call!(socket, "destroy");
    Ok(Value::Undefined)
}

fn on_end(call: &Call<'_>) -> Completion {
    let socket = call.this;
    let request = &get!(socket, "_httpMessage");
    if !request.is_nullish() && !is!(request, "res") {
        hang_up(socket, request)?;
    }
    finish_parsing(socket, request)?;
    call!(socket, "destroy");
    Ok(Value::Undefined)
}

/// The end of the connection is the end of a response that doesn't say where it ends.
fn finish_parsing(socket: &Value, request: &Value) -> Completion<()> {
    if let Some(mut parser) = stop_parsing(socket)?
        && js::to_boolean(request)
    {
        handle(socket, request, parser.read(None, true))?;
    }
    Ok(())
}

fn on_data(call: &Call<'_>) -> Completion {
    let socket = call.this;
    let Some(own) = receiving_of!(socket) else {
        return Ok(Value::Undefined);
    };
    let events = js::with_bytes(call.borrowed(0), |bytes| {
        let mut parser = own.parser.borrow_mut();
        parser.as_mut().map(|parser| parser.read(Some(bytes), true))
    });
    if let Some(Some(events)) = events {
        handle(socket, &get!(socket, "_httpMessage"), events)?;
    }
    Ok(Value::Undefined)
}

fn handle(socket: &Value, request: &Value, events: Vec<Event>) -> Completion<()> {
    let mut events = events.into_iter().peekable();
    while let Some(event) = events.next() {
        match event {
            Event::Response(head) => {
                if is!(request, "res") {
                    // Nobody asked for a second response.
                    call!(socket, "destroy");
                    return Ok(());
                }
                let (status, stays_open, is_upgrade) =
                    (head.status, head.stays_open, head.is_upgrade);
                let response = response_of(socket, request, head)?;
                if is_upgrade {
                    let rest = match events.next() {
                        Some(Event::Upgrade(rest)) => rest,
                        _ => buffer::create(Vec::new()),
                    };
                    return on_upgrade(socket, request, response, rest);
                }
                if status < 200 && status != 101 {
                    on_information(request, &response)?;
                } else {
                    on_response(socket, request, &response, stays_open)?;
                }
            }
            Event::Body(bytes) => {
                let response = get!(request, "res");
                if !is!(&response, "_dumped") && !js::to_boolean(&call!(&response, "push", bytes)) {
                    if net::can_consume(socket)? {
                        net::stop_reading(socket)?;
                    } else {
                        call!(socket, "pause");
                    }
                }
            }
            Event::End(trailers) => {
                let response = get!(request, "res");
                put!(&response, "complete", true);
                put!(
                    &response,
                    "rawTrailers",
                    js::create_array_from_list(trailers)
                );
                if events.peek().is_none() {
                    stop_parsing(socket)?;
                }
                call!(&response, "push", Value::Null);
            }
            Event::Failed((code, message), _) => {
                let text = format!("Parse Error: {message}");
                let error = js::error_object(ErrorKind::Error, &text);
                error.define_value("code", code, Attributes::ALL);
                error.define_value("reason", message, Attributes::ALL);
                stop_parsing(socket)?;
                call!(socket, "destroy");
                put!(socket, "_hadError", true);
                emit!(request, "error", error.into())?;
                return Ok(());
            }
            Event::Request(_) | Event::Upgrade(_) => {}
        }
    }
    Ok(())
}

fn response_of(socket: &Value, request: &Value, head: ResponseHead) -> Completion {
    let response = new_incoming(socket)?;
    let version = if head.minor == 1 {
        js::string!("1.1")
    } else {
        js::string!("1.0")
    };
    put!(&response, "httpVersionMajor", 1);
    put!(&response, "httpVersionMinor", u32::from(head.minor));
    put!(&response, "httpVersion", version);
    let joins = get!(request, "joinDuplicateHeaders");
    put!(&response, "joinDuplicateHeaders", joins);
    let mut headers = head.headers;
    let most = get!(request, "maxHeadersCount");
    if !most.is_nullish() && js::is_greater_than(&most, 0.0)? {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "saturates"
        )]
        headers.truncate((js::to_number(&most)? * 2.0) as usize);
    }
    put!(&response, "rawHeaders", js::create_array_from_list(headers));
    put!(&response, "statusCode", u32::from(head.status));
    put!(&response, "statusMessage", head.reason);
    put!(&response, "upgrade", head.is_upgrade);
    Ok(response)
}

fn on_information(request: &Value, response: &Value) -> Completion<()> {
    if js::is_strictly_equal(&get!(response, "statusCode"), 100.0) {
        emit!(request, "continue")?;
    }
    let keys = js::literal![
        js::key!("statusCode"),
        js::key!("statusMessage"),
        js::key!("httpVersion"),
        js::key!("httpVersionMajor"),
        js::key!("httpVersionMinor"),
        js::key!("headers"),
        js::key!("rawHeaders")
    ];
    let parts = [
        get!(response, "statusCode"),
        get!(response, "statusMessage"),
        get!(response, "httpVersion"),
        get!(response, "httpVersionMajor"),
        get!(response, "httpVersionMinor"),
        get!(response, "headers"),
        get!(response, "rawHeaders"),
    ];
    emit!(
        request,
        "information",
        js::object_literal(keys, parts).into()
    )?;
    Ok(())
}

fn on_upgrade(socket: &Value, request: &Value, response: Value, rest: Value) -> Completion<()> {
    put!(request, "res", response.clone());
    let listener = get!(request, "timeoutCb");
    if js::to_boolean(&listener) {
        call!(socket, "removeListener", js::string!("timeout"), listener);
    }
    stop_parsing(socket)?;
    let is_connect = js::is_text(&get!(request, "method"), "CONNECT");
    let event = if is_connect {
        js::string!("connect")
    } else {
        js::string!("upgrade")
    };
    if js::is_strictly_equal(&call!(request, "listenerCount", event.clone()), 0.0) {
        call!(socket, "destroy");
        return Ok(());
    }
    put!(request, "upgradeOrConnect", true);
    emit!(socket, "agentRemove")?;
    stop_listening(socket)?;
    put!(socket, "_httpMessage", Value::Null);
    if let Some(state) = readable_of!(socket) {
        state.flowing.set(Flow::Unknown);
    }
    call!(request, "emit", event, response, socket.clone(), rest);
    put!(request, "destroyed", true);
    close(request)
}

fn on_response(
    socket: &Value,
    request: &Value,
    response: &Value,
    stays_open: bool,
) -> Completion<()> {
    if !stays_open {
        put!(request, "shouldKeepAlive", false);
    }
    if let Some(state) = outgoing_of!(request)
        && let Some(started_at) = state.started_at.take()
    {
        let described = state.described.get();
        state.link_value(|it| &it.described, Value::Undefined);
        let detail = detail(described, response, get!(response, "headers"))?;
        let timeline = optional::part(&js::text!("timeline"));
        call!(
            &timeline,
            "finish",
            "HttpClient",
            "http",
            started_at,
            detail
        );
    }
    put!(request, "res", response.clone());
    put!(response, "req", request.clone());
    let shared = shared()?;
    call!(
        response,
        "on",
        js::string!("end"),
        shared.response_end.clone()
    );
    call!(
        request,
        "on",
        js::string!("finish"),
        shared.request_finish.clone()
    );
    call!(
        socket,
        "on",
        js::string!("timeout"),
        shared.response_timeout.clone()
    );
    // Without a listener nobody can read the body.
    if is!(request, "aborted") || !js::to_boolean(&emit!(request, "response", response.clone())?) {
        call!(response, "_dump");
    }
    Ok(())
}

fn on_response_end(call: &Call<'_>) -> Completion {
    let request = &get!(call.this, "req");
    let socket = get!(request, "socket");
    if js::to_boolean(&socket) {
        let shared = shared()?;
        let event = js::string!("timeout");
        if is!(request, "timeoutCb") {
            let listener = shared.request_timeout.clone();
            call!(&socket, "removeListener", event.clone(), listener);
        }
        call!(
            &socket,
            "removeListener",
            event,
            shared.response_timeout.clone()
        );
    }
    put!(request, "_isResponseEnded", true);
    if !is!(request, "shouldKeepAlive") {
        if is!(&socket, "writable") {
            if is_function(&get!(&socket, "destroySoon")) {
                call!(&socket, "destroySoon");
            } else {
                call!(&socket, "end");
            }
        }
    } else if is!(request, "writableFinished") && !is!(call.this, "aborted") {
        release(request)?;
    }
    Ok(Value::Undefined)
}

/// The response can end before the request does.
fn on_request_finish(call: &Call<'_>) -> Completion {
    let request = call.this;
    if is!(request, "shouldKeepAlive")
        && is!(request, "_isResponseEnded")
        && !is!(request, "destroyed")
    {
        release(request)?;
    }
    Ok(Value::Undefined)
}

/// Gives the connection back to the agent.
fn release(request: &Value) -> Completion<()> {
    let socket = &get!(request, "socket");
    let listener = get!(request, "timeoutCb");
    if js::to_boolean(&listener) {
        call!(socket, "setTimeout", 0, listener);
        put!(request, "timeoutCb", Value::Null);
    }
    stop_parsing(socket)?;
    stop_listening(socket)?;
    // The program's own listeners come first.
    let own = request.clone();
    js::next_tick(move || {
        close(&own)?;
        let socket = get!(&own, "socket");
        if !socket.is_nullish() {
            emit!(&socket, "free")?;
        }
        Ok(Value::Undefined)
    });
    put!(request, "destroyed", true);
    let response = get!(request, "res");
    if js::to_boolean(&response) {
        put!(&response, "socket", Value::Null);
    }
    Ok(())
}

fn make_class() -> Completion<Class> {
    let parent = &crate::http1::classes()?.outgoing.constructor;
    let (constructor, prototype) = js::native_class("ClientRequest", 3, Some(parent), construct)?;
    prototype.define_functions(&[
        ("_finish", 0, finish),
        ("_implicitHeader", 0, implicit_header),
        ("abort", 0, abort),
        ("destroy", 1, destroy),
        ("onSocket", 2, take_socket),
        ("setTimeout", 2, set_timeout),
        ("clearTimeout", 1, |call| {
            Ok(call!(call.this, "setTimeout", 0, call.argument(0)))
        }),
        ("setNoDelay", 1, |call| {
            when_connected(call, &js::string!("setNoDelay"), 1)
        }),
        ("setSocketKeepAlive", 2, |call| {
            when_connected(call, &js::string!("setKeepAlive"), 2)
        }),
    ]);
    Ok(Class {
        constructor,
        prototype,
    })
}

/// `new ClientRequest(…)`
pub(crate) fn new_request(arguments: &[Value]) -> Completion {
    let class = (&shared()?.request.constructor).into();
    js::evaluate_new(&class, arguments, "ClientRequest")
}

/// The global agents by name.
#[cfg(feature = "https")]
pub(crate) fn agents() -> Completion {
    Ok(shared()?.agents.clone())
}

fn request(call: &Call<'_>) -> Completion {
    new_request(&[call.argument(0), call.argument(1), call.argument(2)])
}

/// `node:http`'s client.
pub(super) fn make_exports(_: &Call<'_>) -> Completion<Object> {
    let shared = shared()?;
    let exports = Object::new();
    exports.define_value("Agent", &agent::class()?.constructor, Attributes::ALL);
    exports.define_value(
        "ClientRequest",
        &shared.request.constructor,
        Attributes::ALL,
    );
    exports.define_value("agents", shared.agents.clone(), Attributes::ALL);
    exports.define_functions(&[
        ("get", 3, |call| {
            let own = request(call)?;
            call!(&own, "end");
            Ok(own)
        }),
        ("request", 3, request),
    ]);
    let agent = get!(&shared.agents, "http");
    exports.define_value("globalAgent", agent, Attributes::ALL);
    Ok(exports)
}
