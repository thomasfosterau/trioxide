//! The kinds of connections that `node:net` has: over TCP, over a Unix socket, which has a path for
//! an address, and what the program was started with.

use std::{
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
};

use socket2::SockRef;
#[cfg(unix)]
use socket2::{Domain, Type};
use tokio::net::{TcpListener, TcpStream};
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream};

#[cfg(unix)]
use super::descriptor::Descriptor;
#[cfg(not(unix))]
use super::descriptor::Reading;
use super::shared::{Load, Share};

pub(super) enum Connection {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(UnixStream),
    #[cfg(unix)]
    Descriptor(Descriptor),
    /// The standard input, where nothing tells when it is ready.
    #[cfg(not(unix))]
    Input(Reading),
}

pub(super) enum Listener {
    Tcp(TcpListener),
    #[cfg(unix)]
    Unix(UnixListener),
    /// Of several copies of the program.
    Shared(Share),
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

    /// What a descriptor stands for, which the connection owns from then on, but for the ones that
    /// every program starts with.
    #[cfg(unix)]
    pub(super) fn of_descriptor(descriptor: i32) -> io::Result<Self> {
        use std::os::fd::{BorrowedFd, FromRawFd, OwnedFd};

        // SAFETY: a descriptor that isn't open makes the calls fail that use it.
        let borrowed = unsafe { BorrowedFd::borrow_raw(descriptor) };
        let own = if descriptor <= 2 {
            borrowed.try_clone_to_owned()?
        } else {
            rustix::io::fcntl_getfd(borrowed)?;
            // SAFETY: it's open, and the program gave it away.
            unsafe { OwnedFd::from_raw_fd(descriptor) }
        };
        Self::of_owned(own)
    }

    #[cfg(unix)]
    pub(super) fn of_owned(own: std::os::fd::OwnedFd) -> io::Result<Self> {
        let socket = SockRef::from(&own);
        let is_stream = socket.r#type().is_ok_and(|own| own == Type::STREAM);
        let domain = socket.domain().ok().filter(|_| is_stream);
        match domain {
            Some(Domain::UNIX) => {
                socket.set_nonblocking(true)?;
                UnixStream::from_std(own.into()).map(Self::Unix)
            }
            Some(Domain::IPV4 | Domain::IPV6) => {
                socket.set_nonblocking(true)?;
                TcpStream::from_std(own.into()).map(Self::Tcp)
            }
            _ => Descriptor::new(own).map(Self::Descriptor),
        }
    }

    /// What a descriptor stands for, which is only known for the standard input here.
    #[cfg(not(unix))]
    pub(super) fn of_descriptor(descriptor: i32) -> io::Result<Self> {
        match descriptor {
            0 => Ok(Self::Input(Reading::new(io::stdin()))),
            _ => Err(io::ErrorKind::Unsupported.into()),
        }
    }

    pub(super) fn tcp(&self) -> Option<&TcpStream> {
        match self {
            Self::Tcp(socket) => Some(socket),
            _ => None,
        }
    }

    /// The options of a socket. Other connections have none.
    pub(super) fn options(&self) -> Option<SockRef<'_>> {
        match self {
            Self::Tcp(socket) => Some(SockRef::from(socket)),
            #[cfg(unix)]
            Self::Unix(socket) => Some(SockRef::from(socket)),
            _ => None,
        }
    }

    /// The number of its descriptor, or -1 where the system has none.
    pub(super) fn descriptor(&self) -> i32 {
        #[cfg(unix)]
        {
            use std::os::fd::{AsFd, AsRawFd};

            match self {
                Self::Tcp(socket) => socket.as_raw_fd(),
                Self::Unix(socket) => socket.as_raw_fd(),
                Self::Descriptor(own) => own.as_fd().as_raw_fd(),
            }
        }
        #[cfg(not(unix))]
        -1
    }

    /// Whether something arrived that wasn't read yet, even if it's the end.
    pub(super) fn has_pending(&self) -> bool {
        let Some(socket) = self.options() else {
            return match self {
                #[cfg(unix)]
                Self::Descriptor(own) => own.is_ready(),
                #[cfg(not(unix))]
                Self::Input(own) => own.is_ready(),
                _ => false,
            };
        };
        let mut byte = [std::mem::MaybeUninit::uninit()];
        match socket.peek(&mut byte) {
            Ok(_) => true,
            Err(error) => !super::is_retried(&error),
        }
    }

    pub(super) async fn readable(&self) -> io::Result<()> {
        match self {
            Self::Tcp(socket) => socket.readable().await,
            #[cfg(unix)]
            Self::Unix(socket) => socket.readable().await,
            #[cfg(unix)]
            Self::Descriptor(own) => own.readable().await,
            #[cfg(not(unix))]
            Self::Input(own) => {
                own.readable().await;
                Ok(())
            }
        }
    }

    pub(super) async fn writable(&self) -> io::Result<()> {
        match self {
            Self::Tcp(socket) => socket.writable().await,
            #[cfg(unix)]
            Self::Unix(socket) => socket.writable().await,
            #[cfg(unix)]
            Self::Descriptor(own) => own.writable().await,
            #[cfg(not(unix))]
            Self::Input(_) => Ok(()),
        }
    }

    pub(super) fn try_read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(socket) => socket.try_read(buffer),
            #[cfg(unix)]
            Self::Unix(socket) => socket.try_read(buffer),
            #[cfg(unix)]
            Self::Descriptor(own) => own.try_read(buffer),
            #[cfg(not(unix))]
            Self::Input(own) => own.try_read(buffer),
        }
    }

    pub(super) fn try_write(&self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(socket) => socket.try_write(bytes),
            #[cfg(unix)]
            Self::Unix(socket) => socket.try_write(bytes),
            #[cfg(unix)]
            Self::Descriptor(own) => own.try_write(bytes),
            #[cfg(not(unix))]
            Self::Input(_) => Err(io::ErrorKind::Unsupported.into()),
        }
    }
}

impl Listener {
    /// The next connection, and what to keep for as long as it is open.
    pub(super) async fn accept(&self) -> io::Result<(Connection, Option<Load>)> {
        let connection = match self {
            Self::Tcp(listener) => Connection::Tcp(listener.accept().await?.0),
            #[cfg(unix)]
            Self::Unix(listener) => Connection::Unix(listener.accept().await?.0),
            Self::Shared(share) => return share.accept().await,
        };
        Ok((connection, None))
    }

    /// Makes a Unix socket at a path. One that starts with a null byte is a name that has no file,
    /// on Linux. `mode` has the permissions that the file gets, or 0.
    #[cfg(unix)]
    pub(super) fn bind(path: &Path, backlog: u32, mode: u32) -> io::Result<Self> {
        let socket = Self::bind_path(path, mode)?;
        if let Err(error) = socket.listen(i32::try_from(backlog).unwrap_or(i32::MAX)) {
            let _ = std::fs::remove_file(path);
            return Err(error);
        }
        UnixListener::from_std(socket.into()).map(Self::Unix)
    }

    /// The socket, which doesn't listen yet.
    #[cfg(unix)]
    pub(super) fn bind_path(path: &Path, mode: u32) -> io::Result<socket2::Socket> {
        use std::os::unix::fs::PermissionsExt;

        let socket = socket2::Socket::new(Domain::UNIX, Type::STREAM, None)?;
        socket.set_nonblocking(true)?;
        socket.bind(&socket2::SockAddr::unix(path)?)?;
        if mode != 0
            && let Err(error) = std::fs::set_permissions(path, PermissionsExt::from_mode(mode))
        {
            let _ = std::fs::remove_file(path);
            return Err(error);
        }
        Ok(socket)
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
    /// The file of a Unix socket that another process made.
    #[cfg(unix)]
    Elsewhere,
}

impl Drop for Place {
    fn drop(&mut self) {
        if let Self::Path(path) = self {
            let _ = std::fs::remove_file(path);
        }
    }
}
