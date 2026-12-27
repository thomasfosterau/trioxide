//! `WebSocket` (<https://websockets.spec.whatwg.org>), a client of RFC 6455. What programs see of
//! it is what undici's shows, down to the messages.

mod class;
mod connection;
mod frames;

pub use self::class::exports;
