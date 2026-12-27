//! The servers of `node:http2`: their streams, their sessions and `createServer`.

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, JsString, Object, Symbol, Value,
};

use super::{
    classes,
    compat::on_server_stream,
    errors::{self, check_optional_array, check_optional_object},
    headers::{Purpose, SENSITIVE, authority_of, sensitive_of, write_headers},
    protocol::{frame::Fault, session::Session as Protocol},
    settings::{check_settings, take_custom_ids},
    state::{Session, Stream, bare_copy_of, copy_of},
};
use crate::{
    access::{call, get, is, put},
    buffer,
    common::{self, is_function, is_object},
    errors::{
        check_function, check_integer, check_string, invalid_type, invalid_value, out_of_range,
    },
    functions::closure,
    http::date_now,
    http1::lower,
    net, optional,
    streams::{Class, constructed_by, emit},
};

/// The longest value of the frames for origins, with the origin of the first.
const LONGEST_VALUE: usize = 16382;
const UINT32: f64 = 4_294_967_295.0;

thread_local! {
    /// The key of the options of a server.
    static OPTIONS: Symbol = Symbol::new(Some("options".into()));
}

/// The options of a server, which are the library's own object.
pub(crate) fn options_of(server: &Value) -> Completion {
    js::get_v_at(server, js::site!(symbol OPTIONS.with(Clone::clone)))
}

/// What servers and their streams listen with, by functions that all of them share.
pub(super) struct Listeners {
    new_listener: Value,
    stream: Value,
    connection: Value,
}

impl Listeners {
    pub(super) fn new() -> Self {
        Self {
            new_listener: js::native_method("setUp", 1, on_new_listener),
            stream: js::native_method("", 4, |call| {
                on_server_stream(call.this, call.arguments)?;
                Ok(Value::Undefined)
            }),
            connection: js::native_method("", 1, |call| {
                serve(call.this, call.borrowed(0))?;
                Ok(Value::Undefined)
            }),
        }
    }
}

// Headers

/// Whether responses with this status have no body.
fn has_no_body(status: i32) -> bool {
    matches!(status, 204 | 205 | 304)
}

fn check_response(headers: &Value, status: i32) -> Completion<()> {
    if !(200..=599).contains(&status) {
        return Err(errors::invalid_status(&status.to_string()));
    }
    let sensitive = sensitive_of(headers)?;
    if !sensitive.is_undefined() && !js::is_array(&sensitive)? {
        let name = "headers[http2.neverIndex]";
        return Err(invalid_value(name, &sensitive, "is invalid"));
    }
    Ok(())
}

/// Whether a response gets a date: the option `sendDate`.
fn sends_date(options: &Value) -> Completion<bool> {
    let own = get!(options, "sendDate");
    Ok(own.is_nullish() || js::to_boolean(&own))
}

fn status_or_ok(status: &Value) -> Completion<i32> {
    Ok(match js::to_int32(status)? {
        0 => 200,
        status => status,
    })
}

/// A response's headers from an object, with a status and a date. Returns the status too.
fn response_headers(given: &Value, options: &Value) -> Completion<(Value, i32)> {
    errors::check_optional(given, "headers", "an instance of Object or Array")?;
    let headers = Object::create(None);
    if !given.is_undefined() {
        for name in js::object_names(given)? {
            headers.define_value(&name, js::get_element(given, &name)?, Attributes::ALL);
        }
        let sensitive = sensitive_of(given)?;
        headers.define_value(SENSITIVE.with(Clone::clone), sensitive, Attributes::ALL);
    }
    let headers = Value::from(headers);
    let status = status_or_ok(&get!(&headers, ":status"))?;
    put!(&headers, ":status", status);
    if sends_date(options)? && get!(&headers, "date").is_nullish() {
        put!(&headers, "date", date_now());
    }
    check_response(&headers, status)?;
    Ok((headers, status))
}

/// The same with a list of names and values in turn, which this adds to.
fn fill_response_list(headers: &Value, options: &Value) -> Completion<i32> {
    let mut status = 0;
    let mut has_date = false;
    for pair in js::create_list_from_array_like(headers)?.chunks(2) {
        let name = lower(&js::to_string(&pair[0])?);
        match name.as_ascii() {
            Some(":status") => status = js::to_int32(pair.get(1).unwrap_or(&Value::Undefined))?,
            Some("date") => has_date = true,
            _ => {}
        }
    }
    if status == 0 {
        status = 200;
        call!(headers, "unshift", js::string!(":status"), status);
    }
    if !has_date && sends_date(options)? {
        call!(headers, "push", js::string!("date"), date_now());
    }
    check_response(headers, status)?;
    Ok(status)
}

// Streams

/// Makes the object of a stream that a client opened.
pub(super) fn accept(
    session: &Session,
    id: u32,
    headers: &Value,
    is_end: bool,
) -> Completion<Stream> {
    let stream = new_stream(session, id, headers)?;
    if is_end {
        stream.push_end()?;
    }
    if js::is_text(&get!(headers, ":method"), "HEAD") {
        // Its response has no body.
        stream.end()?;
        stream.state.is_head_request.set(true);
    }
    Ok(stream)
}

fn new_stream(session: &Session, id: u32, headers: &Value) -> Completion<Stream> {
    let stream = Stream::new(&classes()?.server_stream, session, Some(id))?;
    let state = &stream.state;
    state.link_value(|it| &it.scheme, get!(headers, ":scheme"));
    state.link_value(|it| &it.authority, authority_of(headers)?);
    Ok(stream)
}

fn is_push_allowed(stream: &Stream) -> Completion<bool> {
    if stream.is_over()? {
        return Ok(false);
    }
    let Some(session) = stream.session()? else {
        return Ok(false);
    };
    let is_open = !session.state.is_closed.get() && !session.state.is_destroyed.get();
    Ok(is_open && session.protocol(|protocol| protocol.remote.enable_push != 0))
}

/// `pushStream(headers, options, callback)`.
fn push_stream(call: &Call<'_>) -> Completion {
    let (stream, given) = (Stream::this(call.this)?, call.borrowed(0));
    if !is_push_allowed(&stream)? {
        return Err(errors::push_disabled());
    }
    let id = stream.state.id.get().unwrap_or(0);
    if id.is_multiple_of(2) {
        return Err(errors::nested_push());
    }
    stream.refresh()?;
    let (options, callback) = if is_function(call.borrowed(1)) {
        (&Value::Undefined, call.borrowed(1))
    } else {
        (call.borrowed(1), call.borrowed(2))
    };
    check_function(callback, "callback")?;
    check_optional_object(options, "options")?;
    check_optional_object(given, "headers")?;
    let headers = &Value::from(bare_copy_of(given)?);
    if get!(headers, ":method").is_nullish() {
        put!(headers, ":method", js::string!("GET"));
    }
    if authority_of(headers)?.is_undefined() {
        put!(headers, ":authority", stream.state.authority.get());
    }
    if get!(headers, ":scheme").is_nullish() {
        put!(headers, ":scheme", stream.state.scheme.get());
    }
    if get!(headers, ":path").is_nullish() {
        put!(headers, ":path", js::string!("/"));
    }
    let is_head = js::is_text(&get!(headers, ":method"), "HEAD");
    let own = write_headers(headers, Purpose::Request)?;
    let Some(session) = stream.session()? else {
        return Err(errors::invalid_stream());
    };
    let pushed = session.with(|protocol: &mut Protocol| Some(protocol.push(id, own)));
    let callback = callback.clone();
    let promised = match pushed.unwrap_or(Err(Fault::SessionClosing)) {
        Ok(promised) => promised,
        Err(fault) => {
            let error = match fault {
                Fault::NoStreamId => errors::out_of_streams().into_value(),
                Fault::StreamClosed => errors::invalid_stream().into_value(),
                fault => errors::fault(fault)?,
            };
            js::next_tick(move || js::call(&callback, &Value::Undefined, &[error]));
            return Ok(Value::Undefined);
        }
    };
    let own = new_stream(&session, promised, headers)?;
    own.state.link_value(|it| &it.sent_headers, headers.clone());
    // Nothing is received in it.
    own.push_end()?;
    if is_head || !options.is_undefined() && is!(options, "endStream") {
        own.end()?;
    }
    if is_head {
        own.state.is_head_request.set(true);
    }
    let arguments = [Value::Null, own.object, headers.clone(), 0.into()];
    js::next_tick(move || js::call(&callback, &Value::Undefined, &arguments));
    Ok(Value::Undefined)
}

/// Throws if a stream can't have a response any more.
fn check_answerable(stream: &Stream) -> Completion<()> {
    if stream.is_over()? {
        return Err(errors::invalid_stream());
    }
    if stream.state.are_headers_sent.get() {
        return Err(errors::headers_sent());
    }
    Ok(())
}

/// `respond(headers, options)`, which is also what a write before a response does.
pub(super) fn respond(stream: &Stream, given: &Value, options: &Value) -> Completion<()> {
    check_answerable(stream)?;
    check_optional_object(options, "options")?;
    let (ends, has_trailers) = if options.is_undefined() {
        (false, false)
    } else {
        (is!(options, "endStream"), is!(options, "waitForTrailers"))
    };
    let empty = Object::new().into();
    let options = if options.is_undefined() {
        &empty
    } else {
        options
    };
    stream.refresh()?;
    let state = &stream.state;
    if has_trailers {
        state.has_trailers.set(true);
    }
    let (headers, status) = if js::is_array(given)? {
        let status = fill_response_list(given, options)?;
        state.link_value(|it| &it.raw_headers, given.clone());
        (given.clone(), status)
    } else {
        let (headers, status) = response_headers(given, options)?;
        state.link_value(|it| &it.sent_headers, headers.clone());
        (headers, status)
    };
    let headers = write_headers(&headers, Purpose::Response)?;
    state.are_headers_sent.set(true);
    if ends || has_no_body(status) || state.is_head_request.get() {
        stream.end()?;
    }
    stream.send_response(headers, ends, has_trailers)
}

/// Prepares what the methods for files share. Returns the options and the headers.
pub(crate) fn prepare_file(
    stream: &Stream,
    given: &Value,
    options: &Value,
) -> Completion<(Value, Value)> {
    check_optional_object(options, "options")?;
    let own = Value::from(copy_of(options)?);
    for name in ["offset", "length", "statCheck"] {
        let value = common::get(&own, name)?;
        let is_right = match &value {
            Value::Undefined => true,
            Value::Number(_) => name != "statCheck",
            value => name == "statCheck" && is_function(value),
        };
        if !is_right {
            let name = format!("options.{name}");
            return Err(invalid_value(&name, &value, "is invalid"));
        }
    }
    if is!(&own, "waitForTrailers") {
        stream.state.has_trailers.set(true);
    }
    stream.refresh()?;
    let (headers, status) = response_headers(given, &own)?;
    if has_no_body(status) || stream.state.is_head_request.get() {
        return Err(errors::payload_forbidden(&status.to_string()));
    }
    Ok((own, headers))
}

/// Answers with a file, which only programs that name the method can.
fn respond_with(call: &Call<'_>, name: &str) -> Completion {
    check_answerable(&Stream::this(call.this)?)?;
    let api = format!("http2stream.{name}()");
    let files = optional::required_part(&js::text!("http2Files"), &api)?;
    js::call(&common::get(&files, name)?, call.this, call.arguments)?;
    Ok(Value::Undefined)
}

/// `additionalHeaders(headers)`.
fn additional_headers(call: &Call<'_>) -> Completion {
    let (stream, given) = (Stream::this(call.this)?, call.borrowed(0));
    let state = &stream.state;
    if stream.is_over()? {
        return Err(errors::invalid_stream());
    }
    if state.are_headers_sent.get() {
        return Err(errors::headers_after_respond());
    }
    check_optional_object(given, "headers")?;
    let headers = Value::from(bare_copy_of(given)?);
    let status = get!(&headers, ":status");
    if !status.is_nullish() {
        let status = js::to_int32(&status)?;
        put!(&headers, ":status", status);
        if status == 101 {
            return Err(errors::switching_protocols());
        }
        if !(100..200).contains(&status) {
            return Err(errors::invalid_info_status(&status.to_string()));
        }
    }
    stream.refresh()?;
    let own = write_headers(&headers, Purpose::Response)?;
    let mut sent = state.sent_info.get();
    if sent.is_undefined() {
        sent = js::create_array_from_list([]).into();
        state.link_value(|it| &it.sent_info, sent.clone());
    }
    call!(&sent, "push", headers);
    stream.send_info(own)?;
    Ok(Value::Undefined)
}

pub(super) fn make_stream_class(parent: &Class) -> Completion<Class> {
    let (constructor, prototype) =
        js::native_class("ServerHttp2Stream", 0, Some(&parent.constructor), |_| {
            Err(common::illegal_constructor())
        })?;
    prototype.define_accessor(
        "pushAllowed",
        |call| Ok(is_push_allowed(&Stream::this(call.this)?)?.into()),
        None,
        Attributes::CONFIGURABLE,
    );
    prototype.define_methods(&[
        ("pushStream", 1, push_stream),
        ("respond", 2, |call| {
            let stream = Stream::this(call.this)?;
            respond(&stream, call.borrowed(0), call.borrowed(1))?;
            Ok(Value::Undefined)
        }),
        ("respondWithFD", 3, |call| {
            respond_with(call, "respondWithFD")
        }),
        ("respondWithFile", 3, |call| {
            respond_with(call, "respondWithFile")
        }),
        ("additionalHeaders", 1, additional_headers),
    ]);
    Ok(Class {
        constructor,
        prototype,
    })
}

// Sessions

fn new_session(options: Value, socket: &Value, server: Value) -> Completion<Session> {
    let session = Session::new(&classes()?.server_session, true, options, socket)?;
    session.state.link_value(|it| &it.server, server);
    Ok(session)
}

/// The origin of something that has one.
fn origin_of(value: &Value) -> Completion {
    if let Value::String(text) = value {
        return Ok(crate::url::origin_of(text)?.into());
    }
    if value.as_object().is_some() {
        return Ok(get!(value, "origin"));
    }
    Ok(Value::Undefined)
}

fn latin1(text: &JsString) -> Vec<u8> {
    let mut bytes = Vec::new();
    buffer::append(&mut bytes, &text.clone().into(), &js::string!("latin1"));
    bytes
}

/// Whether a text can be the value of the frames for alternative services.
fn is_alternative(text: &JsString) -> bool {
    (0..text.len())
        .filter_map(|index| text.code_unit_at(index))
        .all(|unit| matches!(unit, 0x09 | 0x20..=0x5b | 0x5d..=0x7e | 0x80..=0xff))
}

/// `altsvc(value, originOrStream)`.
fn send_alternative(call: &Call<'_>) -> Completion {
    let (session, value) = (usable(call)?, call.borrowed(0));
    let (mut id, mut origin) = (0, JsString::empty());
    match call.borrowed(1) {
        Value::Undefined => {}
        given @ Value::Number(number) => {
            id = js::to_uint32(given)?;
            if id == 0 || !js::is_strictly_equal(given, f64::from(id)) || number.get() < 0.0 {
                let range = "> 0 && < 4294967296";
                return Err(out_of_range("originOrStream", range, given));
            }
        }
        given => {
            let Value::String(own) = origin_of(given)? else {
                let expected = "one of type string, number, or object or an instance of URL";
                return Err(invalid_type("originOrStream", expected, given));
            };
            if own.is_empty() || own.as_ascii() == Some("null") {
                return Err(errors::alternative_origin());
            }
            origin = own;
        }
    }
    let value = check_string(value, "alt")?;
    if !is_alternative(value) {
        let message = "Invalid character in alt";
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_INVALID_CHAR",
            message,
        ));
    }
    if value.len() + origin.len() > LONGEST_VALUE {
        return Err(errors::alternative_length());
    }
    let (origin, value) = (latin1(&origin), latin1(value));
    session.with(|protocol| protocol.send_alternative(id, origin, value));
    Ok(Value::Undefined)
}

/// `origin(...origins)`.
fn send_origins(call: &Call<'_>) -> Completion {
    let session = usable(call)?;
    if call.arguments.is_empty() {
        return Ok(Value::Undefined);
    }
    let mut origins = Vec::new();
    let mut length = 0;
    for given in call.arguments {
        let origin = if is_object(given) || matches!(given, Value::String(_)) {
            origin_of(given)?
        } else {
            given.clone()
        };
        let origin = check_string(&origin, "origin")?;
        if origin.as_ascii() == Some("null") {
            return Err(errors::invalid_origin());
        }
        length += origin.len();
        origins.push(latin1(origin));
    }
    if length > LONGEST_VALUE {
        return Err(errors::origin_length());
    }
    session.with(|protocol| protocol.send_origins(origins));
    Ok(Value::Undefined)
}

fn usable(call: &Call<'_>) -> Completion<Session> {
    let session = Session::this(call.this)?;
    if session.state.is_destroyed.get() {
        return Err(errors::invalid_session());
    }
    Ok(session)
}

pub(super) fn make_session_class(parent: &Class) -> Completion<Class> {
    let (constructor, prototype) =
        js::native_class("ServerHttp2Session", 3, Some(&parent.constructor), |_| {
            Err(common::illegal_constructor())
        })?;
    prototype.define_accessor(
        "server",
        |call| Ok(Session::this(call.this)?.state.server.get()),
        None,
        Attributes::CONFIGURABLE,
    );
    prototype.define_methods(&[("altsvc", 2, send_alternative), ("origin", 0, send_origins)]);
    Ok(Class {
        constructor,
        prototype,
    })
}

// Servers

/// Passes an event of a session on to its server.
macro_rules! pass_on {
    ($session:expr, $server:expr, $name:literal) => {
        let pass = closure([$server], |call| {
            let [server] = call.values();
            let arguments: Vec<_> = std::iter::once(js::string!($name))
                .chain(call.arguments.iter().cloned())
                .collect();
            js::Method::member(server, js::site!("emit"))?.call(&arguments, "server.emit")
        });
        call!($session, "on", js::string!($name), pass);
    };
}

/// Turns the socket of a new connection into a session.
pub(crate) fn serve(server: &Value, socket: &Value) -> Completion<()> {
    let session = new_session(options_of(server)?, socket, server.clone())?.object;
    pass_on!(&session, server, "stream");
    let on_error = closure([server, &session], |call| {
        let [server, session] = call.values();
        emit!(server, "sessionError", call.argument(0), session.clone())
    });
    call!(&session, "on", js::string!("error"), on_error);
    pass_on!(&session, server, "priority");
    let timeout = get!(server, "timeout");
    if js::to_boolean(&timeout) {
        let on_timeout = closure([server, &session], |call| {
            let [server, session] = call.values();
            let state = Session::this(session)?.state;
            if !state.is_destroyed.get()
                && !state.is_closed.get()
                && !js::to_boolean(&emit!(server, "timeout", session.clone())?)
            {
                call!(session, "destroy");
            }
            Ok(Value::Undefined)
        });
        call!(&session, "setTimeout", timeout, on_timeout);
    }
    emit!(server, "session", session)?;
    Ok(())
}

/// Checks and copies the options of a server.
pub(crate) fn checked_options(given: &Value) -> Completion {
    check_optional_object(given, "options")?;
    let own = copy_of(given)?;
    let options = Value::from(&own);
    let settings = get!(&options, "settings");
    check_optional_object(&settings, "options.settings")?;
    put!(&options, "settings", copy_of(&settings)?);
    let custom = get!(&options, "remoteCustomSettings");
    check_optional_array(&custom, "options.remoteCustomSettings")?;
    take_custom_ids(&own)?;
    for name in [
        "maxSessionInvalidFrames",
        "maxSessionRejectedStreams",
        "unknownProtocolTimeout",
    ] {
        let value = common::get(&options, name)?;
        if !value.is_undefined() {
            check_integer(&value, name, 0.0, UINT32)?;
        }
    }
    if get!(&options, "unknownProtocolTimeout").is_nullish() {
        put!(&options, "unknownProtocolTimeout", 10_000);
    }
    let classes = classes()?;
    if !is!(&options, "Http2ServerRequest") {
        let class = &classes.request.constructor;
        put!(&options, "Http2ServerRequest", class);
    }
    if !is!(&options, "Http2ServerResponse") {
        let class = &classes.response.constructor;
        put!(&options, "Http2ServerResponse", class);
    }
    Ok(options)
}

/// Requests and responses are only made for programs that listen for them.
fn on_new_listener(call: &Call<'_>) -> Completion {
    if js::is_text(call.borrowed(0), "request") {
        let listener = call.function;
        call!(
            call.this,
            "removeListener",
            js::string!("newListener"),
            listener
        );
        let on_stream = classes()?.server_listeners.stream.clone();
        call!(call.this, "on", js::string!("stream"), on_stream);
    }
    Ok(Value::Undefined)
}

/// Sets a server up.
pub(crate) fn initialize(server: &Value, options: Value, on_request: &Value) -> Completion<()> {
    if let Value::Object(server) = server {
        server.define_value(OPTIONS.with(Clone::clone), options, Attributes::HIDDEN);
    }
    put!(server, "timeout", 0);
    let on_new_listener = classes()?.server_listeners.new_listener.clone();
    call!(server, "on", js::string!("newListener"), on_new_listener);
    if is_function(on_request) {
        call!(server, "on", js::string!("request"), on_request.clone());
    }
    Ok(())
}

/// The methods that servers have with and without TLS.
pub(crate) fn define_methods(prototype: &Object) {
    prototype.define_functions(&[
        ("setTimeout", 2, |call| {
            let (server, callback) = (call.this, call.borrowed(1));
            put!(server, "timeout", call.argument(0));
            if !callback.is_undefined() {
                check_function(callback, "callback")?;
                call!(server, "on", js::string!("timeout"), callback.clone());
            }
            Ok(server.clone())
        }),
        ("updateSettings", 1, |call| {
            let given = call.borrowed(0);
            check_optional_object(given, "settings")?;
            check_settings(given)?;
            let options = options_of(call.this)?;
            let settings = copy_of(&get!(&options, "settings"))?;
            js::copy_data_properties(&settings, given, &[])?;
            put!(&options, "settings", settings);
            Ok(Value::Undefined)
        }),
    ]);
}

fn construct(call: &Call<'_>) -> Completion {
    let classes = classes()?;
    constructed_by(call, &classes.server, |server, given| {
        let options = checked_options(given)?;
        let on_connection = &classes.server_listeners.connection;
        net::start_server(server, &options, on_connection)?;
        initialize(server, options, call.borrowed(1))
    })
}

/// What happens when a listener returns a promise that is rejected.
fn on_rejection(call: &Call<'_>) -> Completion {
    let (error, event) = (call.borrowed(0), call.borrowed(1));
    if js::is_text(event, "stream") {
        let stream = call.borrowed(2);
        if is!(stream, "sentHeaders") {
            call!(stream, "destroy", error.clone());
        } else {
            let headers = Object::new();
            headers.define_value(":status", 500, Attributes::ALL);
            call!(stream, "respond", headers);
            call!(stream, "end");
        }
    } else if js::is_text(event, "request") {
        let response = call.borrowed(3);
        if is!(response, "headersSent") || is!(response, "finished") {
            call!(response, "destroy");
            return Ok(Value::Undefined);
        }
        for name in js::create_list_from_array_like(&call!(response, "getHeaderNames"))? {
            call!(response, "removeHeader", name);
        }
        put!(response, "statusCode", 500);
        call!(response, "end", js::string!("Internal Server Error"));
    } else if js::is_text(event, "connection") {
        call!(call.borrowed(2), "destroy", error.clone());
    } else {
        emit!(call.this, "error", error.clone())?;
    }
    Ok(Value::Undefined)
}

pub(super) fn make_class() -> Completion<Class> {
    let parent = net::server()?;
    let (constructor, prototype) = js::native_class("Http2Server", 2, Some(&parent), construct)?;
    prototype.define_symbol_method(js::shared_symbol("nodejs.rejection"), 2, on_rejection);
    define_methods(&prototype);
    Ok(Class {
        constructor,
        prototype,
    })
}

/// `createServer(options, onRequest)`.
pub(super) fn create_server(call: &Call<'_>) -> Completion {
    let class = (&classes()?.server.constructor).into();
    if is_function(call.borrowed(0)) {
        let arguments = [Object::new().into(), call.argument(0)];
        return js::evaluate_new(&class, &arguments, "Http2Server");
    }
    let arguments = [call.argument(0), call.argument(1)];
    js::evaluate_new(&class, &arguments, "Http2Server")
}

/// `performServerHandshake(socket, options)`.
pub(super) fn perform_handshake(call: &Call<'_>) -> Completion {
    let options = checked_options(call.borrowed(1))?;
    Ok(new_session(options, call.borrowed(0), Value::Undefined)?.object)
}
