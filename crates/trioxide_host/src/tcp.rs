//! TCP and Unix sockets on Tokio, for `node:net`, and `native:tcp` for what else uses them.
//!
//! Sockets are numbers here. What happens to one is an event of the program's event loop, which
//! calls the function the module gave for it, so the program's code never runs inside Tokio.

mod connection;
mod descriptor;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod large_pages;
#[cfg(unix)]
mod passing;
#[cfg(not(unix))]
#[path = "tcp/no_passing.rs"]
mod passing;
mod shared;

use std::{
    cell::{Cell, RefCell},
    io::{self, ErrorKind},
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use std::collections::{HashMap, VecDeque};

use connection::{Connection, Listener, Place};
use shared::{Load, Wanted};
use socket2::{SockRef, TcpKeepalive};
use tokio::{
    net::{TcpSocket, TcpStream},
    sync::Notify,
    task::{AbortHandle, yield_now},
};
use trioxide_ecma::{self as js, Call, Completion, Value};

#[cfg(feature = "ipc")]
pub(crate) use passing::{expect_descriptors, send_with};
pub(crate) use passing::{hold, hold_bound, hold_path, listen_held, open_held};

use crate::{
    buffer,
    failure::failure,
    held,
    reactor::{Reactor, reactor},
};

/// Bytes read at once at most, as in Node.
const READ_SIZE: usize = 1 << 16;

/// The sockets of the program, by number.
#[derive(Default)]
struct Sockets {
    handles: RefCell<HashMap<u32, Handle>>,
    /// Connections that aren't there yet
    attempts: RefCell<HashMap<u32, AbortHandle>>,
    last_id: Cell<u32>,
}

struct Handle {
    kind: Kind,
    /// Whether it keeps the program running.
    is_referenced: bool,
}

enum Kind {
    Listener {
        #[cfg_attr(not(unix), expect(dead_code, reason = "for other processes"))]
        listener: Rc<Listener>,
        place: Arc<Place>,
        task: AbortHandle,
    },
    Stream(Rc<Stream>),
}

struct Stream {
    socket: Connection,
    is_reading: Cell<bool>,
    /// Whether the program wants the descriptors that another process sends along.
    takes_descriptors: Cell<bool>,
    reading_changed: Notify,
    reader: Cell<Option<AbortHandle>>,
    writes: RefCell<VecDeque<Write>>,
    writer: Cell<Option<AbortHandle>>,
    is_closed: Cell<bool>,
    /// Tells who shares out the connections that this one is open.
    _load: Option<Load>,
}

struct Write {
    bytes: Vec<u8>,
    written: usize,
    /// Whether to end the socket's writing side instead.
    is_end: bool,
    /// What goes along with the first byte.
    descriptor: Option<held::Own>,
    callback: Value,
}

thread_local! {
    static SOCKETS: Rc<Sockets> = {
        reactor().has_handles.set(has_handles);
        Rc::default()
    };
    static READ_BUFFER: RefCell<Vec<u8>> = RefCell::new(vec![0; READ_SIZE]);
}

fn sockets() -> Rc<Sockets> {
    SOCKETS.with(Clone::clone)
}

fn has_handles() -> bool {
    let sockets = sockets();
    let handles = sockets.handles.borrow();
    handles
        .values()
        .any(|handle| handle.is_referenced && handle.is_active())
}

impl Sockets {
    fn next_id(&self) -> u32 {
        let id = self.last_id.get().wrapping_add(1).max(1);
        self.last_id.set(id);
        id
    }

    fn insert(&self, kind: Kind) -> u32 {
        let id = self.next_id();
        let handle = Handle {
            kind,
            is_referenced: true,
        };
        self.handles.borrow_mut().insert(id, handle);
        id
    }

    fn stream(&self, id: u32) -> Option<Rc<Stream>> {
        match &self.handles.borrow().get(&id)?.kind {
            Kind::Stream(stream) => Some(stream.clone()),
            Kind::Listener { .. } => None,
        }
    }

    fn insert_stream(&self, socket: Connection, load: Option<Load>) -> u32 {
        self.insert(Kind::Stream(Rc::new(Stream {
            socket,
            is_reading: Cell::new(false),
            takes_descriptors: Cell::new(false),
            reading_changed: Notify::new(),
            reader: Cell::default(),
            writes: RefCell::default(),
            writer: Cell::default(),
            is_closed: Cell::new(false),
            _load: load,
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

/// The number of a socket that JavaScript has, or 0.
pub(crate) fn number(id: &Value) -> u32 {
    match id {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "ids are made here"
        )]
        Value::Number(id) => id.get() as u32,
        _ => 0,
    }
}

fn parsed(ip: &str, port: u16) -> io::Result<SocketAddr> {
    let ip = ip.parse::<IpAddr>().map_err(|_| ErrorKind::InvalidInput)?;
    Ok(SocketAddr::new(ip, port))
}

fn bind(at: SocketAddr, is_only_v6: bool, reuses_port: bool) -> io::Result<TcpSocket> {
    let socket = if at.is_ipv4() {
        TcpSocket::new_v4()?
    } else {
        TcpSocket::new_v6()?
    };
    // As libuv: on Windows it would let two servers share a port.
    #[cfg(not(windows))]
    socket.set_reuseaddr(true)?;
    if at.is_ipv6() && is_only_v6 {
        SockRef::from(&socket).set_only_v6(true)?;
    }
    if reuses_port {
        #[cfg(target_os = "linux")]
        socket.set_reuseport(true)?;
        #[cfg(not(target_os = "linux"))]
        return Err(ErrorKind::Unsupported.into());
    }
    socket.bind(at)?;
    Ok(socket)
}

/// Listens on an address, and calls `connected` with each connection. Returns the listener, or an
/// error.
pub(crate) fn listen(
    (ip, port): (&str, u16),
    backlog: u32,
    connected: Value,
    [is_only_v6, reuses_port]: [bool; 2],
) -> Result<u32, Value> {
    let at = parsed(ip, port).map_err(|error| failure(&error))?;
    let reactor = reactor();
    let _guard = reactor.runtime.enter();
    let bind = || {
        let socket = bind(at, is_only_v6, reuses_port)?;
        let listener = socket.listen(backlog)?;
        let place = Place::Address(listener.local_addr()?);
        Ok((Listener::Tcp(listener), place))
    };
    // With `reusesPort` each copy has a socket of its own, and the system shares out connections.
    let wanted = (!reuses_port).then_some(Wanted::Address(at, is_only_v6));
    listen_on(wanted, bind, connected)
}

/// Listens on what `bind` makes, which the copies of the program share if they want the same.
fn listen_on(
    wanted: Option<Wanted>,
    bind: impl FnOnce() -> io::Result<(Listener, Place)>,
    connected: Value,
) -> Result<u32, Value> {
    let has_replicas = js::has_replicas();
    let bound = match wanted.filter(|_| has_replicas) {
        Some(wanted) => shared::listen(&wanted, bind),
        None => bind().map(|(listener, place)| (listener, Arc::new(place))),
    };
    match bound {
        Ok((listener, place)) => {
            if has_replicas {
                js::start_replicas(leave);
            }
            Ok(serve(listener, place, connected))
        }
        Err(error) => Err(failure(&error)),
    }
}

/// Closes everything, on a thread that runs no more code while others go on.
fn leave() {
    let handles = sockets().handles.take();
    for handle in handles.into_values() {
        match handle.kind {
            Kind::Listener { task, .. } => task.abort(),
            Kind::Stream(stream) => {
                if let Some(socket) = stream.socket.options() {
                    let _ = socket.shutdown(std::net::Shutdown::Both);
                }
            }
        }
    }
    let reactor = reactor();
    // Drops the tasks that were stopped, and what they have.
    reactor.yield_once();
}

fn serve(listener: Listener, place: Arc<Place>, connected: Value) -> u32 {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    large_pages::use_large_pages();
    let connected = js::bind_async_operation(connected, "TCPSERVERWRAP", false);
    let listener = Rc::new(listener);
    let task = accept(listener.clone(), connected);
    let task = reactor().spawn(task);
    let kind = Kind::Listener {
        listener,
        place,
        task: task.abort_handle(),
    };
    sockets().insert(kind)
}

/// Like [`listen`], but on a Unix socket. `mode` has the permissions of its file, or 0.
pub(crate) fn listen_at(
    path: &str,
    backlog: u32,
    mode: u32,
    connected: Value,
) -> Result<u32, Value> {
    let path = PathBuf::from(path);
    let _guard = reactor().runtime.enter();
    let wanted = Wanted::Path(path.clone());
    let bind = || match Listener::bind(&path, backlog, mode) {
        Ok(listener) => Ok((listener, Place::Path(path))),
        // As libuv.
        Err(error) if error.kind() == ErrorKind::NotFound => Err(io::Error::from_raw_os_error(13)),
        Err(error) => Err(error),
    };
    listen_on(Some(wanted), bind, connected)
}

async fn accept(listener: Rc<Listener>, connected: Value) {
    loop {
        match listener.accept().await {
            Ok((socket, load)) => {
                js::hear_replica();
                let reactor = reactor();
                let id = sockets().insert_stream(socket, load);
                reactor.emit(&connected, move || vec![id.into()]);
                yield_now().await;
            }
            // Out of file descriptors, say: let connections finish.
            Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
        }
    }
}

/// Connects, and calls `connected` with an error or `undefined`, the stream, and the number of the
/// attempt. Returns that number for [`cancel`], or an error if the socket can't have the address
/// `from`.
pub(crate) fn connect(
    (ip, port): (&str, u16),
    from: Option<(&str, u16)>,
    connected: Value,
) -> Result<u32, Value> {
    let at = parsed(ip, port);
    let bound = from
        .map(|(ip, port)| {
            let _guard = reactor().runtime.enter();
            bind(parsed(ip, port)?, false, false)
        })
        .transpose()
        .map_err(|error| failure(&error))?;
    Ok(begin(connected, async move {
        let at = at?;
        let connected = match bound {
            Some(own) => own.connect(at).await,
            None => TcpStream::connect(at).await,
        };
        connected.map(Connection::Tcp)
    }))
}

/// Like [`connect`], but to a Unix socket.
pub(crate) fn connect_to(path: &str, connected: Value) -> u32 {
    let path = PathBuf::from(path);
    begin(connected, async move { Connection::open(&path).await })
}

/// Gives up on a connection. Nothing happens if it's there already.
pub(crate) fn cancel(attempt: u32) {
    let attempt = sockets().attempts.borrow_mut().remove(&attempt);
    if let Some(attempt) = attempt {
        attempt.abort();
        reactor().pending.update(|count| count - 1);
    }
}

/// `open(descriptor)`: a stream for a descriptor that is open, or an error.
pub fn open(call: &Call<'_>) -> Completion {
    Ok(open_descriptor(js::to_int32(&call.argument(0))?))
}

pub(crate) fn open_descriptor(descriptor: i32) -> Value {
    let _guard = reactor().runtime.enter();
    match Connection::of_descriptor(descriptor) {
        Ok(connection) => sockets().insert_stream(connection, None).into(),
        Err(error) => failure(&error),
    }
}

/// The number of a stream's descriptor, or -1.
pub(crate) fn descriptor(stream: u32) -> i32 {
    let stream = sockets().stream(stream);
    stream.map_or(-1, |stream| stream.socket.descriptor())
}

fn begin(
    connected: Value,
    connecting: impl Future<Output = io::Result<Connection>> + 'static,
) -> u32 {
    let connected = js::bind_async_operation(connected, "TCPCONNECTWRAP", true);
    let reactor = reactor();
    let sockets = sockets();
    let id = sockets.next_id();
    reactor.pending.update(|count| count + 1);
    let task = reactor.spawn(async move {
        let result = connecting.await;
        let sockets = self::sockets();
        if sockets.attempts.borrow_mut().remove(&id).is_none() {
            return;
        }
        let reactor = self::reactor();
        reactor.pending.update(|count| count - 1);
        let result = result.map(|socket| sockets.insert_stream(socket, None));
        reactor.emit(&connected, move || match result {
            Ok(stream) => vec![Value::Undefined, stream.into(), id.into()],
            Err(error) => vec![failure(&error), Value::Undefined, id.into()],
        });
    });
    sockets
        .attempts
        .borrow_mut()
        .insert(id, task.abort_handle());
    id
}

/// Calls `found` with the host's addresses, or `undefined` if it has none.
pub(crate) fn lookup(host: String, found: Value) {
    let found = js::bind_async_operation(found, "GETADDRINFOREQWRAP", true);
    let reactor = reactor();
    reactor.pending.update(|count| count + 1);
    reactor.spawn(async move {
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
}

/// 4, 6, or 0 if a text isn't an IP address.
pub(crate) fn version_of(text: &str) -> u8 {
    // An IPv6 address can name its interface.
    let ip = text.split_once('%').map_or(text, |(ip, _)| ip);
    match ip.parse() {
        Ok(IpAddr::V4(_)) if ip.len() == text.len() => 4,
        Ok(IpAddr::V6(_)) => 6,
        _ => 0,
    }
}

/// `ip_version(text)`, as [`version_of`].
pub fn ip_version(call: &Call<'_>) -> Completion {
    let version = version_of(&crate::text(call, 0)?.to_string());
    Ok(u32::from(version).into())
}

/// `read_start(stream, read)`: calls `read` with what arrives: a buffer, `undefined` at the
/// end, or an error. Numbers of descriptors may come after it. The function of the first call
/// stays.
pub fn read_start(call: &Call<'_>) -> Completion {
    start_reading(number(call.borrowed(0)), || call.argument(1));
    Ok(Value::Undefined)
}

/// The same for a function that is only made for the first call.
pub(crate) fn start_reading(stream: u32, callback: impl FnOnce() -> Value) {
    let Some(stream) = sockets().stream(stream) else {
        return;
    };
    if stream.is_reading.replace(true) {
        return;
    }
    if let Some(reader) = stream.reader.take() {
        stream.reader.set(Some(reader));
        stream.reading_changed.notify_one();
        return;
    }
    let callback = js::bind_async_operation(callback(), "TCPWRAP", false);
    let task = reactor().spawn(read(stream.clone(), callback));
    stream.reader.set(Some(task.abort_handle()));
}

/// Whether something arrived that wasn't read yet, even if it's the end.
pub(crate) fn has_pending(stream: u32) -> bool {
    let stream = sockets().stream(stream);
    stream.is_some_and(|stream| stream.socket.has_pending())
}

/// `read_stop(stream)`. What was read already still arrives.
pub fn read_stop(call: &Call<'_>) -> Completion {
    stop_reading(number(call.borrowed(0)));
    Ok(Value::Undefined)
}

pub(crate) fn stop_reading(stream: u32) {
    if let Some(stream) = sockets().stream(stream) {
        stream.is_reading.set(false);
    }
}

async fn read(stream: Rc<Stream>, callback: Value) {
    let reactor = reactor();
    loop {
        if !stream.is_reading.get() {
            stream.reading_changed.notified().await;
            continue;
        }
        let mut received: Vec<held::Own> = Vec::new();
        let result = match stream.socket.readable().await {
            _ if !stream.is_reading.get() => continue,
            Ok(()) => READ_BUFFER.with_borrow_mut(|buffer| {
                let length = if stream.takes_descriptors.get() {
                    #[cfg(unix)]
                    let length = stream.socket.try_receive(buffer, &mut received)?;
                    #[cfg(not(unix))]
                    let length = stream.socket.try_read(buffer)?;
                    length
                } else {
                    stream.socket.try_read(buffer)?
                };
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
        reactor.queue(move || {
            // Closing the socket drops what it didn't get to.
            if own.is_closed.get() {
                return Ok(Value::Undefined);
            }
            let data = match result {
                Ok(bytes) if bytes.is_empty() => Value::Undefined,
                Ok(bytes) => buffer::create(bytes),
                Err(error) => failure(&error),
            };
            if received.is_empty() {
                return js::call(&read, &Value::Undefined, std::slice::from_ref(&data));
            }
            let mut arguments = Vec::with_capacity(1 + received.len());
            arguments.push(data);
            arguments.extend(received.into_iter().map(held::hold));
            js::call(&read, &Value::Undefined, &arguments)
        });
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
    let bytes = chunks(call.borrowed(1))?;
    let stream = number(call.borrowed(0));
    Ok(send(stream, bytes, || call.argument(2)).into())
}

/// The same for bytes, and a function that is only made if it's needed.
pub(crate) fn send(stream: u32, bytes: Vec<u8>, callback: impl FnOnce() -> Value) -> bool {
    submit(stream, bytes, None, false, callback)
}

/// Attempts to write `bytes` directly without allocating unless the socket would block or is
/// already queued behind an earlier write.
#[cfg(feature = "net")]
pub(crate) fn send_slice(stream: u32, bytes: &[u8], callback: impl FnOnce() -> Value) -> bool {
    let reactor = reactor();
    let callback = || js::bind_async_operation(callback(), "WRITEWRAP", true);
    let Some(stream) = sockets().stream(stream) else {
        reactor.emit(&callback(), || vec![failure(&ErrorKind::BrokenPipe.into())]);
        return false;
    };
    let mut written = 0;
    if stream.writes.borrow().is_empty() {
        while written < bytes.len() {
            match stream.socket.try_write(&bytes[written..]) {
                Ok(n) => written += n,
                Err(error) if is_retried(&error) => break,
                Err(error) => {
                    reactor.emit(&callback(), move || vec![failure(&error)]);
                    return false;
                }
            }
        }
        if written == bytes.len() {
            return true;
        }
    }
    queue_write(
        &reactor,
        &stream,
        Write {
            bytes: bytes[written..].to_vec(),
            written: 0,
            is_end: false,
            descriptor: None,
            callback: callback(),
        },
    );
    false
}

fn queue_write(reactor: &Rc<Reactor>, stream: &Rc<Stream>, write: Write) {
    stream.writes.borrow_mut().push_back(write);
    let writer = stream.writer.take();
    let is_running = writer.as_ref().is_some_and(|writer| !writer.is_finished());
    stream.writer.set(if is_running {
        writer
    } else {
        let task = reactor.spawn(write_queued(stream.clone()));
        Some(task.abort_handle())
    });
}

fn chunks(chunks: &Value) -> Completion<Vec<u8>> {
    let chunks = js::create_list_from_array_like(chunks)?;
    let size = |data: &Value| match data {
        Value::String(text) => text.len(),
        _ => js::with_bytes(data, <[u8]>::len).unwrap_or(0),
    };
    let mut bytes = Vec::with_capacity(chunks.iter().step_by(2).map(size).sum());
    for pair in chunks.chunks(2) {
        if let [data, encoding] = pair {
            buffer::append(&mut bytes, data, encoding);
        }
    }
    Ok(bytes)
}

/// Ends the writing side once everything is written. Returns `true` if that is now, like [`write`].
pub(crate) fn shutdown(stream: u32, done: impl FnOnce() -> Value) -> bool {
    submit(stream, Vec::new(), None, true, done)
}

fn submit(
    stream: u32,
    bytes: Vec<u8>,
    descriptor: Option<held::Own>,
    is_end: bool,
    callback: impl FnOnce() -> Value,
) -> bool {
    let reactor = reactor();
    let callback = || js::bind_async_operation(callback(), "WRITEWRAP", true);
    let Some(stream) = sockets().stream(stream) else {
        reactor.emit(&callback(), || vec![failure(&ErrorKind::BrokenPipe.into())]);
        return false;
    };
    let mut write = Write {
        bytes,
        written: 0,
        is_end,
        descriptor,
        callback: Value::Undefined,
    };
    if stream.writes.borrow().is_empty() {
        match stream.attempt(&mut write) {
            Ok(()) => return true,
            Err(error) if is_retried(&error) => {}
            Err(error) => {
                reactor.emit(&callback(), move || vec![failure(&error)]);
                return false;
            }
        }
    }
    write.callback = callback();
    queue_write(&reactor, &stream, write);
    false
}

impl Stream {
    /// Writes as much as the socket takes.
    fn attempt(&self, write: &mut Write) -> io::Result<()> {
        if write.is_end {
            return self
                .socket
                .options()
                .map_or(Ok(()), |socket| socket.shutdown(std::net::Shutdown::Write));
        }
        #[cfg(unix)]
        if let Some(sent) = &write.descriptor {
            use std::os::fd::AsFd;

            write.written += self.socket.try_send(&write.bytes, sent.as_fd())?;
            write.descriptor = None;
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
    close_handle(number(call.borrowed(0)), call.argument(1));
    Ok(Value::Undefined)
}

pub(crate) fn close_handle(handle: u32, closed: Value) {
    let reactor = reactor();
    let handle = sockets().handles.borrow_mut().remove(&handle);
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
    let closed = js::bind_async_operation(closed, "TCPWRAP", true);
    if closed.as_callable().is_some() {
        reactor.pending.update(|count| count + 1);
        // The tasks it stopped are dropped before this one runs, and their sockets with them.
        reactor.spawn(async move {
            let reactor = self::reactor();
            reactor.pending.update(|count| count - 1);
            reactor.emit(&closed, Vec::new);
        });
    }
}

/// Makes closing a stream abort the connection.
pub(crate) fn reset(stream: u32) {
    if let Some(stream) = sockets().stream(stream)
        && let Some(socket) = stream.socket.options()
    {
        let _ = socket.set_linger(Some(Duration::ZERO));
    }
}

/// `reference(handle, isReferenced)`: whether it keeps the program running.
pub fn reference(call: &Call<'_>) -> Completion {
    refer_to(number(call.borrowed(0)), js::to_boolean(call.borrowed(1)));
    Ok(Value::Undefined)
}

pub(crate) fn refer_to(handle: u32, is_referenced: bool) {
    if let Some(handle) = sockets().handles.borrow_mut().get_mut(&handle) {
        handle.is_referenced = is_referenced;
    }
}

/// The address of a stream or a listener, or nothing for a Unix socket.
pub(crate) fn local_address(handle: u32) -> Option<SocketAddr> {
    match &sockets().handles.borrow().get(&handle)?.kind {
        Kind::Listener { place, .. } => match &**place {
            Place::Address(address) => Some(*address),
            _ => None,
        },
        Kind::Stream(stream) => stream.socket.tcp()?.local_addr().ok(),
    }
}

/// The address of the other side of a stream, like [`local_address`].
pub(crate) fn peer_address(stream: u32) -> Option<SocketAddr> {
    sockets().stream(stream)?.socket.tcp()?.peer_addr().ok()
}

pub(crate) fn set_no_delay(stream: u32, is_on: bool) {
    if let Some(stream) = sockets().stream(stream)
        && let Some(socket) = stream.socket.tcp()
    {
        let _ = socket.set_nodelay(is_on);
    }
}

pub(crate) fn set_keep_alive(stream: u32, is_on: bool, delay: Duration) {
    if let Some(stream) = sockets().stream(stream)
        && let Some(socket) = stream.socket.options()
    {
        let _ = socket.set_keepalive(is_on);
        if !delay.is_zero() {
            let _ = socket.set_tcp_keepalive(&TcpKeepalive::new().with_time(delay));
        }
    }
}
