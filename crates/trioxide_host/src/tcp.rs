//! `native:tcp`: TCP and Unix sockets on Tokio, for `node:net`.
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

pub use passing::{
    hold, hold_bound, hold_path, listen_held, open_held, take_descriptors, write_with,
};

use crate::{buffer, failure::failure, held, reactor::reactor};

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

    fn stream(&self, id: &Value) -> Option<Rc<Stream>> {
        match &self.handles.borrow().get(&number(id))?.kind {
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

fn number(id: &Value) -> u32 {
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

/// `listen(ip, port, backlog, connected, isOnlyV6, reusesPort)`: the listener, or an error.
/// `connected` is called with each connection.
pub fn listen(call: &Call<'_>) -> Completion {
    let Some(at) = socket_address(call)? else {
        return Ok(failure(&ErrorKind::InvalidInput.into()));
    };
    let backlog = u32::try_from(crate::size(call, 2, 511)?).unwrap_or(u32::MAX);
    let reactor = reactor();
    let _guard = reactor.runtime.enter();
    let [is_only_v6, reuses_port] = [4, 5].map(|index| js::to_boolean(&call.argument(index)));
    let bind = || {
        let socket = bind(at, is_only_v6, reuses_port)?;
        let listener = socket.listen(backlog)?;
        let place = Place::Address(listener.local_addr()?);
        Ok((Listener::Tcp(listener), place))
    };
    // With `reusesPort` each copy has a socket of its own, and the system shares out connections.
    let wanted = (!reuses_port).then_some(Wanted::Address(at, is_only_v6));
    Ok(listen_on(wanted, bind, call.argument(3)))
}

/// Listens on what `bind` makes, which the copies of the program share if they want the same.
fn listen_on(
    wanted: Option<Wanted>,
    bind: impl FnOnce() -> io::Result<(Listener, Place)>,
    connected: Value,
) -> Value {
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
            serve(listener, place, connected)
        }
        Err(error) => failure(&error),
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
    reactor
        .runtime
        .block_on(reactor.tasks.run_until(yield_now()));
}

fn serve(listener: Listener, place: Arc<Place>, connected: Value) -> Value {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    large_pages::use_large_pages();
    let connected = js::bind_async_operation(connected, "TCPSERVERWRAP", false);
    let listener = Rc::new(listener);
    let task = accept(listener.clone(), connected);
    let task = reactor().tasks.spawn_local(task);
    let kind = Kind::Listener {
        listener,
        place,
        task: task.abort_handle(),
    };
    sockets().insert(kind).into()
}

/// `listen_at(path, backlog, mode, connected)`, like [`listen`] but on a Unix socket. `mode` has the
/// permissions of its file, or 0.
pub fn listen_at(call: &Call<'_>) -> Completion {
    let path = PathBuf::from(crate::text(call, 0)?.to_string());
    let backlog = u32::try_from(crate::size(call, 1, 511)?).unwrap_or(u32::MAX);
    let mode = js::to_uint32(&call.argument(2))?;
    let _guard = reactor().runtime.enter();
    let wanted = Wanted::Path(path.clone());
    let bind = || match Listener::bind(&path, backlog, mode) {
        Ok(listener) => Ok((listener, Place::Path(path))),
        // As libuv.
        Err(error) if error.kind() == ErrorKind::NotFound => Err(io::Error::from_raw_os_error(13)),
        Err(error) => Err(error),
    };
    Ok(listen_on(Some(wanted), bind, call.argument(3)))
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

/// `connect(ip, port, connected, localIp, localPort)`: calls `connected` with an error or `undefined`,
/// and the stream. Returns the number of the attempt for [`cancel`], or an error if the socket can't
/// have the address `localIp`.
pub fn connect(call: &Call<'_>) -> Completion {
    let at = socket_address(call)?;
    let mut bound = None;
    if !matches!(call.argument(3), Value::Undefined) {
        let from = crate::text(call, 3)?.to_string().parse::<IpAddr>();
        let port = u16::try_from(crate::size(call, 4, 0)?).unwrap_or_default();
        let _guard = reactor().runtime.enter();
        let own = from
            .map_err(|_| ErrorKind::InvalidInput.into())
            .and_then(|from| bind(SocketAddr::new(from, port), false, false));
        match own {
            Ok(own) => bound = Some(own),
            Err(error) => return Ok(failure(&error)),
        }
    }
    Ok(begin(call.argument(2), async move {
        let at = at.ok_or(ErrorKind::InvalidInput)?;
        let connected = match bound {
            Some(own) => own.connect(at).await,
            None => TcpStream::connect(at).await,
        };
        connected.map(Connection::Tcp)
    }))
}

/// `connect_to(path, connected)`, like [`connect`] but to a Unix socket.
pub fn connect_to(call: &Call<'_>) -> Completion {
    let path = PathBuf::from(crate::text(call, 0)?.to_string());
    Ok(begin(call.argument(1), async move {
        Connection::open(&path).await
    }))
}

/// `cancel(attempt)`: gives up on a connection. Nothing happens if it's there already.
pub fn cancel(call: &Call<'_>) -> Completion {
    let attempt = sockets()
        .attempts
        .borrow_mut()
        .remove(&number(&call.argument(0)));
    if let Some(attempt) = attempt {
        attempt.abort();
        reactor().pending.update(|count| count - 1);
    }
    Ok(Value::Undefined)
}

/// `open(descriptor)`: a stream for a descriptor that is open, or an error.
pub fn open(call: &Call<'_>) -> Completion {
    let descriptor = js::to_int32(&call.argument(0))?;
    let _guard = reactor().runtime.enter();
    Ok(match Connection::of_descriptor(descriptor) {
        Ok(connection) => sockets().insert_stream(connection, None).into(),
        Err(error) => failure(&error),
    })
}

/// `descriptor(stream)`: the number of its descriptor, or -1.
pub fn descriptor(call: &Call<'_>) -> Completion {
    let stream = sockets().stream(&call.argument(0));
    let own = stream.map_or(-1, |stream| stream.socket.descriptor());
    Ok(own.into())
}

fn begin(
    connected: Value,
    connecting: impl Future<Output = io::Result<Connection>> + 'static,
) -> Value {
    let connected = js::bind_async_operation(connected, "TCPCONNECTWRAP", true);
    let reactor = reactor();
    let sockets = sockets();
    let id = sockets.next_id();
    reactor.pending.update(|count| count + 1);
    let task = reactor.tasks.spawn_local(async move {
        let result = connecting.await;
        let sockets = self::sockets();
        if sockets.attempts.borrow_mut().remove(&id).is_none() {
            return;
        }
        let reactor = self::reactor();
        reactor.pending.update(|count| count - 1);
        let result = result.map(|socket| sockets.insert_stream(socket, None));
        reactor.emit(&connected, move || match result {
            Ok(id) => vec![Value::Undefined, id.into()],
            Err(error) => vec![failure(&error)],
        });
    });
    sockets
        .attempts
        .borrow_mut()
        .insert(id, task.abort_handle());
    id.into()
}

/// `lookup(host, found)`: calls `found` with the host's addresses, or `undefined` if it has
/// none.
pub fn lookup(call: &Call<'_>) -> Completion {
    let host = crate::text(call, 0)?.to_string();
    let found = js::bind_async_operation(call.argument(1), "GETADDRINFOREQWRAP", true);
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
/// end, or an error. Numbers of descriptors may come after it. The function of the first call
/// stays.
pub fn read_start(call: &Call<'_>) -> Completion {
    let reactor = reactor();
    if let Some(stream) = sockets().stream(&call.argument(0))
        && !stream.is_reading.replace(true)
    {
        if let Some(reader) = stream.reader.take() {
            stream.reader.set(Some(reader));
            stream.reading_changed.notify_one();
        } else {
            let task = read(
                stream.clone(),
                js::bind_async_operation(call.argument(1), "TCPWRAP", false),
            );
            let task = reactor.tasks.spawn_local(task).abort_handle();
            stream.reader.set(Some(task));
        }
    }
    Ok(Value::Undefined)
}

/// `has_pending(stream)`: whether something arrived that wasn't read yet, even if it's the end.
pub fn has_pending(call: &Call<'_>) -> Completion {
    let stream = sockets().stream(&call.argument(0));
    let is_pending = stream.is_some_and(|stream| stream.socket.has_pending());
    Ok(is_pending.into())
}

/// `read_stop(stream)`. What was read already still arrives.
pub fn read_stop(call: &Call<'_>) -> Completion {
    if let Some(stream) = sockets().stream(&call.argument(0)) {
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
        let received = Cell::new(received);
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
            let arguments: Vec<Value> = std::iter::once(data)
                .chain(received.take().into_iter().map(held::hold))
                .collect();
            js::call(&read, &Value::Undefined, &arguments)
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
    let bytes = chunks(&call.argument(1))?;
    Ok(submit(&call.argument(0), bytes, None, false, call.argument(2)).into())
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

/// `shutdown(stream, done)`: ends the writing side once everything is written. Returns `true`
/// if that is now, like [`write`].
pub fn shutdown(call: &Call<'_>) -> Completion {
    Ok(submit(&call.argument(0), Vec::new(), None, true, call.argument(1)).into())
}

fn submit(
    stream: &Value,
    bytes: Vec<u8>,
    descriptor: Option<held::Own>,
    is_end: bool,
    callback: Value,
) -> bool {
    let reactor = reactor();
    let callback = js::bind_async_operation(callback, "WRITEWRAP", true);
    let Some(stream) = sockets().stream(stream) else {
        reactor.emit(&callback, || vec![failure(&ErrorKind::BrokenPipe.into())]);
        return false;
    };
    let mut write = Write {
        bytes,
        written: 0,
        is_end,
        descriptor,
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
    let reactor = reactor();
    let handle = sockets()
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
    let closed = js::bind_async_operation(call.argument(1), "TCPWRAP", true);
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
    if let Some(stream) = sockets().stream(&call.argument(0))
        && let Some(socket) = stream.socket.options()
    {
        let _ = socket.set_linger(Some(Duration::ZERO));
    }
    Ok(Value::Undefined)
}

/// `reference(handle, isReferenced)`: whether it keeps the program running.
pub fn reference(call: &Call<'_>) -> Completion {
    let id = number(&call.argument(0));
    if let Some(handle) = sockets().handles.borrow_mut().get_mut(&id) {
        handle.is_referenced = js::to_boolean(&call.argument(1));
    }
    Ok(Value::Undefined)
}

/// `local_address(handle)`: its IP address, port and family, or nothing for a Unix
/// socket.
pub fn local_address(call: &Call<'_>) -> Completion {
    let sockets = sockets();
    let handles = sockets.handles.borrow();
    let own = match handles.get(&number(&call.argument(0))).map(|own| &own.kind) {
        Some(Kind::Listener { place, .. }) => match &**place {
            Place::Address(address) => Some(*address),
            _ => None,
        },
        Some(Kind::Stream(stream)) => {
            let socket = stream.socket.tcp();
            socket.and_then(|socket| socket.local_addr().ok())
        }
        _ => None,
    };
    Ok(own.map(address).unwrap_or_default())
}

/// `peer_address(stream)`, like [`local_address`].
pub fn peer_address(call: &Call<'_>) -> Completion {
    let stream = sockets().stream(&call.argument(0));
    let peer = stream.and_then(|stream| stream.socket.tcp()?.peer_addr().ok());
    Ok(peer.map(address).unwrap_or_default())
}

/// `no_delay(stream, isOn)`.
pub fn no_delay(call: &Call<'_>) -> Completion {
    if let Some(stream) = sockets().stream(&call.argument(0))
        && let Some(socket) = stream.socket.tcp()
    {
        let _ = socket.set_nodelay(js::to_boolean(&call.argument(1)));
    }
    Ok(Value::Undefined)
}

/// `keep_alive(stream, isOn, seconds)`.
pub fn keep_alive(call: &Call<'_>) -> Completion {
    let delay = crate::size(call, 2, 0)?;
    if let Some(stream) = sockets().stream(&call.argument(0))
        && let Some(socket) = stream.socket.options()
    {
        let _ = socket.set_keepalive(js::to_boolean(&call.argument(1)));
        if delay > 0 {
            let time = Duration::from_secs(delay as u64);
            let _ = socket.set_tcp_keepalive(&TcpKeepalive::new().with_time(time));
        }
    }
    Ok(Value::Undefined)
}
