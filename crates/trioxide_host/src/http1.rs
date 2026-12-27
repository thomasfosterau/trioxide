//! `node:http`: servers and their responses, and what those share with the client in
//! [`crate::http1_client`].
//!
//! Messages are ordinary objects, as programs extend, patch and inspect them, whose methods are
//! called by name where packages replace them. What they and connections keep for themselves is in
//! structs.

mod connection;
pub(crate) mod head;
mod incoming;
pub(crate) mod outgoing;
mod response;
mod server;
pub(crate) mod state;

use std::{cell::OnceCell, rc::Rc};

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, JsString, Object, Value};

pub(crate) use self::response::{detail, timeline};
#[cfg(feature = "https")]
pub(crate) use self::server::{define_methods as define_server_methods, serve};
use crate::{
    access::{get, put},
    errors::{MAX_SAFE_INTEGER, check_integer},
    http::METHODS,
    optional,
    streams::Class,
};

/// Bytes that the head of a message has at most, unless an option says otherwise.
pub(crate) const MAX_HEADER_SIZE: f64 = 16384.0;

const STATUS_CODES: [(u16, &str); 63] = [
    (100, "Continue"),
    (101, "Switching Protocols"),
    (102, "Processing"),
    (103, "Early Hints"),
    (200, "OK"),
    (201, "Created"),
    (202, "Accepted"),
    (203, "Non-Authoritative Information"),
    (204, "No Content"),
    (205, "Reset Content"),
    (206, "Partial Content"),
    (207, "Multi-Status"),
    (208, "Already Reported"),
    (226, "IM Used"),
    (300, "Multiple Choices"),
    (301, "Moved Permanently"),
    (302, "Found"),
    (303, "See Other"),
    (304, "Not Modified"),
    (305, "Use Proxy"),
    (307, "Temporary Redirect"),
    (308, "Permanent Redirect"),
    (400, "Bad Request"),
    (401, "Unauthorized"),
    (402, "Payment Required"),
    (403, "Forbidden"),
    (404, "Not Found"),
    (405, "Method Not Allowed"),
    (406, "Not Acceptable"),
    (407, "Proxy Authentication Required"),
    (408, "Request Timeout"),
    (409, "Conflict"),
    (410, "Gone"),
    (411, "Length Required"),
    (412, "Precondition Failed"),
    (413, "Payload Too Large"),
    (414, "URI Too Long"),
    (415, "Unsupported Media Type"),
    (416, "Range Not Satisfiable"),
    (417, "Expectation Failed"),
    (418, "I'm a Teapot"),
    (421, "Misdirected Request"),
    (422, "Unprocessable Entity"),
    (423, "Locked"),
    (424, "Failed Dependency"),
    (425, "Too Early"),
    (426, "Upgrade Required"),
    (428, "Precondition Required"),
    (429, "Too Many Requests"),
    (431, "Request Header Fields Too Large"),
    (451, "Unavailable For Legal Reasons"),
    (500, "Internal Server Error"),
    (501, "Not Implemented"),
    (502, "Bad Gateway"),
    (503, "Service Unavailable"),
    (504, "Gateway Timeout"),
    (505, "HTTP Version Not Supported"),
    (506, "Variant Also Negotiates"),
    (507, "Insufficient Storage"),
    (508, "Loop Detected"),
    (509, "Bandwidth Limit Exceeded"),
    (510, "Not Extended"),
    (511, "Network Authentication Required"),
];

/// The classes, which each thread has once.
pub(crate) struct Classes {
    pub(crate) incoming: Class,
    pub(crate) outgoing: Class,
    response: Class,
    server: Class,
    listeners: Listeners,
}

/// The listeners of all sockets and servers. They are not closures, as one that has a response would
/// keep that until the next collection.
struct Listeners {
    timeout: Value,
    error: Value,
    end: Value,
    close: Value,
    drain: Value,
    data: Value,
    finish: Value,
    connection: Value,
    listening: Value,
    nothing: Value,
}

impl Listeners {
    /// Those of a server's sockets, by event.
    fn of_socket(&self) -> [(Value, &Value); 5] {
        [
            (js::string!("timeout"), &self.timeout),
            (js::string!("error"), &self.error),
            (js::string!("end"), &self.end),
            (js::string!("close"), &self.close),
            (js::string!("drain"), &self.drain),
        ]
    }
}

pub(crate) fn classes() -> Completion<Rc<Classes>> {
    thread_local!(static CLASSES: OnceCell<Rc<Classes>> = const { OnceCell::new() });
    if let Some(classes) = CLASSES.with(|own| own.get().cloned()) {
        return Ok(classes);
    }
    let outgoing = outgoing::make_class()?;
    let made = Rc::new(Classes {
        incoming: incoming::make_class()?,
        response: response::make_class(&outgoing)?,
        outgoing,
        server: server::make_class()?,
        listeners: Listeners {
            timeout: js::native_method("onTimeout", 0, connection::on_timeout),
            error: js::native_method("onSocketError", 1, connection::on_error),
            end: js::native_method("onEnd", 0, connection::on_end),
            close: js::native_method("onClose", 0, connection::on_close),
            drain: js::native_method("onDrain", 0, outgoing::on_drain),
            data: js::native_method("onData", 1, connection::on_data),
            finish: js::native_method("onFinish", 0, connection::on_finish),
            connection: js::native_method("connectionListener", 1, server::on_connection),
            listening: js::native_method("onListening", 0, server::on_listening),
            nothing: js::native_method("nop", 0, |_| Ok(Value::Undefined)),
        },
    });
    Ok(CLASSES.with(|own| own.get_or_init(|| made).clone()))
}

/// Makes a message for the client.
pub(crate) fn new_incoming(socket: &Value) -> Completion {
    let class = &classes()?.incoming;
    let made = Object::create(Some(class.prototype.clone())).into();
    incoming::start(&made, socket)?;
    Ok(made)
}

/// `ECONNRESET`.
pub(crate) fn connection_reset(message: &str) -> Value {
    let error = js::error_object(ErrorKind::Error, message);
    error.define_value("code", "ECONNRESET", Attributes::ALL);
    error.into()
}

/// A name in lower case.
pub(crate) fn lower(name: &JsString) -> JsString {
    match name.as_ascii() {
        Some(text) if !text.bytes().any(|byte| byte.is_ascii_uppercase()) => name.clone(),
        Some(text) => text.to_ascii_lowercase().into(),
        None => name.to_lower_case(),
    }
}

/// `Object.entries(value)`. `null` and `undefined` have none.
pub(crate) fn entries(value: &Value) -> Completion<Vec<(JsString, Value)>> {
    if value.is_nullish() {
        return Ok(Vec::new());
    }
    let object = js::to_object(value)?;
    let mut all = Vec::new();
    for key in object.own_property_keys()? {
        if matches!(key, js::PropertyKey::Symbol(_)) {
            continue;
        }
        if let Some(own) = object.get_own_property(&key)?
            && own.attributes.enumerable
        {
            let value = match own.value {
                js::PropertyValue::Data(value) => value,
                js::PropertyValue::Accessor(..) => object.get(&key, value)?,
            };
            all.push((key.to_js_string(), value));
        }
    }
    Ok(all)
}

fn create_server(call: &Call<'_>) -> Completion {
    let class = (&classes()?.server.constructor).into();
    js::evaluate_new(&class, &[call.argument(0), call.argument(1)], "Server")
}

fn validate_name(call: &Call<'_>) -> Completion {
    let label = call.borrowed(1);
    if label.is_undefined() {
        head::check_name(call.borrowed(0), "Header name")?;
    } else {
        head::check_name(call.borrowed(0), &js::to_string(label)?.to_string())?;
    }
    Ok(Value::Undefined)
}

fn validate_value(call: &Call<'_>) -> Completion {
    head::check_value(call.borrowed(0), call.borrowed(1))?;
    Ok(Value::Undefined)
}

/// Parsers aren't kept, as making one is cheap.
fn set_max_idle_parsers(call: &Call<'_>) -> Completion {
    check_integer(call.borrowed(0), "max", 1.0, MAX_SAFE_INTEGER)?;
    Ok(Value::Undefined)
}

/// A part of the client, or a function that says that the program has to name it.
macro_rules! of_client {
    ($exports:ident, $client:ident, $($name:literal),*) => {$({
        let own = if $client.is_undefined() {
            js::native_method("", 0, |_| {
                optional::required_part(&js::text!("httpClient"), concat!("http.", $name))
            })
        } else {
            get!(&$client, $name)
        };
        $exports.define_value($name, own, Attributes::ALL);
    })*};
}

/// `node:http`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        let classes = classes()?;
        let client = optional::part(&js::text!("httpClient"));
        of_client!(exports, client, "Agent", "ClientRequest", "get", "request");
        for (name, class) in [
            ("IncomingMessage", &classes.incoming),
            ("OutgoingMessage", &classes.outgoing),
            ("Server", &classes.server),
            ("ServerResponse", &classes.response),
        ] {
            exports.define_value(name, &class.constructor, Attributes::ALL);
        }
        let methods = js::create_array_from_list(METHODS.iter().map(|it| Value::from(*it)));
        exports.define_value("METHODS", methods, Attributes::ALL);
        let codes = Object::new();
        for (code, text) in STATUS_CODES {
            codes.define_value(&*code.to_string(), text, Attributes::ALL);
        }
        exports.define_value("STATUS_CODES", codes, Attributes::ALL);
        let listener = classes.listeners.connection.clone();
        exports.define_value("_connectionListener", listener, Attributes::ALL);
        let websocket = optional::part(&js::text!("websocket"));
        if !websocket.is_undefined() {
            exports.define_value(
                "CloseEvent",
                get!(&websocket, "CloseEvent"),
                Attributes::ALL,
            );
            let own = get!(&websocket, "MessageEvent");
            exports.define_value("MessageEvent", own, Attributes::ALL);
            exports.define_value("WebSocket", get!(&websocket, "WebSocket"), Attributes::ALL);
        }
        exports.define_functions(&[
            ("createServer", 2, create_server),
            ("setMaxIdleHTTPParsers", 1, set_max_idle_parsers),
            ("validateHeaderName", 0, validate_name),
            ("validateHeaderValue", 0, validate_value),
        ]);
        exports.define_value("maxHeaderSize", MAX_HEADER_SIZE, Attributes::ALL);
        exports.define_accessor(
            "globalAgent",
            |_| {
                let client = optional::part(&js::text!("httpClient"));
                if client.is_undefined() {
                    return Ok(client);
                }
                Ok(get!(&get!(&client, "agents"), "http"))
            },
            Some(|call| {
                let client = optional::required_part(&js::text!("httpClient"), "http.globalAgent")?;
                put!(&get!(&client, "agents"), "http", call.argument(0));
                Ok(Value::Undefined)
            }),
            Attributes::ALL,
        );
        exports
    });
    Ok(exports.into())
}

/// `inherit(constructor, parent, members)`: makes a function a class with these methods.
fn inherit(call: &Call<'_>) -> Completion {
    let (constructor, parent) = (call.borrowed(0), call.borrowed(1));
    let prototype = get!(constructor, "prototype");
    let (Value::Object(own), Value::Object(class)) = (&prototype, constructor) else {
        return Ok(Value::Undefined);
    };
    own.set_prototype_of(get!(parent, "prototype").as_object().cloned())?;
    class.set_prototype_of(parent.as_object().cloned())?;
    let members = js::to_object(call.borrowed(2))?;
    for key in members.own_property_keys()? {
        if let Some(member) = members.get_own_property(&key)? {
            own.define_own_property(&key, member.into())?;
        }
    }
    Ok(Value::Undefined)
}

/// `internal/http/messages`: what the modules of `node:https` and `node:http2` need of this one.
pub fn internals(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        exports.define_functions(&[
            ("_serve", 3, server::serve_any),
            ("inherit", 3, inherit),
            ("validateHeaderName", 2, validate_name),
        ]);
        exports.define_value("_serverMembers", server::members(), Attributes::ALL);
        exports
    });
    Ok(exports.into())
}
