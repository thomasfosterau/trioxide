//! UDP sockets on Tokio, for `node:dgram`. Their errors are lists of a code and its number.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    io::{self, ErrorKind},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6},
    rc::Rc,
};

use socket2::{Domain, SockRef, Socket, Type};
use tokio::{
    net::UdpSocket,
    task::{AbortHandle, yield_now},
};
use trioxide_ecma::{self as js, Value};

pub(crate) use passing::{bind_held, hold, hold_bound};

use crate::{buffer, failure::failure, reactor::reactor};

/// The largest packet.
const PACKET_SIZE: usize = 1 << 16;

/// A socket of the system's.
pub(crate) struct Handle {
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

/// Something, or an error.
pub(crate) type Outcome<T> = Result<T, Value>;

fn outcome<T>(result: io::Result<T>) -> Outcome<T> {
    result.map_err(|error| failure(&error))
}

/// The error for a socket that isn't open.
pub(crate) fn not_open() -> Value {
    failure(&io::Error::from_raw_os_error(9))
}

/// The error for a descriptor of something else.
pub(crate) fn not_valid() -> Value {
    failure(&ErrorKind::InvalidInput.into())
}

/// Where a packet goes, or a socket is. There may be no such port.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Place<'t> {
    pub(crate) ip: &'t str,
    pub(crate) port: Option<u16>,
}

impl Place<'_> {
    fn address(self) -> io::Result<SocketAddr> {
        address(self.ip, self.port.ok_or(ErrorKind::InvalidInput)?)
    }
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

/// How to bind a socket.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sharing {
    pub(crate) reuses_address: bool,
    pub(crate) reuses_port: bool,
    pub(crate) is_only_v6: bool,
}

/// A new socket at an address.
pub(crate) fn bind(at: Place<'_>, sharing: Sharing) -> Outcome<Rc<Handle>> {
    let _guard = reactor().runtime.enter();
    let bound = at.address().and_then(|at| open(at, sharing));
    opened(bound.and_then(|socket| UdpSocket::from_std(socket.into())))
}

fn open(at: SocketAddr, sharing: Sharing) -> io::Result<Socket> {
    let socket = Socket::new(Domain::for_address(at), Type::DGRAM, None)?;
    socket.set_nonblocking(true)?;
    if at.is_ipv6() {
        socket.set_only_v6(sharing.is_only_v6)?;
    }
    if sharing.reuses_address {
        socket.set_reuse_address(true)?;
    }
    if sharing.reuses_port {
        #[cfg(target_os = "linux")]
        socket.set_reuse_port(true)?;
        #[cfg(not(target_os = "linux"))]
        return Err(ErrorKind::Unsupported.into());
    }
    socket.bind(&at.into())?;
    Ok(socket)
}

fn opened(bound: io::Result<UdpSocket>) -> Outcome<Rc<Handle>> {
    let own = Handle {
        socket: outcome(bound)?,
        is_referenced: Cell::new(true),
        packets: RefCell::default(),
        tasks: RefCell::default(),
        is_writing: Cell::new(false),
        is_closed: Cell::new(false),
    };
    reactor().pending.update(|count| count + 1);
    Ok(Rc::new(own))
}

/// The address, family and port of an end.
pub(crate) type Name = [Value; 3];

fn describe(at: SocketAddr) -> Name {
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

/// Calls `received` with each packet and the address, family and port that it came from, or with
/// `undefined` and an error.
pub(crate) fn receive(own: &Rc<Handle>, received: Value) {
    let received = js::bind_async_operation(received, "UDPWRAP", false);
    let (socket, own) = (own.clone(), own.clone());
    let task = reactor().tasks.spawn_local(async move {
        let mut buffer = vec![0; PACKET_SIZE];
        loop {
            let result = own.socket.recv_from(&mut buffer).await;
            let result = result.map(|(length, from)| (buffer[..length].to_vec(), from));
            let source = own.clone();
            let received = received.clone();
            reactor().queue(move || {
                if source.is_closed.get() {
                    return Ok(Value::Undefined);
                }
                match result {
                    Ok((bytes, from)) => {
                        let [address, family, port] = describe(from);
                        let arguments = [buffer::create(bytes), address, family, port];
                        js::call(&received, &Value::Undefined, &arguments)
                    }
                    Err(error) => {
                        let arguments = [Value::Undefined, failure(&error)];
                        js::call(&received, &Value::Undefined, &arguments)
                    }
                }
            });
            yield_now().await;
        }
    });
    socket.tasks.borrow_mut().push(task.abort_handle());
}

/// Sends a packet, to where the socket is connected if there is no address. If it can't do so now,
/// it gives nothing and calls `sent` later, with an error or nothing.
pub(crate) fn send(
    own: &Rc<Handle>,
    bytes: Vec<u8>,
    to: Option<Place<'_>>,
    sent: Value,
) -> Option<Outcome<()>> {
    let to = match to.map(Place::address).transpose() {
        Ok(to) => to,
        Err(error) => return Some(Err(failure(&error))),
    };
    if own.packets.borrow().is_empty() {
        match own.attempt(&bytes, to) {
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            result => return Some(outcome(result)),
        }
    }
    let sent = js::bind_async_operation(sent, "UDPSENDWRAP", true);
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
    None
}

impl Handle {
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

/// An option of a socket.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Setting<'t> {
    Broadcast(bool),
    Loopback(bool),
    Interface(&'t str),
    Ttl(i32),
    MulticastTtl(i32),
}

impl Handle {
    /// How many bytes and packets still wait to be sent.
    pub(crate) fn queued(&self) -> [usize; 2] {
        let packets = self.packets.borrow();
        let size = packets.iter().map(|packet| packet.bytes.len()).sum();
        [size, packets.len()]
    }

    /// Makes it only talk to one address, or to any if there is none.
    pub(crate) fn connect(&self, to: Option<Place<'_>>) -> Outcome<()> {
        outcome(if let Some(to) = to {
            let connect = |to: SocketAddr| SockRef::from(&self.socket).connect(&to.into());
            to.address().and_then(connect)
        } else {
            #[cfg(unix)]
            {
                rustix::net::connect_unspec(&self.socket).map_err(io::Error::from)
            }
            #[cfg(not(unix))]
            Err(ErrorKind::Unsupported.into())
        })
    }

    pub(crate) fn local(&self) -> Option<Name> {
        self.socket.local_addr().ok().map(describe)
    }

    /// The end that it's connected to.
    pub(crate) fn peer(&self) -> Option<Name> {
        self.socket.peer_addr().ok().map(describe)
    }

    pub(crate) fn set(&self, setting: Setting<'_>) -> Outcome<()> {
        let is_v4 = self.socket.local_addr().is_ok_and(|at| at.is_ipv4());
        let socket = SockRef::from(&self.socket);
        let count = |count: i32, least: u32| {
            let count = u32::try_from(count).ok();
            let count = count.filter(|count| (least..=255).contains(count));
            count.ok_or_else(|| io::Error::from(ErrorKind::InvalidInput))
        };
        outcome(match setting {
            Setting::Broadcast(is_on) => socket.set_broadcast(is_on),
            Setting::Loopback(is_on) if is_v4 => socket.set_multicast_loop_v4(is_on),
            Setting::Loopback(is_on) => socket.set_multicast_loop_v6(is_on),
            Setting::Interface(name) => set_interface(&socket, name, is_v4),
            Setting::Ttl(ttl) => count(ttl, 1).and_then(|ttl| {
                if is_v4 {
                    socket.set_ttl_v4(ttl)
                } else {
                    socket.set_unicast_hops_v6(ttl)
                }
            }),
            Setting::MulticastTtl(ttl) => count(ttl, 0).and_then(|ttl| {
                if is_v4 {
                    socket.set_multicast_ttl_v4(ttl)
                } else {
                    socket.set_multicast_hops_v6(ttl)
                }
            }),
        })
    }

    /// Sets the size of what the system keeps for the socket, unless it's 0. Returns the size.
    pub(crate) fn buffer_size(&self, size: usize, is_receiving: bool) -> Outcome<usize> {
        let socket = SockRef::from(&self.socket);
        outcome(match (is_receiving, size) {
            (true, 0) => socket.recv_buffer_size(),
            (false, 0) => socket.send_buffer_size(),
            (true, size) => socket.set_recv_buffer_size(size).map(|()| size),
            (false, size) => socket.set_send_buffer_size(size).map(|()| size),
        })
    }

    /// Joins or leaves a multicast group through an interface, for the packets of one source if
    /// that's given.
    pub(crate) fn change_membership(
        &self,
        is_joining: bool,
        group: &str,
        through: &str,
        source: Option<&str>,
    ) -> Outcome<()> {
        let socket = SockRef::from(&self.socket);
        outcome(change_membership(
            &socket, is_joining, group, through, source,
        ))
    }

    /// Says whether it keeps the program running.
    pub(crate) fn refer(&self, wanted: bool) {
        let pending = &reactor().pending;
        match (self.is_referenced.replace(wanted), wanted) {
            (false, true) => pending.update(|count| count + 1),
            (true, false) => pending.update(|count| count - 1),
            _ => {}
        }
    }

    /// Packets that still wait are given up.
    pub(crate) fn close(&self) {
        if self.is_closed.replace(true) {
            return;
        }
        for task in self.tasks.take() {
            task.abort();
        }
        let reactor = reactor();
        if self.is_referenced.get() {
            reactor.pending.update(|count| count - 1);
        }
        for packet in self.packets.take() {
            reactor.emit(&packet.sent, || {
                vec![js::create_array_from_list(["ECANCELED".into(), (-125).into()]).into()]
            });
        }
    }
}

fn set_interface(socket: &Socket, text: &str, is_v4: bool) -> io::Result<()> {
    match address(text, 0)? {
        SocketAddr::V4(at) if is_v4 => socket.set_multicast_if_v4(at.ip()),
        SocketAddr::V6(at) if !is_v4 => socket.set_multicast_if_v6(at.scope_id()),
        _ => Err(ErrorKind::InvalidInput.into()),
    }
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

#[cfg(not(unix))]
mod passing {
    use std::rc::Rc;

    use super::{ErrorKind, Handle, Outcome, Place, Sharing, Value, failure, js};

    /// Returns an error: sockets can't go to other processes here.
    pub(crate) fn hold(_: &Handle) -> Option<Value> {
        None
    }

    pub(crate) fn hold_bound(_: Place<'_>, _: Sharing) -> Outcome<Value> {
        Err(failure(&ErrorKind::Unsupported.into()))
    }

    pub(crate) fn bind_held(_: &Value) -> js::Completion<Outcome<Rc<Handle>>> {
        Ok(Err(failure(&ErrorKind::Unsupported.into())))
    }
}

#[cfg(unix)]
mod passing {
    use std::{os::fd::AsFd, rc::Rc};

    use super::{
        ErrorKind, Handle, Outcome, Place, Sharing, UdpSocket, Value, io, js, open, opened,
        outcome, reactor,
    };
    use crate::held;

    /// A descriptor of the socket, for another process.
    pub(crate) fn hold(own: &Handle) -> Option<Value> {
        let copy = own.socket.as_fd().try_clone_to_owned().ok();
        copy.map(held::hold)
    }

    /// A socket for another process.
    pub(crate) fn hold_bound(at: Place<'_>, sharing: Sharing) -> Outcome<Value> {
        let bound = at.address().and_then(|at| open(at, sharing));
        Ok(held::hold(outcome(bound)?.into()))
    }

    /// Like [`super::bind`], with a socket that has an address, which [`held`] has.
    pub(crate) fn bind_held(id: &Value) -> js::Completion<Outcome<Rc<Handle>>> {
        let own = held::take(id)?;
        let _guard = reactor().runtime.enter();
        let bound = own.ok_or_else(|| io::Error::from(ErrorKind::InvalidInput));
        Ok(opened(bound.and_then(|own| {
            let socket = std::net::UdpSocket::from(own);
            socket.set_nonblocking(true)?;
            UdpSocket::from_std(socket)
        })))
    }
}
