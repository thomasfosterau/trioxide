//! `node:https`: `node:http` over TLS.

use std::{
    cell::{Cell, OnceCell},
    fmt::Write,
    rc::Rc,
};

use trioxide_ecma::{self as js, Attributes, Call, Completion, JsString, Object, Symbol, Value};

use crate::{
    access::{call, get, put},
    buffer,
    errors::invalid_type,
    functions::{closure, is_function},
    http1::{define_server_methods as define_http_methods, serve},
    http1_client::{
        add_request, agent_name, agents, keep_socket_alive, new_request, normalize, parent_agent,
        start_agent,
    },
    net,
    streams::{Class, constructed_by, emit},
    tls,
};

/// The classes, and the listeners that they share.
struct Classes {
    agent: Class,
    server: Class,
    on_failure: Value,
    /// A `WeakMap` with the numbers of objects in the names of connections.
    numbers: Value,
}

fn classes() -> Completion<Rc<Classes>> {
    thread_local!(static CLASSES: OnceCell<Rc<Classes>> = const { OnceCell::new() });
    if let Some(classes) = CLASSES.with(|own| own.get().cloned()) {
        return Ok(classes);
    }
    let made = Rc::new(Classes {
        agent: make_agent()?,
        server: make_server()?,
        on_failure: js::native_method("", 2, on_failure),
        numbers: js::evaluate_new(&js::host_global_at(js::site!("WeakMap"))?, &[], "WeakMap")?,
    });
    Ok(CLASSES.with(|own| own.get_or_init(|| made).clone()))
}

// The server

/// `new Server(options, listener)`.
fn construct_server(call: &Call<'_>) -> Completion {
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
        let own = Object::new();
        own.define_value("noDelay", true, Attributes::ALL);
        js::copy_data_properties(&own, options, &[])?;
        let own = &Value::from(own);
        net::start_server(server, own, &Value::Undefined)?;
        let has_protocols = js::to_boolean(&get!(own, "ALPNProtocols"));
        let asks = js::to_boolean(&get!(own, "ALPNCallback"));
        if !has_protocols {
            let protocols = if asks {
                Value::Undefined
            } else {
                js::create_array_from_list([js::string!("http/1.1")]).into()
            };
            put!(own, "ALPNProtocols", protocols);
        }
        tls::start_server(server, own)?;
        serve(server, options, &js::string!("secureConnection"))?;
        if js::to_boolean(listener) {
            call!(server, "on", js::string!("request"), listener.clone());
        }
        let on_failure = classes()?.on_failure.clone();
        call!(server, "on", js::string!("tlsClientError"), on_failure);
        Ok(())
    })
}

/// The listener for `tlsClientError`.
fn on_failure(call: &Call<'_>) -> Completion {
    let (error, socket) = (call.borrowed(0), call.borrowed(1));
    let is_heard = emit!(call.this, "clientError", error.clone(), socket.clone())?;
    if !js::to_boolean(&is_heard) {
        call!(socket, "destroy", error.clone());
    }
    Ok(Value::Undefined)
}

fn make_server() -> Completion<Class> {
    let parent = tls::server()?;
    let (constructor, prototype) = js::native_class("Server", 2, Some(&parent), construct_server)?;
    define_http_methods(&prototype);
    Ok(Class {
        constructor,
        prototype,
    })
}

fn create_server(call: &Call<'_>) -> Completion {
    let class = (&classes()?.server.constructor).into();
    js::evaluate_new(&class, &[call.argument(0), call.argument(1)], "Server")
}

// The client

/// The options that tell connections apart, in Node's order, and whether they can be more than a
/// word, so that they are written with their length.
const TELLING: [(&str, bool); 28] = [
    ("ca", true),
    ("cert", true),
    ("clientCertEngine", false),
    ("ciphers", false),
    ("key", true),
    ("pfx", true),
    ("rejectUnauthorized", false),
    ("servername", false),
    ("minVersion", false),
    ("maxVersion", false),
    ("secureProtocol", false),
    ("crl", true),
    ("honorCipherOrder", false),
    ("ecdhCurve", false),
    ("dhparam", false),
    ("secureOptions", false),
    ("sessionIdContext", false),
    ("sigalgs", false),
    ("privateKeyIdentifier", false),
    ("privateKeyEngine", false),
    ("secureContext", true),
    ("allowPartialTrustChain", true),
    ("ALPNProtocols", true),
    ("certificateCompression", true),
    ("minDHSize", true),
    ("pskCallback", true),
    ("requestOCSP", true),
    ("session", true),
];

/// The number that tells an object from others.
fn number_of(object: &Value) -> Completion<f64> {
    let numbers = &classes()?.numbers;
    let own = call!(numbers, "get", object.clone());
    if let Value::Number(own) = own {
        return Ok(own.get());
    }
    thread_local!(static LAST: Cell<f64> = const { Cell::new(0.0) });
    let own = LAST.get() + 1.0;
    LAST.set(own);
    call!(numbers, "set", object.clone(), own);
    Ok(own)
}

fn describe(value: &Value) -> Completion<String> {
    if js::is_array(value)? {
        let items = js::create_list_from_array_like(value)?;
        return described_list(&items, describe);
    }
    if tls::is_view(value) {
        let shown = js::with_bytes(value, |bytes| {
            let text = buffer::encode_base64(bytes, buffer::BASE64, true);
            format!("v{}:{text}", bytes.len())
        });
        return Ok(shown.unwrap_or_default());
    }
    if value.as_object().is_some() {
        return Ok(format!("o{}", number_of(value)?));
    }
    let text = js::to_string(value)?.to_string();
    let kind = js::to_string(&js::typeof_operator(value))?.to_string();
    let kind = kind.chars().next().unwrap_or_default();
    Ok(format!("{kind}{}:{text}", text.encode_utf16().count()))
}

fn described_list(
    items: &[Value],
    describe: impl Fn(&Value) -> Completion<String>,
) -> Completion<String> {
    let mut text = format!("a{}", items.len());
    for item in items {
        let own = describe(item)?;
        let _ = write!(text, ":{}:{own}", own.encode_utf16().count());
    }
    Ok(text)
}

/// A secret, which each can have its passphrase next to, in a property besides the one that
/// `part` names, or the shared one.
fn describe_secret(value: &Value, part: &str, shared: &Value) -> Completion<String> {
    let with = |value: &Value, passphrase: &Value| {
        let mut own = describe(value)?;
        own.push(':');
        if js::to_boolean(passphrase) {
            own.push_str(&describe(passphrase)?);
        }
        Ok(own)
    };
    if !js::is_array(value)? {
        return with(value, shared);
    }
    let items = js::create_list_from_array_like(value)?;
    described_list(&items, |item| {
        if item.as_object().is_none() || tls::is_view(item) {
            return with(item, shared);
        }
        let own = js::get_element(item, &JsString::from(part))?;
        let passphrase = get!(item, "passphrase");
        let passphrase = if passphrase.is_nullish() {
            shared
        } else {
            &passphrase
        };
        with(if own.is_nullish() { item } else { &own }, passphrase)
    })
}

fn telling(options: &Value, name: &str, is_long: bool) -> Completion<String> {
    let value = js::get_element(options, &JsString::from(name))?;
    if value.is_nullish() || js::is_text(&value, "") {
        return Ok(String::new());
    }
    if name == "servername" && js::is_strictly_equal(&value, &get!(options, "host")) {
        return Ok(String::new());
    }
    if name == "sigalgs" {
        let json = js::host_global_at(js::site!("JSON"))?;
        return Ok(js::to_string(&call!(&json, "stringify", value))?.to_string());
    }
    if !is_long {
        return Ok(js::to_string(&value)?.to_string());
    }
    match name {
        "key" => describe_secret(&value, "pem", &get!(options, "passphrase")),
        "pfx" => describe_secret(&value, "buf", &get!(options, "passphrase")),
        _ => describe(&value),
    }
}

thread_local! {
    /// The number of a request with a `checkServerIdentity` of its own. Its connection was only
    /// checked by that, so no other request may get it, or its session.
    static CHECK: Symbol = Symbol::new(Some("perRequestCheckServerIdentity".into()));
}

fn own_check(value: &Value) -> Completion {
    js::get_v_at(value, js::site!(symbol CHECK.with(Clone::clone)))
}

/// `addRequest(request, options)`.
fn add_checked_request(call: &Call<'_>) -> Completion {
    let (agent, request, given) = (call.this, call.borrowed(0), call.borrowed(1));
    if given.as_object().is_none() {
        let keys = js::literal![js::key!("host"), js::key!("port"), js::key!("localAddress")];
        let parts = [given.clone(), call.argument(2), call.argument(3)];
        return add_request(agent, request, &js::object_literal(keys, parts).into());
    }
    if !own_check(given)?.is_undefined()
        || tls::is_usual_check(&get!(given, "checkServerIdentity"))?
        || !get!(&get!(agent, "options"), "checkServerIdentity").is_undefined()
    {
        return add_request(agent, request, given);
    }
    thread_local!(static LAST: Cell<f64> = const { Cell::new(0.0) });
    LAST.set(LAST.get() + 1.0);
    let own = Object::new();
    js::copy_data_properties(&own, given, &[])?;
    own.define_value(CHECK.with(Clone::clone), LAST.get(), Attributes::ALL);
    add_request(agent, request, &own.into())
}

/// `keepSocketAlive(socket)`.
fn keep_checked_alive(call: &Call<'_>) -> Completion {
    if js::to_boolean(&own_check(call.borrowed(0))?) {
        return Ok(false.into());
    }
    keep_socket_alive(call)
}

/// `getName(options)`.
fn get_name(call: &Call<'_>) -> Completion {
    let empty = Object::new().into();
    let options = match call.borrowed(0) {
        Value::Undefined => &empty,
        options => options,
    };
    let mut name = agent_name(options)?;
    for (option, is_long) in TELLING {
        name.push(':');
        name.push_str(&telling(options, option, is_long)?);
    }
    let check = own_check(options)?;
    if js::to_boolean(&check) {
        name.push(':');
        name.push_str(&js::to_string(&check)?.to_string());
    }
    Ok(name.into())
}

/// `new Agent(options)`.
fn construct_agent(call: &Call<'_>) -> Completion {
    constructed_by(call, &classes()?.agent, |agent, options| {
        let own = Object::create(None);
        js::copy_data_properties(&own, options, &[])?;
        let own = &Value::from(own);
        if get!(own, "defaultPort").is_nullish() {
            put!(own, "defaultPort", 443);
        }
        if get!(own, "protocol").is_nullish() {
            put!(own, "protocol", js::string!("https:"));
        }
        start_agent(agent, own)?;
        let most = get!(&get!(agent, "options"), "maxCachedSessions");
        let most = if most.is_nullish() { 100.into() } else { most };
        put!(agent, "maxCachedSessions", most);
        let keys = js::literal![js::key!("map"), js::key!("list")];
        let list = js::create_array_from_list([]).into();
        let cache = js::object_literal(keys, [Object::new().into(), list]);
        put!(agent, "_sessionCache", cache);
        Ok(())
    })
}

/// `createConnection(port, host, options)`, of which any can be missing.
fn create_connection(call: &Call<'_>) -> Completion {
    let (first, second) = (call.borrowed(0), call.borrowed(1));
    let is_options = |it: &&Value| it.as_object().is_some_and(|it| !it.is_callable());
    let given = call.arguments.iter().take(3).find(is_options);
    let options = if let Some(own) = given.filter(|_| is_options(&first)) {
        own.clone()
    } else {
        let own = Object::new();
        if let Some(given) = given {
            js::copy_data_properties(&own, given, &[])?;
        }
        own.into()
    };
    if matches!(first, Value::Number(_)) {
        put!(&options, "port", first.clone());
    }
    if matches!(second, Value::String(_)) {
        put!(&options, "host", second.clone());
    }
    let agent = call.this;
    let key = get!(&options, "_agentKey");
    let check = own_check(&options)?;
    if js::to_boolean(&check) {
        let socket = tls::connect_with(&[options])?;
        let site = js::site!(symbol CHECK.with(Clone::clone));
        js::put_value_at(&socket, site, true.into())?;
        return Ok(socket);
    }
    if !js::to_boolean(&key) {
        return tls::connect_with(&[options]);
    }
    let session = call!(agent, "_getSession", key.clone());
    let own = if session.is_undefined() {
        options
    } else {
        let own = Object::new();
        own.define_value("session", session, Attributes::ALL);
        js::copy_data_properties(&own, &options, &[])?;
        own.into()
    };
    let socket = tls::connect_with(&[own])?;
    let on_session = closure([agent, &key], |call| {
        let [agent, key] = call.values();
        Ok(call!(agent, "_cacheSession", key.clone(), call.argument(0)))
    });
    call!(&socket, "on", js::string!("session"), on_session);
    // A connection that failed may have done so because of its session.
    let on_close = closure([agent, &key], |call| {
        let [agent, key] = call.values();
        if js::to_boolean(call.borrowed(0)) {
            call!(agent, "_evictSession", key.clone());
        }
        Ok(Value::Undefined)
    });
    call!(&socket, "once", js::string!("close"), on_close);
    Ok(socket)
}

/// The sessions of an agent by the names of their connections, and these names in order.
fn cache_of(agent: &Value) -> Completion<(Value, Value)> {
    let cache = get!(agent, "_sessionCache");
    Ok((get!(&cache, "map"), get!(&cache, "list")))
}

fn get_session(call: &Call<'_>) -> Completion {
    js::get_element(&cache_of(call.this)?.0, call.borrowed(0))
}

fn forget(map: &Value, key: &Value) -> Completion<()> {
    js::delete_property(map, &js::to_property_key(key)?)?;
    Ok(())
}

fn cache_session(call: &Call<'_>) -> Completion {
    let (key, most) = (call.borrowed(0), get!(call.this, "maxCachedSessions"));
    if js::is_strictly_equal(&most, 0.0) {
        return Ok(Value::Undefined);
    }
    let (map, list) = cache_of(call.this)?;
    if js::get_element(&map, key)?.is_undefined() {
        if !js::is_less_than(&get!(&list, "length"), &most)? {
            forget(&map, &call!(&list, "shift"))?;
        }
        call!(&list, "push", key.clone());
    }
    js::put_element(&map, key, call.argument(1))?;
    Ok(Value::Undefined)
}

fn evict_session(call: &Call<'_>) -> Completion {
    let key = call.borrowed(0);
    let (map, list) = cache_of(call.this)?;
    let index = js::to_number(&call!(&list, "indexOf", key.clone()))?;
    if index >= 0.0 {
        call!(&list, "splice", index, 1);
        forget(&map, key)?;
    }
    Ok(Value::Undefined)
}

fn make_agent() -> Completion<Class> {
    let parent = parent_agent()?;
    let (constructor, prototype) = js::native_class("Agent", 1, Some(&parent), construct_agent)?;
    prototype.define_functions(&[
        ("addRequest", 4, add_checked_request),
        ("keepSocketAlive", 1, keep_checked_alive),
        ("createConnection", 0, create_connection),
        ("_getSession", 1, get_session),
        ("_cacheSession", 2, cache_session),
        ("_evictSession", 1, evict_session),
        ("getName", 0, get_name),
    ]);
    Ok(Class {
        constructor,
        prototype,
    })
}

/// The agent that requests use unless they say otherwise. Programs can replace it.
fn global_agent() -> Completion {
    let agents = &agents()?;
    let own = get!(agents, "https");
    if !own.is_undefined() {
        return Ok(own);
    }
    let keys = js::literal![
        js::key!("keepAlive"),
        js::key!("scheduling"),
        js::key!("timeout")
    ];
    let options = js::object_literal(keys, [true.into(), js::string!("lifo"), 5000.into()]);
    let class = (&classes()?.agent.constructor).into();
    let agent = js::evaluate_new(&class, &[options.into()], "Agent")?;
    put!(agents, "https", agent.clone());
    Ok(agent)
}

fn request(call: &Call<'_>) -> Completion {
    let (options, callback) = normalize(call)?;
    put!(&options, "_defaultAgent", global_agent()?);
    new_request(&[options, callback])
}

/// `node:https`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        let classes = classes()?;
        let agent = &classes.agent.constructor;
        exports.define_value("Agent", agent, Attributes::ALL);
        let server = &classes.server.constructor;
        exports.define_value("Server", server, Attributes::ALL);
        exports.define_functions(&[
            ("createServer", 2, create_server),
            ("get", 3, |call| {
                let own = request(call)?;
                call!(&own, "end");
                Ok(own)
            }),
        ]);
        exports.define_accessor(
            "globalAgent",
            |_| global_agent(),
            Some(|call| {
                put!(&agents()?, "https", call.argument(0));
                Ok(Value::Undefined)
            }),
            Attributes::ALL,
        );
        exports.define_functions(&[("request", 3, request)]);
        exports
    });
    Ok(exports.into())
}
