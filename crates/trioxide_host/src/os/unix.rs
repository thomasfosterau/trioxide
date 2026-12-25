//! What `native:os` asks of Linux, macOS and the BSDs.

use std::fs::read_to_string;

use nix::{
    ifaddrs::{InterfaceAddress, getifaddrs},
    libc,
    net::if_::InterfaceFlags,
    sys::utsname::uname,
    unistd::{Uid, User as Entry},
};
use rustix::{
    io::Errno,
    process::{Pid, getpriority_process, setpriority_process},
};

use super::{Failure, Interface, Names, Processor, User};

macro_rules! numbers {
    ($($name:ident)*) => {
        &[$((stringify!($name), libc::$name)),*]
    };
}

pub const ERRORS: &[(&str, i32)] = numbers!(
    E2BIG EACCES EADDRINUSE EADDRNOTAVAIL EAFNOSUPPORT EAGAIN EALREADY EBADF EBADMSG EBUSY
    ECANCELED ECHILD ECONNABORTED ECONNREFUSED ECONNRESET EDEADLK EDESTADDRREQ EDOM EDQUOT EEXIST
    EFAULT EFBIG EHOSTUNREACH EIDRM EILSEQ EINPROGRESS EINTR EINVAL EIO EISCONN EISDIR ELOOP
    EMFILE EMLINK EMSGSIZE EMULTIHOP ENAMETOOLONG ENETDOWN ENETRESET ENETUNREACH ENFILE ENOBUFS
    ENODATA ENODEV ENOENT ENOEXEC ENOLCK ENOLINK ENOMEM ENOMSG ENOPROTOOPT ENOSPC ENOSR ENOSTR
    ENOSYS ENOTCONN ENOTDIR ENOTEMPTY ENOTSOCK ENOTSUP ENOTTY ENXIO EOPNOTSUPP EOVERFLOW EPERM
    EPIPE EPROTO EPROTONOSUPPORT EPROTOTYPE ERANGE EROFS ESPIPE ESRCH ESTALE ETIME ETIMEDOUT
    ETXTBSY EWOULDBLOCK EXDEV
);

#[cfg(target_os = "linux")]
pub const OTHER_ERRORS: &[(&str, i32)] =
    numbers!(EHOSTDOWN ENONET EREMOTEIO ESHUTDOWN ESOCKTNOSUPPORT EUNATCH);
#[cfg(not(target_os = "linux"))]
pub const OTHER_ERRORS: &[(&str, i32)] = numbers!(EHOSTDOWN ESHUTDOWN ESOCKTNOSUPPORT);

#[cfg(target_os = "linux")]
pub const SIGNALS: &[(&str, i32)] = numbers!(
    SIGHUP SIGINT SIGQUIT SIGILL SIGTRAP SIGABRT SIGIOT SIGBUS SIGFPE SIGKILL SIGUSR1 SIGSEGV
    SIGUSR2 SIGPIPE SIGALRM SIGTERM SIGCHLD SIGSTKFLT SIGCONT SIGSTOP SIGTSTP SIGTTIN SIGTTOU
    SIGURG SIGXCPU SIGXFSZ SIGVTALRM SIGPROF SIGWINCH SIGIO SIGPOLL SIGPWR SIGSYS
);
#[cfg(not(target_os = "linux"))]
pub const SIGNALS: &[(&str, i32)] = numbers!(
    SIGHUP SIGINT SIGQUIT SIGILL SIGTRAP SIGABRT SIGBUS SIGFPE SIGKILL SIGUSR1 SIGSEGV SIGUSR2
    SIGPIPE SIGALRM SIGTERM SIGCHLD SIGCONT SIGSTOP SIGTSTP SIGTTIN SIGTTOU SIGURG SIGXCPU
    SIGXFSZ SIGVTALRM SIGPROF SIGWINCH SIGIO SIGINFO SIGSYS
);

#[cfg(target_os = "linux")]
pub const LOADING: &[(&str, i32)] =
    numbers!(RTLD_LAZY RTLD_NOW RTLD_GLOBAL RTLD_LOCAL RTLD_DEEPBIND);
#[cfg(not(target_os = "linux"))]
pub const LOADING: &[(&str, i32)] = numbers!(RTLD_LAZY RTLD_NOW RTLD_GLOBAL RTLD_LOCAL);

fn failure(errno: Errno) -> Failure {
    let number = errno.raw_os_error();
    let name = ERRORS.iter().find(|(_, own)| *own == number);
    (name.map_or("UNKNOWN", |(name, _)| name), -number)
}

pub fn names() -> Names {
    let text = |text: &std::ffi::OsStr| text.to_string_lossy().into_owned();
    uname().map_or_else(
        |_| Names {
            kind: String::new(),
            release: String::new(),
            version: String::new(),
            machine: String::new(),
            host: String::new(),
        },
        |names| Names {
            kind: text(names.sysname()),
            release: text(names.release()),
            version: text(names.version()),
            machine: text(names.machine()),
            host: text(names.nodename()),
        },
    )
}

/// A file of `/proc` or `/sys`, or nothing on systems without them.
fn read(path: &str) -> String {
    read_to_string(path).unwrap_or_default()
}

fn numbers(text: &str) -> impl Iterator<Item = f64> {
    text.split_ascii_whitespace()
        .filter_map(|text| text.parse().ok())
}

pub fn processors() -> Vec<Processor> {
    let info = read("/proc/cpuinfo");
    let models: Vec<&str> = info
        .lines()
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            ["model name", "Processor"]
                .contains(&name.trim())
                .then(|| value.trim())
        })
        .collect();
    // Linux counts in hundredths of a second.
    let milliseconds = 10.0;
    read("/proc/stat")
        .lines()
        .filter_map(|line| {
            let (index, times) = line.strip_prefix("cpu")?.split_once(' ')?;
            let index: usize = index.parse().ok()?;
            let frequency = format!("/sys/devices/system/cpu/cpu{index}/cpufreq/scaling_cur_freq");
            let mut times = numbers(times).map(|time| time * milliseconds);
            let mut next = || times.next().unwrap_or(0.0);
            Some(Processor {
                model: (*models.get(index).unwrap_or(&"unknown")).into(),
                speed: (numbers(&read(&frequency)).next().unwrap_or(0.0) / 1000.0).trunc(),
                user: next(),
                nice: next(),
                system: next(),
                idle: next(),
                interrupts: {
                    next();
                    next()
                },
            })
        })
        .collect()
}

pub fn memory() -> [f64; 2] {
    let info = read("/proc/meminfo");
    ["MemTotal:", "MemAvailable:"].map(|name| {
        let line = info.lines().find_map(|line| line.strip_prefix(name));
        line.and_then(|line| numbers(line).next()).unwrap_or(0.0) * 1024.0
    })
}

pub fn uptime() -> f64 {
    numbers(&read("/proc/uptime")).next().unwrap_or(0.0)
}

pub fn load() -> [f64; 3] {
    let load = read("/proc/loadavg");
    let mut load = numbers(&load);
    [(); 3].map(|()| load.next().unwrap_or(0.0))
}

pub fn interfaces() -> Vec<Interface> {
    let Ok(all) = getifaddrs() else {
        return Vec::new();
    };
    let all: Vec<InterfaceAddress> = all.collect();
    all.iter()
        .filter_map(|own| {
            let running = InterfaceFlags::IFF_UP | InterfaceFlags::IFF_RUNNING;
            let address = own
                .address
                .as_ref()
                .filter(|_| own.flags.contains(running))?;
            let mask = own.netmask.as_ref();
            let (family, address, scope, mask, bits) =
                if let Some(address) = address.as_sockaddr_in() {
                    let mask = mask.and_then(|mask| mask.as_sockaddr_in()).map_or(
                        std::net::Ipv4Addr::UNSPECIFIED,
                        nix::sys::socket::SockaddrIn::ip,
                    );
                    let bits = u128::from(u32::from(mask)) << 96;
                    (
                        "IPv4",
                        address.ip().to_string(),
                        None,
                        mask.to_string(),
                        bits,
                    )
                } else {
                    let address = address.as_sockaddr_in6()?;
                    let mask = mask.and_then(|mask| mask.as_sockaddr_in6()).map_or(
                        std::net::Ipv6Addr::UNSPECIFIED,
                        nix::sys::socket::SockaddrIn6::ip,
                    );
                    let scope = Some(address.scope_id());
                    let bits = u128::from(mask);
                    (
                        "IPv6",
                        address.ip().to_string(),
                        scope,
                        mask.to_string(),
                        bits,
                    )
                };
            let hardware = all
                .iter()
                .filter(|other| other.interface_name == own.interface_name)
                .find_map(|other| other.address.as_ref()?.as_link_addr()?.addr())
                .unwrap_or_default();
            let hardware = hardware.map(|byte| format!("{byte:02x}")).join(":");
            Some(Interface {
                name: own.interface_name.clone(),
                address,
                mask,
                family,
                hardware,
                is_internal: own.flags.contains(InterfaceFlags::IFF_LOOPBACK),
                prefix: (bits.leading_ones() == bits.count_ones()).then(|| bits.count_ones()),
                scope,
            })
        })
        .collect()
}

pub fn user() -> Result<User, Failure> {
    let user = Entry::from_uid(Uid::effective())
        .map_err(|error| failure(Errno::from_raw_os_error(error as i32)))?
        .ok_or(failure(Errno::NOENT))?;
    Ok(User {
        id: user.uid.as_raw().into(),
        group: user.gid.as_raw().into(),
        name: user.name,
        home: user.dir,
        shell: Some(user.shell),
    })
}

/// A process by its number, where 0 is this one.
fn process(number: i32) -> Result<Option<Pid>, Failure> {
    match number {
        0 => Ok(None),
        number => Pid::from_raw(number).map(Some).ok_or(failure(Errno::SRCH)),
    }
}

pub fn priority(number: i32) -> Result<i32, Failure> {
    getpriority_process(process(number)?).map_err(failure)
}

pub fn set_priority(number: i32, priority: i32) -> Result<(), Failure> {
    setpriority_process(process(number)?, priority).map_err(failure)
}
