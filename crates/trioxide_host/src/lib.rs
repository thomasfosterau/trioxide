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
        unused_macros,
        reason = "programs get only the modules they need, and what these share"
    )
)]

#[cfg(any(
    feature = "child_process",
    feature = "cluster",
    feature = "commonjs",
    feature = "credentials",
    feature = "fs",
    feature = "http1",
    feature = "ipc",
    feature = "messaging",
    feature = "module",
    feature = "process",
    feature = "source_map",
    feature = "test_runner",
    feature = "test_timers",
    feature = "tls",
    feature = "web_events",
    feature = "web_streams",
    feature = "worker_threads"
))]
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
#[cfg(feature = "blob")]
pub mod blob;
#[cfg(feature = "blocklist")]
pub mod blocklist;
#[cfg(feature = "fs_blob")]
pub use blob::files as fs_blob;
#[cfg(feature = "object_urls")]
pub use blob::urls as object_urls;
#[cfg(feature = "brotli")]
pub mod brotli;
pub mod buffer;
#[cfg(any(feature = "path", feature = "url"))]
mod bytes;
#[cfg(feature = "child")]
pub mod child;
#[cfg(feature = "child_process")]
pub mod child_process;
#[cfg(feature = "cluster")]
pub mod cluster;
#[cfg(feature = "codec")]
mod codec;
#[cfg(any(
    feature = "async_hooks",
    feature = "blob",
    feature = "blocklist",
    feature = "child_process",
    feature = "cluster",
    feature = "commonjs",
    feature = "compression",
    feature = "console",
    feature = "credentials",
    feature = "dgram",
    feature = "diagnostics",
    feature = "fetch",
    feature = "ipc",
    feature = "messaging",
    feature = "module",
    feature = "navigator",
    feature = "os",
    feature = "performance",
    feature = "process",
    feature = "readline",
    feature = "source_map",
    feature = "sqlite",
    feature = "terminal",
    feature = "test_runner",
    feature = "test_timers",
    feature = "timers",
    feature = "web_events",
    feature = "trace_events",
    feature = "url",
    feature = "usage",
    feature = "util",
    feature = "v8",
    feature = "x509"
))]
mod common;
#[cfg(feature = "commonjs")]
pub mod commonjs;
#[cfg(feature = "compression")]
pub mod compression;
#[cfg(feature = "console")]
pub mod console;
#[cfg(feature = "constants")]
pub mod constants;
#[cfg(feature = "credentials")]
pub mod credentials;
#[cfg(feature = "crypto")]
pub mod crypto;
#[cfg(feature = "crypto_streams")]
pub use crypto::streams as crypto_streams;
#[cfg(feature = "cursor")]
mod cursor;
#[cfg(feature = "compression")]
mod deflate;
#[cfg(feature = "dgram")]
pub mod dgram;
#[cfg(feature = "diagnostics")]
pub mod diagnostics;
#[cfg(feature = "dns")]
pub mod dns;
#[cfg(feature = "domain")]
pub mod domain;
#[cfg(feature = "duplexify")]
pub mod duplexify;
pub mod errors;
#[cfg(feature = "events")]
pub mod events;
#[cfg(feature = "exchange")]
pub mod exchange;
#[cfg(any(feature = "tcp", feature = "udp"))]
mod failure;
#[cfg(feature = "fetch")]
pub mod fetch;
#[cfg(feature = "fetch_client")]
pub mod fetch_client;
#[cfg(feature = "file_url")]
pub mod file_url;
#[cfg(feature = "fs")]
pub mod fs;
#[cfg(any(
    feature = "events",
    feature = "streams",
    feature = "web_events",
    feature = "web_streams"
))]
mod functions;
#[cfg(feature = "fs_promises")]
pub use fs::promises as fs_promises;
#[cfg(feature = "fs_streams")]
pub use fs::streams as fs_streams;
#[cfg(feature = "glob")]
pub mod glob;
#[cfg(feature = "global")]
pub mod global;
#[cfg(feature = "handles")]
pub mod handles;
#[cfg(feature = "held")]
pub mod held;
#[cfg(any(
    feature = "child_process",
    feature = "dgram",
    feature = "ipc",
    feature = "messaging",
    feature = "net",
    feature = "readline",
    feature = "source_map",
    feature = "test_runner",
    feature = "test_timers",
    feature = "watch",
    feature = "websocket"
))]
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
#[cfg(feature = "inspector")]
pub mod inspector;
#[cfg(feature = "ipc")]
pub mod ipc;
#[cfg(feature = "ipc_handles")]
pub use ipc::handles as ipc_handles;
#[cfg(feature = "mailbox")]
mod mailbox;
#[cfg(feature = "messaging")]
pub mod messaging;
#[cfg(feature = "module")]
pub mod module;
#[cfg(feature = "navigator")]
pub mod navigator;
#[cfg(feature = "net")]
pub mod net;
pub mod optional;
#[cfg(all(feature = "os", not(target_family = "wasm")))]
pub mod os;
#[cfg(feature = "package_json")]
pub mod package_json;
#[cfg(feature = "path")]
pub mod path;
#[cfg(feature = "performance")]
pub mod performance;
#[cfg(feature = "primes")]
pub mod primes;
#[cfg(feature = "process")]
pub mod process;
#[cfg(feature = "env_file")]
pub use process::env_file;
#[cfg(feature = "finalization")]
pub use process::finalization;
#[cfg(feature = "process_input")]
pub use process::input as process_input;
#[cfg(feature = "process_output")]
pub use process::output as process_output;
#[cfg(feature = "process_system")]
pub use process::system as process_system;
#[cfg(feature = "punycode")]
pub mod punycode;
#[cfg(feature = "querystring")]
pub mod querystring;
#[cfg(feature = "reactor")]
mod reactor;
#[cfg(feature = "readline")]
pub mod readline;
#[cfg(feature = "roots")]
pub mod roots;
#[cfg(feature = "sea")]
pub mod sea;
#[cfg(feature = "source_map")]
pub mod source_map;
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
#[cfg(feature = "terminal")]
pub mod terminal;
#[cfg(feature = "test_reporters")]
pub use test_runner::reporters as test_reporters;
#[cfg(feature = "test_runner")]
pub mod test_runner;
#[cfg(feature = "test_timers")]
pub mod test_timers;
#[cfg(feature = "timers")]
pub mod timers;
#[cfg(feature = "tls")]
pub mod tls;
#[cfg(feature = "tls_certificates")]
pub use tls::certificates as tls_certificates;
#[cfg(feature = "tls_passphrase")]
pub use tls::passphrase as tls_passphrase;
#[cfg(feature = "tls_pfx")]
pub use tls::pfx as tls_pfx;
#[cfg(feature = "trace_events")]
pub mod trace_events;
#[cfg(feature = "tty")]
pub mod tty;
#[cfg(feature = "udp")]
mod udp;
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
pub use fs::watch;
#[cfg(feature = "web_adapters")]
pub mod web_adapters;
#[cfg(feature = "web_classes")]
pub mod web_classes;
#[cfg(feature = "web_crypto")]
pub mod web_crypto;
#[cfg(feature = "web_events")]
pub mod web_events;
#[cfg(feature = "web_keys")]
pub use web_crypto::keys as web_keys;
#[cfg(feature = "web_streams")]
pub mod web_streams;
#[cfg(feature = "web_transfer")]
pub mod web_transfer;
#[cfg(any(feature = "fetch", feature = "web_events"))]
mod webidl;
#[cfg(feature = "websocket")]
pub mod websocket;
#[cfg(feature = "worker_threads")]
pub mod worker_threads;
#[cfg(feature = "workers")]
pub mod workers;
#[cfg(feature = "x509")]
pub mod x509;
#[cfg(feature = "broadcast")]
pub use messaging::broadcast;
#[cfg(feature = "worker_stdio")]
pub use worker_threads::stdio as worker_stdio;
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
