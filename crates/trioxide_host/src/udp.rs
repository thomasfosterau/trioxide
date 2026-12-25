//! `native:udp`: UDP sockets on Tokio, for `node:dgram`.
//!
//! Sockets are numbers here, as in `native:tcp`.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    io::{self, ErrorKind},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6},
    rc::Rc,
};

use socket2::{Domain, SockRef, Socket, Type};
use tokio::{
    net::UdpSocket,
    task::{AbortHandle, yield_now},
};
use trioxide_ecma::{self as js, Call, Completion, Value};

pub use passing::{bind_held, hold, hold_bound};

use crate::{buffer, failure::failure, reactor::reactor};

/// The largest packet.
const PACKET_SIZE: usize = 1 << 16;

struct Own {
    socket: UdpSocket,
    is_referenced: Cell<bool>,
    packets: RefCell<VecDeque<Packet>>,
    tasks: RefCell<Vec<AbortHandle>>,
    is_writing: Cell<bool>,
    is_closed: Cell<bool>,
}

struct Packet {
    bytes: Vec<u8>,
    to: Option<SocketAddr>,
    sent: Value,
}

thread_local! {
    static SOCKETS: RefCell<HashMap<u32, Rc<Own>>> = RefCell::default();
    static LAST_ID: Cell<u32> = const { Cell::new(0) };
}

fn find(call: &Call<'_>) -> Completion<Result<Rc<Own>, io::Error>> {
    let id = js::to_uint32(&call.argument(0))?;
    let own = SOCKETS.with_borrow(|sockets| sockets.get(&id).cloned());
    Ok(own.ok_or_else(|| io::Error::from_raw_os_error(9)))
}

/// 0, or an error.
fn outcome(result: io::Result<()>) -> Value {
    result.map_or_else(|error| failure(&error), |()| 0.into())
}

/// The number of a network interface, given that or its name.
fn interface(name: &str) -> io::Result<u32> {
    if let Ok(index) = name.parse() {
        return Ok(index);
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let any = Socket::new(Domain::IPV4, Type::DGRAM, None)?;
        Ok(rustix::net::netdevice::name_to_index(&any, name)?)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    Err(ErrorKind::InvalidInput.into())
}

/// An address, which may name its interface.
fn address(text: &str, port: u16) -> io::Result<SocketAddr> {
    let (ip, scope) = match text.split_once('%') {
        Some((ip, scope)) => (ip, interface(scope)?),
        None => (text, 0),
    };
    match ip.parse().map_err(|_| ErrorKind::InvalidInput)? {
        IpAddr::V4(ip) => Ok((ip, port).into()),
        IpAddr::V6(ip) => Ok(SocketAddrV6::new(ip, port, 0, scope).into()),
    }
}

fn argument_address(call: &Call<'_>, index: usize) -> Completion<io::Result<SocketAddr>> {
    let port = u16::try_from(crate::size(call, index + 1, 0)?);
    let text = crate::text(call, index)?.to_string();
    Ok(match port {
        Ok(port) => address(&text, port),
        Err(_) => Err(ErrorKind::InvalidInput.into()),
    })
}

/// `bind(ip, port, reusesAddress, reusesPort, isOnlyV6)`: a socket, or an error.
pub fn bind(call: &Call<'_>) -> Completion {
    let at = argument_address(call, 0)?;
    let [reuses_address, reuses_port, is_only_v6] =
        [2, 3, 4].map(|index| js::to_boolean(&call.argument(index)));
    let _guard = reactor().runtime.enter();
    let bound = at.and_then(|at| {
        let socket = open(at, reuses_address, reuses_port, is_only_v6)?;
        UdpSocket::from_std(socket.into())
    });
    Ok(insert(bound))
}

fn open(
    at: SocketAddr,
    reuses_address: bool,
    reuses_port: bool,
    is_only_v6: bool,
) -> io::Result<Socket> {
    let socket = Socket::new(Domain::for_address(at), Type::DGRAM, None)?;
    socket.set_nonblocking(true)?;
    if at.is_ipv6() {
        socket.set_only_v6(is_only_v6)?;
    }
    if reuses_address {
        socket.set_reuse_address(true)?;
    }
    if reuses_port {
        #[cfg(target_os = "linux")]
        socket.set_reuse_port(true)?;
        #[cfg(not(target_os = "linux"))]
        return Err(ErrorKind::Unsupported.into());
    }
    socket.bind(&at.into())?;
    Ok(socket)
}

fn insert(bound: io::Result<UdpSocket>) -> Value {
    let socket = match bound {
        Ok(socket) => socket,
        Err(error) => return failure(&error),
    };
    let id = LAST_ID.get() + 1;
    LAST_ID.set(id);
    let own = Rc::new(Own {
        socket,
        is_referenced: Cell::new(true),
        packets: RefCell::default(),
        tasks: RefCell::default(),
        is_writing: Cell::new(false),
        is_closed: Cell::new(false),
    });
    SOCKETS.with_borrow_mut(|sockets| sockets.insert(id, own));
    reactor().pending.update(|count| count + 1);
    id.into()
}

fn describe(at: SocketAddr) -> [Value; 3] {
    let scope = match at {
        SocketAddr::V6(at) if at.scope_id() != 0 => format!("%{}", at.scope_id()),
        _ => String::new(),
    };
    [
        format!("{}{scope}", at.ip()).into(),
        if at.is_ipv4() { "IPv4" } else { "IPv6" }.into(),
        u32::from(at.port()).into(),
    ]
}

/// `receive(socket, received)`: calls `received` with each packet and the address, family and port
/// that it came from, or with `undefined` and an error.
pub fn receive(call: &Call<'_>) -> Completion {
    let Ok(own) = find(call)? else {
        return Ok(Value::Undefined);
    };
    let received = js::bind_async_operation(call.argument(1), "UDPWRAP", false);
    let socket = own.clone();
    let task = reactor().tasks.spawn_local(async move {
        let mut buffer = vec![0; PACKET_SIZE];
        loop {
            let result = own.socket.recv_from(&mut buffer).await;
            let result = result.map(|(length, from)| (buffer[..length].to_vec(), from));
            let source = own.clone();
            let received = received.clone();
            let event = js::native_closure("receive", move |_| {
                if source.is_closed.get() {
                    return Ok(Value::Undefined);
                }
                let mut arguments = Vec::new();
                match &result {
                    Ok((bytes, from)) => {
                        arguments.push(buffer::create(bytes.clone()));
                        arguments.extend(describe(*from));
                    }
                    Err(error) => arguments.extend([Value::Undefined, failure(error)]),
                }
                js::call(&received, &Value::Undefined, &arguments)
            });
            reactor().emit(&event, Vec::new);
            yield_now().await;
        }
    });
    socket.tasks.borrow_mut().push(task.abort_handle());
    Ok(Value::Undefined)
}

/// `send(socket, chunks, ip, port, sent)`: sends a packet, to where the socket is connected if
/// there is no address. Returns 0, an error, or `undefined` if `sent` is called later, with an
/// error or nothing.
pub fn send(call: &Call<'_>) -> Completion {
    let own = match find(call)? {
        Ok(own) => own,
        Err(error) => return Ok(failure(&error)),
    };
    let mut bytes = Vec::new();
    for chunk in js::create_list_from_array_like(&call.argument(1))? {
        buffer::append(&mut bytes, &chunk, &Value::Undefined);
    }
    let to = if call.argument(2).is_undefined() {
        None
    } else {
        match argument_address(call, 2)? {
            Ok(to) => Some(to),
            Err(error) => return Ok(failure(&error)),
        }
    };
    if own.packets.borrow().is_empty() {
        match own.attempt(&bytes, to) {
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            result => return Ok(outcome(result)),
        }
    }
    let sent = js::bind_async_operation(call.argument(4), "UDPSENDWRAP", true);
    own.packets
        .borrow_mut()
        .push_back(Packet { bytes, to, sent });
    if !own.is_writing.replace(true) {
        let socket = own.clone();
        let task = reactor().tasks.spawn_local(async move {
            socket.write_queued().await;
            socket.is_writing.set(false);
        });
        own.tasks.borrow_mut().push(task.abort_handle());
    }
    Ok(Value::Undefined)
}

impl Own {
    fn attempt(&self, bytes: &[u8], to: Option<SocketAddr>) -> io::Result<()> {
        match to {
            Some(to) => self.socket.try_send_to(bytes, to),
            None => self.socket.try_send(bytes),
        }
        .map(|_| ())
    }

    async fn write_queued(&self) {
        while let Ok(()) = self.socket.writable().await {
            let result = match self.packets.borrow().front() {
                None => return,
                Some(packet) => self.attempt(&packet.bytes, packet.to),
            };
            if matches!(&result, Err(error) if error.kind() == ErrorKind::WouldBlock) {
                continue;
            }
            let Some(packet) = self.packets.borrow_mut().pop_front() else {
                return;
            };
            reactor().emit(&packet.sent, move || match result {
                Ok(()) => vec![],
                Err(error) => vec![failure(&error)],
            });
        }
    }
}

/// `queued(socket)`: how many bytes and packets still wait to be sent.
pub fn queued(call: &Call<'_>) -> Completion {
    let (mut size, mut count) = (0, 0);
    if let Ok(own) = find(call)? {
        let packets = own.packets.borrow();
        size = packets.iter().map(|packet| packet.bytes.len()).sum();
        count = packets.len();
    }
    Ok(js::create_array_from_list([size.into(), count.into()]).into())
}

/// `connect(socket, ip, port)`: makes it only talk to one address, or to any if there is none.
/// Returns 0 or an error.
pub fn connect(call: &Call<'_>) -> Completion {
    let own = match find(call)? {
        Ok(own) => own,
        Err(error) => return Ok(failure(&error)),
    };
    let result = if call.argument(1).is_undefined() {
        #[cfg(unix)]
        {
            rustix::net::connect_unspec(&own.socket).map_err(io::Error::from)
        }
        #[cfg(not(unix))]
        Err(ErrorKind::Unsupported.into())
    } else {
        let to = argument_address(call, 1)?;
        to.and_then(|to| SockRef::from(&own.socket).connect(&to.into()))
    };
    Ok(outcome(result))
}

/// `addresses(socket)`: its own address, family and port, and those it's connected to.
pub fn addresses(call: &Call<'_>) -> Completion {
    let Ok(own) = find(call)? else {
        return Ok(Value::Undefined);
    };
    let local = own.socket.local_addr().ok();
    let peer = own.socket.peer_addr().ok();
    let list = [local, peer]
        .into_iter()
        .flatten()
        .flat_map(describe)
        .collect::<Vec<_>>();
    Ok(js::create_array_from_list(list).into())
}

/// `set_option(socket, name, value)`: returns 0 or an error.
pub fn set_option(call: &Call<'_>) -> Completion {
    let own = match find(call)? {
        Ok(own) => own,
        Err(error) => return Ok(failure(&error)),
    };
    let name = crate::text(call, 1)?.to_string();
    let value = call.argument(2);
    let is_v4 = own.socket.local_addr().is_ok_and(|at| at.is_ipv4());
    let socket = SockRef::from(&own.socket);
    let is_on = js::to_boolean(&value);
    let result = match (name.as_str(), is_v4) {
        ("broadcast", _) => socket.set_broadcast(is_on),
        ("loopback", true) => socket.set_multicast_loop_v4(is_on),
        ("loopback", false) => socket.set_multicast_loop_v6(is_on),
        ("interface", _) => set_interface(&socket, &js::to_string(&value)?.to_string(), is_v4),
        _ => {
            let count = js::to_int32(&value)?;
            let least = i32::from(name == "ttl");
            match u32::try_from(count) {
                Ok(count) if (least..=255).contains(&count.cast_signed()) => {
                    match (&*name, is_v4) {
                        ("ttl", true) => socket.set_ttl_v4(count),
                        ("ttl", false) => socket.set_unicast_hops_v6(count),
                        (_, true) => socket.set_multicast_ttl_v4(count),
                        (_, false) => socket.set_multicast_hops_v6(count),
                    }
                }
                _ => Err(ErrorKind::InvalidInput.into()),
            }
        }
    };
    Ok(outcome(result))
}

fn set_interface(socket: &Socket, text: &str, is_v4: bool) -> io::Result<()> {
    match address(text, 0)? {
        SocketAddr::V4(at) if is_v4 => socket.set_multicast_if_v4(at.ip()),
        SocketAddr::V6(at) if !is_v4 => socket.set_multicast_if_v6(at.scope_id()),
        _ => Err(ErrorKind::InvalidInput.into()),
    }
}

/// `buffer_size(socket, size, isReceiving)`: sets the size of what the system keeps for the
/// socket, unless it's 0. Returns the size, or an error.
pub fn buffer_size(call: &Call<'_>) -> Completion {
    let own = match find(call)? {
        Ok(own) => own,
        Err(error) => return Ok(failure(&error)),
    };
    let size = crate::size(call, 1, 0)?;
    let socket = SockRef::from(&own.socket);
    let result = match (js::to_boolean(&call.argument(2)), size) {
        (true, 0) => socket.recv_buffer_size(),
        (false, 0) => socket.send_buffer_size(),
        (true, size) => socket.set_recv_buffer_size(size).map(|()| size),
        (false, size) => socket.set_send_buffer_size(size).map(|()| size),
    };
    Ok(result.map_or_else(|error| failure(&error), Value::from))
}

/// `membership(socket, isJoining, group, interface, source)`: joins or leaves a multicast group,
/// for the packets of one source if that's given. Returns 0 or an error.
pub fn membership(call: &Call<'_>) -> Completion {
    let own = match find(call)? {
        Ok(own) => own,
        Err(error) => return Ok(failure(&error)),
    };
    let is_joining = js::to_boolean(&call.argument(1));
    let group = crate::text(call, 2)?.to_string();
    let through = crate::text(call, 3)?.to_string();
    let source = match call.argument(4) {
        Value::Undefined => None,
        source => Some(js::to_string(&source)?.to_string()),
    };
    let socket = SockRef::from(&own.socket);
    Ok(outcome(change_membership(
        &socket,
        is_joining,
        &group,
        &through,
        source.as_deref(),
    )))
}

fn change_membership(
    socket: &Socket,
    is_joining: bool,
    group: &str,
    through: &str,
    source: Option<&str>,
) -> io::Result<()> {
    let is_v4 = socket.domain().is_ok_and(|domain| domain == Domain::IPV4);
    match address(group, 0)? {
        SocketAddr::V4(group) if is_v4 => {
            let through = match through {
                "" => Ipv4Addr::UNSPECIFIED,
                text => text.parse().map_err(|_| ErrorKind::InvalidInput)?,
            };
            let source: Option<Ipv4Addr> = source
                .map(str::parse)
                .transpose()
                .map_err(|_| ErrorKind::InvalidInput)?;
            match (source, is_joining) {
                (None, true) => socket.join_multicast_v4(group.ip(), &through),
                (None, false) => socket.leave_multicast_v4(group.ip(), &through),
                #[cfg(not(target_os = "openbsd"))]
                (Some(source), true) => socket.join_ssm_v4(&source, group.ip(), &through),
                #[cfg(not(target_os = "openbsd"))]
                (Some(source), false) => socket.leave_ssm_v4(&source, group.ip(), &through),
            }
        }
        SocketAddr::V6(group) if !is_v4 && source.is_none() => {
            let through = match through {
                "" => SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, 0, 0, 0),
                text => match address(text, 0)? {
                    SocketAddr::V6(at) => at,
                    SocketAddr::V4(_) => return Err(ErrorKind::InvalidInput.into()),
                },
            };
            if is_joining {
                socket.join_multicast_v6(group.ip(), through.scope_id())
            } else {
                socket.leave_multicast_v6(group.ip(), through.scope_id())
            }
        }
        _ => Err(ErrorKind::InvalidInput.into()),
    }
}

/// `reference(socket, isReferenced)`: whether it keeps the program running.
pub fn reference(call: &Call<'_>) -> Completion {
    if let Ok(own) = find(call)? {
        let wanted = js::to_boolean(&call.argument(1));
        let pending = &reactor().pending;
        match (own.is_referenced.replace(wanted), wanted) {
            (false, true) => pending.update(|count| count + 1),
            (true, false) => pending.update(|count| count - 1),
            _ => {}
        }
    }
    Ok(Value::Undefined)
}

/// `close(socket)`. Packets that still wait are given up.
pub fn close(call: &Call<'_>) -> Completion {
    let id = js::to_uint32(&call.argument(0))?;
    let Some(own) = SOCKETS.with_borrow_mut(|sockets| sockets.remove(&id)) else {
        return Ok(Value::Undefined);
    };
    own.is_closed.set(true);
    for task in own.tasks.take() {
        task.abort();
    }
    let reactor = reactor();
    if own.is_referenced.get() {
        reactor.pending.update(|count| count - 1);
    }
    for packet in own.packets.take() {
        reactor.emit(&packet.sent, || {
            vec![js::create_array_from_list(["ECANCELED".into(), (-125).into()]).into()]
        });
    }
    Ok(Value::Undefined)
}

#[cfg(not(unix))]
mod passing {
    use super::{Call, Completion, ErrorKind, failure};

    /// Returns an error: sockets can't go to other processes here.
    pub fn hold(_: &Call<'_>) -> Completion {
        Ok(failure(&ErrorKind::Unsupported.into()))
    }
    pub use hold as bind_held;
    pub use hold as hold_bound;
}

#[cfg(unix)]
mod passing {
    use std::os::fd::AsFd;

    use super::{
        Call, Completion, ErrorKind, UdpSocket, argument_address, failure, find, insert, io, js,
        open, reactor,
    };
    use crate::held;

    /// `hold(socket)`: a descriptor of the socket, for another process, or `undefined`.
    pub fn hold(call: &Call<'_>) -> Completion {
        let own = find(call)?.ok();
        let copy = own.and_then(|own| own.socket.as_fd().try_clone_to_owned().ok());
        Ok(copy.map(held::hold).unwrap_or_default())
    }

    /// `hold_bound(ip, port, reusesAddress, isOnlyV6)`: a socket for another process, or an error.
    pub fn hold_bound(call: &Call<'_>) -> Completion {
        let at = argument_address(call, 0)?;
        let [reuses_address, is_only_v6] =
            [2, 3].map(|index| js::to_boolean(&call.argument(index)));
        let bound = at.and_then(|at| open(at, reuses_address, false, is_only_v6));
        Ok(bound.map_or_else(|error| failure(&error), |own| held::hold(own.into())))
    }

    /// `bind_held(held)`: like [`super::bind`], with a socket that has an address.
    pub fn bind_held(call: &Call<'_>) -> Completion {
        let own = held::take(&call.argument(0))?;
        let _guard = reactor().runtime.enter();
        let bound = own
            .ok_or_else(|| io::Error::from(ErrorKind::InvalidInput))
            .and_then(|own| {
                let socket = std::net::UdpSocket::from(own);
                socket.set_nonblocking(true)?;
                UdpSocket::from_std(socket)
            });
        Ok(insert(bound))
    }
}
