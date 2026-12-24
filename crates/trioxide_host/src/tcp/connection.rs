//! The two kinds of connections that `node:net` has: over TCP, and over a Unix socket, which has a
//! path for an address.

use std::{
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
};

use socket2::SockRef;
use tokio::net::{TcpListener, TcpStream};
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream};

pub(super) enum Connection {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(UnixStream),
}

pub(super) enum Listener {
    Tcp(TcpListener),
    #[cfg(unix)]
    Unix(UnixListener),
}

/// Calls a method that both kinds have.
macro_rules! either {
    ($own:expr, $socket:ident => $action:expr) => {
        match $own {
            Self::Tcp($socket) => $action,
            #[cfg(unix)]
            Self::Unix($socket) => $action,
        }
    };
}

impl Connection {
    /// Connects to a Unix socket.
    #[cfg(unix)]
    pub(super) async fn open(path: &Path) -> io::Result<Self> {
        UnixStream::connect(path).await.map(Self::Unix)
    }

    /// Connects to a Unix socket, which nothing here can on this system.
    #[cfg(not(unix))]
    #[expect(clippy::unused_async, reason = "as the other")]
    pub(super) async fn open(_: &Path) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(super) fn tcp(&self) -> Option<&TcpStream> {
        match self {
            Self::Tcp(socket) => Some(socket),
            #[cfg(unix)]
            Self::Unix(_) => None,
        }
    }

    pub(super) fn options(&self) -> SockRef<'_> {
        either!(self, socket => SockRef::from(socket))
    }

    pub(super) async fn readable(&self) -> io::Result<()> {
        either!(self, socket => socket.readable().await)
    }

    pub(super) async fn writable(&self) -> io::Result<()> {
        either!(self, socket => socket.writable().await)
    }

    pub(super) fn try_read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        either!(self, socket => socket.try_read(buffer))
    }

    pub(super) fn try_write(&self, bytes: &[u8]) -> io::Result<usize> {
        either!(self, socket => socket.try_write(bytes))
    }
}

impl Listener {
    pub(super) async fn accept(&self) -> io::Result<Connection> {
        Ok(match self {
            Self::Tcp(listener) => Connection::Tcp(listener.accept().await?.0),
            #[cfg(unix)]
            Self::Unix(listener) => Connection::Unix(listener.accept().await?.0),
        })
    }

    /// Makes a Unix socket at a path. One that starts with a null byte is a name that has no file,
    /// on Linux. `mode` has the permissions that the file gets, or 0.
    #[cfg(unix)]
    pub(super) fn bind(path: &Path, backlog: u32, mode: u32) -> io::Result<Self> {
        use std::os::unix::fs::PermissionsExt;

        use socket2::{Domain, SockAddr, Socket, Type};

        let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
        socket.set_nonblocking(true)?;
        socket.bind(&SockAddr::unix(path)?)?;
        let listening = socket
            .listen(i32::try_from(backlog).unwrap_or(i32::MAX))
            .and_then(|()| match mode {
                0 => Ok(()),
                mode => std::fs::set_permissions(path, PermissionsExt::from_mode(mode)),
            });
        if let Err(error) = listening {
            let _ = std::fs::remove_file(path);
            return Err(error);
        }
        UnixListener::from_std(socket.into()).map(Self::Unix)
    }

    /// Makes a Unix socket, which nothing here can on this system.
    #[cfg(not(unix))]
    pub(super) fn bind(_: &Path, _: u32, _: u32) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// What a listener is bound to.
pub(super) enum Place {
    Address(SocketAddr),
    /// The file of a Unix socket, which goes with the listener.
    Path(PathBuf),
}

impl Drop for Place {
    fn drop(&mut self) {
        if let Self::Path(path) = self {
            let _ = std::fs::remove_file(path);
        }
    }
}
