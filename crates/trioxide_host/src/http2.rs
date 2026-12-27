//! `node:http2`. `connect`, the servers with TLS and the responses that are files are parts that
//! programs have if they name them.

mod compat;
mod connection;
mod constants;
pub(crate) mod errors;
pub(crate) mod headers;
pub(crate) mod protocol;
pub(crate) mod server;
mod session;
mod settings;
pub(crate) mod state;
pub(crate) mod stream;
mod timeout;

use std::{cell::OnceCell, rc::Rc};

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, Value};

use crate::{access::get, optional, streams::Class};
#[cfg(feature = "http2_client")]
pub(crate) use settings::take_custom_ids;

/// The classes, and the functions that their instances share.
pub(crate) struct Classes {
    pub(crate) stream: Class,
    pub(crate) session: Class,
    server_stream: Class,
    server_session: Class,
    server: Class,
    request: Class,
    response: Class,
    /// The options of the streams that a stream of HTTP/2 is.
    stream_options: Value,
    stream_listeners: stream::Listeners,
    session_listeners: session::Listeners,
    server_listeners: server::Listeners,
    compat_listeners: compat::Listeners,
    socket_traps: Value,
    stream_traps: Value,
}

fn make_classes() -> Completion<Classes> {
    let (stream, session) = (stream::make_class()?, session::make_class()?);
    let literal = js::literal![
        js::key!("allowHalfOpen"),
        js::key!("decodeStrings"),
        js::key!("autoDestroy")
    ];
    let options = [true.into(), false.into(), false.into()];
    Ok(Classes {
        server_stream: server::make_stream_class(&stream)?,
        server_session: server::make_session_class(&session)?,
        stream,
        session,
        server: server::make_class()?,
        request: compat::make_request_class()?,
        response: compat::make_response_class()?,
        stream_options: js::object_literal(literal, options).into(),
        stream_listeners: stream::Listeners::new(),
        session_listeners: session::Listeners::new(),
        server_listeners: server::Listeners::new(),
        compat_listeners: compat::Listeners::new(),
        socket_traps: session::socket_traps(),
        stream_traps: compat::socket_traps(),
    })
}

pub(crate) fn classes() -> Completion<Rc<Classes>> {
    thread_local!(static CLASSES: OnceCell<Rc<Classes>> = const { OnceCell::new() });
    if let Some(classes) = CLASSES.with(|own| own.get().cloned()) {
        return Ok(classes);
    }
    let made = Rc::new(make_classes()?);
    Ok(CLASSES.with(|own| own.get_or_init(|| made).clone()))
}

/// `node:http2`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        let classes = classes()?;
        let client = optional::part(&js::text!("http2Client"));
        let connect = if client.is_undefined() {
            js::native_method("connect", 0, |_| {
                optional::required_part(&js::text!("http2Client"), "http2.connect")
            })
        } else {
            get!(&client, "connect")
        };
        let secure = optional::part(&js::text!("http2SecureServer"));
        let create_secure = if secure.is_undefined() {
            js::native_method("createSecureServer", 0, |_| {
                let name = js::text!("http2SecureServer");
                optional::required_part(&name, "http2.createSecureServer")
            })
        } else {
            get!(&secure, "createSecureServer")
        };
        exports.define_value("connect", connect, Attributes::ALL);
        exports.define_value("constants", constants::constants(), Attributes::ALL);
        exports.define_functions(&[("createServer", 2, server::create_server)]);
        exports.define_value("createSecureServer", create_secure, Attributes::ALL);
        exports.define_functions(&[
            ("getDefaultSettings", 0, settings::default_settings),
            ("getPackedSettings", 1, settings::packed_settings),
            ("getUnpackedSettings", 1, settings::unpacked_settings),
            ("performServerHandshake", 1, server::perform_handshake),
        ]);
        let sensitive = headers::SENSITIVE.with(Clone::clone);
        exports.define_value("sensitiveHeaders", sensitive, Attributes::ALL);
        for (name, class) in [
            ("Http2ServerRequest", &classes.request),
            ("Http2ServerResponse", &classes.response),
        ] {
            exports.define_value(name, &class.constructor, Attributes::ALL);
        }
        exports
    });
    Ok(exports.into())
}
