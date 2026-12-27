//! The servers of `node:http2` with TLS, which can also speak HTTP/1 with those that ask for it.

use std::{cell::OnceCell, rc::Rc};

use trioxide_ecma::{self as js, Call, Completion, Object, Symbol, Value};

use crate::{
    access::{call, get, is, put},
    functions::closure,
    http1::{close_idle_connections, close_server as close_http1, serve as serve_http1},
    http2::server::{checked_options, define_methods, initialize, options_of, serve},
    net,
    streams::{Class, constructed_by, emit},
    tls,
};

const REFUSAL: &str = "HTTP/1.0 403 Forbidden\r\n\
    Content-Type: text/plain\r\n\r\n\
    Missing ALPN Protocol, expected `h2` to be available.\n\
    If this is a HTTP request: The server was not configured with the `allowHTTP1` option or a \
    listener for the `unknownProtocol` event.\n";

struct Classes {
    server: Class,
    /// The event of a connection that speaks HTTP/1.
    http1: Value,
    on_connection: Value,
    on_failure: Value,
}

fn classes() -> Completion<Rc<Classes>> {
    thread_local!(static CLASSES: OnceCell<Rc<Classes>> = const { OnceCell::new() });
    if let Some(classes) = CLASSES.with(|own| own.get().cloned()) {
        return Ok(classes);
    }
    let made = Rc::new(Classes {
        server: make_class()?,
        http1: Symbol::new(Some("kHttp1".into())).into(),
        on_connection: js::native_method("", 1, on_connection),
        on_failure: js::native_method("", 2, on_failure),
    });
    Ok(CLASSES.with(|own| own.get_or_init(|| made).clone()))
}

fn allows_http1(options: &Value) -> Completion<bool> {
    Ok(js::is_strictly_equal(&get!(options, "allowHTTP1"), true))
}

fn on_connection(call: &Call<'_>) -> Completion {
    let (server, socket) = (call.this, call.borrowed(0));
    let options = options_of(server)?;
    let protocol = get!(socket, "alpnProtocol");
    if !js::is_strictly_equal(&protocol, false) && !js::is_text(&protocol, "http/1.1") {
        serve(server, socket)?;
        return Ok(Value::Undefined);
    }
    if allows_http1(&options)? {
        return Ok(call!(
            server,
            "emit",
            classes()?.http1.clone(),
            socket.clone()
        ));
    }
    if js::to_boolean(&emit!(server, "unknownProtocol", socket.clone())?) {
        return Ok(Value::Undefined);
    }
    let destroy = closure([socket], |call| {
        let [socket] = call.values();
        Ok(call!(socket, "destroy"))
    });
    let delay = js::to_uint32(&get!(&options, "unknownProtocolTimeout"))?;
    let timer = js::set_host_timer(destroy, delay.max(1).into());
    let forget = closure([&timer], |call| {
        let [timer] = call.values();
        js::clear_host_timer(timer);
        Ok(Value::Undefined)
    });
    call!(socket, "once", js::string!("close"), forget);
    call!(socket, "end", REFUSAL);
    Ok(Value::Undefined)
}

fn on_failure(call: &Call<'_>) -> Completion {
    let (error, socket) = (call.borrowed(0), call.borrowed(1));
    let is_heard = emit!(call.this, "clientError", error.clone(), socket.clone())?;
    if !js::to_boolean(&is_heard) {
        call!(socket, "destroy", error.clone());
    }
    Ok(Value::Undefined)
}

fn construct(call: &Call<'_>) -> Completion {
    let classes = classes()?;
    constructed_by(call, &classes.server, |server, given| {
        let options = checked_options(given)?;
        let allows_http1 = allows_http1(&options)?;
        if !is!(&options, "ALPNCallback") {
            let mut protocols = vec![js::string!("h2")];
            if allows_http1 {
                protocols.push(js::string!("http/1.1"));
            }
            let protocols = js::create_array_from_list(protocols);
            put!(&options, "ALPNProtocols", protocols);
        }
        net::start_server(server, &options, &Value::Undefined)?;
        tls::start_server(server, &options)?;
        let on_connection = classes.on_connection.clone();
        call!(server, "on", js::string!("secureConnection"), on_connection);
        if allows_http1 {
            let own = Object::new();
            js::copy_data_properties(&own, &options, &[])?;
            let own = Value::from(own);
            put!(
                &own,
                "IncomingMessage",
                get!(&options, "Http1IncomingMessage")
            );
            put!(
                &own,
                "ServerResponse",
                get!(&options, "Http1ServerResponse")
            );
            serve_http1(server, &own, &classes.http1)?;
        }
        initialize(server, options, call.borrowed(1))?;
        let on_failure = classes.on_failure.clone();
        call!(server, "on", js::string!("tlsClientError"), on_failure);
        Ok(())
    })
}

fn make_class() -> Completion<Class> {
    let parent = tls::server()?;
    let (constructor, prototype) =
        js::native_class("Http2SecureServer", 2, Some(&parent), construct)?;
    prototype.define_functions(&[
        ("close", 0, |call| {
            if allows_http1(&options_of(call.this)?)? {
                return close_http1(call);
            }
            net::close_server(call)?;
            Ok(call.this.clone())
        }),
        ("closeIdleConnections", 0, |call| {
            if allows_http1(&options_of(call.this)?)? {
                return close_idle_connections(call);
            }
            Ok(Value::Undefined)
        }),
    ]);
    define_methods(&prototype);
    Ok(Class {
        constructor,
        prototype,
    })
}

/// `internal/http2/secure`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        exports.define_functions(&[("createSecureServer", 2, |call| {
            let class = (&classes()?.server.constructor).into();
            let arguments = [call.argument(0), call.argument(1)];
            js::evaluate_new(&class, &arguments, "Http2SecureServer")
        })]);
        let part = exports.clone().into();
        crate::optional::provide_part(js::text!("http2SecureServer"), part);
        exports
    });
    Ok(exports.into())
}
