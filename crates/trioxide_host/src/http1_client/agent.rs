//! `http.Agent`: the connections of a client, by where they go to. As in Node its lists are
//! properties, which programs and packages read.

use std::{cell::OnceCell, rc::Rc};

use trioxide_ecma::{self as js, Attributes, Call, Completion, JsString, Object, Symbol, Value};

use crate::{
    access::{call, get, is, put},
    errors::{check_string, invalid_type, invalid_value, out_of_range},
    events,
    functions::closure,
    http1::entries,
    net,
    streams::{Class, constructed_by, emit},
};

thread_local! {
    /// What a request that waits for a connection wants.
    static OPTIONS: Symbol = Symbol::new(Some("kOptions".into()));
}

/// `new Agent(options)`.
fn construct(call: &Call<'_>) -> Completion {
    constructed_by(call, &class()?.agent, start)
}

/// The class and the listeners that all agents share.
pub(super) struct Shared {
    agent: Class,
    on_free: Value,
    on_free_error: Value,
    give_back: Value,
}

impl std::ops::Deref for Shared {
    type Target = Class;

    fn deref(&self) -> &Class {
        &self.agent
    }
}

pub(super) fn class() -> Completion<Rc<Shared>> {
    thread_local!(static SHARED: OnceCell<Rc<Shared>> = const { OnceCell::new() });
    if let Some(shared) = SHARED.with(|own| own.get().cloned()) {
        return Ok(shared);
    }
    let made = Rc::new(Shared {
        agent: make_class()?,
        on_free: js::native_method("", 2, |call| {
            on_free(call.this, call.borrowed(0), call.borrowed(1))?;
            Ok(Value::Undefined)
        }),
        on_free_error: js::native_method("onFreeError", 0, |call| {
            call!(call.this, "destroy");
            emit!(call.this, "agentRemove")
        }),
        give_back: js::native_method("", 1, |call| Ok(call!(call.this, "destroy"))),
    });
    Ok(SHARED.with(|own| own.get_or_init(|| made).clone()))
}

/// `value || otherwise`
fn or(value: Value, otherwise: impl Into<Value>) -> Value {
    if js::to_boolean(&value) {
        value
    } else {
        otherwise.into()
    }
}

/// Does what the constructor does for a new agent.
pub(crate) fn start(agent: &Value, given: &Value) -> Completion<()> {
    events::start(agent, &Value::Undefined)?;
    let own = Object::create(None);
    js::copy_data_properties(&own, given, &[])?;
    let options = &Value::from(own);
    put!(agent, "options", options.clone());
    put!(agent, "defaultPort", or(get!(options, "defaultPort"), 80));
    put!(
        agent,
        "protocol",
        or(get!(options, "protocol"), js::string!("http:"))
    );
    if get!(options, "noDelay").is_nullish() {
        put!(options, "noDelay", true);
    }
    // It's not the path of a socket.
    put!(options, "path", Value::Null);
    put!(agent, "requests", Object::create(None));
    put!(agent, "sockets", Object::create(None));
    put!(agent, "freeSockets", Object::create(None));
    put!(
        agent,
        "keepAliveMsecs",
        or(get!(options, "keepAliveMsecs"), 1000)
    );
    put!(agent, "keepAlive", or(get!(options, "keepAlive"), false));
    let class = Value::from(&class()?.constructor);
    let most = or(
        get!(options, "maxSockets"),
        get!(&class, "defaultMaxSockets"),
    );
    put!(agent, "maxSockets", most);
    put!(
        agent,
        "maxFreeSockets",
        or(get!(options, "maxFreeSockets"), 256)
    );
    let scheduling = or(get!(options, "scheduling"), js::string!("lifo"));
    put!(agent, "scheduling", scheduling.clone());
    let most = get!(options, "maxTotalSockets");
    let total = if most.is_undefined() {
        f64::INFINITY.into()
    } else {
        most.clone()
    };
    put!(agent, "maxTotalSockets", total);
    put!(agent, "totalSocketCount", 0);
    let buffer = match get!(options, "agentKeepAliveTimeoutBuffer") {
        Value::Number(buffer) if buffer.get().is_finite() && buffer.get() >= 0.0 => buffer.get(),
        _ => 1000.0,
    };
    put!(agent, "agentKeepAliveTimeoutBuffer", buffer);
    if !js::is_text(&scheduling, "fifo") && !js::is_text(&scheduling, "lifo") {
        let expected = "must be one of: 'fifo', 'lifo'";
        return Err(invalid_value("scheduling", &scheduling, expected));
    }
    match &most {
        Value::Undefined => {}
        Value::Number(number) if number.get() >= 1.0 => {}
        Value::Number(_) => return Err(out_of_range("maxTotalSockets", ">= 1", &most)),
        _ => return Err(invalid_type("maxTotalSockets", "of type number", &most)),
    }
    call!(
        agent,
        "on",
        js::string!("free"),
        self::class()?.on_free.clone()
    );
    Ok(())
}

// Lists of sockets or requests, by the names of their connections

fn list(lists: &Value, name: &Value) -> Completion {
    js::get_element(lists, name)
}

fn length(list: &Value) -> Completion<f64> {
    if list.is_nullish() {
        return Ok(0.0);
    }
    js::to_number(&get!(list, "length"))
}

fn remove_list(lists: &Value, name: &Value) -> Completion<()> {
    js::delete_property(lists, &js::to_property_key(name)?)?;
    Ok(())
}

/// Adds to a list, which may be new.
fn add(lists: &Value, name: &Value, value: &Value) -> Completion<()> {
    let mut own = list(lists, name)?;
    if own.is_nullish() {
        own = js::create_array_from_list([]).into();
        js::put_element(lists, name, own.clone())?;
    }
    call!(&own, "push", value.clone());
    Ok(())
}

fn name_of(agent: &Value, options: &Value) -> Completion {
    Ok(call!(agent, "getName", options.clone()))
}

/// Whether something came on a free connection that nobody asked for. Over TLS, that can be about
/// the connection itself.
fn has_pending(socket: &Value) -> Completion<bool> {
    Ok(!is!(socket, "connecting") && !is!(socket, "encrypted") && net::has_pending(socket)?)
}

/// Gives a connection that finished its request to the next one, or keeps it.
fn on_free(agent: &Value, socket: &Value, options: &Value) -> Completion<()> {
    if !is!(socket, "writable") {
        call!(socket, "destroy");
        return Ok(());
    }
    let name = &name_of(agent, options)?;
    let requests = get!(agent, "requests");
    let waiting = list(&requests, name)?;
    if length(&waiting)? > 0.0 {
        if has_pending(socket)? {
            call!(socket, "destroy");
            return Ok(());
        }
        let request = call!(&waiting, "shift");
        if length(&waiting)? == 0.0 {
            remove_list(&requests, name)?;
        }
        return assign(agent, &request, socket);
    }
    let request = get!(socket, "_httpMessage");
    let all_free = get!(agent, "freeSockets");
    let free = length(&list(&all_free, name)?)?;
    let count = free + length(&list(&get!(agent, "sockets"), name)?)?;
    let is_kept = !request.is_nullish()
        && is!(&request, "shouldKeepAlive")
        && is!(agent, "keepAlive")
        && !js::is_greater_than(
            &get!(agent, "totalSocketCount"),
            &get!(agent, "maxTotalSockets"),
        )?
        && !js::is_less_than(&get!(agent, "maxSockets"), count)?
        && js::is_less_than(free, &get!(agent, "maxFreeSockets"))?
        && js::to_boolean(&call!(agent, "keepSocketAlive", socket.clone()));
    if !is_kept {
        call!(socket, "destroy");
        return Ok(());
    }
    // `removeSocket` may drop an empty list.
    put!(socket, "_httpMessage", Value::Null);
    call!(agent, "removeSocket", socket.clone(), options.clone());
    let shared = class()?;
    call!(
        socket,
        "once",
        js::string!("error"),
        shared.on_free_error.clone()
    );
    // What arrives between two requests isn't the response to the next one.
    if net::can_consume(socket)? {
        net::consume_with(socket, shared.give_back.clone())?;
        net::read_on(socket)?;
    }
    add(&all_free, name, socket)
}

/// Gives a request its connection.
fn assign(agent: &Value, request: &Value, socket: &Value) -> Completion<()> {
    call!(request, "onSocket", socket.clone());
    let timeout = get!(request, "timeout");
    if timeout.is_undefined() {
        return Ok(());
    }
    let own = or(get!(&get!(agent, "options"), "timeout"), 0);
    if !js::is_strictly_equal(&timeout, &own) {
        call!(socket, "setTimeout", timeout);
    }
    Ok(())
}

/// The options for a connection. Those of the agent win over those of a request.
fn combine(agent: &Value, options: &Value, request: &Value) -> Completion {
    let all = Object::create(None);
    js::copy_data_properties(&all, options, &[])?;
    js::copy_data_properties(&all, &get!(agent, "options"), &[])?;
    let all = Value::from(all);
    let path = get!(&all, "socketPath");
    if js::to_boolean(&path) {
        put!(&all, "path", path);
    }
    let name = get!(&all, "servername");
    if !js::to_boolean(&name) && !js::is_text(&name, "") {
        let name = server_name(&all, request)?;
        put!(&all, "servername", name);
    }
    Ok(all)
}

/// The name of the server without its port, if it isn't an address.
fn server_name(options: &Value, request: &Value) -> Completion {
    let header = call!(request, "getHeader", js::string!("host"));
    let name = if js::to_boolean(&header) {
        let host = check_string(&header, "options.headers.host")?.to_string();
        let name = match host.strip_prefix('[') {
            Some(rest) => rest.split_once(']').map_or(&*host, |(name, _)| name),
            None => host.split(':').next().unwrap_or_default(),
        };
        name.into()
    } else {
        get!(options, "host")
    };
    if let Value::String(name) = &name
        && net::is_address(&name.to_string())
    {
        return Ok(js::string!(""));
    }
    Ok(name)
}

/// Listens to a new connection.
fn listen(agent: &Value, socket: &Value, options: &Value) -> Completion<()> {
    let own = [agent, socket, options];
    let free = closure(own, |call| {
        let [agent, socket, options] = call.values();
        emit!(agent, "free", socket.clone(), options.clone())
    });
    let close = closure(own, |call| {
        let [agent, socket, options] = call.values();
        forget(agent, socket, options)
    });
    let timeout = closure([agent, socket], |call| {
        let [agent, socket] = call.values();
        for (_, free) in entries(&get!(agent, "freeSockets"))? {
            if js::to_boolean(&call!(&free, "includes", socket.clone())) {
                call!(socket, "destroy");
                break;
            }
        }
        Ok(Value::Undefined)
    });
    let listeners = Value::from(js::create_array_from_list([
        js::string!("free"),
        free,
        js::string!("close"),
        close,
        js::string!("timeout"),
        timeout,
    ]));
    // The program takes over the connection.
    let remove = closure([agent, socket, options, &listeners], |call| {
        let [agent, socket, options, listeners] = call.values();
        forget(agent, socket, options)?;
        for pair in js::create_list_from_array_like(listeners)?
            .as_chunks::<2>()
            .0
        {
            call!(socket, "removeListener", pair[0].clone(), pair[1].clone());
        }
        Ok(Value::Undefined)
    });
    call!(&listeners, "push", js::string!("agentRemove"), remove);
    for pair in js::create_list_from_array_like(&listeners)?
        .as_chunks::<2>()
        .0
    {
        call!(socket, "on", pair[0].clone(), pair[1].clone());
    }
    Ok(())
}

fn forget(agent: &Value, socket: &Value, options: &Value) -> Completion {
    let count = js::to_number(&get!(agent, "totalSocketCount"))?;
    put!(agent, "totalSocketCount", count - 1.0);
    Ok(call!(
        agent,
        "removeSocket",
        socket.clone(),
        options.clone()
    ))
}

/// What tells the connections for these options from others.
pub(crate) fn name_from(options: &Value) -> Completion<String> {
    let text = |value: Value, otherwise: &'static str| {
        let own = or(value, otherwise);
        Ok(js::to_string(&own)?.to_string())
    };
    let mut name = format!(
        "{}:{}:{}",
        text(get!(options, "host"), "localhost")?,
        text(get!(options, "port"), "")?,
        text(get!(options, "localAddress"), "")?
    );
    let family = get!(options, "family");
    if js::is_strictly_equal(&family, 4.0) {
        name.push_str(":4");
    } else if js::is_strictly_equal(&family, 6.0) {
        name.push_str(":6");
    }
    let path = get!(options, "socketPath");
    if js::to_boolean(&path) {
        name.push(':');
        name.push_str(&js::to_string(&path)?.to_string());
    }
    Ok(name)
}

/// `getName(options)`.
fn get_name(call: &Call<'_>) -> Completion {
    match call.borrowed(0) {
        Value::Undefined => Ok(js::string!("localhost::")),
        options => Ok(name_from(options)?.into()),
    }
}

/// Takes a free connection, unless something is wrong with all of them.
fn take_free(agent: &Value, free: &Value) -> Completion<Option<Value>> {
    while length(free)? > 0.0 && is!(&js::get_element_at(free, 0)?, "destroyed") {
        call!(free, "shift");
    }
    let is_fifo = js::is_text(&get!(agent, "scheduling"), "fifo");
    while length(free)? > 0.0 {
        let socket = if is_fifo {
            call!(free, "shift")
        } else {
            call!(free, "pop")
        };
        if !has_pending(&socket)? {
            return Ok(Some(socket));
        }
        call!(&socket, "destroy");
    }
    Ok(None)
}

/// `addRequest(request, options)`.
fn add_request(call: &Call<'_>) -> Completion {
    let (agent, request) = (call.this, call.borrowed(0));
    let mut given = call.argument(1);
    if matches!(given, Value::String(_)) {
        let keys = js::literal![js::key!("host"), js::key!("port"), js::key!("localAddress")];
        given = js::object_literal(keys, [given, call.argument(2), call.argument(3)]).into();
    }
    add_with(agent, request, &given)
}

/// Gives a request a connection with these options, now or once there may be one.
pub(crate) fn add_with(agent: &Value, request: &Value, given: &Value) -> Completion {
    let own = &combine(agent, given, request)?;
    let name = &name_of(agent, own)?;
    let all = get!(agent, "sockets");
    if list(&all, name)?.is_nullish() {
        js::put_element(&all, name, js::create_array_from_list([]).into())?;
    }
    let all_free = get!(agent, "freeSockets");
    let free = list(&all_free, name)?;
    let mut socket = None;
    if js::to_boolean(&free) {
        socket = take_free(agent, &free)?;
        if length(&free)? == 0.0 {
            remove_list(&all_free, name)?;
        }
    }
    let count = length(&free)? + length(&list(&all, name)?)?;
    if let Some(socket) = socket {
        call!(agent, "reuseSocket", socket.clone(), request.clone());
        assign(agent, request, &socket)?;
        add(&all, name, &socket)?;
    } else if js::is_less_than(count, &get!(agent, "maxSockets"))?
        && js::is_less_than(
            &get!(agent, "totalSocketCount"),
            &get!(agent, "maxTotalSockets"),
        )?
    {
        let done = closure([agent, request], |call| {
            let [agent, request] = call.values();
            let (error, socket) = (call.borrowed(0), call.borrowed(1));
            if js::to_boolean(error) {
                call!(request, "onSocket", socket.clone(), error.clone());
            } else {
                assign(agent, request, socket)?;
            }
            Ok(Value::Undefined)
        });
        call!(agent, "createSocket", request.clone(), own.clone(), done);
    } else {
        let site = js::site!(symbol OPTIONS.with(Clone::clone));
        js::put_value_at(request, site, own.clone())?;
        add(&get!(agent, "requests"), name, request)?;
    }
    Ok(Value::Undefined)
}

/// `createSocket(request, options, callback)`.
fn create_socket(call: &Call<'_>) -> Completion {
    let (agent, request, callback) = (call.this, call.borrowed(0), call.borrowed(2));
    let own = &combine(agent, call.borrowed(1), request)?;
    let timeout = or(
        get!(request, "timeout"),
        get!(&get!(agent, "options"), "timeout"),
    );
    if js::to_boolean(&timeout) {
        put!(own, "timeout", timeout);
    }
    let name = name_of(agent, own)?;
    put!(own, "_agentKey", name);
    put!(own, "encoding", Value::Null);
    let keeps_alive = get!(agent, "keepAlive");
    if js::to_boolean(&keeps_alive) {
        put!(own, "keepAlive", keeps_alive);
        put!(own, "keepAliveInitialDelay", get!(agent, "keepAliveMsecs"));
    }
    // The socket is returned, or this is called with it, or both.
    let once = Value::from(js::create_array_from_list([callback.clone()]));
    let on_create = closure([agent, own, &once], |call| {
        let [agent, own, once] = call.values();
        let callback = call!(once, "pop");
        if callback.is_undefined() {
            return Ok(Value::Undefined);
        }
        let (error, socket) = (call.borrowed(0), call.borrowed(1));
        if js::to_boolean(error) {
            return js::call(&callback, &Value::Undefined, std::slice::from_ref(error));
        }
        add(&get!(agent, "sockets"), &name_of(agent, own)?, socket)?;
        let count = js::to_number(&get!(agent, "totalSocketCount"))?;
        put!(agent, "totalSocketCount", count + 1.0);
        listen(agent, socket, own)?;
        js::call(&callback, &Value::Undefined, &[Value::Null, socket.clone()])
    });
    let socket = call!(agent, "createConnection", own.clone(), on_create.clone());
    if js::to_boolean(&socket) {
        js::call(&on_create, &Value::Undefined, &[Value::Null, socket])?;
    }
    Ok(Value::Undefined)
}

/// Takes a socket out of the lists of an agent.
fn take_out(lists: &Value, name: &Value, socket: &Value) -> Completion<()> {
    let own = list(lists, name)?;
    if own.is_nullish() {
        return Ok(());
    }
    let index = js::to_number(&call!(&own, "indexOf", socket.clone()))?;
    if index >= 0.0 {
        call!(&own, "splice", index, 1);
        if length(&own)? == 0.0 {
            remove_list(lists, name)?;
        }
    }
    Ok(())
}

/// `removeSocket(socket, options)`.
fn remove_socket(call: &Call<'_>) -> Completion {
    let (agent, socket, options) = (call.this, call.borrowed(0), call.borrowed(1));
    let name = &name_of(agent, options)?;
    let sockets = get!(agent, "sockets");
    take_out(&sockets, name, socket)?;
    if !is!(socket, "writable") {
        take_out(&get!(agent, "freeSockets"), name, socket)?;
    }
    // A request that waited gets a new connection.
    let requests = get!(agent, "requests");
    let site = js::site!(symbol OPTIONS.with(Clone::clone));
    let waiting = list(&requests, name)?;
    let (request, own) = if length(&waiting)? > 0.0 {
        (js::get_element_at(&waiting, 0)?, options.clone())
    } else {
        let Some((other, waiting)) = entries(&requests)?.into_iter().next() else {
            return Ok(Value::Undefined);
        };
        if length(&list(&sockets, &other.into())?)? > 0.0 {
            return Ok(Value::Undefined);
        }
        let request = js::get_element_at(&waiting, 0)?;
        let own = js::get_v_at(&request, site)?;
        (request, own)
    };
    if !js::to_boolean(&own) {
        return Ok(Value::Undefined);
    }
    js::put_value_at(
        &request,
        js::site!(symbol OPTIONS.with(Clone::clone)),
        Value::Undefined,
    )?;
    let done = closure([&request], |call| {
        let [request] = call.values();
        let (error, socket) = (call.borrowed(0), call.borrowed(1));
        if js::to_boolean(error) {
            return Ok(call!(request, "onSocket", Value::Null, error.clone()));
        }
        emit!(socket, "free")
    });
    call!(agent, "createSocket", request, own, done);
    Ok(Value::Undefined)
}

/// The seconds of a header `timeout=…`.
fn seconds_of(hint: &JsString) -> Option<f64> {
    let hint = hint.to_string();
    let digits = hint.strip_prefix("timeout=")?;
    let end = digits
        .find(|it: char| !it.is_ascii_digit())
        .unwrap_or(digits.len());
    digits[..end].parse().ok()
}

/// `keepSocketAlive(socket)`.
pub(crate) fn keep_socket_alive(call: &Call<'_>) -> Completion {
    let (agent, socket) = (call.this, call.borrowed(0));
    call!(socket, "setKeepAlive", true, get!(agent, "keepAliveMsecs"));
    call!(socket, "unref");
    let mut timeout = or(get!(&get!(agent, "options"), "timeout"), 0);
    let request = get!(socket, "_httpMessage");
    let response = if request.is_nullish() {
        request
    } else {
        get!(&request, "res")
    };
    if !response.is_nullish()
        && let Value::String(hint) = get!(&get!(&response, "headers"), "keep-alive")
        && let Some(seconds) = seconds_of(&hint)
    {
        // It has to be over before the server closes the connection.
        let buffer = js::to_number(&get!(agent, "agentKeepAliveTimeoutBuffer"))?;
        let most = (seconds * 1000.0 - buffer).max(0.0);
        if most == 0.0 {
            return Ok(false.into());
        }
        if js::is_less_than(most, &timeout)? {
            timeout = most.into();
        }
    }
    if !js::is_strictly_equal(&get!(socket, "timeout"), &timeout) {
        call!(socket, "setTimeout", timeout);
    }
    Ok(true.into())
}

/// `reuseSocket(socket, request)`.
fn reuse_socket(call: &Call<'_>) -> Completion {
    let (socket, request) = (call.borrowed(0), call.borrowed(1));
    let listener = class()?.on_free_error.clone();
    call!(socket, "removeListener", js::string!("error"), listener);
    if net::can_consume(socket)? {
        net::consume_with(socket, Value::Null)?;
    }
    put!(request, "reusedSocket", true);
    call!(socket, "ref");
    Ok(Value::Undefined)
}

fn destroy(call: &Call<'_>) -> Completion {
    for lists in [get!(call.this, "freeSockets"), get!(call.this, "sockets")] {
        for (_, sockets) in entries(&lists)? {
            for socket in js::create_list_from_array_like(&sockets)? {
                call!(&socket, "destroy");
            }
        }
    }
    Ok(Value::Undefined)
}

fn make_class() -> Completion<Class> {
    let parent = events::class()?;
    let (constructor, prototype) = js::native_class("Agent", 1, Some(&parent), construct)?;
    constructor.define_value("defaultMaxSockets", f64::INFINITY, Attributes::ALL);
    prototype.define_functions(&[
        ("createConnection", 0, |call| {
            net::connect_by(call.arguments)
        }),
        ("getName", 0, get_name),
        ("addRequest", 4, add_request),
        ("createSocket", 3, create_socket),
        ("removeSocket", 2, remove_socket),
        ("keepSocketAlive", 1, keep_socket_alive),
        ("reuseSocket", 2, reuse_socket),
        ("destroy", 0, destroy),
    ]);
    Ok(Class {
        constructor,
        prototype,
    })
}
