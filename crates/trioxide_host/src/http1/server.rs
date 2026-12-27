//! `http.Server`.

use trioxide_ecma::{self as js, Call, Completion, FunctionKind, Object, Value};

use super::{
    classes, connection,
    state::{Serving, serving_of},
};
use crate::{
    access::{call, get, is, put},
    errors::{MAX_SAFE_INTEGER, invalid_type, out_of_range},
    functions::is_function,
    net,
    streams::{Class, constructed_by},
};

/// `new Server(options, listener)`.
fn construct(call: &Call<'_>) -> Completion {
    constructed_by(call, &classes()?.server, |server, options| {
        let empty = Object::new().into();
        let (options, listener) = if is_function(options) {
            (&empty, options)
        } else if options.is_nullish() {
            (&empty, call.borrowed(1))
        } else if options.as_object().is_none() {
            return Err(invalid_type("options", "of type object", options));
        } else {
            (options, call.borrowed(1))
        };
        let mut no_delay = get!(options, "noDelay");
        if no_delay.is_nullish() {
            no_delay = true.into();
        }
        let keys = js::literal![
            js::key!("allowHalfOpen"),
            js::key!("noDelay"),
            js::key!("keepAlive"),
            js::key!("keepAliveInitialDelay"),
            js::key!("highWaterMark")
        ];
        let own = [
            true.into(),
            no_delay,
            get!(options, "keepAlive"),
            get!(options, "keepAliveInitialDelay"),
            get!(options, "highWaterMark"),
        ];
        let own = js::object_literal(keys, own).into();
        net::start_server(server, &own, &Value::Undefined)?;
        serve(server, options, &js::string!("connection"))?;
        if js::to_boolean(listener) {
            call!(server, "on", js::string!("request"), listener.clone());
        }
        Ok(())
    })
}

/// An option that is a whole number, or `otherwise` if it's left out.
fn integer(options: &Value, name: &str, otherwise: f64) -> Completion<f64> {
    let value = js::get_element(options, &js::JsString::from(name))?;
    match &value {
        Value::Undefined => Ok(otherwise),
        Value::Number(number) => {
            let own = number.get();
            if own.fract() != 0.0 || !own.is_finite() {
                return Err(out_of_range(name, "an integer", &value));
            }
            if own < 0.0 {
                let range = format!(">= 0 && <= {MAX_SAFE_INTEGER}");
                return Err(out_of_range(name, &range, &value));
            }
            Ok(own)
        }
        value => Err(invalid_type(name, "of type number", value)),
    }
}

/// Makes a server of `net` one of HTTP. `event` is that of a new connection.
pub(crate) fn serve(server: &Value, options: &Value, event: &Value) -> Completion<()> {
    let classes = classes()?;
    let or = |value: Value, class: &Class| {
        if js::to_boolean(&value) {
            value
        } else {
            (&class.constructor).into()
        }
    };
    let class = or(get!(options, "IncomingMessage"), &classes.incoming);
    put!(server, "_IncomingMessage", class);
    let class = or(get!(options, "ServerResponse"), &classes.response);
    put!(server, "_ServerResponse", class);
    integer(options, "maxHeaderSize", 0.0)?;
    put!(server, "maxHeaderSize", get!(options, "maxHeaderSize"));
    let request_timeout = integer(options, "requestTimeout", 300_000.0)?;
    put!(server, "requestTimeout", request_timeout);
    let otherwise = if request_timeout == 0.0 {
        60_000.0
    } else {
        request_timeout.min(60_000.0)
    };
    let headers_timeout = integer(options, "headersTimeout", otherwise)?;
    put!(server, "headersTimeout", headers_timeout);
    if request_timeout > 0.0 && headers_timeout > request_timeout {
        let given = get!(options, "headersTimeout");
        return Err(out_of_range("headersTimeout", "<= requestTimeout", &given));
    }
    put!(
        server,
        "keepAliveTimeout",
        integer(options, "keepAliveTimeout", 5000.0)?
    );
    let interval = integer(options, "connectionsCheckingInterval", 30_000.0)?;
    put!(server, "connectionsCheckingInterval", interval);
    let mut requires_host = get!(options, "requireHostHeader");
    if requires_host.is_nullish() {
        requires_host = true.into();
    }
    put!(server, "requireHostHeader", requires_host);
    put!(
        server,
        "joinDuplicateHeaders",
        get!(options, "joinDuplicateHeaders")
    );
    put!(server, "httpAllowHalfOpen", false);
    put!(server, "timeout", 0);
    put!(server, "maxHeadersCount", Value::Null);
    put!(server, "maxRequestsPerSocket", 0);
    Serving::default().put_into(server);
    let listeners = &classes.listeners;
    call!(server, "on", event.clone(), listeners.connection.clone());
    call!(
        server,
        "on",
        js::string!("listening"),
        listeners.listening.clone()
    );
    Ok(())
}

/// The listener of servers for new connections.
pub(super) fn on_connection(call: &Call<'_>) -> Completion {
    connection::start(call.this, call.borrowed(0))?;
    Ok(Value::Undefined)
}

fn stop_checking(server: &Value) -> Completion<()> {
    if let Some(serving) = serving_of!(server) {
        let checker = serving.checker.get();
        if !checker.is_undefined() {
            js::clear_host_timer(&checker);
            serving.link_value(|it| &it.checker, Value::Undefined);
        }
    }
    Ok(())
}

/// The listener of servers for `listening`: looks for requests that take too long now and then.
pub(super) fn on_listening(call: &Call<'_>) -> Completion {
    let server = call.this;
    stop_checking(server)?;
    let Some(serving) = serving_of!(server) else {
        return Ok(Value::Undefined);
    };
    let captured = js::captured([], [server], []);
    let check = js::function_create(FunctionKind::Method, &js::key!(""), 0, captured, |call| {
        let [server] = call.values();
        let now = js::now();
        for socket in sockets(server)? {
            connection::check_timeouts(server, &socket, now)?;
        }
        if let Some(serving) = serving_of!(server) {
            js::refresh_host_timer(&serving.checker.get());
        }
        Ok(Value::Undefined)
    });
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "saturates"
    )]
    let interval = js::to_number(&get!(server, "connectionsCheckingInterval"))? as u64;
    let checker = js::set_host_timer(check.into(), interval.clamp(1, i32::MAX as u64));
    serving.link_value(|it| &it.checker, checker);
    Ok(Value::Undefined)
}

fn sockets(server: &Value) -> Completion<Vec<Value>> {
    let serving = serving_of!(server);
    Ok(serving.map_or_else(Vec::new, |serving| {
        serving.sockets.borrow().values().cloned().collect()
    }))
}

fn set_timeout(call: &Call<'_>) -> Completion {
    put!(call.this, "timeout", call.argument(0));
    if js::to_boolean(call.borrowed(1)) {
        call!(call.this, "on", js::string!("timeout"), call.argument(1));
    }
    Ok(call.this.clone())
}

fn close(call: &Call<'_>) -> Completion {
    call!(call.this, "closeIdleConnections");
    stop_checking(call.this)?;
    net::close_server(call)?;
    Ok(call.this.clone())
}

fn close_all(call: &Call<'_>) -> Completion {
    for socket in sockets(call.this)? {
        call!(&socket, "destroy");
    }
    Ok(Value::Undefined)
}

fn close_idle(call: &Call<'_>) -> Completion {
    for socket in sockets(call.this)? {
        if connection::is_idle(&socket)? && !is!(&socket, "destroyed") {
            call!(&socket, "destroy");
        }
    }
    Ok(Value::Undefined)
}

/// The methods that servers of `node:http` and `node:https` add to those of `node:net`.
pub(crate) fn define_methods(prototype: &Object) {
    prototype.define_functions(&[
        ("setTimeout", 2, set_timeout),
        ("close", 0, close),
        ("closeAllConnections", 0, close_all),
        ("closeIdleConnections", 0, close_idle),
    ]);
}

pub(super) fn make_class() -> Completion<Class> {
    let parent = net::server()?;
    let (constructor, prototype) = js::native_class("Server", 2, Some(&parent), construct)?;
    define_methods(&prototype);
    Ok(Class {
        constructor,
        prototype,
    })
}

/// `_serve(server, options, event)`, for the servers with TLS.
pub(super) fn serve_any(call: &Call<'_>) -> Completion {
    serve(call.borrowed(0), call.borrowed(1), call.borrowed(2))?;
    Ok(Value::Undefined)
}

/// `_serverMembers`: the methods for the same.
pub(super) fn members() -> Value {
    let members = Object::new();
    define_methods(&members);
    members.into()
}
