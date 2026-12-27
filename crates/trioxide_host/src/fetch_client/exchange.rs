//! A request on its way, and its response.

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

use trioxide_ecma::{self as js, Completion, Coroutine, Deferred, JsString, Throw, Value};

use super::{
    connection::{self, Connection, number},
    errors,
    opening::Opening,
};
use crate::{
    buffer::{self, Encoding},
    fetch::{body::Body, headers::HeaderList},
    http::is_value,
    url::{Address, Part},
};

/// How much of a body waits here for the program at most, about.
const BUFFERED: usize = 64 * 1024;
/// How much of a body that nobody wants is read, so that the connection can be used again.
const DISCARDED: usize = 128 * 1024;

const PAYLOAD_METHODS: [&str; 6] = ["PUT", "POST", "PATCH", "QUERY", "PROPFIND", "PROPPATCH"];

/// The start of a response.
pub(super) struct Received {
    pub(super) status: u16,
    pub(super) reason: JsString,
    /// Names and values in turn.
    pub(super) headers: Vec<Value>,
}

/// The body of a response, as it arrives.
pub(super) struct Incoming {
    connection: Rc<Connection>,
    chunks: RefCell<VecDeque<Value>>,
    size: Cell<usize>,
    is_ended: Cell<bool>,
    error: RefCell<Option<Value>>,
    waiting: RefCell<Option<Deferred>>,
    is_discarded: Cell<bool>,
}

fn length_of(chunk: &Value) -> usize {
    js::with_bytes(chunk, <[u8]>::len).unwrap_or_default()
}

impl Incoming {
    pub(super) fn new(connection: &Rc<Connection>) -> Rc<Self> {
        Rc::new(Self {
            connection: Rc::clone(connection),
            chunks: RefCell::default(),
            size: Cell::default(),
            is_ended: Cell::default(),
            error: RefCell::default(),
            waiting: RefCell::default(),
            is_discarded: Cell::default(),
        })
    }

    /// Adds bytes, and tells whether there is room for more.
    pub(super) fn push(&self, chunk: Value) -> bool {
        self.size.update(|size| size + length_of(&chunk));
        if self.is_discarded.get() {
            if self.size.get() > DISCARDED {
                self.connection.close();
            }
            return true;
        }
        self.chunks.borrow_mut().push_back(chunk);
        self.wake();
        self.size.get() < BUFFERED
    }

    pub(super) fn end(&self) {
        self.is_ended.set(true);
        self.wake();
    }

    fn fail(&self, error: &Value) {
        if self.is_ended.replace(true) {
            return;
        }
        *self.error.borrow_mut() = Some(error.clone());
        self.wake();
    }

    fn wake(&self) {
        let waiting = self.waiting.take();
        if let Some(waiting) = waiting {
            waiting.resolve(Value::Undefined);
        }
    }

    /// The next bytes, or nothing at the end.
    pub(super) async fn next(&self, coroutine: &Coroutine) -> Completion<Option<Value>> {
        loop {
            let chunk = self.chunks.borrow_mut().pop_front();
            if let Some(chunk) = chunk {
                self.size.update(|size| size - length_of(&chunk));
                if !self.is_ended.get() && self.size.get() < BUFFERED {
                    self.connection.resume();
                }
                return Ok(Some(chunk));
            }
            let error = self.error.borrow().clone();
            if let Some(error) = error {
                return Err(Throw::new(error));
            }
            if self.is_ended.get() {
                return Ok(None);
            }
            let waiting = Deferred::new();
            let woken = waiting.promise();
            *self.waiting.borrow_mut() = Some(waiting);
            coroutine.await_value(woken).await?;
        }
    }

    pub(super) fn discard(&self) {
        self.is_discarded.set(true);
        let _chunks = self.chunks.take();
        if !self.is_ended.get() {
            self.connection.resume();
        }
    }
}

/// A request and its response.
pub(super) struct Exchange {
    pub(super) url: Rc<Address>,
    pub(super) is_head: bool,
    /// The line and headers of the request, without the empty line at the end.
    pub(super) head: Vec<u8>,
    /// What `content-length` says.
    pub(super) length: Option<f64>,
    /// Whether the method usually has a body.
    pub(super) expects_payload: bool,
    /// Whether the connection isn't used again.
    pub(super) is_reset: bool,
    pub(super) body: RefCell<Option<Body>>,
    pub(super) is_started: Cell<bool>,
    pub(super) incoming: OnceCell<Rc<Incoming>>,
    /// Called once the request starts on a connection.
    on_start: RefCell<Option<Box<dyn FnOnce()>>>,
    connection: RefCell<Option<Rc<Connection>>>,
    opening: RefCell<Option<Rc<Opening>>>,
    is_over: Cell<bool>,
    /// Settles once the start of the response is there.
    response: RefCell<Option<Deferred>>,
    received: RefCell<Option<Received>>,
}

/// The headers as they are sent, without those that the client decides on itself.
#[derive(Default)]
struct Lines {
    text: Vec<u8>,
    length: Option<f64>,
    is_reset: bool,
}

impl Lines {
    fn read(headers: &HeaderList) -> Result<Self, Value> {
        let mut own = Self::default();
        for [name, value] in headers.combined() {
            if !is_value(&value) {
                return Err(errors::invalid_argument(&format!("invalid {name} header")));
            }
            let lower = name.to_string().to_ascii_lowercase();
            match lower.as_str() {
                "content-length" => {
                    let length = leading_integer(&value.to_string());
                    let invalid = || errors::invalid_argument("invalid content-length header");
                    own.length = Some(length.ok_or_else(invalid)?);
                }
                "transfer-encoding" | "keep-alive" | "upgrade" => {
                    return Err(errors::invalid_argument(&format!("invalid {lower} header")));
                }
                "connection" => match value.to_string().to_lowercase().as_str() {
                    "close" => own.is_reset = true,
                    "keep-alive" => {}
                    _ => return Err(errors::invalid_argument("invalid connection header")),
                },
                "expect" => return Err(errors::not_supported("expect header not supported")),
                _ => {
                    own.text.extend(name.to_string().bytes());
                    own.text.extend(b": ");
                    own.text.extend(buffer::encode(&value, Encoding::Latin1));
                    own.text.extend(b"\r\n");
                }
            }
        }
        Ok(own)
    }
}

/// `parseInt(text, 10)`.
fn leading_integer(text: &str) -> Option<f64> {
    let text = text.trim_start();
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    let end = digits.find(|it: char| !it.is_ascii_digit());
    let digits = &digits[..end.unwrap_or(digits.len())];
    let number: f64 = digits.parse().ok()?;
    let is_negative = text.starts_with('-');
    let number = if is_negative { -number } else { number };
    number.is_finite().then_some(number)
}

impl Exchange {
    /// Whether a body of so many bytes isn't as long as the request says.
    #[expect(clippy::float_cmp, reason = "they are integers")]
    pub(super) fn has_other_length(&self, length: usize) -> bool {
        self.length.is_some_and(|it| it != number(length))
    }

    /// Sends a request. `on_start` is called once there is a connection.
    pub(super) fn send(
        url: Rc<Address>,
        method: &JsString,
        headers: &HeaderList,
        body: Option<Body>,
        on_start: Box<dyn FnOnce()>,
    ) -> Result<Rc<Self>, Value> {
        let lines = Lines::read(headers)?;
        let method = method.to_string();
        let is_head = method == "HEAD";
        let is_reset = lines.is_reset || is_head;
        let connection = if is_reset { "close" } else { "keep-alive" };
        let mut head = format!(
            "{method} {}{} HTTP/1.1\r\nhost: {}\r\nconnection: {connection}\r\n",
            url.get(Part::Pathname),
            url.get(Part::Search),
            url.get(Part::Host),
        )
        .into_bytes();
        head.extend(lines.text);
        let own = Rc::new(Self {
            url,
            is_head,
            head,
            length: lines.length,
            expects_payload: PAYLOAD_METHODS.contains(&method.as_str()),
            is_reset,
            body: RefCell::new(body),
            is_started: Cell::default(),
            incoming: OnceCell::new(),
            on_start: RefCell::new(Some(on_start)),
            connection: RefCell::default(),
            opening: RefCell::default(),
            is_over: Cell::default(),
            response: RefCell::new(Some(Deferred::new())),
            received: RefCell::default(),
        });
        own.connect();
        Ok(own)
    }

    /// Finds a connection for it, or makes one.
    pub(super) fn connect(self: &Rc<Self>) {
        let (connection, opening) = connection::find(self);
        let _old = self.connection.replace(Some(connection));
        let _old = self.opening.replace(opening);
    }

    pub(super) fn start(&self) {
        self.is_started.set(true);
        let _opening = self.opening.take();
        let on_start = self.on_start.take();
        if let Some(on_start) = on_start {
            on_start();
        }
    }

    /// Waits for the start of the response.
    pub(super) async fn response(&self, coroutine: &Coroutine) -> Completion<Received> {
        let promise = self.response.borrow().as_ref().map(Deferred::promise);
        coroutine.await_value(promise.unwrap_or_default()).await?;
        let received = self.received.take();
        received.ok_or_else(|| js::type_error("there is no response"))
    }

    pub(super) fn receive(&self, received: Received, incoming: Rc<Incoming>) {
        let _ = self.incoming.set(incoming);
        *self.received.borrow_mut() = Some(received);
        let response = self.response.take();
        if let Some(response) = response {
            response.resolve(Value::Undefined);
        }
    }

    /// The connection broke.
    pub(super) fn fail(&self, error: &Value) {
        if self.is_over.replace(true) {
            return;
        }
        let response = self.response.take();
        if let Some(response) = response {
            response.reject(error.clone());
        }
        if let Some(incoming) = self.incoming.get() {
            incoming.fail(error);
        }
    }

    /// Gives up, with the reason.
    pub(super) fn abort(self: &Rc<Self>, error: &Value) {
        if self.is_over.get() {
            return;
        }
        self.fail(error);
        let opening = self.opening.take();
        if let Some(opening) = opening {
            opening.give_up();
        }
        let connection = self.connection.take();
        if let Some(connection) = connection {
            connection.drop_exchange(self);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::leading_integer;

    #[test]
    fn lengths_are_read_like_parse_int() {
        let read = ["12, 12", " 7x", "-3", "x", ""].map(leading_integer);
        assert_eq!(read, [Some(12.0), Some(7.0), Some(-3.0), None, None]);
    }
}
