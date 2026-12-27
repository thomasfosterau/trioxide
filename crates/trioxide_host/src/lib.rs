//! What Node's modules are built on, for programs trioxide compiles.
//!
//! Many of the modules themselves (`node:http`, say) are JavaScript in this crate's `lib`
//! directory, which `trioxide_translate` translates with the program, much as Node's own are
//! JavaScript over a layer of C++. This is that layer: functions with the signature of a built-in
//! one, which a module imports from `native:<module>`. Other modules (`node:path`) are all here.
//!
//! Sockets are on Tokio, which also has threads for what blocks (files, say). The program, its
//! event loop and Tokio share one thread: when the event loop has nothing to do it lets Tokio run
//! until something happened.

#![cfg_attr(
    not(feature = "default"),
    allow(
        dead_code,
        unused_imports,
        reason = "programs get only the modules they need, and what these share"
    )
)]

#[cfg(any(feature = "http1", feature = "tls", feature = "web_streams"))]
mod access;
#[cfg(feature = "assert")]
pub mod assert;
#[cfg(feature = "asymmetric")]
pub mod asymmetric;
#[cfg(feature = "async_context")]
pub mod async_context;
#[cfg(feature = "async_hooks")]
pub mod async_hooks;
#[cfg(feature = "async_resource")]
pub mod async_resource;
#[cfg(feature = "blocklist")]
pub mod blocklist;
#[cfg(feature = "brotli")]
pub mod brotli;
pub mod buffer;
#[cfg(any(feature = "path", feature = "url"))]
mod bytes;
#[cfg(feature = "child")]
pub mod child;
#[cfg(feature = "codec")]
mod codec;
#[cfg(any(
    feature = "async_hooks",
    feature = "blocklist",
    feature = "diagnostics",
    feature = "v8",
    feature = "os",
    feature = "performance",
    feature = "sqlite",
    feature = "timers",
    feature = "util",
    feature = "x509"
))]
mod common;
#[cfg(feature = "credentials")]
pub mod credentials;
#[cfg(feature = "crypto")]
pub mod crypto;
#[cfg(feature = "decode")]
pub mod decode;
#[cfg(feature = "deflate")]
pub mod deflate;
#[cfg(feature = "diagnostics")]
pub mod diagnostics;
#[cfg(feature = "digest")]
pub mod digest;
#[cfg(feature = "dns")]
pub mod dns;
#[cfg(feature = "duplexify")]
pub mod duplexify;
pub mod errors;
#[cfg(feature = "events")]
pub mod events;
#[cfg(feature = "exchange")]
pub mod exchange;
#[cfg(any(feature = "tcp", feature = "udp"))]
mod failure;
#[cfg(feature = "file_url")]
pub mod file_url;
#[cfg(feature = "fs")]
pub mod fs;
#[cfg(any(feature = "events", feature = "streams", feature = "web_streams"))]
mod functions;
#[cfg(feature = "glob")]
pub mod glob;
#[cfg(feature = "global")]
pub mod global;
#[cfg(feature = "handles")]
pub mod handles;
#[cfg(feature = "held")]
pub mod held;
#[cfg(feature = "net")]
mod hidden;
#[cfg(feature = "histogram")]
pub mod histogram;
#[cfg(feature = "http")]
pub mod http;
#[cfg(feature = "http1")]
pub mod http1;
#[cfg(feature = "http1_client")]
pub mod http1_client;
#[cfg(feature = "http2")]
pub mod http2;
#[cfg(feature = "http2_client")]
pub mod http2_client;
#[cfg(feature = "http2_files")]
pub mod http2_files;
#[cfg(feature = "http2_secure")]
pub mod http2_secure;
#[cfg(feature = "https")]
pub mod https;
#[cfg(feature = "mailbox")]
pub mod mailbox;
#[cfg(feature = "messaging")]
pub mod messaging;
#[cfg(feature = "net")]
pub mod net;
pub mod optional;
#[cfg(all(feature = "os", not(target_family = "wasm")))]
pub mod os;
#[cfg(feature = "path")]
pub mod path;
#[cfg(feature = "performance")]
pub mod performance;
#[cfg(feature = "primes")]
pub mod primes;
#[cfg(feature = "process")]
pub mod process;
#[cfg(feature = "punycode")]
pub mod punycode;
#[cfg(feature = "querystring")]
pub mod querystring;
#[cfg(feature = "reactor")]
mod reactor;
#[cfg(feature = "roots")]
pub mod roots;
#[cfg(feature = "sqlite")]
pub mod sqlite;
#[cfg(feature = "stream_consumers")]
pub mod stream_consumers;
#[cfg(feature = "streams")]
pub mod streams;
#[cfg(feature = "string_decoder")]
pub mod string_decoder;
#[cfg(feature = "tcp")]
pub mod tcp;
#[cfg(feature = "threads")]
pub mod threads;
#[cfg(feature = "timers")]
pub mod timers;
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
#[cfg(feature = "v8")]
pub mod v8;
#[cfg(feature = "warning")]
pub mod warning;
#[cfg(feature = "watch")]
pub mod watch;
#[cfg(feature = "web_adapters")]
pub mod web_adapters;
#[cfg(feature = "web_classes")]
pub mod web_classes;
#[cfg(feature = "web_crypto")]
pub mod web_crypto;
#[cfg(feature = "web_keys")]
pub use web_crypto::keys as web_keys;
#[cfg(feature = "web_streams")]
pub mod web_streams;
#[cfg(feature = "web_transfer")]
pub mod web_transfer;
#[cfg(feature = "websocket")]
pub mod websocket;
#[cfg(feature = "workers")]
pub mod workers;
#[cfg(feature = "x509")]
pub mod x509;
#[cfg(feature = "certificate")]
pub use x509::site as certificate;
#[cfg(feature = "zlib")]
pub mod zlib;
#[cfg(feature = "zstd")]
pub mod zstd;

use trioxide_ecma as js;

/// The exports of a module that is all Rust, which each thread makes once.
macro_rules! exports {
    ($($make:tt)*) => {{
        ::std::thread_local!(
            static EXPORTS: ::std::cell::OnceCell<::trioxide_ecma::Object> =
                const { ::std::cell::OnceCell::new() }
        );
        match EXPORTS.with(|own| own.get().cloned()) {
            Some(own) => own,
            None => {
                let made = $($make)*;
                EXPORTS.with(|own| own.get_or_init(|| made).clone())
            }
        }
    }};
}
use exports;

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
