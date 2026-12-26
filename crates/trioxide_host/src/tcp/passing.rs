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
use trioxide_ecma::{self as js, Call, Completion, Value};

use super::{Connection, Kind, Listener, Place, bind, number, sockets, submit};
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

/// `take_descriptors(stream)`: from then on what `read_start` calls also gets the numbers that
/// `native:held` has for the descriptors that came.
pub fn take_descriptors(call: &Call<'_>) -> Completion {
    if let Some(stream) = sockets().stream(&call.argument(0)) {
        stream.takes_descriptors.set(true);
    }
    Ok(Value::Undefined)
}

/// `write_with(stream, chunks, held, written)`, like [`super::write`], but another descriptor of
/// `held` goes along.
pub fn write_with(call: &Call<'_>) -> Completion {
    let sent = held::copy(&call.argument(2))?;
    let bytes = super::chunks(&call.argument(1))?;
    Ok(submit(&call.argument(0), bytes, sent, false, call.argument(3)).into())
}

/// `hold(handle)`: a descriptor of the stream or the listener, for another process, or
/// `undefined`.
pub fn hold(call: &Call<'_>) -> Completion {
    let sockets = sockets();
    let handles = sockets.handles.borrow();
    let own = handles.get(&number(&call.argument(0)));
    let copy = own.and_then(|own| match &own.kind {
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
    Ok(copy.map(held::hold).unwrap_or_default())
}

/// `hold_bound(ip, port, isOnlyV6)`: a socket with an address that nothing listens on yet, or an
/// error.
pub fn hold_bound(call: &Call<'_>) -> Completion {
    let at = super::socket_address(call)?;
    let is_only_v6 = js::to_boolean(&call.argument(2));
    let _guard = reactor().runtime.enter();
    let bound = at
        .ok_or_else(|| io::ErrorKind::InvalidInput.into())
        .and_then(|at| bind(at, is_only_v6, false)?.as_fd().try_clone_to_owned());
    Ok(bound.map_or_else(|error| failure(&error), held::hold))
}

/// `hold_path(path, mode)`: like [`hold_bound`], but a Unix socket.
pub fn hold_path(call: &Call<'_>) -> Completion {
    let path = PathBuf::from(crate::text(call, 0)?.to_string());
    let mode = js::to_uint32(&call.argument(1))?;
    let bound = Listener::bind_path(&path, mode);
    Ok(bound.map_or_else(|error| failure(&error), |own| held::hold(own.into())))
}

/// `open_held(held)`: the stream of a connection, or an error.
pub fn open_held(call: &Call<'_>) -> Completion {
    let own = held::take(&call.argument(0))?;
    let _guard = reactor().runtime.enter();
    let opened = own
        .ok_or_else(bad_descriptor)
        .and_then(Connection::of_owned);
    Ok(match opened {
        Ok(connection) => sockets().insert_stream(connection, None).into(),
        Err(error) => failure(&error),
    })
}

/// `listen_held(held, backlog, connected)`, like [`super::listen`].
pub fn listen_held(call: &Call<'_>) -> Completion {
    let own = held::take(&call.argument(0))?;
    let backlog = crate::size(call, 1, 511)?;
    let _guard = reactor().runtime.enter();
    let listening = own.ok_or_else(bad_descriptor).and_then(|own| {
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
    Ok(match listening {
        Ok((listener, place)) => super::serve(listener, Arc::new(place), call.argument(2)),
        Err(error) => failure(&error),
    })
}

fn bad_descriptor() -> io::Error {
    rustix::io::Errno::BADF.into()
}
