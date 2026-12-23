//! `native:tcp`: TCP sockets on Tokio, for `node:net`.
//!
//! Sockets are numbers here. What happens to one is an event of the program's event loop, which
//! calls the function the module gave for it, so the program's code never runs inside Tokio.

use std::{
    cell::{Cell, OnceCell, RefCell},
    future::poll_fn,
    io::{self, ErrorKind},
    net::{IpAddr, SocketAddr},
    rc::Rc,
    task::{Poll, Waker},
    time::Duration,
};

use std::collections::{HashMap, VecDeque};

use socket2::{SockRef, TcpKeepalive};
use tokio::{
    net::{TcpListener, TcpSocket, TcpStream},
    runtime::Runtime,
    sync::Notify,
    task::{AbortHandle, LocalSet, yield_now},
};
use trioxide_ecma::{self as js, Call, Completion, Value};

use crate::buffer;

/// Bytes read at once at most, as in Node.
const READ_SIZE: usize = 1 << 16;

/// Tokio, as the event loop's source of events.
struct Reactor {
    runtime: Runtime,
    tasks: LocalSet,
    /// Wakes the event loop's wait.
    waiter: Cell<Option<Waker>>,
    handles: RefCell<HashMap<u32, Handle>>,
    next_id: Cell<u32>,
    /// Connections and lookups that will call back.
    pending: Cell<usize>,
}

struct Handle {
    kind: Kind,
    /// Whether it keeps the program running.
    is_referenced: bool,
}

enum Kind {
    Listener {
        address: SocketAddr,
        task: AbortHandle,
    },
    Stream(Rc<Stream>),
}

struct Stream {
    socket: TcpStream,
    is_reading: Cell<bool>,
    reading_changed: Notify,
    reader: Cell<Option<AbortHandle>>,
    writes: RefCell<VecDeque<Write>>,
    writer: Cell<Option<AbortHandle>>,
    is_closed: Cell<bool>,
}

struct Write {
    bytes: Vec<u8>,
    written: usize,
    /// Whether to end the socket's writing side instead.
    is_end: bool,
    callback: Value,
}

thread_local! {
    static REACTOR: OnceCell<Rc<Reactor>> = const { OnceCell::new() };
    static READ_BUFFER: RefCell<Vec<u8>> = RefCell::new(vec![0; READ_SIZE]);
}

fn reactor() -> Rc<Reactor> {
    REACTOR.with(|own| {
        own.get_or_init(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("the system has an event queue");
            let reactor = Rc::new(Reactor {
                runtime,
                tasks: LocalSet::new(),
                waiter: Cell::default(),
                handles: RefCell::default(),
                next_id: Cell::new(1),
                pending: Cell::new(0),
            });
            js::set_event_source(reactor.clone());
            reactor
        })
        .clone()
    })
}

impl js::EventSource for Reactor {
    fn is_active(&self) -> bool {
        self.pending.get() > 0
            || self
                .handles
                .borrow()
                .values()
                .any(|handle| handle.is_referenced && handle.is_active())
    }

    fn wait(&self, timeout: Option<Duration>) {
        let event = poll_fn(|context| {
            if js::has_events() {
                return Poll::Ready(());
            }
            self.waiter.set(Some(context.waker().clone()));
            Poll::Pending
        });
        self.runtime.block_on(self.tasks.run_until(async {
            match timeout {
                Some(Duration::ZERO) => {
                    // Once to look at the sockets and once to run the tasks that wait for them.
                    yield_now().await;
                    yield_now().await;
                }
                Some(timeout) => {
                    let _ = tokio::time::timeout(timeout, event).await;
                }
                None => event.await,
            }
        }));
    }
}

impl Reactor {
    /// Queues a call of one of the program's functions.
    fn emit(&self, callback: &Value, arguments: impl FnOnce() -> Vec<Value> + 'static) {
        let callback = callback.clone();
        js::queue_event(move || js::call(&callback, &Value::Undefined, &arguments()));
        if let Some(waiter) = self.waiter.take() {
            waiter.wake();
        }
    }

    fn insert(&self, kind: Kind) -> u32 {
        let id = self.next_id.get();
        self.next_id.set(id.wrapping_add(1).max(1));
        let handle = Handle {
            kind,
            is_referenced: true,
        };
        self.handles.borrow_mut().insert(id, handle);
        id
    }

    fn stream(&self, id: &Value) -> Option<Rc<Stream>> {
        match &self.handles.borrow().get(&number(id))?.kind {
            Kind::Stream(stream) => Some(stream.clone()),
            Kind::Listener { .. } => None,
        }
    }

    fn insert_stream(&self, socket: TcpStream) -> u32 {
        self.insert(Kind::Stream(Rc::new(Stream {
            socket,
            is_reading: Cell::new(false),
            reading_changed: Notify::new(),
            reader: Cell::default(),
            writes: RefCell::default(),
            writer: Cell::default(),
            is_closed: Cell::new(false),
        })))
    }
}

impl Handle {
    fn is_active(&self) -> bool {
        match &self.kind {
            Kind::Listener { .. } => true,
            Kind::Stream(stream) => stream.is_reading.get() || !stream.writes.borrow().is_empty(),
        }
    }
}

fn number(id: &Value) -> u32 {
    match id {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "ids are made here"
        )]
        Value::Number(id) => *id as u32,
        _ => 0,
    }
}

/// An error as `node:net` is told about it: its code and its number.
fn failure(error: &io::Error) -> Value {
    let code = match error.kind() {
        ErrorKind::AddrInUse => "EADDRINUSE",
        ErrorKind::AddrNotAvailable => "EADDRNOTAVAIL",
        ErrorKind::BrokenPipe => "EPIPE",
        ErrorKind::ConnectionAborted => "ECONNABORTED",
        ErrorKind::ConnectionRefused => "ECONNREFUSED",
        ErrorKind::ConnectionReset => "ECONNRESET",
        ErrorKind::HostUnreachable => "EHOSTUNREACH",
        ErrorKind::InvalidInput => "EINVAL",
        ErrorKind::NetworkUnreachable => "ENETUNREACH",
        ErrorKind::NotConnected => "ENOTCONN",
        ErrorKind::PermissionDenied => "EACCES",
        ErrorKind::TimedOut => "ETIMEDOUT",
        _ => "UNKNOWN",
    };
    let number = error.raw_os_error().map_or(-4094, |number| -number);
    js::create_array_from_list([code.into(), number.into()]).into()
}

fn address(address: SocketAddr) -> Value {
    let family = if address.is_ipv4() { "IPv4" } else { "IPv6" };
    js::create_array_from_list([
        address.ip().to_string().into(),
        u32::from(address.port()).into(),
        family.into(),
    ])
    .into()
}

fn socket_address(call: &Call<'_>) -> Completion<Option<SocketAddr>> {
    let ip = crate::text(call, 0)?.to_string().parse::<IpAddr>();
    let port = u16::try_from(crate::size(call, 1, 0)?);
    Ok(ip.ok().zip(port.ok()).map(SocketAddr::from))
}

/// `listen(ip, port, backlog, connected)`: the listener, or an error. `connected` is called
/// with each connection.
pub fn listen(call: &Call<'_>) -> Completion {
    let Some(at) = socket_address(call)? else {
        return Ok(failure(&ErrorKind::InvalidInput.into()));
    };
    let backlog = u32::try_from(crate::size(call, 2, 511)?).unwrap_or(u32::MAX);
    let reactor = reactor();
    let _guard = reactor.runtime.enter();
    let bound = (|| {
        let socket = if at.is_ipv4() {
            TcpSocket::new_v4()?
        } else {
            TcpSocket::new_v6()?
        };
        // As libuv: on Windows it would let two servers share a port.
        #[cfg(not(windows))]
        socket.set_reuseaddr(true)?;
        socket.bind(at)?;
        let listener = socket.listen(backlog)?;
        Ok((listener.local_addr()?, listener))
    })();
    let (address, listener) = match bound {
        Ok(bound) => bound,
        Err(error) => return Ok(failure(&error)),
    };
    let connected = call.argument(3);
    let task = reactor.tasks.spawn_local(accept(listener, connected));
    let kind = Kind::Listener {
        address,
        task: task.abort_handle(),
    };
    Ok(reactor.insert(kind).into())
}

async fn accept(listener: TcpListener, connected: Value) {
    loop {
        match listener.accept().await {
            Ok((socket, _)) => {
                let reactor = reactor();
                let id = reactor.insert_stream(socket);
                reactor.emit(&connected, move || vec![id.into()]);
                yield_now().await;
            }
            // Out of file descriptors, say: let connections finish.
            Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
        }
    }
}

/// `connect(ip, port, connected)`: calls `connected` with an error or `undefined`, and the
/// stream.
pub fn connect(call: &Call<'_>) -> Completion {
    let at = socket_address(call)?;
    let connected = call.argument(2);
    let reactor = reactor();
    reactor.pending.update(|count| count + 1);
    reactor.tasks.spawn_local(async move {
        let result = match at {
            Some(at) => TcpStream::connect(at).await,
            None => Err(ErrorKind::InvalidInput.into()),
        };
        let reactor = self::reactor();
        reactor.pending.update(|count| count - 1);
        let result = result.map(|socket| reactor.insert_stream(socket));
        reactor.emit(&connected, move || match result {
            Ok(id) => vec![Value::Undefined, id.into()],
            Err(error) => vec![failure(&error)],
        });
    });
    Ok(Value::Undefined)
}

/// `lookup(host, found)`: calls `found` with the host's addresses, or `undefined` if it has
/// none.
pub fn lookup(call: &Call<'_>) -> Completion {
    let host = crate::text(call, 0)?.to_string();
    let found = call.argument(1);
    let reactor = reactor();
    reactor.pending.update(|count| count + 1);
    reactor.tasks.spawn_local(async move {
        let result = tokio::net::lookup_host((host, 0)).await;
        let reactor = self::reactor();
        reactor.pending.update(|count| count - 1);
        reactor.emit(&found, move || {
            let addresses = result.map(|found| {
                js::create_array_from_list(found.map(|at| at.ip().to_string().into())).into()
            });
            vec![addresses.unwrap_or_default()]
        });
    });
    Ok(Value::Undefined)
}

/// `ip_version(text)`: 4, 6, or 0 if it isn't an IP address.
pub fn ip_version(call: &Call<'_>) -> Completion {
    let text = crate::text(call, 0)?.to_string();
    // An IPv6 address can name its interface.
    let ip = text.split_once('%').map_or(text.as_str(), |(ip, _)| ip);
    let version = match ip.parse() {
        Ok(IpAddr::V4(_)) if ip.len() == text.len() => 4,
        Ok(IpAddr::V6(_)) => 6,
        _ => 0,
    };
    Ok(version.into())
}

/// `read_start(stream, read)`: calls `read` with what arrives: a buffer, `undefined` at the
/// end, or an error. The function of the first call stays.
pub fn read_start(call: &Call<'_>) -> Completion {
    let reactor = reactor();
    if let Some(stream) = reactor.stream(&call.argument(0))
        && !stream.is_reading.replace(true)
    {
        if let Some(reader) = stream.reader.take() {
            stream.reader.set(Some(reader));
            stream.reading_changed.notify_one();
        } else {
            let task = read(stream.clone(), call.argument(1));
            let task = reactor.tasks.spawn_local(task).abort_handle();
            stream.reader.set(Some(task));
        }
    }
    Ok(Value::Undefined)
}

/// `read_stop(stream)`. What was read already still arrives.
pub fn read_stop(call: &Call<'_>) -> Completion {
    if let Some(stream) = reactor().stream(&call.argument(0)) {
        stream.is_reading.set(false);
    }
    Ok(Value::Undefined)
}

async fn read(stream: Rc<Stream>, callback: Value) {
    let reactor = reactor();
    loop {
        if !stream.is_reading.get() {
            stream.reading_changed.notified().await;
            continue;
        }
        let result = match stream.socket.readable().await {
            _ if !stream.is_reading.get() => continue,
            Ok(()) => READ_BUFFER.with_borrow_mut(|buffer| {
                let length = stream.socket.try_read(buffer)?;
                Ok(buffer[..length].to_vec())
            }),
            Err(error) => Err(error),
        };
        if result.as_ref().is_err_and(is_retried) {
            continue;
        }
        let is_last = result.as_ref().map_or(true, Vec::is_empty);
        if is_last {
            stream.is_reading.set(false);
        }
        let own = stream.clone();
        let read = callback.clone();
        let event = js::native_closure("read", move |_| {
            // Closing the socket drops what it didn't get to.
            if own.is_closed.get() {
                return Ok(Value::Undefined);
            }
            let data = match &result {
                Ok(bytes) if bytes.is_empty() => Value::Undefined,
                Ok(bytes) => buffer::create(bytes.clone()),
                Err(error) => failure(error),
            };
            js::call(&read, &Value::Undefined, &[data])
        });
        reactor.emit(&event, Vec::new);
        if is_last {
            return;
        }
        yield_now().await;
    }
}

fn is_retried(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted)
}

/// `write(stream, chunks, written)`, where `chunks` has data and encodings in turn. Returns
/// `true` if it wrote all of it; otherwise it calls `written` later, with an error or
/// `undefined`.
pub fn write(call: &Call<'_>) -> Completion {
    let mut bytes = Vec::new();
    for pair in js::create_list_from_array_like(&call.argument(1))?.chunks(2) {
        if let [data, encoding] = pair {
            buffer::append(&mut bytes, data, encoding);
        }
    }
    Ok(submit(call, bytes, false).into())
}

/// `shutdown(stream, done)`: ends the writing side once everything is written. Returns `true`
/// if that is now, like [`write`].
pub fn shutdown(call: &Call<'_>) -> Completion {
    Ok(submit(call, Vec::new(), true).into())
}

fn submit(call: &Call<'_>, bytes: Vec<u8>, is_end: bool) -> bool {
    let reactor = reactor();
    let callback = call.argument(if is_end { 1 } else { 2 });
    let Some(stream) = reactor.stream(&call.argument(0)) else {
        reactor.emit(&callback, || vec![failure(&ErrorKind::BrokenPipe.into())]);
        return false;
    };
    let mut write = Write {
        bytes,
        written: 0,
        is_end,
        callback,
    };
    if stream.writes.borrow().is_empty() {
        match stream.attempt(&mut write) {
            Ok(()) => return true,
            Err(error) if is_retried(&error) => {}
            Err(error) => {
                reactor.emit(&write.callback, move || vec![failure(&error)]);
                return false;
            }
        }
    }
    stream.writes.borrow_mut().push_back(write);
    let writer = stream.writer.take();
    let is_running = writer.as_ref().is_some_and(|writer| !writer.is_finished());
    stream.writer.set(if is_running {
        writer
    } else {
        let task = reactor.tasks.spawn_local(write_queued(stream.clone()));
        Some(task.abort_handle())
    });
    false
}

impl Stream {
    /// Writes as much as the socket takes.
    fn attempt(&self, write: &mut Write) -> io::Result<()> {
        if write.is_end {
            return SockRef::from(&self.socket).shutdown(std::net::Shutdown::Write);
        }
        while write.written < write.bytes.len() {
            write.written += self.socket.try_write(&write.bytes[write.written..])?;
        }
        Ok(())
    }
}

async fn write_queued(stream: Rc<Stream>) {
    let reactor = reactor();
    loop {
        let Some(mut write) = stream.writes.borrow_mut().pop_front() else {
            return;
        };
        let result = loop {
            match stream.attempt(&mut write) {
                Err(error) if is_retried(&error) => {}
                result => break result,
            }
            stream.writes.borrow_mut().push_front(write);
            let ready = stream.socket.writable().await;
            let Some(own) = stream.writes.borrow_mut().pop_front() else {
                return;
            };
            write = own;
            if let Err(error) = ready {
                break Err(error);
            }
        };
        reactor.emit(&write.callback, move || match result {
            Ok(()) => vec![],
            Err(error) => vec![failure(&error)],
        });
    }
}

/// `close(handle, closed)`: calls `closed` once the socket is free.
pub fn close(call: &Call<'_>) -> Completion {
    let reactor = reactor();
    let handle = reactor
        .handles
        .borrow_mut()
        .remove(&number(&call.argument(0)));
    match handle.map(|handle| handle.kind) {
        Some(Kind::Listener { task, .. }) => task.abort(),
        Some(Kind::Stream(stream)) => {
            stream.is_closed.set(true);
            let writes = stream.writes.take();
            for task in [stream.reader.take(), stream.writer.take()]
                .into_iter()
                .flatten()
            {
                task.abort();
            }
            for write in writes {
                reactor.emit(&write.callback, || {
                    vec![js::create_array_from_list(["ECANCELED".into(), (-125).into()]).into()]
                });
            }
        }
        None => {}
    }
    let closed = call.argument(1);
    if closed.as_callable().is_some() {
        reactor.pending.update(|count| count + 1);
        // The tasks it stopped are dropped before this one runs, and their sockets with them.
        reactor.tasks.spawn_local(async move {
            let reactor = self::reactor();
            reactor.pending.update(|count| count - 1);
            reactor.emit(&closed, Vec::new);
        });
    }
    Ok(Value::Undefined)
}

/// `reset(stream)`: makes closing it abort the connection.
pub fn reset(call: &Call<'_>) -> Completion {
    if let Some(stream) = reactor().stream(&call.argument(0)) {
        let _ = SockRef::from(&stream.socket).set_linger(Some(Duration::ZERO));
    }
    Ok(Value::Undefined)
}

/// `reference(handle, isReferenced)`: whether it keeps the program running.
pub fn reference(call: &Call<'_>) -> Completion {
    let id = number(&call.argument(0));
    if let Some(handle) = reactor().handles.borrow_mut().get_mut(&id) {
        handle.is_referenced = js::to_boolean(&call.argument(1));
    }
    Ok(Value::Undefined)
}

/// `local_address(handle)`: its IP address, port and family.
pub fn local_address(call: &Call<'_>) -> Completion {
    let reactor = reactor();
    let handles = reactor.handles.borrow();
    let own = match handles.get(&number(&call.argument(0))).map(|own| &own.kind) {
        Some(Kind::Listener { address, .. }) => Some(*address),
        Some(Kind::Stream(stream)) => stream.socket.local_addr().ok(),
        None => None,
    };
    Ok(own.map(address).unwrap_or_default())
}

/// `peer_address(stream)`, like [`local_address`].
pub fn peer_address(call: &Call<'_>) -> Completion {
    let stream = reactor().stream(&call.argument(0));
    let peer = stream.and_then(|stream| stream.socket.peer_addr().ok());
    Ok(peer.map(address).unwrap_or_default())
}

/// `no_delay(stream, isOn)`.
pub fn no_delay(call: &Call<'_>) -> Completion {
    if let Some(stream) = reactor().stream(&call.argument(0)) {
        let _ = stream.socket.set_nodelay(js::to_boolean(&call.argument(1)));
    }
    Ok(Value::Undefined)
}

/// `keep_alive(stream, isOn, seconds)`.
pub fn keep_alive(call: &Call<'_>) -> Completion {
    let delay = crate::size(call, 2, 0)?;
    if let Some(stream) = reactor().stream(&call.argument(0)) {
        let socket = SockRef::from(&stream.socket);
        let _ = socket.set_keepalive(js::to_boolean(&call.argument(1)));
        if delay > 0 {
            let time = Duration::from_secs(delay as u64);
            let _ = socket.set_tcp_keepalive(&TcpKeepalive::new().with_time(time));
        }
    }
    Ok(Value::Undefined)
}
