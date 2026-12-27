//! The protocol of HTTP/2 (RFC 9113), which knows neither sockets nor the objects of programs.

pub(crate) mod frame;
pub(crate) mod hpack;
mod huffman;
mod messaging;
pub(super) mod session;
mod stream;
