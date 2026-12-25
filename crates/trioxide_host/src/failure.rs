//! The errors of sockets.

use std::io::{self, ErrorKind};

use trioxide_ecma::{self as js, Value};

/// An error as `node:net` and `node:dgram` are told about it: its code and its number.
pub(crate) fn failure(error: &io::Error) -> Value {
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
        ErrorKind::NotFound => "ENOENT",
        ErrorKind::PermissionDenied => "EACCES",
        ErrorKind::TimedOut => "ETIMEDOUT",
        ErrorKind::Unsupported => "ENOTSUP",
        _ => other_code(error),
    };
    let number = error.raw_os_error().map_or(-4094, |number| -number);
    js::create_array_from_list([code.into(), number.into()]).into()
}

/// The name of an error that the standard library has no kind for.
#[cfg(unix)]
fn other_code(error: &io::Error) -> &'static str {
    use rustix::io::Errno;

    match error.raw_os_error().map(Errno::from_raw_os_error) {
        Some(Errno::AFNOSUPPORT) => "EAFNOSUPPORT",
        Some(Errno::BADF) => "EBADF",
        Some(Errno::DESTADDRREQ) => "EDESTADDRREQ",
        Some(Errno::IO) => "EIO",
        Some(Errno::ISCONN) => "EISCONN",
        Some(Errno::MSGSIZE) => "EMSGSIZE",
        Some(Errno::NOBUFS) => "ENOBUFS",
        Some(Errno::NODEV) => "ENODEV",
        Some(Errno::NOPROTOOPT) => "ENOPROTOOPT",
        _ => "UNKNOWN",
    }
}

#[cfg(not(unix))]
const fn other_code(_: &io::Error) -> &'static str {
    "UNKNOWN"
}
