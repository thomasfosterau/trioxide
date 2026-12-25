//! What `native:os` asks of Windows, which is only what the standard library knows.

use std::env::var;

use super::{Failure, Interface, Names, Processor, User};

pub const ERRORS: &[(&str, i32)] = &[];
pub const SIGNALS: &[(&str, i32)] = &[
    ("SIGHUP", 1),
    ("SIGINT", 2),
    ("SIGILL", 4),
    ("SIGABRT", 22),
    ("SIGFPE", 8),
    ("SIGKILL", 9),
    ("SIGSEGV", 11),
    ("SIGTERM", 15),
    ("SIGBREAK", 21),
    ("SIGWINCH", 28),
];
pub const LOADING: &[(&str, i32)] = &[];

const UNSUPPORTED: Failure = ("ENOSYS", -4054);

pub fn names() -> Names {
    Names {
        kind: "Windows_NT".into(),
        release: String::new(),
        version: String::new(),
        machine: std::env::consts::ARCH.into(),
        host: var("COMPUTERNAME").unwrap_or_default(),
    }
}

pub fn processors() -> Vec<Processor> {
    Vec::new()
}

pub fn memory() -> [f64; 2] {
    [0.0; 2]
}

pub fn uptime() -> f64 {
    0.0
}

pub fn load() -> [f64; 3] {
    [0.0; 3]
}

pub fn interfaces() -> Vec<Interface> {
    Vec::new()
}

pub fn user() -> Result<User, Failure> {
    let name = var("USERNAME").map_err(|_| UNSUPPORTED)?;
    Ok(User {
        id: -1.0,
        group: -1.0,
        name,
        home: std::env::home_dir().unwrap_or_default(),
        shell: None,
    })
}

pub fn priority(_: i32) -> Result<i32, Failure> {
    Err(UNSUPPORTED)
}

pub fn set_priority(_: i32, _: i32) -> Result<(), Failure> {
    Err(UNSUPPORTED)
}

/// Errors that `os.constants` leaves out.
pub const OTHER_ERRORS: &[(&str, i32)] = &[];
