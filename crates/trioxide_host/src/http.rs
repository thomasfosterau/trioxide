//! `native:http`: parsing HTTP/1.1 requests, for `node:http`'s servers, and responses, for its
//! client and `fetch`.
//!
//! As strict as Node's parser where a server and a proxy in front of it could disagree on where
//! a message ends.

mod headers;

use std::cell::RefCell;

use trioxide_ecma::{self as js, Call, Completion, JsString, Value};

use crate::buffer;

pub use self::headers::{
    append_header, append_pairs, append_valid, clear_headers, combine_headers, create_headers,
    delete_header, find_header, get_header, has_header, header_iterators, header_pairs,
    list_cookies, list_headers, list_texts, set_header, set_valid,
};

/// What a parser reports.
pub(crate) enum Event {
    Request(RequestHead),
    Response(ResponseHead),
    /// A part of a body: a `Buffer`, or a plain `Uint8Array` for `fetch`.
    Body(Value),
    /// The message ended, with these raw trailers.
    End(Vec<Value>),
    /// With Node's code and message, and the bytes that are left.
    Failed(Problem, Vec<u8>),
    /// The rest is another protocol. These are its bytes.
    Upgrade(Value),
}

impl Event {
    /// The values that `fetch` gets for it: its kind and what belongs to it.
    fn values(self, values: &mut Vec<Value>) {
        let kind = |kind: u8| Value::from(u32::from(kind));
        match self {
            Self::Response(head) => values.extend([
                kind(0),
                u32::from(head.status).into(),
                head.reason.into(),
                js::create_array_from_list(head.headers).into(),
                head.stays_open.into(),
            ]),
            Self::Body(bytes) => values.extend([kind(1), bytes]),
            Self::End(trailers) => {
                values.extend([kind(2), js::create_array_from_list(trailers).into()]);
            }
            Self::Failed((code, message), _) => {
                values.extend([kind(3), code.into(), message.into()]);
            }
            Self::Request(_) | Self::Upgrade(_) => {}
        }
    }
}

/// Where a parser is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Head,
    /// In a body with this many bytes left.
    Sized(u64),
    /// In a body that lasts as long as the connection.
    Unsized,
    ChunkSize,
    Chunk(u64),
    ChunkEnd,
    Trailers,
    Failed,
}

/// Which messages a parser reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Request,
    Response {
        /// Whether the request was `HEAD`, whose response has no body.
        is_head: bool,
        reader: Reader,
    },
}

/// Who reads the responses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reader {
    Fetch,
    Http {
        /// Whether the request was `CONNECT`, after which the connection is the program's.
        is_connect: bool,
    },
}

pub(crate) struct Parser {
    kind: Kind,
    state: State,
    /// What isn't complete yet.
    input: Vec<u8>,
    max_header_size: usize,
    /// Whether the program can take over a connection that switches protocols.
    accepts_upgrade: bool,
}

/// A problem with a request: Node's code and message for it.
pub(crate) type Problem = (&'static str, &'static str);

/// `response_parser(maxHeaderSize)`: a function that takes a chunk of the responses of a
/// connection, or `undefined` at its end, and whether the request was `HEAD`. It returns what the
/// chunk means: events, each followed by its values.
pub fn response_parser(call: &Call<'_>) -> Completion {
    let parser = RefCell::new(Parser {
        kind: Kind::Response {
            is_head: false,
            reader: Reader::Fetch,
        },
        state: State::Head,
        input: Vec::new(),
        max_header_size: crate::size(call, 0, 16 << 10)?,
        accepts_upgrade: false,
    });
    Ok(js::native_closure("parse", move |call| {
        let mut parser = parser.borrow_mut();
        parser.kind = Kind::Response {
            is_head: js::to_boolean(&call.argument(1)),
            reader: Reader::Fetch,
        };
        let mut events = Vec::new();
        let is_end = js::with_bytes(&call.argument(0), |bytes| {
            parser.input.extend_from_slice(bytes);
        })
        .is_none();
        let problem = parser.run(&mut events).err().or_else(|| {
            if !is_end {
                return None;
            }
            match parser.state {
                State::Head if parser.input.is_empty() => None,
                State::Failed => None,
                State::Unsized => {
                    events.push(Event::End(Vec::new()));
                    None
                }
                State::Sized(_) => Some((
                    "UND_ERR_RES_CONTENT_LENGTH_MISMATCH",
                    "Response body length does not match content-length header",
                )),
                _ => Some(("HPE_INVALID_EOF_STATE", "Invalid EOF state")),
            }
        });
        if let Some(problem) = problem {
            parser.state = State::Failed;
            events.push(Event::Failed(problem, Vec::new()));
        }
        let mut values = Vec::new();
        for event in events {
            event.values(&mut values);
        }
        Ok(js::create_array_from_list(values).into())
    }))
}

/// `handshake_parser()`: a function that takes chunks of the answer to a request for another
/// protocol, for `WebSocket`. Once it is there, it returns its status, raw headers and what follows
/// them. The status is 0 if it's no answer.
#[cfg(feature = "websocket")]
pub fn handshake_parser(_: &Call<'_>) -> Completion {
    let parser = RefCell::new(Parser::of_response(16 << 10, "GET"));
    Ok(js::native_closure("parse", move |call| {
        let mut parser = parser.borrow_mut();
        let events = js::with_bytes(call.borrowed(0), |bytes| parser.read(Some(bytes), true));
        let mut answer = None;
        for event in events.unwrap_or_default() {
            match event {
                // Other responses may come before the one that counts.
                Event::Response(head) if head.status == 101 || head.status >= 200 => {
                    answer = Some([
                        u32::from(head.status).into(),
                        js::create_array_from_list(head.headers).into(),
                        Value::Undefined,
                    ]);
                }
                Event::Upgrade(rest) => {
                    if let Some([_, _, own]) = &mut answer {
                        *own = rest;
                    }
                }
                Event::Failed(..) if answer.is_none() => {
                    answer = Some([0.into(), Value::Undefined, Value::Undefined]);
                }
                _ => {}
            }
        }
        Ok(answer.map_or(Value::Undefined, |answer| {
            js::create_array_from_list(answer).into()
        }))
    }))
}

/// What `node:http` reads messages with.
impl Parser {
    fn new(kind: Kind, max_header_size: usize) -> Self {
        Self {
            kind,
            state: State::Head,
            input: Vec::new(),
            max_header_size,
            accepts_upgrade: true,
        }
    }

    /// For the requests of a connection.
    pub(crate) fn of_requests(max_header_size: usize) -> Self {
        Self::new(Kind::Request, max_header_size)
    }

    /// For the response to a request with this method.
    pub(crate) fn of_response(max_header_size: usize, method: &str) -> Self {
        let kind = Kind::Response {
            is_head: method == "HEAD",
            reader: Reader::Http {
                is_connect: method == "CONNECT",
            },
        };
        Self::new(kind, max_header_size)
    }

    /// What a chunk means, or the end of the connection. `accepts_upgrade` is whether the program
    /// can take over a connection that switches protocols.
    pub(crate) fn read(&mut self, chunk: Option<&[u8]>, accepts_upgrade: bool) -> Vec<Event> {
        self.accepts_upgrade = accepts_upgrade;
        let mut events = Vec::new();
        self.input.extend_from_slice(chunk.unwrap_or_default());
        let mut problem = self.run(&mut events).err();
        let is_end = chunk.is_none() && problem.is_none() && self.state != State::Failed;
        if is_end && self.kind != Kind::Request {
            if self.state == State::Unsized {
                events.push(Event::End(Vec::new()));
                self.state = State::Failed;
            }
        } else if is_end && (self.state != State::Head || !self.input.is_empty()) {
            problem = Some(("HPE_INVALID_EOF_STATE", "Invalid EOF state"));
        }
        if let Some(problem) = problem {
            self.state = State::Failed;
            events.push(Event::Failed(problem, std::mem::take(&mut self.input)));
        }
        events
    }
}

impl Parser {
    /// Reads as much as is complete.
    fn run(&mut self, events: &mut Vec<Event>) -> Result<(), Problem> {
        let mut position = 0;
        let result = loop {
            match self.step(position, events) {
                Ok(Some(next)) => position = next,
                Ok(None) => break Ok(()),
                Err(problem) => break Err(problem),
            }
        };
        self.input.drain(..position);
        result
    }

    /// Reads one part of the input from `at` on, and returns where the next starts. `None` if
    /// more input is needed.
    fn step(&mut self, at: usize, events: &mut Vec<Event>) -> Result<Option<usize>, Problem> {
        let input = &self.input[at..];
        let body = |length: u64| {
            let length = usize::try_from(length).unwrap_or(usize::MAX);
            &input[..length.min(input.len())]
        };
        match self.state {
            State::Failed => Ok(None),
            State::Unsized => {
                if input.is_empty() {
                    return Ok(None);
                }
                events.push(Event::Body(self.bytes(input)));
                Ok(Some(at + input.len()))
            }
            State::Head => {
                let skipped = input
                    .iter()
                    .take_while(|byte| matches!(byte, b'\r' | b'\n'))
                    .count();
                if skipped == input.len() {
                    return Ok(None);
                }
                match self.kind {
                    Kind::Request => self.head(at + skipped, events),
                    Kind::Response { is_head, reader } => {
                        self.response_head(at + skipped, is_head, reader, events)
                    }
                }
            }
            State::Sized(left) | State::Chunk(left) => {
                let part = body(left);
                if part.is_empty() {
                    return Ok(None);
                }
                let length = part.len();
                events.push(Event::Body(self.bytes(part)));
                let left = left - length as u64;
                self.state = match (self.state, left) {
                    (State::Sized(_), 0) => {
                        events.push(Event::End(Vec::new()));
                        State::Head
                    }
                    (State::Sized(_), left) => State::Sized(left),
                    (_, 0) => State::ChunkEnd,
                    (_, left) => State::Chunk(left),
                };
                Ok(Some(at + length))
            }
            State::ChunkEnd => {
                if input.len() < 2 {
                    return Ok(None);
                }
                if !input.starts_with(b"\r\n") {
                    return Err(("HPE_STRICT", "Expected LF after chunk data"));
                }
                self.state = State::ChunkSize;
                Ok(Some(at + 2))
            }
            State::ChunkSize => {
                let Some(length) = input.iter().position(|&byte| byte == b'\n') else {
                    return if input.len() > self.max_header_size {
                        Err(("HPE_CHUNK_EXTENSIONS_OVERFLOW", "Chunk extensions overflow"))
                    } else {
                        Ok(None)
                    };
                };
                let size = chunk_size(&input[..length])?;
                self.state = if size == 0 {
                    State::Trailers
                } else {
                    State::Chunk(size)
                };
                Ok(Some(at + length + 1))
            }
            State::Trailers => {
                if input.starts_with(b"\r\n") {
                    events.push(Event::End(Vec::new()));
                    self.state = State::Head;
                    return Ok(Some(at + 2));
                }
                let mut headers = vec![httparse::EMPTY_HEADER; 128];
                match httparse::parse_headers(input, &mut headers) {
                    Ok(httparse::Status::Complete((length, headers))) => {
                        check_lines(&input[..length])?;
                        let trailers = raw_headers(headers);
                        events.push(Event::End(trailers));
                        self.state = State::Head;
                        Ok(Some(at + length))
                    }
                    Ok(httparse::Status::Partial) if input.len() <= self.max_header_size => {
                        Ok(None)
                    }
                    Ok(httparse::Status::Partial) => Err(OVERFLOW),
                    Err(error) => Err(problem(error)),
                }
            }
        }
    }

    /// A part of a body: a `Buffer`, or a plain `Uint8Array` for `fetch`.
    fn bytes(&self, bytes: &[u8]) -> Value {
        match self.kind {
            Kind::Request
            | Kind::Response {
                reader: Reader::Http { .. },
                ..
            } => buffer::create(bytes.to_vec()),
            Kind::Response { .. } => js::create_uint8_array(bytes.to_vec()).into(),
        }
    }

    /// Reads a request's line and headers.
    fn head(&mut self, at: usize, events: &mut Vec<Event>) -> Result<Option<usize>, Problem> {
        let input = &self.input[at..];
        let mut count = 64;
        let (length, mut head) = loop {
            let mut headers = vec![httparse::EMPTY_HEADER; count];
            let mut request = httparse::Request::new(&mut headers);
            match request.parse(input) {
                Ok(httparse::Status::Complete(length)) => {
                    check_lines(&input[..length])?;
                    break (length, RequestHead::read(&request)?);
                }
                Ok(httparse::Status::Partial) => {
                    return if input.len() > self.max_header_size {
                        Err(OVERFLOW)
                    } else {
                        Ok(None)
                    };
                }
                Err(httparse::Error::TooManyHeaders) if count < 1 << 14 => count *= 4,
                Err(error) => return Err(problem(error)),
            }
        };
        if length > self.max_header_size {
            return Err(OVERFLOW);
        }
        let next = at + length;
        head.is_upgrade &= self.accepts_upgrade;
        let (body, is_upgrade) = (head.body, head.is_upgrade);
        events.push(Event::Request(head));
        if is_upgrade {
            let rest = buffer::create(self.input[next..].to_vec());
            events.push(Event::Upgrade(rest));
            self.state = State::Failed;
            return Ok(Some(self.input.len()));
        }
        self.start_body(body, events);
        Ok(Some(next))
    }

    fn start_body(&mut self, body: Body, events: &mut Vec<Event>) {
        self.state = match body {
            Body::Sized(0) => {
                events.push(Event::End(Vec::new()));
                State::Head
            }
            Body::Sized(length) => State::Sized(length),
            Body::Chunked => State::ChunkSize,
            Body::Unsized => State::Unsized,
        };
    }

    /// Reads a response's line and headers.
    fn response_head(
        &mut self,
        at: usize,
        is_head: bool,
        reader: Reader,
        events: &mut Vec<Event>,
    ) -> Result<Option<usize>, Problem> {
        let input = &self.input[at..];
        let mut count = 64;
        let (length, head) = loop {
            let mut headers = vec![httparse::EMPTY_HEADER; count];
            let mut response = httparse::Response::new(&mut headers);
            match response.parse(input) {
                Ok(httparse::Status::Complete(length)) => {
                    check_lines(&input[..length])?;
                    break (length, ResponseHead::read(&response, is_head, reader)?);
                }
                Ok(httparse::Status::Partial) if input.len() <= self.max_header_size => {
                    return Ok(None);
                }
                Ok(httparse::Status::Partial) => return Err(OVERFLOW),
                Err(httparse::Error::TooManyHeaders) if count < 1 << 14 => count *= 4,
                Err(httparse::Error::Version | httparse::Error::Token) => {
                    let message = match reader {
                        Reader::Fetch => "Expected HTTP/",
                        Reader::Http { .. } => "Expected HTTP/, RTSP/ or ICE/",
                    };
                    return Err(("HPE_INVALID_CONSTANT", message));
                }
                Err(httparse::Error::Status) => {
                    return Err(("HPE_INVALID_STATUS", "Invalid status code"));
                }
                Err(error) => return Err(problem(error)),
            }
        };
        if length > self.max_header_size {
            return Err(OVERFLOW);
        }
        let next = at + length;
        let (body, is_upgrade) = (head.body, head.is_upgrade);
        events.push(Event::Response(head));
        if is_upgrade {
            let rest = buffer::create(self.input[next..].to_vec());
            events.push(Event::Upgrade(rest));
            self.state = State::Failed;
            return Ok(Some(self.input.len()));
        }
        match body {
            Some(body) => self.start_body(body, events),
            // Another response follows.
            None => self.state = State::Head,
        }
        Ok(Some(next))
    }
}

/// What a response says of itself.
pub(crate) struct ResponseHead {
    pub(crate) status: u16,
    pub(crate) reason: JsString,
    pub(crate) minor: u8,
    /// Their names and values in turn.
    pub(crate) headers: Vec<Value>,
    /// Whether the connection can be used again.
    pub(crate) stays_open: bool,
    /// Whether the connection switches to another protocol.
    pub(crate) is_upgrade: bool,
    /// None if the response isn't the last one.
    body: Option<Body>,
}

impl ResponseHead {
    fn read(
        response: &httparse::Response<'_, '_>,
        is_head: bool,
        reader: Reader,
    ) -> Result<Self, Problem> {
        let status = response.code.unwrap_or_default();
        let minor = response.version.unwrap_or(1);
        let framing = Framing::read(response.headers)?;
        let is_upgrade = match reader {
            Reader::Fetch => false,
            Reader::Http { is_connect } => is_connect || status == 101 && framing.is_upgrade,
        };
        let is_last = status >= 200 || status == 101 && reader != Reader::Fetch;
        let body = if !is_last {
            None
        } else if is_head || matches!(status, 101 | 204 | 304) {
            Some(Body::Sized(0))
        } else {
            Some(match (framing.is_chunked, framing.length) {
                (Some(true), _) => Body::Chunked,
                (None, Some(length)) => Body::Sized(length),
                _ => Body::Unsized,
            })
        };
        let stays_open = framing.stays_open(minor) && !matches!(body, Some(Body::Unsized));
        Ok(Self {
            status,
            reason: response.reason.unwrap_or_default().into(),
            minor,
            headers: raw_headers(response.headers),
            stays_open,
            is_upgrade,
            body,
        })
    }
}

const OVERFLOW: Problem = ("HPE_HEADER_OVERFLOW", "Header overflow");

#[derive(Debug, Clone, Copy)]
enum Body {
    Sized(u64),
    Chunked,
    Unsized,
}

/// What a request says of itself.
pub(crate) struct RequestHead {
    pub(crate) method: JsString,
    pub(crate) url: JsString,
    pub(crate) minor: u8,
    /// Their names and values in turn.
    pub(crate) headers: Vec<Value>,
    /// Whether the connection can be used again.
    pub(crate) stays_open: bool,
    /// Whether the connection switches to another protocol.
    pub(crate) is_upgrade: bool,
    pub(crate) has_host: bool,
    pub(crate) has_expect: bool,
    body: Body,
}

/// The methods Node's parser knows.
pub(crate) const METHODS: &[&str] = &[
    "ACL",
    "BIND",
    "CHECKOUT",
    "CONNECT",
    "COPY",
    "DELETE",
    "GET",
    "HEAD",
    "LINK",
    "LOCK",
    "M-SEARCH",
    "MERGE",
    "MKACTIVITY",
    "MKCALENDAR",
    "MKCOL",
    "MOVE",
    "NOTIFY",
    "OPTIONS",
    "PATCH",
    "POST",
    "PROPFIND",
    "PROPPATCH",
    "PURGE",
    "PUT",
    "QUERY",
    "REBIND",
    "REPORT",
    "SEARCH",
    "SOURCE",
    "SUBSCRIBE",
    "TRACE",
    "UNBIND",
    "UNLINK",
    "UNLOCK",
    "UNSUBSCRIBE",
];

impl RequestHead {
    fn read(request: &httparse::Request<'_, '_>) -> Result<Self, Problem> {
        let method = request.method.unwrap_or_default();
        if !METHODS.contains(&method) {
            return Err(("HPE_INVALID_METHOD", "Invalid method encountered"));
        }
        let url = request.path.unwrap_or_default();
        if !url.is_ascii() {
            return Err(("HPE_INVALID_URL", "Invalid characters in url"));
        }
        let minor = request.version.unwrap_or(1);
        let framing = Framing::read(request.headers)?;
        let has = |name: &str| {
            let mut headers = request.headers.iter();
            headers.any(|header| header.name.eq_ignore_ascii_case(name))
        };
        let body = match (framing.is_chunked, framing.length) {
            (Some(true), _) => Body::Chunked,
            (Some(false), _) => {
                return Err((
                    "HPE_INVALID_TRANSFER_ENCODING",
                    "Request has invalid `Transfer-Encoding`",
                ));
            }
            (None, length) => Body::Sized(length.unwrap_or(0)),
        };
        Ok(Self {
            method: method.into(),
            url: url.into(),
            minor,
            headers: raw_headers(request.headers),
            stays_open: framing.stays_open(minor),
            is_upgrade: method == "CONNECT" || framing.is_upgrade,
            has_host: has("host"),
            has_expect: has("expect"),
            body,
        })
    }
}

/// Where a message ends and what happens to its connection then, as its headers say.
struct Framing {
    length: Option<u64>,
    /// Whether the last of the transfer codings is `chunked`, if there are any.
    is_chunked: Option<bool>,
    closes: bool,
    keeps: bool,
    is_upgrade: bool,
}

impl Framing {
    fn read(headers: &[httparse::Header<'_>]) -> Result<Self, Problem> {
        let mut length = None;
        let mut is_chunked = None;
        let (mut closes, mut keeps, mut upgrades, mut has_upgrade) = (false, false, false, false);
        for header in headers {
            let is = |name: &str| header.name.eq_ignore_ascii_case(name);
            if is("connection") {
                for token in tokens(header.value) {
                    closes |= token.eq_ignore_ascii_case(b"close");
                    keeps |= token.eq_ignore_ascii_case(b"keep-alive");
                    upgrades |= token.eq_ignore_ascii_case(b"upgrade");
                }
            } else if is("upgrade") {
                has_upgrade = true;
            } else if is("content-length") {
                if length.is_some() {
                    return Err((
                        "HPE_UNEXPECTED_CONTENT_LENGTH",
                        "Content-Length already present",
                    ));
                }
                length = Some(content_length(header.value)?);
            } else if is("transfer-encoding") {
                let last = tokens(header.value).last();
                is_chunked =
                    Some(last.is_some_and(|coding| coding.eq_ignore_ascii_case(b"chunked")));
            }
        }
        if is_chunked.is_some() && length.is_some() {
            return Err((
                "HPE_INVALID_TRANSFER_ENCODING",
                "Transfer-Encoding can't be present with Content-Length",
            ));
        }
        Ok(Self {
            length,
            is_chunked,
            closes,
            keeps,
            is_upgrade: upgrades && has_upgrade,
        })
    }

    fn stays_open(&self, minor: u8) -> bool {
        !self.closes && (minor == 1 || self.keeps)
    }
}

/// The parts of a list in a header.
fn tokens(value: &[u8]) -> impl Iterator<Item = &[u8]> {
    value.split(|&byte| byte == b',').map(<[u8]>::trim_ascii)
}

fn content_length(value: &[u8]) -> Result<u64, Problem> {
    let digits = value.trim_ascii();
    let is_number = !digits.is_empty() && digits.iter().all(u8::is_ascii_digit);
    std::str::from_utf8(digits)
        .ok()
        .filter(|_| is_number)
        .and_then(|digits| digits.parse().ok())
        .ok_or((
            "HPE_INVALID_CONTENT_LENGTH",
            "Invalid character in Content-Length",
        ))
}

/// A chunk's size, from its line without the line feed.
fn chunk_size(line: &[u8]) -> Result<u64, Problem> {
    let invalid = ("HPE_INVALID_CHUNK_SIZE", "Invalid character in chunk size");
    let line = line.strip_suffix(b"\r").ok_or(invalid)?;
    let digits = line
        .iter()
        .take_while(|byte| byte.is_ascii_hexdigit())
        .count();
    let (digits, extension) = line.split_at(digits);
    if digits.is_empty() || !matches!(extension.first(), None | Some(b';')) {
        return Err(invalid);
    }
    if extension.contains(&b'\r') {
        return Err(("HPE_STRICT", "Expected LF after chunk extensions"));
    }
    std::str::from_utf8(digits)
        .ok()
        .and_then(|digits| u64::from_str_radix(digits, 16).ok())
        .ok_or(("HPE_INVALID_CHUNK_SIZE", "Chunk size overflow"))
}

/// Every line has to end with a carriage return and a line feed, and have neither elsewhere.
fn check_lines(head: &[u8]) -> Result<(), Problem> {
    let mut previous = 0;
    for &byte in head {
        if (byte == b'\n') != (previous == b'\r') {
            return Err(("HPE_CR_EXPECTED", "Missing expected CR after header value"));
        }
        previous = byte;
    }
    Ok(())
}

fn raw_headers(headers: &[httparse::Header<'_>]) -> Vec<Value> {
    headers
        .iter()
        .flat_map(|header| [header.name.into(), buffer::latin1(header.value).into()])
        .collect()
}

fn problem(error: httparse::Error) -> Problem {
    match error {
        httparse::Error::Token => ("HPE_INVALID_METHOD", "Invalid method encountered"),
        httparse::Error::Version => ("HPE_INVALID_VERSION", "Invalid HTTP version"),
        httparse::Error::HeaderName | httparse::Error::NewLine | httparse::Error::Status => {
            ("HPE_INVALID_HEADER_TOKEN", "Invalid header token")
        }
        httparse::Error::HeaderValue => ("HPE_INVALID_HEADER_TOKEN", "Invalid header value char"),
        httparse::Error::TooManyHeaders => OVERFLOW,
    }
}

/// `date()`, as [`date_now`].
pub fn date(_: &Call<'_>) -> Completion {
    Ok(date_now().into())
}

/// The time for a `Date` header.
pub(crate) fn date_now() -> JsString {
    thread_local!(static LAST: RefCell<(i64, JsString)> = RefCell::new((i64::MIN, JsString::empty())));
    let now = jiff::Timestamp::now();
    LAST.with_borrow_mut(|(second, text)| {
        if *second != now.as_second() {
            *second = now.as_second();
            *text = now.strftime("%a, %d %b %Y %H:%M:%S GMT").to_string().into();
        }
        text.clone()
    })
}

/// `is_token(text)`: whether it can be a header's name or a method.
pub fn is_token(call: &Call<'_>) -> Completion {
    let text = crate::text(call, 0)?;
    Ok(is_name(&text).into())
}

/// Whether a header can have a name, or a request a method.
pub(crate) fn is_name(text: &JsString) -> bool {
    const IN_TOKENS: [bool; 256] = {
        let mut all = [false; 256];
        let others = b"!#$%&'*+-.^_`|~";
        let mut at = 0;
        while at < others.len() {
            all[others[at] as usize] = true;
            at += 1;
        }
        let mut byte = 0;
        while byte < 128_u8 {
            all[byte as usize] |= byte.is_ascii_alphanumeric();
            byte += 1;
        }
        all
    };
    text.as_ascii().is_some_and(|text| {
        !text.is_empty() && text.bytes().all(|byte| IN_TOKENS[usize::from(byte)])
    })
}

/// `find_wide_unit(text)`: the index of the first code unit that isn't a byte, or -1.
pub fn find_wide_unit(call: &Call<'_>) -> Completion {
    let text = crate::text(call, 0)?;
    if text.as_ascii().is_some() {
        return Ok((-1.0).into());
    }
    let index = text.to_units().into_iter().position(|unit| unit > 255);
    Ok(index.map_or(Value::number(-1.0), Value::from))
}

/// `normalize_header_value(text)`: the value without the spaces and line ends around it.
pub fn normalize_header_value(call: &Call<'_>) -> Completion {
    Ok(Value::String(normalized(&crate::text(call, 0)?)))
}

fn normalized(text: &JsString) -> JsString {
    let is_space = |unit: u16| matches!(unit, 9 | 10 | 13 | 32);
    let is_normal = |at: usize| text.code_unit_at(at).is_none_or(|unit| !is_space(unit));
    if is_normal(0) && is_normal(text.len().saturating_sub(1)) {
        return text.clone();
    }
    let units = text.to_units();
    let start = units.iter().take_while(|unit| is_space(**unit)).count();
    let end = units.iter().rposition(|unit| !is_space(*unit));
    end.map_or_else(JsString::empty, |end| text.substring(start, end + 1))
}

/// `has_line_end(text)`: whether a header with this value could end early.
pub fn has_line_end(call: &Call<'_>) -> Completion {
    Ok(has_line_end_in(&crate::text(call, 0)?).into())
}

fn has_line_end_in(text: &JsString) -> bool {
    let is_end = |unit: u16| matches!(unit, 0 | 10 | 13);
    match text.as_ascii() {
        Some(text) => text.bytes().any(|byte| is_end(byte.into())),
        None => text.to_units().into_iter().any(is_end),
    }
}

/// `is_header_value(text)`: whether a header can have it.
pub fn is_header_value(call: &Call<'_>) -> Completion {
    Ok(is_value(&crate::text(call, 0)?).into())
}

/// Whether a header can have a value.
pub(crate) fn is_value(text: &JsString) -> bool {
    let is_allowed = |unit: u16| unit == 9 || (32..256).contains(&unit) && unit != 127;
    match text.as_ascii() {
        Some(text) => text.bytes().all(|byte| is_allowed(byte.into())),
        None => text.to_units().into_iter().all(is_allowed),
    }
}
