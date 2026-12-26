//! `node:http`'s server on hyper.
//!
//! Responses are framed as Node frames them: a body passed to the first `end` gets a
//! `Content-Length`; after `writeHead` or `write` it is chunked, unless the program set a
//! length; responses to `HEAD` and with status 204 or 304 have neither.

use std::{
    cell::RefCell,
    collections::VecDeque,
    convert::Infallible,
    future::{Future, pending},
    net::{Ipv4Addr, Ipv6Addr},
    pin::Pin,
    rc::Rc,
    task::{Context, Poll},
    time::Duration,
};

use bytes::Bytes;
use http_body_util::BodyExt as _;
use hyper::{
    HeaderMap, Method, Request, Response, StatusCode,
    body::{Body, Frame, Incoming, SizeHint},
    header::{HeaderName, HeaderValue},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::oneshot,
    task::spawn_local,
};

use crate::{convert::number_to_string, replicas, throw};

/// `http.IncomingMessage`: a request.
#[derive(Debug, Clone)]
pub struct IncomingMessage(Rc<RequestParts>);

#[derive(Debug)]
struct RequestParts {
    method: String,
    url: String,
    body: RefCell<Option<Incoming>>,
}

impl IncomingMessage {
    /// `req.method`.
    pub fn method(&self) -> String {
        self.0.method.clone()
    }

    /// `req.url`.
    pub fn url(&self) -> String {
        self.0.url.clone()
    }

    /// Starts reading the body (`for await (const chunk of req)`).
    pub fn body(&self) -> RequestBody {
        match self.0.body.borrow_mut().take() {
            Some(body) => RequestBody(body),
            None => throw("Error: the request body was already read"),
        }
    }
}

/// The body of a request being read.
#[derive(Debug)]
pub struct RequestBody(Incoming);

impl RequestBody {
    /// The next chunk, or `None` at the end. A client that disconnects first makes this
    /// throw, as the async iterator does in Node.
    pub async fn next(&mut self) -> Option<Chunk> {
        loop {
            match self.0.frame().await? {
                Ok(frame) => {
                    if let Ok(data) = frame.into_data() {
                        return Some(Chunk(data));
                    }
                }
                Err(_) => throw("Error: aborted"),
            }
        }
    }
}

/// A `Buffer` read from a request.
#[derive(Debug, Clone)]
pub struct Chunk(Bytes);

impl Chunk {
    /// `String(chunk)`: decoded as UTF-8.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0).into_owned()
    }
}

/// `http.ServerResponse`.
#[derive(Debug, Clone)]
pub struct ServerResponse(Rc<RefCell<ResponseState>>);

#[derive(Debug)]
struct ResponseState {
    status: f64,
    headers: HeaderMap,
    /// `writeHead` ran (or the head was sent), so the headers are fixed.
    head_written: bool,
    ended: bool,
    is_head_request: bool,
    reply: Option<oneshot::Sender<Response<ResponseBody>>>,
    body: Rc<RefCell<BodyQueue>>,
}

impl ServerResponse {
    /// `res.statusCode = status`. After the head is written Node ignores it.
    pub fn set_status(&self, status: f64) {
        let mut state = self.0.borrow_mut();
        if !state.head_written {
            state.status = status;
        }
    }

    /// `res.setHeader(name, value)`. `name` is lowercase.
    pub fn set_header(&self, name: &'static str, value: &str) {
        let mut state = self.0.borrow_mut();
        if state.head_written {
            throw(
                "Error [ERR_HTTP_HEADERS_SENT]: Cannot set headers after they are sent to the client",
            );
        }
        state.insert_header(name, value);
    }

    /// `res.writeHead(status, headers)`. Names are lowercase.
    pub fn write_head(&self, status: f64, headers: &[(&'static str, String)]) {
        let mut state = self.0.borrow_mut();
        if state.head_written {
            throw(
                "Error [ERR_HTTP_HEADERS_SENT]: Cannot write headers after they are sent to the client",
            );
        }
        state.status = status;
        state.status_code();
        for (name, value) in headers {
            state.insert_header(name, value);
        }
        state.head_written = true;
    }

    /// `res.write(text)`.
    pub fn write(&self, text: String) {
        let mut state = self.0.borrow_mut();
        if state.ended {
            throw("Error [ERR_STREAM_WRITE_AFTER_END]: write after end");
        }
        state.head_written = true;
        state.send(text, None);
    }

    /// `res.end()` or `res.end(text)`.
    pub fn end(&self, text: Option<String>) {
        let mut state = self.0.borrow_mut();
        if state.ended {
            if text.is_some() {
                throw("Error [ERR_STREAM_WRITE_AFTER_END]: write after end");
            }
            return;
        }
        let text = text.unwrap_or_default();
        let length = (!state.head_written).then_some(text.len() as u64);
        state.head_written = true;
        state.ended = true;
        state.send(text, length);
        let mut queue = state.body.borrow_mut();
        queue.ended = true;
        queue.wake();
    }
}

impl ResponseState {
    fn insert_header(&mut self, name: &'static str, value: &str) {
        // The compiler only lets ASCII literals and numbers through.
        let value = HeaderValue::from_str(value).unwrap_or_else(|_| {
            throw("TypeError [ERR_INVALID_CHAR]: Invalid character in header content")
        });
        self.headers.insert(HeaderName::from_static(name), value);
    }

    fn status_code(&self) -> StatusCode {
        // Node applies `| 0` first.
        #[expect(clippy::cast_possible_truncation, reason = "that is ToInt32")]
        let int = (self.status % 4_294_967_296.0) as i64 as i32;
        match u16::try_from(int) {
            Ok(100..200) => throw("Error: trioxide doesn't support informational (1xx) responses"),
            Ok(code @ 200..=999) => StatusCode::from_u16(code).expect("in range"),
            _ => throw(&format!(
                "RangeError [ERR_HTTP_INVALID_STATUS_CODE]: Invalid status code: {}",
                number_to_string(self.status)
            )),
        }
    }

    /// Sends the head if it wasn't yet, then `text`. `length` is the body's length when this
    /// is all of it and nothing fixed the framing before.
    fn send(&mut self, text: String, length: Option<u64>) {
        let status = self.status_code();
        let has_body = !self.is_head_request
            && status != StatusCode::NO_CONTENT
            && status != StatusCode::NOT_MODIFIED;
        if has_body && !text.is_empty() {
            let mut queue = self.body.borrow_mut();
            queue.chunks.push_back(text.into());
            queue.wake();
        }
        if let Some(reply) = self.reply.take() {
            let mut response = Response::new(ResponseBody {
                queue: self.body.clone(),
                length: length.filter(|_| has_body),
            });
            *response.status_mut() = status;
            *response.headers_mut() = std::mem::take(&mut self.headers);
            // The client may be gone, which Node ignores too.
            let _ = reply.send(response);
        }
    }
}

/// Body data on its way from the handler to the connection.
#[derive(Debug, Default)]
struct BodyQueue {
    chunks: VecDeque<Bytes>,
    ended: bool,
    waker: Option<std::task::Waker>,
}

impl BodyQueue {
    fn wake(&mut self) {
        if let Some(waker) = self.waker.take() {
            waker.wake();
        }
    }
}

#[derive(Debug)]
struct ResponseBody {
    queue: Rc<RefCell<BodyQueue>>,
    length: Option<u64>,
}

impl Body for ResponseBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        let mut queue = self.queue.borrow_mut();
        if let Some(chunk) = queue.chunks.pop_front() {
            Poll::Ready(Some(Ok(Frame::data(chunk))))
        } else if queue.ended {
            Poll::Ready(None)
        } else {
            queue.waker = Some(context.waker().clone());
            Poll::Pending
        }
    }

    fn size_hint(&self) -> SizeHint {
        self.length
            .map_or_else(SizeHint::default, SizeHint::with_exact)
    }
}

/// `http.createServer(handler)`.
#[derive(Debug, Clone)]
pub struct Server<H>(H);

impl<H, F> Server<H>
where
    H: Fn(IncomingMessage, ServerResponse) -> F + Clone + 'static,
    F: Future<Output = ()> + 'static,
{
    /// A server that calls `handler` for each request.
    pub fn new(handler: H) -> Self {
        Self(handler)
    }

    /// `server.listen(port, host, callback)`.
    pub fn listen(&self, port: f64, host: Option<String>, callback: impl FnOnce() + 'static) {
        if !(0.0..65536.0).contains(&port) || port.fract() != 0.0 {
            throw(&format!(
                "RangeError [ERR_SOCKET_BAD_PORT]: options.port should be >= 0 and < 65536. Received {}.",
                number_to_string(port)
            ));
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked above"
        )]
        let port = port as u16;
        let handler = self.0.clone();
        spawn_local(async move {
            let bound = bind(port, host.as_deref());
            let mut listener = match replicas::listen(port, host.as_deref(), bound).await {
                Ok(listener) => listener,
                Err(error) => throw(&format!("Error: listen: {error} (port {port})")),
            };
            callback();
            loop {
                match listener.accept().await {
                    Ok((stream, load)) => {
                        let served = serve(stream, handler.clone());
                        spawn_local(async move {
                            served.await;
                            drop(load);
                        });
                    }
                    // Out of file descriptors, say: let connections finish.
                    Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
                }
            }
        });
    }
}

async fn bind(port: u16, host: Option<&str>) -> std::io::Result<TcpListener> {
    match host {
        Some(host) => TcpListener::bind((host, port)).await,
        // Node listens on every IPv6 and IPv4 address, or only IPv4 without IPv6.
        None => match TcpListener::bind((Ipv6Addr::UNSPECIFIED, port)).await {
            Err(error) if error.kind() != std::io::ErrorKind::AddrInUse => {
                TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).await
            }
            result => result,
        },
    }
}

async fn serve<H, F>(stream: TcpStream, handler: H)
where
    H: Fn(IncomingMessage, ServerResponse) -> F + Clone + 'static,
    F: Future<Output = ()> + 'static,
{
    let _ = stream.set_nodelay(true);
    let service = service_fn(move |request: Request<Incoming>| {
        let (reply, response) = oneshot::channel();
        let is_head_request = request.method() == Method::HEAD;
        let request = IncomingMessage(Rc::new(RequestParts {
            method: request.method().to_string(),
            url: request.uri().to_string(),
            body: RefCell::new(Some(request.into_body())),
        }));
        let state = ServerResponse(Rc::new(RefCell::new(ResponseState {
            status: 200.0,
            headers: HeaderMap::new(),
            head_written: false,
            ended: false,
            is_head_request,
            reply: Some(reply),
            body: Rc::default(),
        })));
        // Its own task: in Node a handler keeps running after it ends the response, or the
        // client leaves.
        spawn_local(handler(request, state));
        async move {
            match response.await {
                Ok(response) => Ok::<_, Infallible>(response),
                // The handler finished without ending the response: Node leaves it open.
                Err(_) => pending().await,
            }
        }
    });
    // An error here is the client's (a malformed request, a reset connection).
    let _ = http1::Builder::new()
        .timer(TokioTimer::new())
        .half_close(true)
        .serve_connection(TokioIo::new(stream), service)
        .await;
}
