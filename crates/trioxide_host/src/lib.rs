//! What Node's modules are built on, for programs trioxide compiles.
//!
//! The modules themselves (`node:http`, say) are JavaScript in this crate's `lib` directory,
//! which `trioxide_translate` translates with the program, much as Node's own are JavaScript
//! over a layer of C++. This is that layer: functions with the signature of a built-in one,
//! which a module imports from `native:<module>`.
//!
//! Sockets are on Tokio, which also has threads for what blocks (files, say). The program, its
//! event loop and Tokio share one thread: when the event loop has nothing to do it lets Tokio run
//! until something happened.

#[cfg(feature = "asymmetric")]
pub mod asymmetric;
#[cfg(feature = "async_context")]
pub mod async_context;
#[cfg(feature = "brotli")]
pub mod brotli;
pub mod buffer;
#[cfg(feature = "child")]
pub mod child;
#[cfg(feature = "codec")]
mod codec;
#[cfg(feature = "credentials")]
pub mod credentials;
#[cfg(feature = "crypto")]
pub mod crypto;
#[cfg(feature = "decode")]
pub mod decode;
#[cfg(feature = "deflate")]
pub mod deflate;
#[cfg(feature = "digest")]
pub mod digest;
#[cfg(feature = "dns")]
pub mod dns;
#[cfg(feature = "events")]
pub mod events;
#[cfg(any(feature = "tcp", feature = "udp"))]
mod failure;
#[cfg(feature = "fs")]
pub mod fs;
#[cfg(feature = "global")]
pub mod global;
#[cfg(feature = "held")]
pub mod held;
#[cfg(feature = "histogram")]
pub mod histogram;
#[cfg(feature = "http")]
pub mod http;
#[cfg(feature = "http2")]
pub mod http2;
#[cfg(feature = "mailbox")]
pub mod mailbox;
#[cfg(feature = "messaging")]
pub mod messaging;
#[cfg(feature = "os")]
pub mod os;
#[cfg(feature = "performance")]
pub mod performance;
#[cfg(feature = "primes")]
pub mod primes;
#[cfg(feature = "process")]
pub mod process;
#[cfg(feature = "reactor")]
mod reactor;
#[cfg(feature = "roots")]
pub mod roots;
#[cfg(feature = "sqlite")]
pub mod sqlite;
#[cfg(feature = "streams")]
pub mod streams;
#[cfg(feature = "tcp")]
pub mod tcp;
#[cfg(feature = "threads")]
pub mod threads;
#[cfg(feature = "tls")]
pub mod tls;
#[cfg(feature = "tty")]
pub mod tty;
#[cfg(feature = "udp")]
pub mod udp;
#[cfg(feature = "url")]
pub mod url;
#[cfg(feature = "usage")]
pub mod usage;
#[cfg(feature = "util")]
pub mod util;
#[cfg(feature = "watch")]
pub mod watch;
#[cfg(feature = "websocket")]
pub mod websocket;
#[cfg(feature = "workers")]
pub mod workers;
#[cfg(feature = "x509")]
pub mod x509;
#[cfg(feature = "zlib")]
pub mod zlib;
#[cfg(feature = "zstd")]
pub mod zstd;

use trioxide_ecma as js;

/// An argument as text, or empty.
fn text(call: &js::Call<'_>, index: usize) -> js::Completion<js::JsString> {
    match call.argument(index) {
        js::Value::Undefined => Ok(js::JsString::empty()),
        value => js::to_string(&value),
    }
}

/// An argument as an offset or a length, or what it is when it's left out.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "saturates"
)]
fn size(call: &js::Call<'_>, index: usize, otherwise: usize) -> js::Completion<usize> {
    match call.argument(index) {
        js::Value::Undefined => Ok(otherwise),
        value => Ok(js::to_number(&value)? as usize),
    }
}
