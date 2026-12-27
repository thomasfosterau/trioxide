//! `node:net`, over TCP and Unix sockets on Tokio.
//!
//! Sockets and servers are ordinary objects, as programs extend, patch and inspect them. What they
//! keep for themselves is in structs, and as in Node they call their own methods by name.

mod connect;
mod servers;
pub(crate) mod socket;
mod state;

#[cfg(any(feature = "http1", feature = "tls"))]
pub(crate) use self::servers::start as start_server;
#[cfg(feature = "http1_client")]
pub(crate) use self::socket::{can_consume, connect_by, has_pending};
#[cfg(feature = "http1")]
pub(crate) use self::{
    servers::close as close_server,
    socket::{consume_with, hold_reading as stop_reading, read_on},
};
use std::{cell::OnceCell, rc::Rc};

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Value};

use crate::{
    errors::{check_boolean, describe_received, invalid_type},
    optional,
    streams::Class,
    tcp,
};

/// The classes, which each thread has once, and functions that all sockets share.
struct Classes {
    socket: Class,
    server: Class,
    on_end: Value,
    write_after_end: Value,
    read_later: Value,
    send_waiting: Value,
}

fn classes() -> Completion<Rc<Classes>> {
    thread_local!(static CLASSES: OnceCell<Rc<Classes>> = const { OnceCell::new() });
    if let Some(classes) = CLASSES.with(|own| own.get().cloned()) {
        return Ok(classes);
    }
    let made = Rc::new(Classes {
        socket: socket::make_class()?,
        server: servers::make_class()?,
        on_end: js::native_method("onReadableStreamEnd", 0, socket::on_end),
        write_after_end: js::native_method("writeAfterFIN", 3, socket::write_after_end),
        read_later: js::native_method("", 0, socket::read_later),
        send_waiting: js::native_method("", 0, socket::send_waiting),
    });
    Ok(CLASSES.with(|own| own.get_or_init(|| made).clone()))
}

/// `Socket`.
#[cfg(feature = "tls")]
pub(crate) fn socket() -> Completion<Object> {
    Ok(classes()?.socket.constructor.clone())
}

/// `Server`.
#[cfg(any(feature = "http1", feature = "tls"))]
pub(crate) fn server() -> Completion<Object> {
    Ok(classes()?.server.constructor.clone())
}

/// Whether a text is an address, and not a name.
#[cfg(feature = "http1_client")]
pub(crate) fn is_address(text: &str) -> bool {
    tcp::version_of(text) != 0
}

/// The addresses that a socket or a server has nothing to do with, if its options have some.
fn check_block_list(options: &Value) -> Completion<Option<Value>> {
    let list = js::get_v_at(options, js::site!("blockList"))?;
    if !js::to_boolean(&list) {
        return Ok(None);
    }
    let part = optional::part(&js::text!("blocklist"));
    if !part.is_undefined() {
        let class = js::get_v_at(&part, js::site!("BlockList"))?;
        let is_list = js::Method::member(&class, js::site!("isBlockList"))?
            .call(std::slice::from_ref(&list), "BlockList.isBlockList")?;
        if js::to_boolean(&is_list) {
            return Ok(Some(list));
        }
    }
    Err(invalid_type("options.blockList", "an net.BlockList", &list))
}

fn check_port(port: &Value, name: &str) -> Completion<u16> {
    let number = match port {
        Value::Number(port) => Some(port.get()),
        Value::String(text) if !text.to_string().trim().is_empty() => Some(js::to_number(port)?),
        _ => None,
    };
    if let Some(number) = number
        && number.fract() == 0.0
        && (0.0..=f64::from(u16::MAX)).contains(&number)
    {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "in range"
        )]
        return Ok(number as u16);
    }
    let received = describe_received(port)?;
    let message = format!("{name} should be >= 0 and < 65536.{received}.");
    Err(js::coded_error(
        ErrorKind::Range,
        "ERR_SOCKET_BAD_PORT",
        &message,
    ))
}

/// Sorts out the arguments of `listen` and `connect`: options and a callback.
pub(crate) fn normalize(arguments: &[Value]) -> Completion<(Value, Option<Value>)> {
    let inner;
    let list = match arguments {
        [only] if js::is_array(only)? => {
            inner = js::create_list_from_array_like(only)?;
            &inner[..]
        }
        list => list,
    };
    let is_function = |value: &&Value| value.as_callable().is_some();
    let callback = list.last().filter(is_function).cloned();
    let first = list.first().cloned().unwrap_or_default();
    if first.as_object().is_some_and(|it| !it.is_callable()) {
        return Ok((first, callback));
    }
    let options = Object::new();
    if matches!(first, Value::String(_)) && js::to_number(&first)?.is_nan() {
        options.define_value("path", first, Attributes::ALL);
        return Ok((options.into(), callback));
    }
    if first.as_object().is_none() {
        options.define_value("port", first, Attributes::ALL);
    }
    if let Some(host @ Value::String(_)) = list.get(1) {
        options.define_value("host", host.clone(), Attributes::ALL);
    }
    Ok((options.into(), callback))
}

/// `_normalize(args)`: the same as a list.
fn normalize_list(call: &Call<'_>) -> Completion {
    let arguments = js::create_list_from_array_like(call.borrowed(0))?;
    let (options, callback) = normalize(&arguments)?;
    Ok(js::create_array_from_list([options, callback.unwrap_or(Value::Null)]).into())
}

fn version_of(call: &Call<'_>) -> Completion<u32> {
    let text = js::to_string(call.borrowed(0))?.to_string();
    Ok(tcp::version_of(&text).into())
}

fn is_ip(call: &Call<'_>) -> Completion {
    Ok(version_of(call)?.into())
}

fn is_ipv4(call: &Call<'_>) -> Completion {
    Ok((version_of(call)? == 4).into())
}

fn is_ipv6(call: &Call<'_>) -> Completion {
    Ok((version_of(call)? == 6).into())
}

fn create_server(call: &Call<'_>) -> Completion {
    let class = (&classes()?.server.constructor).into();
    js::evaluate_new(&class, &[call.argument(0), call.argument(1)], "Server")
}

#[expect(clippy::unnecessary_wraps, reason = "as all functions")]
fn get_selects_family(_: &Call<'_>) -> Completion {
    Ok(connect::SELECTS_FAMILY.get().into())
}

fn set_selects_family(call: &Call<'_>) -> Completion {
    check_boolean(call.borrowed(0), "value")?;
    connect::SELECTS_FAMILY.set(js::to_boolean(call.borrowed(0)));
    Ok(Value::Undefined)
}

#[expect(clippy::unnecessary_wraps, reason = "as all functions")]
fn get_attempt_timeout(_: &Call<'_>) -> Completion {
    Ok(connect::ATTEMPT_TIMEOUT.get().into())
}

fn set_attempt_timeout(call: &Call<'_>) -> Completion {
    let timeout = connect::check_attempt_timeout(call.borrowed(0), "value")?;
    connect::ATTEMPT_TIMEOUT.set(timeout);
    Ok(Value::Undefined)
}

/// A class that is only there if the program names it.
macro_rules! named {
    ($name:literal) => {
        |_: &Call<'_>| {
            let part = optional::part(&js::text!("blocklist"));
            if part.is_undefined() {
                return Ok(part);
            }
            js::get_v_at(&part, js::site!($name))
        }
    };
}

/// `node:net`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        let is_shown = Attributes {
            writable: false,
            ..Attributes::ALL
        };
        exports.define_accessor("BlockList", named!("BlockList"), None, is_shown);
        exports.define_accessor("SocketAddress", named!("SocketAddress"), None, is_shown);
        let connect = js::native_method("connect", 0, socket::connect_new);
        exports.define_value("connect", connect.clone(), Attributes::ALL);
        exports.define_value("createConnection", connect, Attributes::ALL);
        exports.define_functions(&[
            ("createServer", 2, create_server),
            ("isIP", 1, is_ip),
            ("isIPv4", 1, is_ipv4),
            ("isIPv6", 1, is_ipv6),
        ]);
        let classes = classes()?;
        let socket = &classes.socket.constructor;
        exports.define_value("Server", &classes.server.constructor, Attributes::ALL);
        exports.define_value("Socket", socket, Attributes::ALL);
        exports.define_value("Stream", socket, Attributes::ALL);
        exports.define_functions(&[
            ("getDefaultAutoSelectFamily", 0, get_selects_family),
            ("setDefaultAutoSelectFamily", 1, set_selects_family),
            (
                "getDefaultAutoSelectFamilyAttemptTimeout",
                0,
                get_attempt_timeout,
            ),
            (
                "setDefaultAutoSelectFamilyAttemptTimeout",
                1,
                set_attempt_timeout,
            ),
        ]);
        exports
    });
    Ok(exports.into())
}

/// `internal/net`: what the library's other modules need of sockets and servers.
pub fn internals(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        let consume = socket::CONSUME.with(Clone::clone);
        exports.define_value("kConsume", consume, Attributes::ALL);
        exports.define_functions(&[
            ("_acceptWith", 2, servers::accept_with),
            ("_bind", 4, servers::bind),
            ("_consume", 2, socket::consume),
            ("_descriptorOf", 1, socket::descriptor_of),
            ("_detach", 1, socket::detach),
            ("_hasPending", 1, socket::has_pending_of),
            ("_hold", 1, servers::hold),
            ("_holdDescriptor", 2, servers::hold_descriptor_of),
            ("_normalize", 1, normalize_list),
            ("_passOn", 1, servers::pass_on),
            ("_putOnTopOf", 2, socket::put_on_top_of),
            ("_refresh", 1, socket::refresh_socket),
            ("_socketOf", 1, socket::socket_of),
            ("_startReading", 1, socket::start_reading_of),
            ("_stopReading", 1, socket::stop_reading_of),
        ]);
        exports
    });
    Ok(exports.into())
}
