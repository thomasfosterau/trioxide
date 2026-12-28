//! The connections of a server. As in Node a connection's requests are answered in order.

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Instance, Object, Value};

use super::{
    MAX_HEADER_SIZE, STATUS_CODES, classes, connection_reset,
    head::has_word,
    incoming,
    outgoing::emit_close,
    response,
    state::{Connection, connection_of, outgoing_of, serving_of},
};
use crate::{
    access::{call, get, is, put},
    http::{Event, Parser, RequestHead},
    net,
    streams::{emit, readable_of},
};

type Own = Instance<Connection>;

/// Whether a server or a socket has listeners for an event.
macro_rules! listens {
    ($emitter:expr, $name:literal) => {
        $crate::events::has_listener($emitter, js::site!($name), $name)?
    };
}

/// A number that a program can set to anything. What isn't one is 0.
fn number(value: &Value) -> Completion<f64> {
    let number = js::to_number(value)?;
    Ok(if number.is_nan() { 0.0 } else { number })
}

/// Serves the connection of a new socket.
pub(super) fn start(server: &Value, socket: &Value) -> Completion<()> {
    let Some(serving) = serving_of!(server) else {
        return Ok(());
    };
    let mut most = number(&get!(server, "maxHeaderSize"))?;
    if most <= 0.0 {
        most = MAX_HEADER_SIZE;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "saturates"
    )]
    let most = most as usize;
    let connection = Connection::default();
    *connection.parser.borrow_mut() = Some(Parser::of_requests(most));
    connection.started_at.set(js::now());
    let id = serving.last_id.get() + 1;
    serving.last_id.set(id);
    connection.id.set(id);
    let connection = connection.put_into(socket);
    connection.link_value(|it| &it.server, server.clone());
    serving.note(socket);
    serving.sockets.borrow_mut().insert(id, socket.clone());
    let timeout = get!(server, "timeout");
    if js::to_boolean(&timeout) {
        call!(socket, "setTimeout", timeout);
    }
    let listeners = &classes()?.listeners;
    for (event, listener) in listeners.of_socket() {
        call!(socket, "on", event, listener.clone());
    }
    net::consume_with(socket, listeners.data.clone())?;
    put!(socket, "_httpMessage", Value::Null);
    net::read_on(socket)
}

/// Forgets a connection. Returns its server.
fn forget(own: &Own) -> Completion {
    let server = own.server.get();
    if let Some(serving) = serving_of!(&server) {
        let socket = serving.sockets.borrow_mut().remove(&own.id.get());
        drop(socket);
    }
    drop(own.parser.take());
    Ok(server)
}

/// Lets go of the socket.
fn detach(own: &Own, socket: &Value) -> Completion<()> {
    for (event, listener) in classes()?.listeners.of_socket() {
        call!(socket, "removeListener", event, listener.clone());
    }
    net::consume_with(socket, Value::Null)?;
    forget(own)?;
    Ok(())
}

fn message_of(socket: &Value) -> Completion<Option<Value>> {
    let message = get!(socket, "_httpMessage");
    Ok(js::to_boolean(&message).then_some(message))
}

pub(super) fn is_idle(socket: &Value) -> Completion<bool> {
    let Some(own) = connection_of!(socket) else {
        return Ok(false);
    };
    Ok(own.requests.borrow().is_empty()
        && own.incoming.peek().is_undefined()
        && message_of(socket)?.is_none())
}

/// Takes what arrived.
pub(super) fn on_data(call: &Call<'_>) -> Completion {
    let socket = call.this;
    let Some(own) = connection_of!(socket) else {
        return Ok(Value::Undefined);
    };
    let server = own.server.get();
    let accepts = listens!(&server, "upgrade") || listens!(&server, "connect");
    let events = js::with_bytes(call.borrowed(0), |bytes| {
        let mut parser = own.parser.borrow_mut();
        parser
            .as_mut()
            .map(|parser| parser.read(Some(bytes), accepts))
    });
    if let Some(Some(events)) = events {
        handle(&own, &server, socket, events)?;
    }
    Ok(Value::Undefined)
}

fn handle(own: &Own, server: &Value, socket: &Value, events: Vec<Event>) -> Completion<()> {
    for event in events {
        match event {
            Event::Request(head) => on_head(own, server, socket, head)?,
            Event::Response(_) => {}
            Event::Body(bytes) => {
                let request = own.incoming.get();
                if !request.is_undefined()
                    && !is!(&request, "_dumped")
                    && !js::to_boolean(&call!(&request, "push", bytes))
                {
                    net::stop_reading(socket)?;
                }
            }
            Event::End(trailers) => on_request_end(own, socket, trailers)?,
            Event::Failed((code, message), rest) => {
                let text = format!("Parse Error: {message}");
                let error = js::error_object(ErrorKind::Error, &text);
                error.define_value("code", code, Attributes::ALL);
                error.define_value("reason", message, Attributes::ALL);
                error.define_value("rawPacket", crate::buffer::create(rest), Attributes::ALL);
                return fail(server, socket, error.into());
            }
            Event::Upgrade(rest) => return on_upgrade(own, server, socket, rest),
        }
        if is!(socket, "destroyed") {
            return Ok(());
        }
    }
    Ok(())
}

fn on_head(own: &Own, server: &Value, socket: &Value, head: RequestHead) -> Completion<()> {
    let classes = classes()?;
    own.is_head_complete.set(true);
    if own.is_keep_alive_timeout_set.replace(false) {
        let mut timeout = get!(server, "timeout");
        if !js::to_boolean(&timeout) {
            timeout = 0.into();
        }
        call!(socket, "setTimeout", timeout);
    }
    let class = &classes.incoming;
    let incoming_class = get!(server, "_IncomingMessage");
    let RequestHead {
        method,
        mut headers,
        mut has_host,
        minor,
        ..
    } = head;
    let is_connect = method.as_ascii() == Some("CONNECT");
    let is_head = method.as_ascii() == Some("HEAD");
    let most = get!(server, "maxHeadersCount");
    if !most.is_nullish() && js::is_greater_than(&most, 0.0)? {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "saturates"
        )]
        headers.truncate((js::to_number(&most)? * 2.0) as usize);
        has_host = headers.iter().step_by(2).any(|name| {
            matches!(name, Value::String(name)
                if name.as_ascii().is_some_and(|name| name.eq_ignore_ascii_case("host")))
        });
    }
    let version = if minor == 1 {
        js::string!("1.1")
    } else {
        js::string!("1.0")
    };
    let is_upgrade = head.is_upgrade || is_connect;
    let joins = get!(server, "joinDuplicateHeaders");
    let raw_headers = js::create_array_from_list(headers).into();
    let request = if incoming_class.as_object() == Some(&class.constructor) {
        let made = Object::create(Some(class.prototype.clone())).into();
        incoming::start_request(
            &made,
            socket,
            incoming::RequestFields {
                minor,
                version,
                joins,
                url: head.url.into(),
                method: method.into(),
                raw_headers,
                is_upgrade,
            },
        )?;
        made
    } else {
        let request = js::evaluate_new(
            &incoming_class,
            std::slice::from_ref(socket),
            "server._IncomingMessage",
        )?;
        put!(&request, "httpVersionMajor", 1);
        put!(&request, "httpVersionMinor", u32::from(minor));
        put!(&request, "httpVersion", version);
        put!(&request, "joinDuplicateHeaders", joins);
        put!(&request, "url", head.url);
        put!(&request, "method", method);
        put!(&request, "rawHeaders", raw_headers);
        put!(&request, "upgrade", is_upgrade);
        request
    };
    own.link_value(|it| &it.incoming, request.clone());
    if is_upgrade {
        return Ok(());
    }
    own.note(&request);
    own.requests.borrow_mut().push_back(request.clone());

    let mark = get!(socket, "writableHighWaterMark");
    let class = &classes.response;
    let response_class = get!(server, "_ServerResponse");
    let response = if response_class.as_object() == Some(&class.constructor) {
        let made: Value = Object::create(Some(class.prototype.clone())).into();
        let state = response::start_request(
            &made,
            &request,
            js::to_number(&mark)?,
            is_head,
            minor,
            head.stays_open,
        )?;
        let timeout = number(&get!(server, "keepAliveTimeout"))?;
        state.keep_alive_timeout.set(timeout);
        let most = number(&get!(server, "maxRequestsPerSocket"))?;
        state.max_requests.set(most);
        made
    } else {
        let keys = js::literal![js::key!("highWaterMark")];
        let arguments = [
            request.clone(),
            js::object_literal(keys, [mark.clone()]).into(),
        ];
        let response = js::evaluate_new(&response_class, &arguments, "server._ServerResponse")?;
        if let Some(state) = outgoing_of!(&response) {
            let timeout = number(&get!(server, "keepAliveTimeout"))?;
            state.keep_alive_timeout.set(timeout);
            let most = number(&get!(server, "maxRequestsPerSocket"))?;
            state.max_requests.set(most);
        }
        let keeps_alive = head.stays_open && (minor == 0 || is!(&response, "shouldKeepAlive"));
        put!(&response, "shouldKeepAlive", keeps_alive);
        response
    };
    if message_of(socket)?.is_some() {
        own.note(&response);
        own.waiting.borrow_mut().push_back(response.clone());
    } else {
        call!(&response, "assignSocket", socket.clone());
    }
    let listener = classes.listeners.finish.clone();
    call!(&response, "on", js::string!("finish"), listener);
    let (has_expect, is_newest) = (head.has_expect, minor == 1);
    if is_newest
        && !admit(
            own,
            server,
            socket,
            [&request, &response],
            [has_host, has_expect],
        )?
    {
        return Ok(());
    }
    emit!(server, "request", request, response)?;
    Ok(())
}

/// Sends an answer without a body.
fn refuse(response: &Value, code: u16, headers: Value) -> Completion<bool> {
    call!(response, "writeHead", u32::from(code), headers);
    call!(response, "end");
    Ok(false)
}

/// Whether the program gets a request. Otherwise it is answered here.
fn admit(
    own: &Own,
    server: &Value,
    socket: &Value,
    [request, response]: [&Value; 2],
    [has_host, has_expect]: [bool; 2],
) -> Completion<bool> {
    if !has_host && is!(server, "requireHostHeader") {
        let headers = js::create_array_from_list(["Connection".into(), "close".into()]);
        return refuse(response, 400, headers.into());
    }
    own.request_count.update(|count| count + 1.0);
    if let Value::Number(most) = get!(server, "maxRequestsPerSocket")
        && most.get() > 0.0
    {
        let (most, count) = (most.get(), own.request_count.get());
        put!(response, "maxRequestsOnConnectionReached", most <= count);
        if most < count {
            emit!(server, "dropRequest", request.clone(), socket.clone())?;
            return refuse(response, 503, Value::Undefined);
        }
    }
    if !has_expect {
        return Ok(true);
    }
    let expect = get!(&get!(request, "headers"), "expect");
    if expect.is_undefined() {
        return Ok(true);
    }
    if has_word(&expect, "100-continue")? {
        if let Some(state) = outgoing_of!(response) {
            state.expects_continue.set(true);
        }
        if listens!(server, "checkContinue") {
            emit!(server, "checkContinue", request.clone(), response.clone())?;
            return Ok(false);
        }
        call!(response, "writeContinue");
        return Ok(true);
    }
    if listens!(server, "checkExpectation") {
        emit!(
            server,
            "checkExpectation",
            request.clone(),
            response.clone()
        )?;
        return Ok(false);
    }
    refuse(response, 417, Value::Undefined)
}

fn on_request_end(own: &Own, socket: &Value, trailers: Vec<Value>) -> Completion<()> {
    let request = own.incoming.get();
    own.link_value(|it| &it.incoming, Value::Undefined);
    own.is_head_complete.set(false);
    own.started_at.set(0.0);
    if request.is_undefined() {
        return Ok(());
    }
    if is!(&request, "upgrade") {
        // `CONNECT`, which nothing listens for.
        call!(socket, "destroy");
        return Ok(());
    }
    put!(&request, "complete", true);
    if !trailers.is_empty() {
        put!(
            &request,
            "rawTrailers",
            js::create_array_from_list(trailers)
        );
    }
    call!(&request, "push", Value::Null);
    net::read_on(socket)
}

fn on_upgrade(own: &Own, server: &Value, socket: &Value, rest: Value) -> Completion<()> {
    let request = own.incoming.get();
    detach(own, socket)?;
    let is_connect = js::is_text(&get!(&request, "method"), "CONNECT");
    let is_heard = if is_connect {
        listens!(server, "connect")
    } else {
        listens!(server, "upgrade")
    };
    if !is_heard {
        call!(socket, "destroy");
        return Ok(());
    }
    if let Some(state) = readable_of!(socket) {
        state.flowing.set(crate::streams::Flow::Unknown);
    }
    if is_connect {
        emit!(server, "connect", request, socket.clone(), rest)?;
    } else {
        emit!(server, "upgrade", request, socket.clone(), rest)?;
    }
    Ok(())
}

/// The listener of responses for `finish`.
pub(super) fn on_finish(call: &Call<'_>) -> Completion {
    let response = call.this;
    let socket = get!(response, "socket");
    if socket.is_nullish() {
        return Ok(Value::Undefined);
    }
    let (socket, Some(own)) = (&socket, connection_of!(&socket)) else {
        return Ok(Value::Undefined);
    };
    let request = own.requests.borrow_mut().pop_front();
    if let Some(request) = request
        && !is!(&request, "_consumed")
    {
        call!(&request, "_dump");
    }
    call!(response, "detachSocket", socket.clone());
    let closed = response.clone();
    js::next_tick(move || {
        emit_close(&closed)?;
        Ok(Value::Undefined)
    });
    if outgoing_of!(response).is_some_and(|state| state.is_last.get()) {
        call!(socket, "destroySoon");
        return Ok(Value::Undefined);
    }
    let next = own.waiting.borrow_mut().pop_front();
    if let Some(next) = next {
        call!(&next, "assignSocket", socket.clone());
        return Ok(Value::Undefined);
    }
    if own.started_at.get() == 0.0 {
        own.started_at.set(-1.0);
    }
    let server = own.server.get();
    let timeout = number(&get!(&server, "keepAliveTimeout"))?;
    if timeout > 0.0 {
        call!(socket, "setTimeout", timeout + 1000.0);
        own.is_keep_alive_timeout_set.set(true);
    }
    if !is!(&server, "listening") && is_idle(socket)? {
        call!(socket, "destroySoon");
    }
    Ok(Value::Undefined)
}

pub(super) fn on_timeout(call: &Call<'_>) -> Completion {
    let socket = call.this;
    let Some(own) = connection_of!(socket) else {
        return Ok(Value::Undefined);
    };
    let request = own.requests.borrow().back().cloned();
    let mut is_heard = false;
    if let Some(request) = request
        && !is!(&request, "complete")
    {
        is_heard |= js::to_boolean(&emit!(&request, "timeout", socket.clone())?);
    }
    if let Some(message) = message_of(socket)? {
        is_heard |= js::to_boolean(&emit!(&message, "timeout", socket.clone())?);
    }
    is_heard |= js::to_boolean(&emit!(&own.server.get(), "timeout", socket.clone())?);
    if !is_heard {
        call!(socket, "destroy");
    }
    Ok(Value::Undefined)
}

pub(super) fn on_error(call: &Call<'_>) -> Completion {
    if let Some(own) = connection_of!(call.this) {
        fail(&own.server.get(), call.this, call.argument(0))?;
    }
    Ok(Value::Undefined)
}

/// Ends a connection that something is wrong with.
fn fail(server: &Value, socket: &Value, error: Value) -> Completion<()> {
    let listeners = &classes()?.listeners;
    let event = js::string!("error");
    call!(
        socket,
        "removeListener",
        event.clone(),
        listeners.error.clone()
    );
    if !listens!(socket, "error") {
        call!(socket, "on", event, listeners.nothing.clone());
    }
    let is_heard = emit!(server, "clientError", error.clone(), socket.clone())?;
    if js::to_boolean(&is_heard) {
        return Ok(());
    }
    let is_answered = match message_of(socket)? {
        Some(message) => outgoing_of!(&message).is_some_and(|state| state.is_head_sent.get()),
        None => false,
    };
    if is!(socket, "writable") && !is_answered {
        let reason = if error.is_nullish() {
            Value::Undefined
        } else {
            get!(&error, "code")
        };
        let code = match &reason {
            Value::String(reason) => match reason.as_ascii() {
                Some("HPE_HEADER_OVERFLOW") => 431,
                Some("HPE_CHUNK_EXTENSIONS_OVERFLOW") => 413,
                Some("ERR_HTTP_REQUEST_TIMEOUT") => 408,
                _ => 400,
            },
            _ => 400,
        };
        let known = STATUS_CODES.iter().find(|(own, _)| *own == code);
        let text = known.map_or("", |(_, text)| *text);
        let head = format!("HTTP/1.1 {code} {text}\r\nConnection: close\r\n\r\n");
        call!(socket, "write", head, js::string!("latin1"));
    }
    call!(socket, "destroy", error);
    Ok(())
}

pub(super) fn on_end(call: &Call<'_>) -> Completion {
    let socket = call.this;
    let Some(own) = connection_of!(socket) else {
        return Ok(Value::Undefined);
    };
    let events = {
        let mut parser = own.parser.borrow_mut();
        parser.as_mut().map(|parser| parser.read(None, false))
    };
    let Some(events) = events else {
        return Ok(Value::Undefined);
    };
    let server = own.server.get();
    if !events.is_empty() {
        handle(&own, &server, socket, events)?;
        return Ok(Value::Undefined);
    }
    let last = own.waiting.borrow().back().cloned();
    let last = match last {
        Some(last) => Some(last),
        None => message_of(socket)?,
    };
    if is!(&server, "httpAllowHalfOpen")
        && let Some(last) = last
    {
        if let Some(state) = outgoing_of!(&last) {
            state.is_last.set(true);
        }
    } else {
        call!(socket, "end");
    }
    Ok(Value::Undefined)
}

pub(super) fn on_close(call: &Call<'_>) -> Completion {
    let socket = call.this;
    let Some(own) = connection_of!(socket) else {
        return Ok(Value::Undefined);
    };
    forget(&own)?;
    let requests = own.requests.take();
    for request in requests {
        call!(&request, "destroy", connection_reset("aborted"));
    }
    own.link_value(|it| &it.incoming, Value::Undefined);
    if let Some(message) = message_of(socket)? {
        emit_close(&message)?;
    }
    Ok(Value::Undefined)
}

/// Ends a connection whose request takes too long.
pub(super) fn check_timeouts(server: &Value, socket: &Value, now: f64) -> Completion<()> {
    let Some(own) = connection_of!(socket) else {
        return Ok(());
    };
    let started_at = own.started_at.get();
    if started_at <= 0.0 {
        return Ok(());
    }
    let mut limit = number(&get!(server, "headersTimeout"))?;
    if own.is_head_complete.get() || limit <= 0.0 {
        limit = number(&get!(server, "requestTimeout"))?;
    }
    if limit <= 0.0 || now - started_at < limit {
        return Ok(());
    }
    own.started_at.set(0.0);
    let (code, text) = ("ERR_HTTP_REQUEST_TIMEOUT", "Request timeout");
    let error = js::coded_error(ErrorKind::Error, code, text);
    fail(server, socket, error.into_value())
}
