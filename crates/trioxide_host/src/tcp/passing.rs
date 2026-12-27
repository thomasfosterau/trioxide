//! Sockets that go to another process, or come from one, along a Unix socket.

use std::{
    io::{self, IoSlice, IoSliceMut},
    mem::MaybeUninit,
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    path::PathBuf,
};

use std::sync::Arc;

use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags, recvmsg, sendmsg,
};
use socket2::{Domain, SockRef};
use tokio::{
    io::Interest,
    net::{TcpListener, UnixListener, UnixStream},
};
#[cfg(feature = "ipc")]
use trioxide_ecma::Completion;
use trioxide_ecma::Value;

use super::{Connection, Kind, Listener, Place, bind, sockets};
use crate::{failure::failure, held, reactor::reactor};

/// How many descriptors may come with one message. Node sends one.
const MOST_AT_ONCE: usize = 8;

impl Connection {
    pub(super) fn try_send(&self, bytes: &[u8], sent: BorrowedFd<'_>) -> io::Result<usize> {
        let Self::Unix(socket) = self else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        socket.try_io(Interest::WRITABLE, || {
            let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
            let mut control = SendAncillaryBuffer::new(&mut space);
            let all = [sent];
            control.push(SendAncillaryMessage::ScmRights(&all));
            #[cfg(any(target_os = "linux", target_os = "android"))]
            let flags = SendFlags::NOSIGNAL;
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            let flags = SendFlags::empty();
            Ok(sendmsg(
                socket,
                &[IoSlice::new(bytes)],
                &mut control,
                flags,
            )?)
        })
    }

    /// Reads, and takes the descriptors that come with what it reads.
    pub(super) fn try_receive(
        &self,
        buffer: &mut [u8],
        received: &mut Vec<OwnedFd>,
    ) -> io::Result<usize> {
        match self {
            Self::Unix(socket) => {
                socket.try_io(Interest::READABLE, || receive(socket, buffer, received))
            }
            _ => self.try_read(buffer),
        }
    }
}

fn receive(
    socket: &UnixStream,
    buffer: &mut [u8],
    received: &mut Vec<OwnedFd>,
) -> io::Result<usize> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(MOST_AT_ONCE))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let flags = RecvFlags::CMSG_CLOEXEC;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let flags = RecvFlags::empty();
    let read = recvmsg(socket, &mut [IoSliceMut::new(buffer)], &mut control, flags)?;
    for message in control.drain() {
        if let RecvAncillaryMessage::ScmRights(own) = message {
            received.extend(own);
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    for own in received {
        rustix::io::fcntl_setfd(own, rustix::io::FdFlags::CLOEXEC)?;
    }
    Ok(read.bytes)
}

/// From then on what [`super::start_reading`] calls also gets the numbers that [`held`] has for the
/// descriptors that came.
#[cfg(feature = "ipc")]
pub(crate) fn expect_descriptors(stream: u32) {
    if let Some(stream) = sockets().stream(stream) {
        stream.takes_descriptors.set(true);
    }
}

/// Like [`super::send`], but another descriptor of something that [`held`] has goes along.
#[cfg(feature = "ipc")]
pub(crate) fn send_with(
    stream: u32,
    bytes: Vec<u8>,
    id: &Value,
    written: impl FnOnce() -> Value,
) -> Completion<bool> {
    let sent = held::copy(id)?;
    Ok(super::submit(stream, bytes, sent, false, written))
}

/// A descriptor of a stream or a listener, for another process, or `undefined`.
pub(crate) fn hold(handle: u32) -> Value {
    let sockets = sockets();
    let handles = sockets.handles.borrow();
    let copy = handles.get(&handle).and_then(|own| match &own.kind {
        Kind::Listener { listener, .. } => match &**listener {
            Listener::Tcp(own) => own.as_fd().try_clone_to_owned().ok(),
            Listener::Unix(own) => own.as_fd().try_clone_to_owned().ok(),
            Listener::Shared(_) => None,
        },
        Kind::Stream(stream) => match &stream.socket {
            Connection::Tcp(own) => own.as_fd().try_clone_to_owned().ok(),
            Connection::Unix(own) => own.as_fd().try_clone_to_owned().ok(),
            Connection::Descriptor(_) => None,
        },
    });
    copy.map(held::hold).unwrap_or_default()
}

/// A socket with an address that nothing listens on yet, or an error.
pub(crate) fn hold_bound(ip: &str, port: u16, is_only_v6: bool) -> Result<Value, Value> {
    let _guard = reactor().runtime.enter();
    let bound = super::parsed(ip, port)
        .and_then(|at| bind(at, is_only_v6, false)?.as_fd().try_clone_to_owned());
    bound.map(held::hold).map_err(|error| failure(&error))
}

/// Like [`hold_bound`], but a Unix socket.
pub(crate) fn hold_path(path: &str, mode: u32) -> Result<Value, Value> {
    let bound = Listener::bind_path(&PathBuf::from(path), mode);
    let bound = bound.map(|own| held::hold(own.into()));
    bound.map_err(|error| failure(&error))
}

fn taken(held: &Value) -> io::Result<OwnedFd> {
    let own = held::take(held).ok().flatten();
    own.ok_or_else(|| rustix::io::Errno::BADF.into())
}

/// The stream of a connection that something held, or an error.
pub(crate) fn open_held(held: &Value) -> Result<u32, Value> {
    let _guard = reactor().runtime.enter();
    let opened = taken(held).and_then(Connection::of_owned);
    let opened = opened.map(|connection| sockets().insert_stream(connection, None));
    opened.map_err(|error| failure(&error))
}

/// Like [`super::listen`], on a socket that something held.
pub(crate) fn listen_held(held: &Value, backlog: u32, connected: Value) -> Result<u32, Value> {
    let _guard = reactor().runtime.enter();
    let listening = taken(held).and_then(|own| {
        let socket = SockRef::from(&own);
        socket.listen(i32::try_from(backlog).unwrap_or(i32::MAX))?;
        socket.set_nonblocking(true)?;
        let place = socket.local_addr()?.as_socket().map(Place::Address);
        let listener = if socket.domain()? == Domain::UNIX {
            Listener::Unix(UnixListener::from_std(own.into())?)
        } else {
            Listener::Tcp(TcpListener::from_std(own.into())?)
        };
        Ok((listener, place.unwrap_or(Place::Elsewhere)))
    });
    match listening {
        Ok((listener, place)) => Ok(super::serve(listener, Arc::new(place), connected)),
        Err(error) => Err(failure(&error)),
    }
}
