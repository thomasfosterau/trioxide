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

/// What a parser reports, as the first of the values `node:http` gets for it.
#[derive(Clone, Copy)]
enum Event {
    /// Then the method, the URL, the minor version, the raw headers, whether the connection
    /// stays open, whether it switches to another protocol, and whether there are `Host` and
    /// `Expect` headers. For a response the status, its
    /// text, the raw headers and whether the connection stays open, and for `node:http` also the
    /// minor version and whether it switches to another protocol.
    Head,
    /// Then the bytes.
    Body,
    /// The message ended. Then the raw trailers.
    End,
    /// Then the code, the message and the bytes that are left.
    Error,
    /// The rest is another protocol. Then its bytes.
    Upgrade,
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

struct Parser {
    kind: Kind,
    state: State,
    /// What isn't complete yet.
    input: Vec<u8>,
    max_header_size: usize,
    /// Whether the program can take over a connection that switches protocols.
    accepts_upgrade: bool,
}

/// A problem with a request: Node's code and message for it.
type Problem = (&'static str, &'static str);

/// `parser(maxHeaderSize)`: a function that takes a chunk, or `undefined` at the end of the
/// input, and whether the program can switch protocols. It returns what the chunk means: events,
/// each followed by its values.
pub fn parser(call: &Call<'_>) -> Completion {
    let parser = RefCell::new(Parser {
        kind: Kind::Request,
        state: State::Head,
        input: Vec::new(),
        max_header_size: crate::size(call, 0, 16 << 10)?,
        accepts_upgrade: false,
    });
    Ok(js::native_closure("parse", move |call| {
        let mut parser = parser.borrow_mut();
        let mut events = Vec::new();
        parser.accepts_upgrade = js::to_boolean(&call.argument(1));
        let is_end = js::with_bytes(&call.argument(0), |bytes| {
            parser.input.extend_from_slice(bytes);
        })
        .is_none();
        let problem = parser.run(&mut events).err().or_else(|| {
            let is_partial = parser.state != State::Head || !parser.input.is_empty();
            (is_end && is_partial && parser.state != State::Failed)
                .then_some(("HPE_INVALID_EOF_STATE", "Invalid EOF state"))
        });
        if let Some((code, message)) = problem {
            parser.state = State::Failed;
            let rest = std::mem::take(&mut parser.input);
            events.extend([
                kind(Event::Error),
                code.into(),
                message.into(),
                buffer::create(rest),
            ]);
        }
        Ok(js::create_array_from_list(events).into())
    }))
}

/// `response_parser(maxHeaderSize)`: a function like that of [`parser`], for the responses of a
/// connection. Its second argument is whether the request was `HEAD`.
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
                    parser.end(&mut events, Vec::new());
                    None
                }
                State::Sized(_) => Some((
                    "UND_ERR_RES_CONTENT_LENGTH_MISMATCH",
                    "Response body length does not match content-length header",
                )),
                _ => Some(("HPE_INVALID_EOF_STATE", "Invalid EOF state")),
            }
        });
        if let Some((code, message)) = problem {
            parser.state = State::Failed;
            events.extend([kind(Event::Error), code.into(), message.into()]);
        }
        Ok(js::create_array_from_list(events).into())
    }))
}

/// `client_parser(maxHeaderSize, method)`: a function like that of [`parser`], for the response
/// to a request with this method.
pub fn client_parser(call: &Call<'_>) -> Completion {
    let method = crate::text(call, 1)?.to_string();
    let parser = RefCell::new(Parser {
        kind: Kind::Response {
            is_head: method == "HEAD",
            reader: Reader::Http {
                is_connect: method == "CONNECT",
            },
        },
        state: State::Head,
        input: Vec::new(),
        max_header_size: crate::size(call, 0, 16 << 10)?,
        accepts_upgrade: true,
    });
    Ok(js::native_closure("parse", move |call| {
        let mut parser = parser.borrow_mut();
        let mut events = Vec::new();
        let is_end = js::with_bytes(&call.argument(0), |bytes| {
            parser.input.extend_from_slice(bytes);
        })
        .is_none();
        if let Err((code, message)) = parser.run(&mut events) {
            parser.state = State::Failed;
            events.extend([kind(Event::Error), code.into(), message.into()]);
        } else if is_end && parser.state == State::Unsized {
            parser.end(&mut events, Vec::new());
            parser.state = State::Failed;
        }
        Ok(js::create_array_from_list(events).into())
    }))
}

fn kind(event: Event) -> Value {
    f64::from(event as u8).into()
}

impl Parser {
    /// Reads as much as is complete.
    fn run(&mut self, events: &mut Vec<Value>) -> Result<(), Problem> {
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
    fn step(&mut self, at: usize, events: &mut Vec<Value>) -> Result<Option<usize>, Problem> {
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
                events.extend([kind(Event::Body), self.bytes(input)]);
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
                events.extend([kind(Event::Body), self.bytes(part)]);
                let left = left - length as u64;
                self.state = match (self.state, left) {
                    (State::Sized(_), 0) => {
                        self.end(events, Vec::new());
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
                    self.end(events, Vec::new());
                    self.state = State::Head;
                    return Ok(Some(at + 2));
                }
                let mut headers = vec![httparse::EMPTY_HEADER; 128];
                match httparse::parse_headers(input, &mut headers) {
                    Ok(httparse::Status::Complete((length, headers))) => {
                        check_lines(&input[..length])?;
                        let trailers = raw_headers(headers);
                        self.end(events, trailers);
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

    #[expect(clippy::unused_self, reason = "it belongs to the parser")]
    fn end(&self, events: &mut Vec<Value>, trailers: Vec<Value>) {
        events.extend([
            kind(Event::End),
            js::create_array_from_list(trailers).into(),
        ]);
    }

    /// Reads a request's line and headers.
    fn head(&mut self, at: usize, events: &mut Vec<Value>) -> Result<Option<usize>, Problem> {
        let input = &self.input[at..];
        let mut count = 64;
        let (length, head) = loop {
            let mut headers = vec![httparse::EMPTY_HEADER; count];
            let mut request = httparse::Request::new(&mut headers);
            match request.parse(input) {
                Ok(httparse::Status::Complete(length)) => {
                    check_lines(&input[..length])?;
                    break (length, Head::read(&request)?);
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
        let is_upgrade = head.is_upgrade && self.accepts_upgrade;
        events.extend([
            kind(Event::Head),
            head.method,
            head.url,
            u32::from(head.minor).into(),
            js::create_array_from_list(head.headers).into(),
            head.stays_open.into(),
            is_upgrade.into(),
            head.has_host.into(),
            head.has_expect.into(),
        ]);
        if is_upgrade {
            events.extend([
                kind(Event::Upgrade),
                buffer::create(self.input[next..].to_vec()),
            ]);
            self.state = State::Failed;
            return Ok(Some(self.input.len()));
        }
        self.start_body(head.body, events);
        Ok(Some(next))
    }

    fn start_body(&mut self, body: Body, events: &mut Vec<Value>) {
        self.state = match body {
            Body::Sized(0) => {
                self.end(events, Vec::new());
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
        events: &mut Vec<Value>,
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
        events.push(kind(Event::Head));
        events.extend(head.values);
        if reader != Reader::Fetch {
            events.extend([u32::from(head.minor).into(), head.is_upgrade.into()]);
        }
        let next = at + length;
        if head.is_upgrade {
            events.extend([
                kind(Event::Upgrade),
                buffer::create(self.input[next..].to_vec()),
            ]);
            self.state = State::Failed;
            return Ok(Some(self.input.len()));
        }
        match head.body {
            Some(body) => self.start_body(body, events),
            // Another response follows.
            None => self.state = State::Head,
        }
        Ok(Some(next))
    }
}

/// What a response says of itself.
struct ResponseHead {
    /// The status, its text, the raw headers and whether the connection stays open.
    values: [Value; 4],
    minor: u8,
    is_upgrade: bool,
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
        let values = [
            u32::from(status).into(),
            response.reason.unwrap_or_default().into(),
            js::create_array_from_list(raw_headers(response.headers)).into(),
            stays_open.into(),
        ];
        Ok(Self {
            values,
            minor,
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

struct Head {
    method: Value,
    url: Value,
    minor: u8,
    headers: Vec<Value>,
    stays_open: bool,
    is_upgrade: bool,
    has_host: bool,
    has_expect: bool,
    body: Body,
}

/// The methods Node's parser knows.
const METHODS: &[&str] = &[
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

impl Head {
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

/// `date()`: the time for a `Date` header.
pub fn date(_: &Call<'_>) -> Completion {
    thread_local!(static LAST: RefCell<(i64, JsString)> = RefCell::new((i64::MIN, JsString::empty())));
    let now = jiff::Timestamp::now();
    Ok(LAST.with_borrow_mut(|(second, text)| {
        if *second != now.as_second() {
            *second = now.as_second();
            *text = now.strftime("%a, %d %b %Y %H:%M:%S GMT").to_string().into();
        }
        text.clone().into()
    }))
}

/// `is_token(text)`: whether it can be a header's name or a method.
pub fn is_token(call: &Call<'_>) -> Completion {
    let text = crate::text(call, 0)?;
    Ok(is_token_text(&text).into())
}

fn is_token_text(text: &JsString) -> bool {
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

/// `is_header(name, value)`: whether a header can be these, which are strings. Of others, and of
/// ones that aren't ASCII, `node:http` finds out itself.
pub fn is_header(call: &Call<'_>) -> Completion {
    let (Value::String(name), Value::String(value)) = (call.borrowed(0), call.borrowed(1)) else {
        return Ok(false.into());
    };
    let is_value = value.as_ascii().is_some_and(|value| {
        value
            .bytes()
            .all(|byte| byte == b'\t' || (32..127).contains(&byte))
    });
    Ok((is_value && is_token_text(name)).into())
}

/// `join_headers(headers)`: the lines of the headers that a message was given, which are lists of a
/// name and a value under the name in lower case. It is `undefined` if one has several values, or
/// says how the message is sent, but for its length.
pub fn join_headers(call: &Call<'_>) -> Completion {
    Ok(joined(call.borrowed(0)).map_or(Value::Undefined, Value::from))
}

fn joined(headers: &Value) -> Option<JsString> {
    const OTHERS: [&str; 5] = [
        "connection",
        "transfer-encoding",
        "expect",
        "trailer",
        "keep-alive",
    ];
    let mut lines = String::new();
    for (key, header) in js::plain_entries(headers)? {
        if OTHERS
            .iter()
            .any(|name| key == js::PropertyKey::from(*name))
        {
            return None;
        }
        let elements = js::create_list_from_array_like(&header).ok()?;
        let [Value::String(name), value] = elements.as_slice() else {
            return None;
        };
        let value = match value {
            Value::String(value) => value.clone(),
            Value::Number(_) => js::to_string(value).ok()?,
            _ => return None,
        };
        lines.extend([name.as_ascii()?, ": ", value.as_ascii()?, "\r\n"]);
    }
    Some(lines.into())
}

/// `is_header_value(text)`: whether a header can have it.
pub fn is_header_value(call: &Call<'_>) -> Completion {
    let text = crate::text(call, 0)?;
    let is_allowed = |unit: u16| unit == 9 || (32..256).contains(&unit) && unit != 127;
    Ok(match text.as_ascii() {
        Some(text) => text.bytes().all(|byte| is_allowed(byte.into())),
        None => text.to_units().into_iter().all(is_allowed),
    }
    .into())
}
