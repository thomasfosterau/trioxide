//! The requests and responses of `node:http2`'s servers, which look like those of `node:http`.

use std::cell::Cell;

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, JsString, Object, Symbol, Value,
};

use super::{
    classes, errors,
    headers::{Purpose, authority_of},
    server::options_of,
    session::{bound, prototype_of, proxy_of},
    state::{Stream, copy_of},
};
use crate::{
    access::{call, get, is, put},
    common::{is_function, is_object, process},
    errors::{check_function, check_object, check_string, invalid_value},
    events,
    functions::closure,
    http1::{head::check_name, lower},
    streams::{Class, constructed_by, emit, readable_class, start_readable, stream_class},
};

const STATUS_MESSAGE: &str = "Status message is not supported by HTTP/2 (RFC7540 8.1.2.4)";
const CONNECTION_HEADER: &str = "The provided connection header is not valid, \
    the value will be dropped from the header and will never be in use.";

// The names are those of Node's properties, which `util.inspect` shows.
thread_local! {
    static STATE: Symbol = Symbol::new(Some("kState".into()));
    static HEADERS: Symbol = Symbol::new(Some("kHeaders".into()));
    static RAW_HEADERS: Symbol = Symbol::new(Some("kRawHeaders".into()));
    static TRAILERS: Symbol = Symbol::new(Some("kTrailers".into()));
    static RAW_TRAILERS: Symbol = Symbol::new(Some("kRawTrailers".into()));
    static STREAM: Symbol = Symbol::new(Some("kStream".into()));
    static IS_ABORTED: Symbol = Symbol::new(Some("kIsAborted".into()));

    /// Whether the program was warned of status messages and of headers for the connection.
    static WARNED: [Cell<bool>; 2] = const { [Cell::new(false), Cell::new(false)] };
}

/// `object[key]`.
macro_rules! own {
    ($object:expr, $key:ident) => {
        js::get_v_at($object, js::site!(symbol $key.with(Clone::clone)))?
    };
}

/// `object[key] = value`.
macro_rules! put_own {
    ($object:expr, $key:ident, $value:expr) => {
        js::put_value_at(
            $object,
            js::site!(symbol $key.with(Clone::clone)),
            Value::from($value),
        )?
    };
}

fn warn_once(place: usize, message: &str) -> Completion<()> {
    if !WARNED.with(|warned| warned[place].replace(true)) {
        let kind = js::string!("UnsupportedWarning");
        call!(&process()?, "emitWarning", message, kind);
    }
    Ok(())
}

fn trimmed(name: &JsString) -> JsString {
    let is_plain = |text: &str| !text.contains(|it: char| it.is_ascii_whitespace());
    if name.as_ascii().is_some_and(is_plain) {
        return lower(name);
    }
    lower(&name.to_string().trim().into())
}

/// Whether a header is left out, since it is about the connection.
fn is_dropped(name: &JsString, value: &Value) -> bool {
    name.as_ascii() == Some("connection") && !js::is_text(value, "trailers")
}

fn check_header(name: &JsString, value: &Value) -> Completion<()> {
    let text = name.to_string();
    if text.is_empty() || text.contains(' ') {
        check_name(&name.clone().into(), "Header name")?;
    }
    if let ":status" | ":method" | ":path" | ":authority" | ":scheme" = &*text {
        return Err(errors::no_pseudo_headers());
    }
    if value.is_nullish() {
        return Err(errors::invalid_header_value(value, &text));
    }
    if is_dropped(name, value) {
        warn_once(1, CONNECTION_HEADER)?;
    }
    Ok(())
}

/// Listeners for the events of streams and requests, which all of them share.
pub(super) struct Listeners {
    data: Value,
    trailers: Value,
    end: Value,
    error: Value,
    aborted: Value,
    request_close: Value,
    request_timeout: Value,
    pause: Value,
    resume: Value,
    drain: Value,
    response_close: Value,
    want_trailers: Value,
    response_timeout: Value,
}

impl Listeners {
    pub(super) fn new() -> Self {
        let listener = |code: js::Code| js::native_method("", 0, code);
        Self {
            data: listener(on_data),
            trailers: listener(on_trailers),
            end: listener(|call| {
                let request = request_of(call)?;
                if !request.is_nullish() {
                    call!(&request, "push", Value::Null);
                }
                Ok(Value::Undefined)
            }),
            // What goes wrong is the business of whoever listens to the stream.
            error: listener(|_| Ok(Value::Undefined)),
            aborted: listener(on_aborted),
            request_close: listener(on_request_stream_close),
            request_timeout: listener(|call| {
                let request = request_of(call)?;
                if !request.is_nullish() {
                    emit!(&request, "timeout")?;
                }
                Ok(Value::Undefined)
            }),
            pause: listener(|call| Ok(call!(&own!(call.this, STREAM), "pause"))),
            resume: listener(|call| Ok(call!(&own!(call.this, STREAM), "resume"))),
            drain: listener(|call| {
                let response = response_of(call)?;
                if !response.is_nullish() {
                    emit!(&response, "drain")?;
                }
                Ok(Value::Undefined)
            }),
            response_close: listener(|call| {
                on_response_stream_close(call.this)?;
                Ok(Value::Undefined)
            }),
            want_trailers: listener(|call| {
                let trailers = own!(&response_of(call)?, TRAILERS);
                Ok(call!(call.this, "sendTrailers", trailers))
            }),
            response_timeout: listener(|call| {
                let response = response_of(call)?;
                if !response.is_nullish() {
                    emit!(&response, "timeout")?;
                }
                Ok(Value::Undefined)
            }),
        }
    }
}

/// The request of the stream that a listener belongs to.
fn request_of(call: &Call<'_>) -> Completion {
    Ok(Stream::this(call.this)?.state.request.get())
}

fn response_of(call: &Call<'_>) -> Completion {
    Ok(Stream::this(call.this)?.state.response.get())
}

// The socket of a request, most of which is its stream

fn is_of_stream(name: &str) -> bool {
    matches!(name, "on" | "once" | "end" | "emit" | "destroy")
}

fn is_forbidden(name: &str) -> bool {
    matches!(name, "write" | "read" | "pause" | "resume")
}

/// The socket of a stream's session, or the stream if it has none any more.
fn socket_of(stream: &Value) -> Completion {
    let session = Stream::this(stream)?.session()?;
    let socket = session.map(|session| session.state.socket.get());
    Ok(socket
        .filter(|socket| !socket.is_undefined())
        .unwrap_or_else(|| stream.clone()))
}

/// What has the timeout of a request's socket.
fn timed(stream: &Value) -> Completion {
    let session = Stream::this(stream)?.session()?;
    Ok(session.map_or_else(|| stream.clone(), |session| session.object))
}

fn name_of(value: &Value) -> &str {
    match value {
        Value::String(name) => name.as_ascii().unwrap_or_default(),
        _ => "",
    }
}

/// What programs may do with the socket of a request.
pub(super) fn socket_traps() -> Value {
    let traps = Object::new();
    traps.define_functions(&[
        ("has", 2, |call| {
            let (stream, name) = (call.borrowed(0), call.borrowed(1));
            let has =
                js::has_property(stream, name)? || js::has_property(&socket_of(stream)?, name)?;
            Ok(has.into())
        }),
        ("get", 2, |call| {
            let (stream, key) = (call.borrowed(0), call.borrowed(1));
            match name_of(key) {
                name if is_of_stream(name) => bound(stream, key),
                "writable" | "destroyed" => js::get_element(stream, key),
                "readable" => {
                    let request = Stream::this(stream)?.state.request.get();
                    let source = if request.is_nullish() {
                        stream
                    } else {
                        &request
                    };
                    Ok((!is!(stream, "destroyed") && is!(source, "readable")).into())
                }
                "setTimeout" => bound(&timed(stream)?, key),
                name if is_forbidden(name) => Err(errors::socket_manipulation()),
                _ => bound(&socket_of(stream)?, key),
            }
        }),
        ("getPrototypeOf", 1, |call| {
            prototype_of(&socket_of(call.borrowed(0))?)
        }),
        ("set", 3, |call| {
            let (stream, key) = (call.borrowed(0), call.borrowed(1));
            let target = match name_of(key) {
                name if is_forbidden(name) => return Err(errors::socket_manipulation()),
                "setTimeout" => timed(stream)?,
                "writable" | "readable" | "destroyed" => stream.clone(),
                name if is_of_stream(name) => stream.clone(),
                _ => socket_of(stream)?,
            };
            js::put_element(&target, key, call.argument(2))?;
            Ok(true.into())
        }),
    ]);
    traps.into()
}

/// The socket that the program sees of a stream.
fn proxied(stream: &Value) -> Completion {
    let state = Stream::this(stream)?.state;
    if state.shown_socket.peek().is_nullish() {
        let proxy = proxy_of(stream, &classes()?.stream_traps)?;
        state.link_value(|it| &it.shown_socket, proxy);
    }
    Ok(state.shown_socket.get())
}

// Requests

fn on_data(call: &Call<'_>) -> Completion {
    let request = request_of(call)?;
    if !request.is_nullish() && !js::to_boolean(&call!(&request, "push", call.argument(0))) {
        call!(call.this, "pause");
    }
    Ok(Value::Undefined)
}

fn on_trailers(call: &Call<'_>) -> Completion {
    let request = request_of(call)?;
    if request.is_nullish() {
        return Ok(Value::Undefined);
    }
    if let Value::Object(trailers) = own!(&request, TRAILERS) {
        js::copy_data_properties(&trailers, call.borrowed(0), &[])?;
    }
    let list = js::create_list_from_array_like(call.borrowed(2))?;
    js::Method::member(&own!(&request, RAW_TRAILERS), js::site!("push"))?.call(&list, "push")?;
    Ok(Value::Undefined)
}

fn on_aborted(call: &Call<'_>) -> Completion {
    let request = request_of(call)?;
    if !request.is_nullish() && !is!(&own!(&request, STATE), "closed") {
        put_own!(&request, IS_ABORTED, true);
        emit!(&request, "aborted")?;
    }
    Ok(Value::Undefined)
}

fn on_request_stream_close(call: &Call<'_>) -> Completion {
    let stream = Stream::this(call.this)?.state;
    let request = stream.request.get();
    if request.is_nullish() {
        return Ok(Value::Undefined);
    }
    let state = own!(&request, STATE);
    put!(&state, "closed", true);
    call!(&request, "push", Value::Null);
    // Nobody reads it, but it still has to end.
    if !is!(&state, "didRead") && !is!(&get!(&request, "_readableState"), "resumeScheduled") {
        call!(&request, "resume");
    }
    stream.link_value(|it| &it.shown_socket, Value::Null);
    stream.link_value(|it| &it.request, Value::Undefined);
    emit!(&request, "close")
}

/// Adds listeners to a stream or a request.
macro_rules! listen {
    ($object:expr, $listeners:expr, $($name:literal => $listener:ident),*) => {$(
        call!($object, "on", js::string!($name), $listeners.$listener.clone());
    )*};
}

/// `new Http2ServerRequest(stream, headers, options, rawHeaders)`.
fn construct_request(call: &Call<'_>) -> Completion {
    let classes = classes()?;
    constructed_by(call, &classes.request, |request, stream| {
        let options = Object::new();
        options.define_value("autoDestroy", false, Attributes::ALL);
        js::copy_data_properties(&options, call.borrowed(2), &[])?;
        start_readable(request, &options.into())?;
        let literal = js::literal![js::key!("closed"), js::key!("didRead")];
        let state = js::object_literal(literal, [false.into(), false.into()]);
        put_own!(request, STATE, state);
        put_own!(request, HEADERS, call.argument(1));
        put_own!(request, RAW_HEADERS, call.argument(3));
        put_own!(request, TRAILERS, Object::new());
        put_own!(request, RAW_TRAILERS, js::create_array_from_list([]));
        put_own!(request, STREAM, stream.clone());
        put_own!(request, IS_ABORTED, false);
        let state = Stream::this(stream)?.state;
        state.link_value(|it| &it.shown_socket, Value::Null);
        state.link_value(|it| &it.request, request.clone());
        let listeners = &classes.compat_listeners;
        listen!(stream, listeners,
            "trailers" => trailers, "end" => end, "error" => error, "aborted" => aborted,
            "close" => request_close, "timeout" => request_timeout);
        listen!(request, listeners, "pause" => pause, "resume" => resume);
        Ok(())
    })
}

fn read(call: &Call<'_>) -> Completion {
    let (state, stream) = (own!(call.this, STATE), own!(call.this, STREAM));
    if is!(&state, "didRead") {
        js::next_tick(move || Ok(call!(&stream, "resume")));
    } else {
        put!(&state, "didRead", true);
        let on_data = classes()?.compat_listeners.data.clone();
        call!(&stream, "on", js::string!("data"), on_data);
    }
    Ok(Value::Undefined)
}

/// `setTimeout(delay, callback)` of both classes.
fn set_timeout(call: &Call<'_>) -> Completion<()> {
    if !is!(&own!(call.this, STATE), "closed") {
        let stream = own!(call.this, STREAM);
        call!(&stream, "setTimeout", call.argument(0), call.argument(1));
    }
    Ok(())
}

type Property = (&'static str, js::Code, Option<js::Code>);

fn define_properties(prototype: &Object, properties: &[Property]) {
    for (name, get, set) in properties {
        prototype.define_accessor(*name, *get, *set, Attributes::CONFIGURABLE);
    }
}

pub(super) fn make_request_class() -> Completion<Class> {
    let parent = readable_class()?;
    let (constructor, prototype) =
        js::native_class("Http2ServerRequest", 4, Some(&parent), construct_request)?;
    define_properties(
        &prototype,
        &[
            ("aborted", |call| Ok(own!(call.this, IS_ABORTED)), None),
            (
                "complete",
                |call| {
                    let is_complete = js::to_boolean(&own!(call.this, IS_ABORTED))
                        || is!(call.this, "readableEnded")
                        || is!(&own!(call.this, STATE), "closed")
                        || is!(&own!(call.this, STREAM), "destroyed");
                    Ok(is_complete.into())
                },
                None,
            ),
            ("stream", |call| Ok(own!(call.this, STREAM)), None),
            ("headers", |call| Ok(own!(call.this, HEADERS)), None),
            ("rawHeaders", |call| Ok(own!(call.this, RAW_HEADERS)), None),
            ("trailers", |call| Ok(own!(call.this, TRAILERS)), None),
            (
                "rawTrailers",
                |call| Ok(own!(call.this, RAW_TRAILERS)),
                None,
            ),
            ("httpVersionMajor", |_| Ok(2.into()), None),
            ("httpVersionMinor", |_| Ok(0.into()), None),
            ("httpVersion", |_| Ok(js::string!("2.0")), None),
            ("socket", |call| proxied(&own!(call.this, STREAM)), None),
            ("connection", |call| Ok(get!(call.this, "socket")), None),
            (
                "method",
                |call| Ok(get!(&own!(call.this, HEADERS), ":method")),
                Some(|call| {
                    let method = call.borrowed(0);
                    if check_string(method, "method")?
                        .to_string()
                        .trim()
                        .is_empty()
                    {
                        return Err(invalid_value("method", method, "is invalid"));
                    }
                    put!(&own!(call.this, HEADERS), ":method", method.clone());
                    Ok(Value::Undefined)
                }),
            ),
            (
                "authority",
                |call| authority_of(&own!(call.this, HEADERS)),
                None,
            ),
            (
                "scheme",
                |call| Ok(get!(&own!(call.this, HEADERS), ":scheme")),
                None,
            ),
            (
                "url",
                |call| Ok(get!(&own!(call.this, HEADERS), ":path")),
                Some(|call| {
                    put!(&own!(call.this, HEADERS), ":path", call.argument(0));
                    Ok(Value::Undefined)
                }),
            ),
        ],
    );
    prototype.define_methods(&[
        ("_read", 0, read),
        ("setTimeout", 2, |call| {
            set_timeout(call)?;
            Ok(call.this.clone())
        }),
    ]);
    Ok(Class {
        constructor,
        prototype,
    })
}

// Responses

/// `new Http2ServerResponse(stream, options)`.
fn construct_response(call: &Call<'_>) -> Completion {
    let classes = classes()?;
    constructed_by(call, &classes.response, |response, stream| {
        events::start(response, call.borrowed(1))?;
        let literal = js::literal![
            js::key!("closed"),
            js::key!("ending"),
            js::key!("destroyed"),
            js::key!("headRequest"),
            js::key!("sendDate"),
            js::key!("statusCode")
        ];
        let no = || Value::from(false);
        let state = [no(), no(), no(), no(), true.into(), 200.into()];
        put_own!(response, STATE, js::object_literal(literal, state));
        put_own!(response, HEADERS, Object::create(None));
        put_own!(response, TRAILERS, Object::create(None));
        put_own!(response, STREAM, stream.clone());
        let state = Stream::this(stream)?.state;
        state.link_value(|it| &it.shown_socket, Value::Null);
        state.link_value(|it| &it.response, response.clone());
        put!(response, "writable", true);
        put!(response, "req", state.request.get());
        listen!(stream, classes.compat_listeners,
            "drain" => drain, "close" => response_close, "wantTrailers" => want_trailers,
            "timeout" => response_timeout);
        Ok(())
    })
}

fn on_response_stream_close(stream: &Value) -> Completion<()> {
    let own = Stream::this(stream)?.state;
    let response = own.response.get();
    if response.is_nullish() {
        return Ok(());
    }
    let state = own!(&response, STATE);
    // A response to HEAD is only over once the program ended it.
    if own.is_head_request.get() != is!(&state, "headRequest") {
        return Ok(());
    }
    put!(&state, "closed", true);
    own.link_value(|it| &it.shown_socket, Value::Null);
    let on_trailers = classes()?.compat_listeners.want_trailers.clone();
    call!(
        stream,
        "removeListener",
        js::string!("wantTrailers"),
        on_trailers
    );
    own.link_value(|it| &it.response, Value::Undefined);
    emit!(&response, "finish")?;
    emit!(&response, "close")?;
    Ok(())
}

fn are_headers_sent(response: &Value) -> Completion<bool> {
    let stream = Stream::this(&own!(response, STREAM))?;
    Ok(stream.state.are_headers_sent.get())
}

/// Throws if it's too late to change the headers.
fn check_unsent(response: &Value) -> Completion<()> {
    if are_headers_sent(response)? {
        return Err(errors::headers_sent());
    }
    Ok(())
}

fn delete(object: &Value, name: &JsString) -> Completion<()> {
    if let Value::Object(object) = object {
        object.delete(&name.into())?;
    }
    Ok(())
}

fn add(response: &Value, given: &Value, value: &Value, is_appended: bool) -> Completion<()> {
    let name = trimmed(check_string(given, "name")?);
    check_header(&name, value)?;
    if is_dropped(&name, value) {
        return Ok(());
    }
    if name.as_ascii().is_some_and(|name| name.starts_with(':')) {
        Purpose::Request.check(&name.to_string())?;
    } else if let Err(error) = check_name(&name.clone().into(), "Header name") {
        call!(response, "destroy", error.into_value());
    }
    let (headers, key) = (own!(response, HEADERS), Value::from(name));
    let existing = js::get_element(&headers, &key)?;
    let value = if is_appended && js::to_boolean(&existing) {
        let mut all = Vec::new();
        for part in [&existing, value] {
            if js::is_array(part)? {
                all.extend(js::create_list_from_array_like(part)?);
            } else {
                all.push(part.clone());
            }
        }
        js::create_array_from_list(all).into()
    } else {
        value.clone()
    };
    js::put_element(&headers, &key, value)
}

fn remove_header(call: &Call<'_>) -> Completion {
    let given = check_string(call.borrowed(0), "name")?;
    check_unsent(call.this)?;
    let name = trimmed(given);
    if name.as_ascii() == Some("date") {
        put!(&own!(call.this, STATE), "sendDate", false);
    } else {
        delete(&own!(call.this, HEADERS), &name)?;
    }
    Ok(Value::Undefined)
}

fn set_trailer(call: &Call<'_>) -> Completion {
    let name = trimmed(check_string(call.borrowed(0), "name")?);
    check_header(&name, call.borrowed(1))?;
    let trailers = own!(call.this, TRAILERS);
    js::put_element(&trailers, &Value::from(name), call.argument(1))?;
    Ok(Value::Undefined)
}

/// The headers that `writeHead` gets as a list, as pairs or as names and values in turn. They
/// replace what was set before.
fn add_list(response: &Value, headers: &Value) -> Completion<()> {
    let given = js::create_list_from_array_like(headers)?;
    let mut list = Vec::new();
    if let Some(first) = given.first()
        && js::is_array(first)?
    {
        for pair in &given {
            list.push(js::get_element_at(pair, 0)?);
            list.push(js::get_element_at(pair, 1)?);
        }
    } else {
        list = given;
    }
    for name in list.iter().step_by(2) {
        call!(response, "removeHeader", name.clone());
    }
    let (pairs, []) = list.as_chunks::<2>() else {
        return Err(invalid_value("headers", headers, "is invalid"));
    };
    for [name, value] in pairs {
        add(response, name, value, true)?;
    }
    Ok(())
}

/// `writeHead(statusCode, message, headers)`.
fn write_head(call: &Call<'_>) -> Completion {
    let response = call.this;
    let (state, stream) = (own!(response, STATE), own!(response, STREAM));
    if is!(&state, "closed") || is!(&stream, "destroyed") || is!(&stream, "closed") {
        return Ok(response.clone());
    }
    check_unsent(response)?;
    let (status, message) = (call.argument(0), call.borrowed(1));
    if matches!(message, Value::String(_)) {
        warn_once(0, STATUS_MESSAGE)?;
    }
    let given = call.borrowed(2);
    let headers = if given.is_undefined() && is_object(message) {
        message
    } else {
        given
    };
    if js::is_array(headers)? {
        add_list(response, headers)?;
    } else if is_object(headers) {
        for name in js::object_names(headers)? {
            let value = js::get_element(headers, &name)?;
            add(response, &name.into(), &value, false)?;
        }
    }
    put!(&state, "statusCode", status.clone());
    let headers = own!(response, HEADERS);
    put!(&headers, ":status", status);
    let literal = js::literal![
        js::key!("endStream"),
        js::key!("waitForTrailers"),
        js::key!("sendDate")
    ];
    let options = [
        get!(&state, "ending"),
        true.into(),
        get!(&state, "sendDate"),
    ];
    let options = js::object_literal(literal, options);
    call!(&stream, "respond", headers, options);
    Ok(response.clone())
}

/// `write(chunk, encoding, callback)`.
fn write(call: &Call<'_>) -> Completion {
    let response = call.this;
    let (encoding, callback) = if is_function(call.borrowed(1)) {
        (js::string!("utf8"), call.argument(1))
    } else {
        (call.argument(1), call.argument(2))
    };
    let state = own!(response, STATE);
    let error = if is!(&state, "ending") {
        let code = "ERR_STREAM_WRITE_AFTER_END";
        js::coded_error(ErrorKind::Error, code, "write after end")
    } else if is!(&state, "closed") {
        errors::invalid_stream()
    } else if is!(&state, "destroyed") {
        return Ok(false.into());
    } else {
        if !are_headers_sent(response)? {
            call!(response, "writeHead", get!(&state, "statusCode"));
        }
        let stream = own!(response, STREAM);
        return Ok(call!(
            &stream,
            "write",
            call.argument(0),
            encoding,
            callback
        ));
    };
    let error = error.into_value();
    if is_function(&callback) {
        let error = error.clone();
        js::next_tick(move || js::call(&callback, &Value::Undefined, &[error]));
    }
    call!(response, "destroy", error);
    Ok(false.into())
}

/// `end(chunk, encoding, callback)`.
fn end(call: &Call<'_>) -> Completion {
    let response = call.this;
    let given = || [call.argument(0), call.argument(1), call.argument(2)];
    let [mut chunk, mut encoding, mut callback] = given();
    if is_function(&chunk) {
        callback = std::mem::take(&mut chunk);
    } else if is_function(&encoding) {
        callback = std::mem::replace(&mut encoding, js::string!("utf8"));
    }
    let (state, stream) = (own!(response, STATE), own!(response, STREAM));
    let is_head = Stream::this(&stream)?.state.is_head_request.get();
    let is_over = is!(&state, "closed") || is!(&state, "ending");
    if is_over && is!(&state, "headRequest") == is_head {
        if is_function(&callback) {
            js::next_tick(move || js::call(&callback, &Value::Undefined, &[]));
        }
        return Ok(response.clone());
    }
    if !chunk.is_nullish() {
        call!(response, "write", chunk, encoding);
    }
    put!(&state, "headRequest", is_head);
    put!(&state, "ending", true);
    if is_function(&callback) {
        let emitter = if is!(&stream, "writableEnded") {
            response
        } else {
            &stream
        };
        call!(emitter, "once", js::string!("finish"), callback);
    }
    if !are_headers_sent(response)? {
        call!(response, "writeHead", get!(&state, "statusCode"));
    }
    if is!(&state, "closed") || is!(&stream, "destroyed") {
        on_response_stream_close(&stream)?;
    } else {
        call!(&stream, "end");
    }
    Ok(response.clone())
}

/// `createPushResponse(headers, callback)`.
fn create_push_response(call: &Call<'_>) -> Completion {
    let callback = call.borrowed(1);
    check_function(callback, "callback")?;
    if is!(&own!(call.this, STATE), "closed") {
        let callback = callback.clone();
        let error = errors::invalid_stream().into_value();
        js::next_tick(move || js::call(&callback, &Value::Undefined, &[error]));
        return Ok(Value::Undefined);
    }
    let on_push = closure([callback], |call| {
        let ([callback], error) = (call.values(), call.borrowed(0));
        if js::to_boolean(error) {
            return js::call(callback, &Value::Undefined, std::slice::from_ref(error));
        }
        let class = (&classes()?.response.constructor).into();
        let response = js::evaluate_new(&class, &[call.argument(1)], "Http2ServerResponse")?;
        js::call(callback, &Value::Undefined, &[Value::Null, response])
    });
    let stream = own!(call.this, STREAM);
    call!(
        &stream,
        "pushStream",
        call.argument(0),
        Object::new(),
        on_push
    );
    Ok(Value::Undefined)
}

/// Whether information can still be sent before the response.
fn can_inform(response: &Value) -> Completion<bool> {
    Ok(!are_headers_sent(response)? && !is!(&own!(response, STATE), "closed"))
}

/// Whether a text is a link: `</styles.css>; rel=preload; as="style"`.
fn is_link(link: &str) -> bool {
    let is_part = |it: char| !it.is_whitespace() && it != ';' && it != '"';
    let Some((_, mut rest)) = link.strip_prefix('<').and_then(|it| it.split_once('>')) else {
        return false;
    };
    while !rest.is_empty() {
        let Some(parameter) = rest.trim_start().strip_prefix(';') else {
            return false;
        };
        let parameter = parameter.trim_start();
        let after = parameter.trim_start_matches(is_part);
        let name = &parameter[..parameter.len() - after.len()];
        rest = if let Some(quoted) = after.strip_prefix('"')
            && name.len() > 1
            && name.ends_with('=')
        {
            let Some(after) = quoted.trim_start_matches(is_part).strip_prefix('"') else {
                return false;
            };
            after
        } else {
            after
        };
        if name.is_empty() {
            return false;
        }
    }
    true
}

/// `writeEarlyHints(hints)`.
fn write_early_hints(call: &Call<'_>) -> Completion {
    let hints = call.borrowed(0);
    check_object(hints, "hints")?;
    let given = get!(hints, "link");
    let links = if js::is_array(&given)? {
        js::create_list_from_array_like(&given)?
    } else {
        vec![given]
    };
    let mut texts = Vec::new();
    for link in &links {
        let text = (!link.is_undefined()).then(|| js::to_string(link));
        let text = text.transpose()?.map(|text| text.to_string());
        let Some(text) = text.filter(|text| is_link(text)) else {
            let reason =
                "must be an array or string of format \"</styles.css>; rel=preload; as=style\"";
            return Err(invalid_value("hints", link, reason));
        };
        texts.push(text);
    }
    if texts.is_empty() || !can_inform(call.this)? {
        return Ok(false.into());
    }
    let headers = copy_of(hints)?;
    headers.delete(&js::key!("link"))?;
    let headers = Value::from(headers);
    put!(&headers, ":status", 103);
    put!(&headers, "Link", texts.join(", "));
    call!(&own!(call.this, STREAM), "additionalHeaders", headers);
    Ok(true.into())
}

const RESPONSE_PROPERTIES: &[Property] = &[
    // `node:http`'s responses have these, which other libraries look at.
    ("_header", |call| Ok(get!(call.this, "headersSent")), None),
    (
        "writableEnded",
        |call| Ok(get!(&own!(call.this, STATE), "ending")),
        None,
    ),
    (
        "finished",
        |call| Ok(get!(&own!(call.this, STATE), "ending")),
        None,
    ),
    (
        "socket",
        |call| {
            if is!(&own!(call.this, STATE), "closed") {
                return Ok(Value::Undefined);
            }
            proxied(&own!(call.this, STREAM))
        },
        None,
    ),
    ("connection", |call| Ok(get!(call.this, "socket")), None),
    ("stream", |call| Ok(own!(call.this, STREAM)), None),
    (
        "headersSent",
        |call| Ok(are_headers_sent(call.this)?.into()),
        None,
    ),
    (
        "sendDate",
        |call| Ok(get!(&own!(call.this, STATE), "sendDate")),
        Some(|call| {
            let sends = js::to_boolean(call.borrowed(0));
            put!(&own!(call.this, STATE), "sendDate", sends);
            Ok(Value::Undefined)
        }),
    ),
    (
        "writableCorked",
        |call| Ok(get!(&own!(call.this, STREAM), "writableCorked")),
        None,
    ),
    (
        "writableHighWaterMark",
        |call| Ok(get!(&own!(call.this, STREAM), "writableHighWaterMark")),
        None,
    ),
    (
        "writableFinished",
        |call| Ok(get!(&own!(call.this, STREAM), "writableFinished")),
        None,
    ),
    (
        "writableLength",
        |call| Ok(get!(&own!(call.this, STREAM), "writableLength")),
        None,
    ),
    (
        "statusCode",
        |call| Ok(get!(&own!(call.this, STATE), "statusCode")),
        Some(|call| {
            let code = js::to_int32(call.borrowed(0))?;
            if (100..200).contains(&code) {
                return Err(errors::info_status());
            }
            if !(100..=599).contains(&code) {
                return Err(errors::invalid_status(&code.to_string()));
            }
            put!(&own!(call.this, STATE), "statusCode", code);
            Ok(Value::Undefined)
        }),
    ),
    (
        "statusMessage",
        |_| {
            warn_once(0, STATUS_MESSAGE)?;
            Ok(js::string!(""))
        },
        Some(|_| {
            warn_once(0, STATUS_MESSAGE)?;
            Ok(Value::Undefined)
        }),
    ),
];

const RESPONSE_METHODS: &[(&str, u32, js::Code)] = &[
    ("setTrailer", 2, set_trailer),
    ("addTrailers", 1, |call| {
        let headers = call.borrowed(0);
        for name in js::object_names(headers)? {
            let value = js::get_element(headers, &name)?;
            call!(call.this, "setTrailer", name, value);
        }
        Ok(Value::Undefined)
    }),
    ("getHeader", 1, |call| {
        let name = trimmed(check_string(call.borrowed(0), "name")?);
        js::get_element(&own!(call.this, HEADERS), &Value::from(name))
    }),
    ("getHeaderNames", 0, |call| {
        let names = js::object_names(&own!(call.this, HEADERS))?;
        Ok(js::create_array_from_list(names.into_iter().map(Value::from)).into())
    }),
    ("getHeaders", 0, |call| {
        let headers = Object::create(None);
        js::copy_data_properties(&headers, &own!(call.this, HEADERS), &[])?;
        Ok(headers.into())
    }),
    ("hasHeader", 1, |call| {
        let name = trimmed(check_string(call.borrowed(0), "name")?);
        let headers = own!(call.this, HEADERS);
        Ok(js::has_own_property(&headers, &Value::from(name))?.into())
    }),
    ("removeHeader", 1, remove_header),
    ("setHeader", 2, |call| {
        check_string(call.borrowed(0), "name")?;
        check_unsent(call.this)?;
        add(call.this, call.borrowed(0), call.borrowed(1), false)?;
        Ok(Value::Undefined)
    }),
    ("appendHeader", 2, |call| {
        check_string(call.borrowed(0), "name")?;
        check_unsent(call.this)?;
        add(call.this, call.borrowed(0), call.borrowed(1), true)?;
        Ok(Value::Undefined)
    }),
    ("flushHeaders", 0, |call| {
        if can_inform(call.this)? {
            let status = get!(&own!(call.this, STATE), "statusCode");
            call!(call.this, "writeHead", status);
        }
        Ok(Value::Undefined)
    }),
    ("writeHead", 3, write_head),
    ("cork", 0, |call| {
        call!(&own!(call.this, STREAM), "cork");
        Ok(Value::Undefined)
    }),
    ("uncork", 0, |call| {
        call!(&own!(call.this, STREAM), "uncork");
        Ok(Value::Undefined)
    }),
    ("write", 3, write),
    ("end", 3, end),
    ("destroy", 1, |call| {
        let state = own!(call.this, STATE);
        if !is!(&state, "destroyed") {
            put!(&state, "destroyed", true);
            call!(&own!(call.this, STREAM), "destroy", call.argument(0));
        }
        Ok(Value::Undefined)
    }),
    ("setTimeout", 2, |call| {
        set_timeout(call)?;
        Ok(Value::Undefined)
    }),
    ("createPushResponse", 2, create_push_response),
    ("writeContinue", 0, |call| {
        let can_inform = can_inform(call.this)?;
        if can_inform {
            let headers = Value::from(Object::new());
            put!(&headers, ":status", 100);
            call!(&own!(call.this, STREAM), "additionalHeaders", headers);
        }
        Ok(can_inform.into())
    }),
    ("writeEarlyHints", 1, write_early_hints),
];

pub(super) fn make_response_class() -> Completion<Class> {
    let parent = stream_class()?;
    let (constructor, prototype) =
        js::native_class("Http2ServerResponse", 2, Some(&parent), construct_response)?;
    define_properties(&prototype, RESPONSE_PROPERTIES);
    prototype.define_methods(RESPONSE_METHODS);
    Ok(Class {
        constructor,
        prototype,
    })
}

/// Makes a request and a response of a stream, and tells the program of them.
pub(super) fn on_server_stream(server: &Value, arguments: &[Value]) -> Completion<()> {
    let [stream, headers, _, list] = arguments else {
        return Ok(());
    };
    let options = options_of(server)?;
    let class = get!(&options, "Http2ServerRequest");
    let given = [
        stream.clone(),
        headers.clone(),
        Value::Undefined,
        list.clone(),
    ];
    let request = js::evaluate_new(&class, &given, "Request")?;
    let class = get!(&options, "Http2ServerResponse");
    let response = js::evaluate_new(&class, std::slice::from_ref(stream), "Response")?;
    let refuse = |status: i32| {
        put!(&response, "statusCode", status);
        call!(&response, "end");
        Ok(())
    };
    let given = || (request.clone(), response.clone());
    let has_listeners = |name: Value| {
        let count = call!(server, "listenerCount", name);
        Ok(js::to_number(&count)? > 0.0)
    };
    let expect = get!(headers, "expect");
    let (request, response) = given();
    if js::is_text(&get!(headers, ":method"), "CONNECT") {
        if !js::to_boolean(&emit!(server, "connect", request, response)?) {
            return refuse(405);
        }
    } else if js::is_text(&expect, "100-continue") {
        if has_listeners(js::string!("checkContinue"))? {
            emit!(server, "checkContinue", request, response)?;
        } else {
            call!(&response, "writeContinue");
            emit!(server, "request", request, response)?;
        }
    } else if expect.is_undefined() {
        emit!(server, "request", request, response)?;
    } else if has_listeners(js::string!("checkExpectation"))? {
        emit!(server, "checkExpectation", request, response)?;
    } else {
        return refuse(417);
    }
    Ok(())
}
