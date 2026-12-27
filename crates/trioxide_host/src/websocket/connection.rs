//! The connection of a `WebSocket`, and what came of it so far.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
};

use trioxide_ecma::{
    self as js, Code, Completion, Face, Header, Instance, JsString, Object, Value, ValueLink,
};

use super::frames::{BINARY, CLOSE, PING, PONG, Reader, Step, TEXT, frame, handshake};
use crate::{
    access::{call, is},
    blob,
    common::object,
    fetch::headers::HeaderList,
    functions::function_of,
    hidden::faced,
    http::{Event, Parser, ResponseHead},
    net, tls,
    url::{Address, Part},
    web_events::{close_event, error_event, message_event},
};

const CONNECT_TIMEOUT: u64 = 10_000;
const HEADERS_TIMEOUT: u64 = 300_000;
const MAX_HEADER_SIZE: usize = 16 << 10;

pub(super) const CONNECTING: u8 = 0;
pub(super) const OPEN: u8 = 1;
pub(super) const CLOSING: u8 = 2;
pub(super) const CLOSED: u8 = 3;

/// The events that have an `on…` property.
pub(super) const KINDS: [&str; 4] = ["open", "error", "close", "message"];

thread_local! {
    static CONNECTION: js::PrivateName = js::PrivateName::new("connection");
}

/// What waits for a blob to be read.
struct Waiting {
    /// A frame, or a promise for the bytes of one.
    data: Value,
    is_blob: bool,
    size: f64,
}

pub(super) struct Connection {
    header: Header,
    face: Face,
    /// What the program has.
    object: ValueLink,
    socket: ValueLink,
    timer: ValueLink,
    /// The values of the `on…` properties, in the order of [`KINDS`].
    pub(super) handlers: [ValueLink; 4],
    pub(super) url: Address,
    protocols: Vec<JsString>,
    /// What the server has to answer to the key.
    accept: RefCell<String>,
    /// What reads the response, until there is one.
    parser: RefCell<Option<Parser>>,
    reader: RefCell<Reader>,
    is_stopped: Cell<bool>,
    has_sent_close: Cell<bool>,
    has_received_close: Cell<bool>,
    /// The code and the reason that the server closed the connection with.
    reason: RefCell<Option<(u16, JsString)>>,
    queue: RefCell<VecDeque<Waiting>>,
    is_sending: Cell<bool>,
    pub(super) state: Cell<u8>,
    pub(super) protocol: RefCell<JsString>,
    pub(super) extensions: RefCell<JsString>,
    pub(super) wants_buffers: Cell<bool>,
    pub(super) buffered: Cell<f64>,
}

faced!(
    Connection,
    CONNECTIONS,
    [object, socket, timer],
    |this, links| {
        for handler in &this.handlers {
            links.value(handler);
        }
    }
);

/// The connection of a `WebSocket`.
pub(super) fn connection_of(value: &Value) -> Option<Instance<Connection>> {
    let own = CONNECTION.with(|name| value.as_object()?.private_field(name))?;
    js::instance_behind(&own)
}

/// Opens the connection of a new `WebSocket`, to whose request `headers` belong.
pub(super) fn open(
    socket_object: &Object,
    url: Address,
    protocols: Vec<JsString>,
    headers: &HeaderList,
) -> Completion<()> {
    let is_secure = url.get(Part::Protocol) == *"wss:";
    let host = url.get(Part::Hostname).to_string();
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let port = url.get(Part::Port).to_string();
    let port = port.parse().unwrap_or(if is_secure { 443 } else { 80 });
    let options = object([("host", host.into()), ("port", port.into())]);
    let connection = Instance::new(Connection {
        header: Header::default(),
        face: Face::default(),
        object: ValueLink::default(),
        socket: ValueLink::default(),
        timer: ValueLink::default(),
        handlers: std::array::from_fn(|_| ValueLink::default()),
        url,
        protocols,
        accept: RefCell::default(),
        parser: RefCell::new(Some(Parser::of_response(MAX_HEADER_SIZE, "GET"))),
        reader: RefCell::default(),
        is_stopped: Cell::new(false),
        has_sent_close: Cell::new(false),
        has_received_close: Cell::new(false),
        reason: RefCell::default(),
        queue: RefCell::default(),
        is_sending: Cell::new(false),
        state: Cell::new(CONNECTING),
        protocol: RefCell::new(JsString::empty()),
        extensions: RefCell::new(JsString::empty()),
        wants_buffers: Cell::new(false),
        buffered: Cell::new(0.0),
    });
    connection.link_value(|it| &it.object, socket_object.into());
    CONNECTION.with(|name| {
        socket_object.set_private_field(name, js::face(&connection).into());
    });
    let request = connection.request(headers);
    let socket = if is_secure {
        let is_address =
            host.contains(':') || host.bytes().all(|it| it == b'.' || it.is_ascii_digit());
        let name = if is_address { "" } else { host };
        let protocols = js::create_array_from_list(["http/1.1".into()]);
        options.define_value("servername", name, js::Attributes::ALL);
        options.define_value("ALPNProtocols", protocols, js::Attributes::ALL);
        tls::connect_with(&[options.into()])?
    } else {
        net::connect_by(&[options.into()])?
    };
    connection.link_value(|it| &it.socket, socket.clone());
    connection.start_timer(CONNECT_TIMEOUT);
    let on_connect = function_with(&connection, &request.into(), |call| {
        let ([connection], [request]) = (call.instances(), call.values());
        let connection: &Instance<Connection> = connection.instance();
        connection.start_timer(HEADERS_TIMEOUT);
        let socket = connection.socket.get();
        call!(&socket, "setNoDelay", true);
        Ok(call!(&socket, "write", request.clone(), "latin1"))
    });
    let connected = if is_secure {
        "secureConnect"
    } else {
        "connect"
    };
    call!(&socket, "once", connected, on_connect);
    connection.listen("data", |call| {
        let [connection] = call.instances();
        let connection: &Instance<Connection> = connection.instance();
        js::with_bytes(call.borrowed(0), <[u8]>::to_vec)
            .map_or(Ok(()), |bytes| connection.on_data(&bytes))?;
        Ok(Value::Undefined)
    })?;
    connection.listen("error", |call| {
        let [connection] = call.instances();
        let connection: &Instance<Connection> = connection.instance();
        if connection.state.get() == CONNECTING {
            connection.refuse()?;
        } else {
            connection.state.set(CLOSING);
        }
        Ok(Value::Undefined)
    })?;
    connection.listen("close", |call| {
        let [connection] = call.instances();
        let connection: &Instance<Connection> = connection.instance();
        connection.on_close()?;
        Ok(Value::Undefined)
    })
}

/// A function that keeps a connection and a value.
fn function_with(connection: &Instance<Connection>, value: &Value, code: Code) -> Value {
    let kept = js::Kept::of_cyclic(&js::Nullable::of(connection.clone()));
    let captured = js::captured([], [value], [kept]);
    js::function_create(js::FunctionKind::Method, &js::key!(""), 0, captured, code).into()
}

/// The extensions that a server chose, with their parameters among them.
fn read_extensions(text: &str) -> Vec<(&str, &str)> {
    let parts = text.split(';').map(|it| {
        let mut parts = it.split('=');
        let name = parts.next().unwrap_or_default();
        (
            name.trim_start(),
            parts.next().unwrap_or_default().trim_end(),
        )
    });
    parts.collect()
}

const fn is_status_code(code: u16) -> bool {
    matches!(code, 1000..=1003 | 1007..=1014 | 3000..=4999)
}

/// "UTF-8 decode without BOM or fail", except that this leaves out a byte order mark, as undici
/// does.
fn decode(bytes: &[u8]) -> Option<JsString> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    std::str::from_utf8(bytes).ok().map(JsString::from)
}

impl Connection {
    /// The request that opens the connection.
    fn request(&self, list: &HeaderList) -> JsString {
        let [key, accept] = handshake();
        *self.accept.borrow_mut() = accept;
        list.append("sec-websocket-key", key);
        list.append("sec-websocket-version", "13");
        for protocol in &self.protocols {
            list.append("sec-websocket-protocol", protocol.clone());
        }
        list.append(
            "sec-websocket-extensions",
            "permessage-deflate; client_max_window_bits",
        );
        for (name, value) in [("accept", "*/*"), ("accept-language", "*")] {
            if !list.has(name) {
                list.append(name, value);
            }
        }
        list.set("sec-fetch-mode", "websocket");
        let encodings = if self.url.get(Part::Protocol) == *"wss:" {
            "br, gzip, deflate"
        } else {
            "gzip, deflate"
        };
        for (name, value) in [
            ("user-agent", "node"),
            ("pragma", "no-cache"),
            ("cache-control", "no-cache"),
            ("accept-encoding", encodings),
        ] {
            if !list.has(name) {
                list.append(name, value);
            }
        }
        list.delete("host");
        let [path, search, host] =
            [Part::Pathname, Part::Search, Part::Host].map(|part| self.url.get(part));
        let mut text = format!(
            "GET {path}{search} HTTP/1.1\r\nhost: {host}\r\nconnection: upgrade\r\n\
             upgrade: websocket\r\n"
        );
        for [name, value] in list.separated() {
            text.extend([&*name.to_string(), ": ", &value.to_string(), "\r\n"]);
        }
        text.push_str("\r\n");
        text.into()
    }

    fn fire(&self, event: Value) -> Completion<()> {
        call!(&self.object.get(), "dispatchEvent", event);
        Ok(())
    }

    fn write(&self, data: Vec<u8>) -> Completion<()> {
        call!(&self.socket.get(), "write", js::create_uint8_array(data));
        Ok(())
    }

    fn stop_timer(&self) {
        js::clear_host_timer(&self.timer.get());
    }

    fn refuse(&self) -> Completion<()> {
        if self.state.get() == CONNECTING {
            self.fail("Received network error or non-101 status code.")?;
        }
        Ok(())
    }

    /// Ends a connection that something is wrong with.
    fn fail(&self, reason: &str) -> Completion<()> {
        self.is_stopped.set(true);
        self.stop_timer();
        call!(&self.socket.get(), "destroy");
        let was_connecting = self.state.get() == CONNECTING;
        if was_connecting {
            self.state.set(CLOSED);
        }
        self.fire(error_event(reason))?;
        if was_connecting {
            self.fire(close_event(false, 1006, JsString::empty()))?;
        }
        Ok(())
    }

    /// Tells the server why, too.
    fn fail_with(&self, code: u16, reason: &str) -> Completion<()> {
        self.close(Some(code), &reason.into())?;
        self.fail(reason)
    }

    fn on_close(&self) -> Completion<()> {
        self.stop_timer();
        if self.state.get() == CONNECTING {
            return self.refuse();
        }
        // It never was a connection for the program, or it has heard of the end.
        if self.state.get() == CLOSED || self.parser.borrow().is_some() {
            return Ok(());
        }
        self.is_stopped.set(true);
        self.state.set(CLOSED);
        let has_received_close = self.has_received_close.get();
        let (code, reason) = self.reason.take().unwrap_or_else(|| {
            let code = if has_received_close { 1005 } else { 1006 };
            (code, JsString::empty())
        });
        let was_clean = self.has_sent_close.get() && has_received_close;
        self.fire(close_event(was_clean, code, reason))
    }

    fn on_message(&self, is_text: bool, data: Vec<u8>) -> Completion<()> {
        if self.state.get() != OPEN {
            return Ok(());
        }
        let data = if is_text {
            match decode(&data) {
                Some(text) => text.into(),
                None => return self.fail("Received invalid UTF-8 in text frame."),
            }
        } else if self.wants_buffers.get() {
            js::array_buffer(data)
        } else {
            blob::of_bytes(data, "")
        };
        let origin = self.url.get(Part::Origin);
        self.fire(message_event("message", data, origin, Vec::new())?)
    }

    pub(super) fn close(&self, code: Option<u16>, reason: &JsString) -> Completion<()> {
        if self.state.get() == CONNECTING {
            self.fail("Connection was closed before it was established.")?;
            self.state.set(CLOSING);
        } else if self.state.get() == OPEN {
            let mut body = Vec::new();
            if let Some(code) = code {
                body.extend(code.to_be_bytes());
                body.extend(reason.to_string().into_bytes());
            }
            self.write(frame(CLOSE, &body))?;
            self.has_sent_close.set(true);
            self.state.set(CLOSING);
        }
        Ok(())
    }
}

/// What a connection does that needs it again later.
trait Connected {
    fn start_timer(&self, delay: u64);
    fn listen(&self, kind: &str, code: Code) -> Completion<()>;
    fn on_data(&self, data: &[u8]) -> Completion<()>;
    fn on_response(&self, head: &ResponseHead, rest: &Value) -> Completion<()>;
    /// Reads what arrived.
    fn run(&self) -> Completion<()>;
    fn on_control(&self, opcode: u8, body: &[u8]) -> Completion<()>;
    /// Writes a message of so many bytes.
    fn write_message(&self, frame: Value, size: f64) -> Completion<()>;
    fn send_queue(&self) -> Completion<()>;
}

impl Connected for Instance<Connection> {
    fn start_timer(&self, delay: u64) {
        self.stop_timer();
        let refuse = function_of(&js::key!(""), 0, self, |call| {
            let [connection] = call.instances();
            let connection: &Instance<Connection> = connection.instance();
            connection.refuse()?;
            Ok(Value::Undefined)
        });
        self.link_value(|it| &it.timer, js::set_host_timer(refuse, delay));
    }

    fn listen(&self, kind: &str, code: Code) -> Completion<()> {
        let listener = function_of(&js::key!(""), 0, self, code);
        call!(&self.socket.get(), "on", kind, listener);
        Ok(())
    }

    fn on_data(&self, data: &[u8]) -> Completion<()> {
        if self.is_stopped.get() {
            return Ok(());
        }
        let events = {
            let mut parser = self.parser.borrow_mut();
            let Some(parser) = &mut *parser else {
                drop(parser);
                self.reader.borrow_mut().push(data);
                return self.run();
            };
            parser.read(Some(data), true)
        };
        let mut answer = None;
        let mut rest = Value::Undefined;
        for event in events {
            match event {
                // Other responses may come before the one that counts.
                Event::Response(head) if head.status == 101 || head.status >= 200 => {
                    answer = Some(head);
                }
                Event::Upgrade(own) => rest = own,
                Event::Failed(..) if answer.is_none() => {
                    drop(self.parser.take());
                    return self.refuse();
                }
                _ => {}
            }
        }
        answer.map_or(Ok(()), |head| self.on_response(&head, &rest))
    }

    fn on_response(&self, head: &ResponseHead, rest: &Value) -> Completion<()> {
        drop(self.parser.take());
        self.stop_timer();
        if head.status != 101 {
            return self.refuse();
        }
        let list = HeaderList::default();
        for [name, value] in head.headers.as_chunks().0 {
            list.append(js::to_string(name)?, js::to_string(value)?);
        }
        let get = |name: &str| list.get(&name.into());
        let is = |name: &str, value: &str| {
            get(name).is_some_and(|it| it.to_string().eq_ignore_ascii_case(value))
        };
        let protocol = get("sec-websocket-protocol");
        let extensions = get("sec-websocket-extensions");
        let text = extensions.as_ref().map(ToString::to_string);
        let chosen = read_extensions(text.as_deref().unwrap_or_default());
        let find = |name: &str| chosen.iter().rev().find(|it| it.0 == name).map(|it| it.1);
        let accept = get("sec-websocket-accept");
        let has_protocol = protocol.as_ref().is_some_and(|it| !it.is_empty());
        let problems = [
            (
                !self.protocols.is_empty() && !has_protocol,
                "Server did not respond with sent protocols.",
            ),
            (
                !is("upgrade", "websocket"),
                "Server did not set Upgrade header to \"websocket\".",
            ),
            (
                !is("connection", "upgrade"),
                "Server did not set Connection header to \"upgrade\".",
            ),
            (
                accept.is_none_or(|it| it != *self.accept.borrow().as_str()),
                "Incorrect hash received in Sec-WebSocket-Accept header.",
            ),
            (
                extensions.is_some() && find("permessage-deflate").is_none(),
                "Sec-WebSocket-Extensions header does not match.",
            ),
            (
                protocol
                    .as_ref()
                    .is_some_and(|it| !self.protocols.contains(it)),
                "Protocol was not set in the opening handshake.",
            ),
        ];
        if let Some((_, problem)) = problems.iter().find(|(is_wrong, _)| *is_wrong) {
            return self.fail(problem);
        }
        if extensions.is_some() {
            let bits = find("server_max_window_bits").unwrap_or_default();
            self.reader.borrow_mut().accept_compressed(bits);
        }
        *self.protocol.borrow_mut() = protocol.unwrap_or_else(JsString::empty);
        *self.extensions.borrow_mut() = extensions.unwrap_or_else(JsString::empty);
        self.state.set(OPEN);
        let class = js::host_global_at(js::site!("Event"))?;
        self.fire(js::evaluate_new(&class, &["open".into()], "Event")?)?;
        js::with_bytes(rest, |rest| self.reader.borrow_mut().push(rest));
        self.run()
    }

    fn run(&self) -> Completion<()> {
        while !self.is_stopped.get() {
            let Some(step) = self.reader.borrow_mut().next() else {
                return Ok(());
            };
            match step {
                Step::Message { is_text, data } => self.on_message(is_text, data)?,
                Step::Wrong(problem) => self.fail(problem)?,
                Step::Refused(code, problem) => self.fail_with(code, problem)?,
                Step::Control(opcode, body) => {
                    self.on_control(opcode, &body)?;
                    let socket = self.socket.get();
                    if !self.is_stopped.get() && is!(&socket, "writableNeedDrain") {
                        // A server that asks for answers has to read them.
                        call!(&socket, "pause");
                        let on_drain = function_of(&js::key!(""), 0, self, |call| {
                            let [connection] = call.instances();
                            let connection: &Instance<Connection> = connection.instance();
                            call!(&connection.socket.get(), "resume");
                            connection.run()?;
                            Ok(Value::Undefined)
                        });
                        call!(&socket, "once", "drain", on_drain);
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    }

    fn on_control(&self, opcode: u8, body: &[u8]) -> Completion<()> {
        if opcode == PING {
            self.write(frame(PONG, body))?;
        }
        if opcode != CLOSE {
            return Ok(());
        }
        let (code, rest) = match body {
            [] => (None, body),
            [_] => return self.fail("Received close frame with a 1-byte body."),
            [first, second, rest @ ..] => (Some(u16::from_be_bytes([*first, *second])), rest),
        };
        if code.is_some_and(|code| !is_status_code(code)) {
            return self.fail_with(1002, "Invalid status code");
        }
        let Some(reason) = decode(rest) else {
            return self.fail_with(1007, "Invalid UTF-8");
        };
        *self.reason.borrow_mut() = Some((code.unwrap_or(1005), reason));
        if !self.has_sent_close.get() {
            let answer = js::create_uint8_array(frame(CLOSE, &body[..body.len().min(2)]));
            let on_written = function_of(&js::key!(""), 1, self, |call| {
                let [connection] = call.instances();
                let connection: &Instance<Connection> = connection.instance();
                if !js::to_boolean(call.borrowed(0)) {
                    connection.has_sent_close.set(true);
                }
                Ok(Value::Undefined)
            });
            call!(&self.socket.get(), "write", answer, on_written);
        }
        self.state.set(CLOSING);
        self.has_received_close.set(true);
        self.is_stopped.set(true);
        Ok(())
    }

    fn write_message(&self, frame: Value, size: f64) -> Completion<()> {
        let finish = function_with(self, &size.into(), |call| {
            let ([connection], [size]) = (call.instances(), call.values());
            let connection: &Instance<Connection> = connection.instance();
            let size = js::to_number(size)?;
            connection.buffered.update(|buffered| buffered - size);
            Ok(Value::Undefined)
        });
        call!(&self.socket.get(), "write", frame, finish);
        Ok(())
    }

    fn send_queue(&self) -> Completion<()> {
        self.is_sending.set(true);
        let own = self.clone();
        js::async_function_start(move |coroutine| async move {
            loop {
                let next = own.queue.borrow_mut().pop_front();
                let Some(Waiting {
                    mut data,
                    is_blob,
                    size,
                }) = next
                else {
                    break;
                };
                if is_blob {
                    let bytes = coroutine.await_value(data).await?;
                    let bytes = js::with_bytes(&bytes, |bytes| frame(BINARY, bytes));
                    data = js::create_uint8_array(bytes.unwrap_or_default()).into();
                }
                own.write_message(data, size)?;
            }
            own.is_sending.set(false);
            Ok(Value::Undefined)
        })?;
        Ok(())
    }
}

/// `send(data)` with a `Blob`, bytes or a string.
pub(super) fn send(own: &Instance<Connection>, data: &Value) -> Completion<()> {
    if own.state.get() == CONNECTING {
        let message = "Sent before connected.";
        return Err(js::dom_exception("InvalidStateError", message));
    }
    if own.state.get() != OPEN {
        return Ok(());
    }
    let is_blob = blob::is_blob(data);
    let (data, size) = if is_blob {
        let size = crate::access::get!(data, "size");
        (call!(data, "arrayBuffer"), js::to_number(&size)?)
    } else {
        let (frame, size) = match data {
            Value::String(text) => {
                let text = text.to_string();
                (frame(TEXT, text.as_bytes()), text.len())
            }
            data => js::with_bytes(data, |bytes| (frame(BINARY, bytes), bytes.len()))
                .unwrap_or_else(|| (frame(BINARY, &[]), 0)),
        };
        (
            js::create_uint8_array(frame).into(),
            js::to_number(&size.into())?,
        )
    };
    own.buffered.update(|buffered| buffered + size);
    // Messages stay in order.
    if !is_blob && !own.is_sending.get() {
        return own.write_message(data, size);
    }
    own.queue.borrow_mut().push_back(Waiting {
        data,
        is_blob,
        size,
    });
    if !own.is_sending.get() {
        own.send_queue()?;
    }
    Ok(())
}
