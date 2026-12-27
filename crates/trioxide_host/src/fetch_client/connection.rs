//! Connections, which like those of undici are kept for the next request.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    time::Duration,
};

use trioxide_ecma::{
    self as js, Attributes, Completion, Coroutine, Deferred, Object, Throw, Value,
};

use super::{
    errors,
    exchange::{Exchange, Incoming, Received},
    opening::{Opening, callback},
};
use crate::{
    fetch::body::{Origin, next_chunk},
    http::{Event, Parser, ResponseHead},
    tcp, tls,
    url::Part,
    web_streams::{readable, reader},
};

pub(super) const CONNECT_TIMEOUT: u64 = 10_000;
const HEADERS_TIMEOUT: u64 = 300_000;
const BODY_TIMEOUT: u64 = 300_000;
const IDLE_TIMEOUT: u64 = 4_000;
const MAX_IDLE_TIMEOUT: u64 = 600_000;

/// Encrypts and decrypts what goes over a socket, for `https:`.
struct Filter {
    session: tls::Client,
    is_secure: Cell<bool>,
}

pub(super) struct Connection {
    origin: String,
    host: String,
    port: u16,
    handle: Cell<Option<u32>>,
    filter: Option<Filter>,
    parser: RefCell<Parser>,
    exchange: RefCell<Option<Rc<Exchange>>>,
    timer: RefCell<Value>,
    /// How long it is kept without a request.
    keep_alive: Cell<u64>,
    is_writing: Cell<bool>,
    /// Whether it ends with the response.
    is_last: Cell<bool>,
    /// Whether the program has to take what arrived first.
    is_paused: Cell<bool>,
    is_reused: Cell<bool>,
    is_idle: Cell<bool>,
    is_closed: Cell<bool>,
    bytes_written: Cell<usize>,
    bytes_read: Cell<usize>,
}

thread_local! {
    /// The connections by their origin.
    static POOLS: RefCell<HashMap<String, Vec<Rc<Connection>>>> = RefCell::default();
}

/// A connection for a request, and what makes it if it is new.
pub(super) fn find(exchange: &Rc<Exchange>) -> (Rc<Connection>, Option<Rc<Opening>>) {
    let url = &exchange.url;
    let origin = url.get(Part::Origin).to_string();
    let idle = POOLS.with_borrow(|pools| {
        let mut own = pools.get(&origin)?.iter();
        own.find(|it| it.is_idle.get()).cloned()
    });
    if let Some(connection) = idle {
        connection.take(exchange);
        return (connection, None);
    }
    let is_encrypted = url.get(Part::Protocol).as_ascii() == Some("https:");
    let default = if is_encrypted { 443 } else { 80 };
    let host = url.get(Part::Hostname).to_string();
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let connection = Rc::new(Connection {
        origin: origin.clone(),
        host: host.to_owned(),
        port: url.get(Part::Port).to_string().parse().unwrap_or(default),
        handle: Cell::default(),
        filter: is_encrypted.then(|| Filter {
            session: tls::Client::new(host),
            is_secure: Cell::default(),
        }),
        parser: RefCell::new(Parser::of_fetch()),
        exchange: RefCell::new(Some(Rc::clone(exchange))),
        timer: RefCell::default(),
        keep_alive: Cell::new(IDLE_TIMEOUT),
        is_writing: Cell::default(),
        is_last: Cell::default(),
        is_paused: Cell::default(),
        is_reused: Cell::default(),
        is_idle: Cell::default(),
        is_closed: Cell::default(),
        bytes_written: Cell::default(),
        bytes_read: Cell::default(),
    });
    POOLS.with_borrow_mut(|pools| {
        pools
            .entry(origin)
            .or_default()
            .push(Rc::clone(&connection));
    });
    let opening = Opening::start(&connection, host, connection.port);
    (connection, Some(opening))
}

impl Connection {
    /// The socket is there, or there is none.
    pub(super) fn opened(self: &Rc<Self>, result: Result<u32, Value>) {
        let handle = match result {
            Ok(handle) => handle,
            Err(error) => {
                self.fail(&error);
                return;
            }
        };
        self.handle.set(Some(handle));
        // Data goes out without delay. After a minute without any it is checked whether the other
        // side is still there.
        tcp::set_no_delay(handle, true);
        tcp::set_keep_alive(handle, true, Duration::from_mins(1));
        self.resume();
        if self.filter.is_none() {
            self.start();
            return;
        }
        self.set_timer(CONNECT_TIMEOUT, |own| {
            let attempted = format!("address: {}:{}", own.host, own.port);
            own.fail(&errors::connect_timeout(&attempted, CONNECT_TIMEOUT));
        });
        self.decrypt(&Value::Undefined);
    }

    fn current(&self) -> Option<Rc<Exchange>> {
        self.exchange.borrow().clone()
    }

    fn is_current(&self, exchange: &Rc<Exchange>) -> bool {
        let own = self.exchange.borrow();
        own.as_ref().is_some_and(|own| Rc::ptr_eq(own, exchange))
    }

    /// What arrived for the program. Starts the exchange once the connection is secure.
    fn decrypt(self: &Rc<Self>, data: &Value) -> Vec<u8> {
        let Some(filter) = &self.filter else {
            return Vec::new();
        };
        let done = filter.session.exchange(data, &[]);
        if !done.output.is_empty() {
            self.send(done.output);
        }
        if let Some((code, message)) = done.failure {
            self.fail(&errors::tls(code, &message));
            return Vec::new();
        }
        if done.is_secure && !filter.is_secure.replace(true) {
            self.start();
        }
        done.plain
    }

    /// Uses the connection for another request, if the server hasn't closed it by then.
    fn take(self: &Rc<Self>, exchange: &Rc<Exchange>) {
        self.is_idle.set(false);
        self.is_reused.set(true);
        let _old = self.exchange.replace(Some(Rc::clone(exchange)));
        self.stop_timer();
        if let Some(handle) = self.handle.get() {
            tcp::refer_to(handle, true);
        }
        // As in undici: if the server closed it, the event loop knows by then.
        let (own, exchange) = (Rc::clone(self), Rc::clone(exchange));
        js::set_immediate(move || {
            if own.is_current(&exchange) {
                if own.is_closed.get() {
                    let _old = own.exchange.take();
                    exchange.connect();
                } else {
                    own.start();
                }
            }
            Ok(Value::Undefined)
        });
    }

    fn stop_timer(&self) {
        js::clear_host_timer(&self.timer.take());
    }

    fn set_timer(self: &Rc<Self>, delay: u64, action: impl Fn(&Rc<Self>) + 'static) {
        self.stop_timer();
        let timer = js::set_host_timer(callback(self, action), delay);
        *self.timer.borrow_mut() = timer;
    }

    fn refresh_timer(&self) {
        let timer = self.timer.borrow().clone();
        js::refresh_host_timer(&timer);
    }

    fn start(self: &Rc<Self>) {
        let Some(exchange) = self.current() else {
            return;
        };
        exchange.start();
        self.keep_alive.set(IDLE_TIMEOUT);
        self.is_last.set(exchange.is_reset);
        self.set_timer(HEADERS_TIMEOUT, |own| {
            if !own.is_writing.get() {
                own.fail(&errors::headers_timeout());
            }
        });
        let body = exchange.body.take();
        let Some(body) = body else {
            let has_length = exchange.expects_payload && exchange.length == Some(0.0);
            self.write_empty(&exchange, has_length);
            return;
        };
        if let Origin::Bytes(bytes) = &body.origin {
            let bytes = bytes.take();
            if self.write_whole(&exchange, &bytes).is_err() {
                exchange.abort(&errors::wrong_length());
            }
            return;
        }
        self.is_writing.set(true);
        let own = Rc::clone(self);
        let written = js::async_function_start(|coroutine| async move {
            let stream = body.stream;
            let result = own.write_body(&coroutine, &exchange, &stream).await;
            if let Err(throw) = result {
                exchange.abort(throw.value());
            }
            if own.is_current(&exchange) {
                own.is_writing.set(false);
                own.refresh_timer();
            }
            Ok(Value::Undefined)
        });
        drop(written);
    }

    fn write_empty(self: &Rc<Self>, exchange: &Exchange, has_length: bool) {
        let mut data = exchange.head.clone();
        if has_length {
            data.extend(b"content-length: 0\r\n");
        }
        data.extend(b"\r\n");
        self.write(data);
    }

    /// The head of a request that has a body with this first part.
    fn begin(&self, exchange: &Exchange) -> Vec<u8> {
        // Other servers might not expect a body, and take it for the next request.
        if !exchange.expects_payload {
            self.is_last.set(true);
        }
        let mut data = exchange.head.clone();
        match exchange.length {
            None => data.extend(b"transfer-encoding: chunked\r\n"),
            Some(length) => data.extend(format!("content-length: {length}\r\n\r\n").bytes()),
        }
        data
    }

    /// Writes a body that is there. Fails if it isn't as long as the request says.
    fn write_whole(self: &Rc<Self>, exchange: &Exchange, bytes: &[u8]) -> Result<(), ()> {
        if exchange.has_other_length(bytes.len()) {
            return Err(());
        }
        if bytes.is_empty() {
            self.write_empty(exchange, exchange.expects_payload);
            return Ok(());
        }
        let mut data = self.begin(exchange);
        if exchange.length.is_none() {
            data.extend(format!("\r\n{:x}\r\n", bytes.len()).bytes());
        }
        data.extend(bytes);
        if exchange.length.is_none() {
            data.extend(b"\r\n0\r\n\r\n");
        }
        self.write(data);
        Ok(())
    }

    async fn write_body(
        self: &Rc<Self>,
        coroutine: &Coroutine,
        exchange: &Rc<Exchange>,
        stream: &readable::Stream,
    ) -> Completion<()> {
        reader::lock(stream, false)?;
        let result = self.write_chunks(coroutine, exchange, stream).await;
        if stream.is_readable() {
            js::set_handled(&readable::cancel(stream, Value::Undefined));
        }
        let Some(written) = result? else {
            return Ok(());
        };
        if written == 0 {
            self.write_empty(exchange, exchange.expects_payload);
        } else if exchange.length.is_none() {
            self.write(b"\r\n0\r\n\r\n".to_vec());
        }
        if exchange.has_other_length(written) {
            return Err(Throw::new(errors::wrong_length()));
        }
        Ok(())
    }

    /// Writes what a stream gives, and returns how much that was, or nothing if the exchange ended.
    async fn write_chunks(
        self: &Rc<Self>,
        coroutine: &Coroutine,
        exchange: &Rc<Exchange>,
        stream: &readable::Stream,
    ) -> Completion<Option<usize>> {
        let mut written = 0;
        loop {
            let chunk = next_chunk(coroutine, stream).await?;
            if self.is_closed.get() || !self.is_current(exchange) {
                return Ok(None);
            }
            let Some(chunk) = chunk else {
                return Ok(Some(written));
            };
            let bytes = match &chunk {
                Value::String(text) => text.to_utf8().into_owned(),
                chunk => js::with_bytes(chunk, <[u8]>::to_vec)
                    .ok_or_else(|| js::type_error("Received non-Uint8Array chunk"))?,
            };
            if bytes.is_empty() {
                continue;
            }
            let total = written + bytes.len();
            if exchange.length.is_some_and(|it| number(total) > it) {
                return Err(Throw::new(errors::wrong_length()));
            }
            let mut data = if written == 0 {
                self.begin(exchange)
            } else {
                Vec::new()
            };
            if exchange.length.is_none() {
                data.extend(format!("\r\n{:x}\r\n", bytes.len()).bytes());
            }
            data.extend(bytes);
            written = total;
            if let Some(sent) = self.write(data) {
                coroutine.await_value(sent).await?;
            }
        }
    }

    /// Writes bytes. Returns a promise if the socket can't take them now.
    fn write(self: &Rc<Self>, data: Vec<u8>) -> Option<Value> {
        self.bytes_written.update(|count| count + data.len());
        match &self.filter {
            None => self.send(data),
            Some(filter) => self.send(filter.session.exchange(&Value::Undefined, &data).output),
        }
    }

    fn send(self: &Rc<Self>, data: Vec<u8>) -> Option<Value> {
        let mut promise = None;
        let is_done = tcp::send(self.handle.get()?, data, || {
            let sent = Deferred::new();
            promise = Some(sent.promise());
            let own = Rc::clone(self);
            js::native_closure("", move |call| {
                let failure = call.borrowed(0);
                if !failure.is_undefined() && !own.is_closed.get() {
                    own.fail(&errors::system(failure, "write", None));
                }
                sent.resolve(Value::Undefined);
                Ok(Value::Undefined)
            })
        });
        promise.filter(|_| !is_done)
    }

    /// Reads on, if it doesn't.
    pub(super) fn resume(self: &Rc<Self>) {
        let Some(handle) = self.handle.get().filter(|_| !self.is_closed.get()) else {
            return;
        };
        if self.is_paused.replace(false) {
            self.refresh_timer();
        }
        tcp::start_reading(handle, || {
            let own = Rc::clone(self);
            js::native_closure("", move |call| {
                if !own.is_closed.get() {
                    own.arrived(call.borrowed(0));
                }
                Ok(Value::Undefined)
            })
        });
    }

    fn arrived(self: &Rc<Self>, data: &Value) {
        if data.is_undefined() {
            self.end();
        } else if js::is_array(data).unwrap_or(false) {
            self.fail(&errors::system(data, "read", None));
        } else if self.filter.is_none() {
            // The parser's lists are made while the bytes are borrowed, so they are copied first.
            let bytes = js::with_bytes(data, <[u8]>::to_vec);
            self.read(&bytes.unwrap_or_default());
        } else {
            let plain = self.decrypt(data);
            if !plain.is_empty() && !self.is_closed.get() {
                self.read(&plain);
            }
        }
    }

    fn read(self: &Rc<Self>, data: &[u8]) {
        self.bytes_read.update(|count| count + data.len());
        let exchange = self.current().filter(|it| it.is_started.get());
        let Some(exchange) = exchange else {
            self.fail(&self.socket_error("bad response"));
            return;
        };
        if exchange.incoming.get().is_some() {
            self.refresh_timer();
        }
        let events = self
            .parser
            .borrow_mut()
            .read_for_fetch(Some(data), exchange.is_head);
        if !self.handle_events(events)
            && !self.is_closed.get()
            && let Some(handle) = self.handle.get()
        {
            self.is_paused.set(true);
            tcp::stop_reading(handle);
        }
    }

    /// The server closed it.
    fn end(self: &Rc<Self>) {
        if self.filter.as_ref().is_some_and(|it| !it.is_secure.get()) {
            let message = "Client network socket disconnected before secure TLS connection was \
                           established";
            self.fail(&errors::coded(message, "ECONNRESET"));
            return;
        }
        let exchange = self.current().filter(|it| it.incoming.get().is_some());
        if let Some(exchange) = exchange.filter(|_| self.is_last.get()) {
            let events = self
                .parser
                .borrow_mut()
                .read_for_fetch(None, exchange.is_head);
            self.handle_events(events);
            if self.is_closed.get() {
                return;
            }
        }
        self.fail(&self.socket_error("other side closed"));
    }

    /// Whether there is room for more.
    fn handle_events(self: &Rc<Self>, events: Vec<Event>) -> bool {
        let mut has_room = true;
        for event in events {
            if self.is_closed.get() {
                break;
            }
            match event {
                Event::Response(head) => self.on_head(head),
                Event::Body(bytes) => {
                    let exchange = self.current();
                    if let Some(incoming) = exchange.as_ref().and_then(|it| it.incoming.get()) {
                        has_room = incoming.push(bytes);
                    }
                }
                Event::End(_) => self.finish(),
                Event::Failed(problem, _) => {
                    self.fail(&errors::parser(problem));
                    return true;
                }
                Event::Request(_) | Event::Upgrade(_) => {}
            }
        }
        has_room
    }

    fn on_head(self: &Rc<Self>, head: ResponseHead) {
        if let Some(problem) = match head.status {
            100 => Some("bad response"),
            101 => Some("bad upgrade"),
            _ => None,
        } {
            self.fail(&self.socket_error(problem));
            return;
        }
        self.refresh_timer();
        let Some(exchange) = self.current().filter(|_| head.status >= 200) else {
            return;
        };
        if !head.stays_open {
            self.is_last.set(true);
        }
        for pair in head.headers.chunks(2) {
            if let [Value::String(name), Value::String(value)] = pair
                && name.to_string().eq_ignore_ascii_case("keep-alive")
                && let Some(seconds) = timeout_of(&value.to_string())
            {
                let delay = (seconds * 1000).saturating_sub(1000);
                self.keep_alive.set(delay.min(MAX_IDLE_TIMEOUT));
                if delay == 0 {
                    self.is_last.set(true);
                }
            }
        }
        self.set_timer(BODY_TIMEOUT, |own| {
            if !own.is_paused.get() {
                own.fail(&errors::body_timeout());
            }
        });
        let received = Received {
            status: head.status,
            reason: head.reason,
            headers: head.headers,
        };
        exchange.receive(received, Incoming::new(self));
    }

    /// The response is complete.
    fn finish(self: &Rc<Self>) {
        let exchange = self.exchange.take();
        if let Some(incoming) = exchange.as_ref().and_then(|it| it.incoming.get()) {
            incoming.end();
        }
        if self.is_writing.get() || self.is_last.get() {
            self.close();
            return;
        }
        self.stop_timer();
        let own = Rc::clone(self);
        js::set_immediate(move || {
            if !own.is_closed.get() {
                own.is_idle.set(true);
                if let Some(handle) = own.handle.get() {
                    tcp::refer_to(handle, false);
                }
                own.set_timer(own.keep_alive.get().max(1), |own| own.close());
                own.resume();
            }
            Ok(Value::Undefined)
        });
    }

    fn socket_error(&self, message: &str) -> Value {
        let socket = Object::new();
        let handle = self.handle.get();
        let own = handle.and_then(tcp::local_address);
        let other = handle.and_then(tcp::peer_address);
        let show = |name: &str, value: Value| {
            socket.define_value(name, value, Attributes::ALL);
        };
        if let Some(own) = own {
            show("localAddress", own.ip().to_string().into());
            show("localPort", u32::from(own.port()).into());
        }
        if let Some(other) = other {
            let family = if other.is_ipv4() { "IPv4" } else { "IPv6" };
            show("remoteAddress", other.ip().to_string().into());
            show("remotePort", u32::from(other.port()).into());
            show("remoteFamily", family.into());
        }
        show("timeout", Value::Undefined);
        show("bytesWritten", number(self.bytes_written.get()).into());
        show("bytesRead", number(self.bytes_read.get()).into());
        errors::socket(message, socket)
    }

    fn fail(&self, error: &Value) {
        let exchange = self.current();
        // Its request wasn't sent yet: `take` sends it over another one.
        let is_unsent =
            self.is_reused.get() && exchange.as_ref().is_some_and(|it| !it.is_started.get());
        self.close();
        if is_unsent {
            return;
        }
        let _exchange = self.exchange.take();
        if let Some(exchange) = exchange {
            exchange.fail(error);
        }
    }

    /// Closes the connection if it is an exchange's.
    pub(super) fn drop_exchange(&self, exchange: &Rc<Exchange>) {
        if self.is_current(exchange) {
            let _exchange = self.exchange.take();
            self.close();
        }
    }

    pub(super) fn close(&self) {
        if self.is_closed.replace(true) {
            return;
        }
        self.is_idle.set(false);
        self.stop_timer();
        if let Some(handle) = self.handle.get() {
            let closed = js::native_closure("", |_| Ok(Value::Undefined));
            tcp::close_handle(handle, closed);
        }
        let _dropped = POOLS.with_borrow_mut(|pools| {
            let own = pools.get_mut(&self.origin)?;
            let index = own
                .iter()
                .position(|it| std::ptr::eq(&raw const **it, self))?;
            let dropped = own.remove(index);
            if own.is_empty() {
                pools.remove(&self.origin);
            }
            Some(dropped)
        });
    }
}

/// How many seconds a server keeps a connection, by the header `Keep-Alive`.
fn timeout_of(value: &str) -> Option<u64> {
    let mut values = value.match_indices("timeout=");
    values.find_map(|(at, found)| {
        let rest = &value[at + found.len()..];
        let end = rest.find(|it: char| !it.is_ascii_digit());
        rest[..end.unwrap_or(rest.len())].parse().ok()
    })
}

#[expect(clippy::cast_precision_loss, reason = "bodies are shorter")]
pub(super) const fn number(length: usize) -> f64 {
    length as f64
}
