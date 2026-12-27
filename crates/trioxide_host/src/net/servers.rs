//! `net.Server`.

use trioxide_ecma::{
    self as js, Attributes, Binding, Call, Completion, ErrorKind, FunctionKind, Object, Symbol,
    Value,
};

use super::{
    check_block_list, check_port, classes, connect, normalize,
    socket::{define_methods, family_of, names, opened},
    state::{ServerState, server_state, state_of},
};
use crate::{
    errors::{failed_call, invalid_type, invalid_value},
    events, handles,
    handles::is_native_handle,
    held, optional,
    streams::{Class, constructed_by, emit},
    tcp,
};

const BACKLOG: u32 = 511;

/// `new Server(options, listener)`.
fn construct(call: &Call<'_>) -> Completion {
    constructed_by(call, &classes()?.server, |server, options| {
        start(server, options, call.borrowed(1))
    })
}

/// Does what the constructor does for a new server.
pub(crate) fn start(server: &Value, options: &Value, listener: &Value) -> Completion<()> {
    events::start(server, &Value::Undefined)?;
    let own = Object::new();
    let is_listener = options.as_callable().is_some();
    if !is_listener && !options.is_nullish() {
        if options.as_object().is_none() {
            return Err(invalid_type("options", "of type object", options));
        }
        js::copy_data_properties(&own, options, &[])?;
    }
    let listener = if is_listener { options } else { listener };
    if listener.as_callable().is_some() {
        let arguments = [js::string!("connection"), listener.clone()];
        js::Method::member(server, js::site!("on"))?.call(&arguments, "server.on")?;
    }
    let own = Value::from(own);
    let flag = |site| js::get_v_at(&own, site).map(|value| Value::from(js::to_boolean(&value)));
    js::put_value_at(server, js::site!("_connections"), 0.into())?;
    js::put_value_at(server, js::site!("_usingWorkers"), false.into())?;
    let workers = js::create_array_from_list([]).into();
    js::put_value_at(server, js::site!("_workers"), workers)?;
    ServerState::default().put_into(server);
    if let Some(list) = check_block_list(&own)? {
        js::put_value_at(server, js::site!("blockList"), list)?;
    }
    let half_open = flag(js::site!("allowHalfOpen"))?;
    js::put_value_at(server, js::site!("allowHalfOpen"), half_open)?;
    let pauses = flag(js::site!("pauseOnConnect"))?;
    js::put_value_at(server, js::site!("pauseOnConnect"), pauses)?;
    js::put_value_at(server, js::site!("noDelay"), flag(js::site!("noDelay"))?)?;
    let keeps_alive = flag(js::site!("keepAlive"))?;
    js::put_value_at(server, js::site!("keepAlive"), keeps_alive)?;
    let mut delay = js::get_v_at(&own, js::site!("keepAliveInitialDelay"))?;
    if delay.is_nullish() {
        delay = 0.into();
    }
    js::put_value_at(server, js::site!("keepAliveInitialDelay"), delay)?;
    let mark = js::get_v_at(&own, js::site!("highWaterMark"))?;
    js::put_value_at(server, js::site!("highWaterMark"), mark)
}

fn connections(server: &Value) -> Completion<f64> {
    js::to_number(&js::get_v_at(server, js::site!("_connections"))?)
}

/// Changes how many connections a server has.
pub(super) fn count(server: &Value, change: f64) -> Completion<()> {
    let count = connections(server)? + change;
    js::put_value_at(server, js::site!("_connections"), count.into())
}

pub(super) fn emit_close_if_done(server: &Value) -> Completion<()> {
    let state = server_state!(server);
    if state.handle.peek().is_undefined() && connections(server)? <= 0.0 {
        let server = server.clone();
        js::next_tick(move || emit!(&server, "close"));
    }
    Ok(())
}

/// A function that has a server, for its connections.
fn listener_of(server: &Value) -> Value {
    let captured = js::captured([], [server], []);
    js::function_create(FunctionKind::Method, &js::key!(""), 1, captured, |call| {
        let [server] = call.values();
        on_connection(server, tcp::number(call.borrowed(0)))?;
        Ok(Value::Undefined)
    })
    .into()
}

fn on_connection(server: &Value, handle: u32) -> Completion<()> {
    let state = server_state!(server);
    let accept = state.accept.get();
    if !accept.is_undefined() {
        js::call(&accept, server, &[handle.into()])?;
        return Ok(());
    }
    let list = js::get_v_at(server, js::site!("blockList"))?;
    if js::to_boolean(&list)
        && let Some(address) = tcp::peer_address(handle)
    {
        let arguments = [
            address.ip().to_string().into(),
            family_of(&address).to_lowercase().into(),
        ];
        let is_in =
            js::Method::member(&list, js::site!("check"))?.call(&arguments, "blockList.check")?;
        if js::to_boolean(&is_in) {
            tcp::close_handle(handle, Value::Undefined);
            return Ok(());
        }
    }
    let keys = js::literal![
        js::key!("handle"),
        js::key!("allowHalfOpen"),
        js::key!("pauseOnCreate"),
        js::key!("highWaterMark")
    ];
    let options = js::object_literal(
        keys,
        [
            handle.into(),
            js::get_v_at(server, js::site!("allowHalfOpen"))?,
            js::get_v_at(server, js::site!("pauseOnConnect"))?,
            js::get_v_at(server, js::site!("highWaterMark"))?,
        ],
    );
    let socket = &js::Method::member(server, js::site!("_createSocket"))?
        .call(&[options.into()], "server._createSocket")?;
    let most = js::get_v_at(server, js::site!("maxConnections"))?;
    if !most.is_nullish() && connections(server)? >= js::to_number(&most)? {
        return drop_connection(server, socket);
    }
    if js::to_boolean(&js::get_v_at(server, js::site!("noDelay"))?) {
        tcp::set_no_delay(handle, true);
    }
    if js::to_boolean(&js::get_v_at(server, js::site!("keepAlive"))?) {
        let delay = js::get_v_at(server, js::site!("keepAliveInitialDelay"))?;
        js::Method::member(socket, js::site!("setKeepAlive"))?
            .call(&[true.into(), delay], "socket.setKeepAlive")?;
    }
    count(server, 1.0)?;
    js::put_value_at(socket, js::site!("server"), server.clone())?;
    js::put_value_at(socket, js::site!("_server"), server.clone())?;
    if let Some(state) = state_of!(socket) {
        state.link_value(|it| &it.server, server.clone());
    }
    emit!(server, "connection", socket.clone())?;
    Ok(())
}

/// Closes a connection that is one too many.
fn drop_connection(server: &Value, socket: &Value) -> Completion<()> {
    let names = match state_of!(socket) {
        Some(state) => names(&state)?,
        None => super::state::Names::default(),
    };
    js::Method::member(socket, js::site!("destroy"))?.call(&[], "socket.destroy")?;
    let keys = js::literal![
        js::key!("localAddress"),
        js::key!("localPort"),
        js::key!("localFamily"),
        js::key!("remoteAddress"),
        js::key!("remotePort"),
        js::key!("remoteFamily")
    ];
    let [address, port, family] = names.local;
    let [peer_address, peer_port, peer_family] = names.peer;
    let values = [address, port, family, peer_address, peer_port, peer_family];
    let about = js::object_literal(keys, values);
    emit!(server, "drop", about.into())?;
    Ok(())
}

/// What a server listens on: a path has the port -1 and no family.
#[derive(Clone, Default)]
struct Place {
    address: Value,
    port: Value,
    family: Value,
    fd: Value,
    flags: Value,
    /// Whether everyone may read and write, for a path.
    all: Option<[Value; 2]>,
}

/// Has the process that started this one listen, if they are of a `node:cluster`.
fn listen_elsewhere(server: &Value, place: &Place, backlog: u32) -> Completion<bool> {
    let cluster = optional::part(&js::text!("cluster"));
    if cluster.is_undefined() || server_state!(server).is_exclusive.get() {
        return Ok(false);
    }
    let is_worker = js::get_v_at(&cluster, js::site!("isWorker"))?;
    if !js::is_strictly_equal(&is_worker, true) {
        return Ok(false);
    }
    let query = Object::new();
    for (name, value) in [
        ("address", &place.address),
        ("port", &place.port),
        ("addressType", &place.family),
        ("fd", &place.fd),
        ("flags", &place.flags),
    ] {
        query.define_value(name, value.clone(), Attributes::ALL);
    }
    if let Some([readable, writable]) = &place.all {
        query.define_value("readableAll", readable.clone(), Attributes::ALL);
        query.define_value("writableAll", writable.clone(), Attributes::ALL);
    }
    query.define_value("backlog", backlog, Attributes::ALL);
    let backlog = backlog.into();
    let values = [server, &place.address, &place.port, &backlog];
    let captured = js::captured([], values, []);
    let callback = js::function_create(FunctionKind::Method, &js::key!(""), 3, captured, |call| {
        let [server, address, port, backlog] = call.values();
        on_elsewhere(server, (address, port), js::to_uint32(backlog)?, call)?;
        Ok(Value::Undefined)
    });
    js::Method::member(&cluster, js::site!("_getServer"))?.call(
        &[server.clone(), query.into(), callback.into()],
        "cluster._getServer",
    )?;
    Ok(true)
}

/// Takes what the other process gave: an error, or a handle and what to call at the end.
fn on_elsewhere(
    server: &Value,
    (address, port): (&Value, &Value),
    backlog: u32,
    call: &Call<'_>,
) -> Completion<()> {
    let (error, handle) = (call.borrowed(0), call.borrowed(1));
    let state = server_state!(server);
    if js::to_boolean(error) {
        state.is_listening.set(false);
        emit!(server, "error", error.clone())?;
        return Ok(());
    }
    if is_native_handle(handle)? {
        state.link_value(|it| &it.shared, call.argument(2));
        let own = listen_held(server, handle, backlog)?;
        return serve(server, own, address, port);
    }
    js::put_value_at(handle, js::site!("owner"), server.clone())?;
    let captured = js::captured([], [server], []);
    let accept = js::function_create(FunctionKind::Method, &js::key!(""), 1, captured, |call| {
        let [server] = call.values();
        on_connection(server, opened(&handles::id_of(call.borrowed(0))?)?)?;
        Ok(Value::Undefined)
    });
    js::put_value_at(handle, js::site!("accept"), accept.into())?;
    serve(server, Ok(handle.clone()), address, port)
}

/// A listener or an error.
type Listening = Result<Value, Value>;

fn listen_held(server: &Value, handle: &Value, backlog: u32) -> Completion<Listening> {
    let own = tcp::listen_held(&handles::id_of(handle)?, backlog, listener_of(server));
    Ok(own.map(Value::from))
}

fn serve(server: &Value, handle: Listening, address: &Value, port: &Value) -> Completion<()> {
    let state = server_state!(server);
    let server = server.clone();
    let handle = match handle {
        Ok(handle) => handle,
        Err(failure) => {
            state.is_listening.set(false);
            let error = failed_call(&failure, "listen", address.clone(), port.clone())?;
            js::next_tick(move || emit!(&server, "error", error));
            return Ok(());
        }
    };
    if state.is_unreferenced.get() {
        refer_to(&handle, false)?;
    }
    state.link_value(|it| &it.handle, handle);
    let version = match address {
        Value::String(address) => tcp::version_of(&address.to_string()),
        Value::Undefined => 6,
        _ => 0,
    };
    let key = format!(
        "{version}:{}:{}",
        js::to_string(address)?,
        js::to_string(port)?
    );
    js::put_value_at(&server, js::site!("_connectionKey"), key.into())?;
    js::next_tick(move || {
        if state.handle.peek().is_undefined() {
            return Ok(Value::Undefined);
        }
        emit!(&server, "listening")
    });
    Ok(())
}

fn refer_to(handle: &Value, is_referenced: bool) -> Completion<()> {
    if matches!(handle, Value::Number(_)) {
        tcp::refer_to(tcp::number(handle), is_referenced);
    } else if is_referenced {
        js::Method::member(handle, js::site!("ref"))?.call(&[], "handle.ref")?;
    } else {
        js::Method::member(handle, js::site!("unref"))?.call(&[], "handle.unref")?;
    }
    Ok(())
}

fn listen_on(server: &Value, address: Option<&str>, port: u16, backlog: u32) -> Completion<()> {
    let state = server_state!(server);
    let (is_only_v6, reuses_port) = (state.is_only_v6.get(), state.reuses_port.get());
    let is_v6 = address.is_some_and(|address| tcp::version_of(address) == 6);
    let place = Place {
        address: address.map_or(Value::Null, Value::from),
        port: u32::from(port).into(),
        family: if is_v6 { 6 } else { 4 }.into(),
        flags: i32::from(is_only_v6).into(),
        ..Place::default()
    };
    if listen_elsewhere(server, &place, backlog)? {
        return Ok(());
    }
    let flags = [is_only_v6, reuses_port];
    let open = |at| tcp::listen((at, port), backlog, listener_of(server), flags);
    let mut own = address.unwrap_or("::");
    let mut handle = open(own);
    // A system without IPv6.
    if address.is_none()
        && let Err(failure) = &handle
        && !js::is_text(&js::get_element_at(failure, 0)?, "EADDRINUSE")
    {
        own = "0.0.0.0";
        handle = open(own);
    }
    serve(server, handle.map(Value::from), &own.into(), &place.port)
}

fn mode_of([readable, writable]: &[Value; 2]) -> u32 {
    let mode = |all: &Value, mode| {
        if js::is_strictly_equal(all, true) {
            mode
        } else {
            0
        }
    };
    mode(readable, 0o444) | mode(writable, 0o222)
}

fn listen_at(server: &Value, path: &Value, all: [Value; 2], backlog: u32) -> Completion<()> {
    let mode = mode_of(&all);
    js::put_value_at(server, js::site!("_pipeName"), path.clone())?;
    let place = Place {
        address: path.clone(),
        port: (-1).into(),
        family: (-1).into(),
        all: Some(all),
        ..Place::default()
    };
    if listen_elsewhere(server, &place, backlog)? {
        return Ok(());
    }
    let path_text = js::to_string(path)?.to_string();
    let handle = tcp::listen_at(&path_text, backlog, mode, listener_of(server));
    serve(server, handle.map(Value::from), path, &place.port)
}

/// Listens to what something else made a socket of. Returns whether `options` says to.
fn listen_to_own(server: &Value, options: &Value, backlog: u32) -> Completion<bool> {
    let state = server_state!(server);
    let fd = js::get_v_at(options, js::site!("fd"))?;
    let mut own = None;
    if is_native_handle(options)? {
        own = Some(options.clone());
    } else if js::ordinary_has_instance(&(&classes()?.server.constructor).into(), options)? {
        let held = hold_any(options)?;
        own = (!held.is_undefined()).then_some(held);
    } else if !matches!(&fd, Value::Number(fd) if fd.get() >= 0.0) {
        return Ok(false);
    }
    state.is_listening.set(true);
    let own = if let Some(own) = own {
        Ok(own)
    } else {
        let place = Place {
            address: Value::Null,
            port: Value::Null,
            family: Value::Null,
            fd: fd.clone(),
            ..Place::default()
        };
        if !fd.is_undefined() && listen_elsewhere(server, &place, backlog)? {
            return Ok(true);
        }
        hold_descriptor(&fd, false)?
    };
    let name = js::get_v_at(options, js::site!("_pipeName"))?;
    js::put_value_at(server, js::site!("_pipeName"), name)?;
    let handle = match own {
        Ok(own) => listen_held(server, &own, backlog)?,
        Err(failure) => Err(failure),
    };
    serve(server, handle, &Value::Undefined, &Value::Undefined)?;
    Ok(true)
}

fn hold_descriptor(fd: &Value, is_packet: bool) -> Completion<Listening> {
    let own = if fd.is_undefined() {
        Value::Undefined
    } else {
        held::hold_given(js::to_int32(fd)?)
    };
    if own.is_undefined() {
        let failure = js::create_array_from_list(["EINVAL".into(), (-22).into()]);
        return Ok(Err(failure.into()));
    }
    handles::native_handle(own, is_packet).map(Ok)
}

/// `_holdDescriptor(fd, isPacket)`: takes a descriptor of the program's. Returns an error if there's
/// none.
pub(super) fn hold_descriptor_of(call: &Call<'_>) -> Completion {
    let own = hold_descriptor(call.borrowed(0), js::to_boolean(call.borrowed(1)))?;
    Ok(own.unwrap_or_else(|failure| failure))
}

/// `_hold(it)`: a descriptor of a socket or a server, for another process, or `undefined`.
pub(super) fn hold(call: &Call<'_>) -> Completion {
    hold_any(call.borrowed(0))
}

fn hold_any(it: &Value) -> Completion {
    let handle = match state_of!(it) {
        Some(state) => state.handle.get(),
        None => tcp::number(&server_state!(it).handle.get()),
    };
    if handle == 0 {
        return Ok(Value::Undefined);
    }
    let own = tcp::hold(handle);
    if matches!(own, Value::Number(_)) {
        return handles::native_handle(own, false);
    }
    Ok(Value::Undefined)
}

/// `_passOn(handle)`: a connection that this process only passes on.
pub(super) fn pass_on(call: &Call<'_>) -> Completion {
    let handle = tcp::number(call.borrowed(0));
    let own = tcp::hold(handle);
    tcp::close_handle(handle, Value::Undefined);
    handles::native_handle(own, false)
}

/// `_bind(address, port, isOnlyV6, { readableAll, writableAll })`: a socket with an address that
/// another process is to listen on, or an error.
pub(super) fn bind(call: &Call<'_>) -> Completion {
    let (address, port) = (call.borrowed(0), js::to_number(call.borrowed(1))?);
    let own = if port < 0.0 {
        let options = call.borrowed(3);
        let all = if options.is_nullish() {
            Default::default()
        } else {
            [
                js::get_v_at(options, js::site!("readableAll"))?,
                js::get_v_at(options, js::site!("writableAll"))?,
            ]
        };
        tcp::hold_path(&js::to_string(address)?.to_string(), mode_of(&all))
    } else {
        let is_only_v6 = js::to_boolean(call.borrowed(2));
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "it's a port"
        )]
        let port = port as u16;
        if address.is_nullish() {
            tcp::hold_bound("::", port, is_only_v6)
                .or_else(|_| tcp::hold_bound("0.0.0.0", port, false))
        } else {
            tcp::hold_bound(&js::to_string(address)?.to_string(), port, is_only_v6)
        }
    };
    match own {
        Ok(own) => handles::native_handle(own, false),
        Err(failure) => Ok(failure),
    }
}

/// `_acceptWith(server, accept)`: gives the connections of a server to a function.
pub(super) fn accept_with(call: &Call<'_>) -> Completion {
    let state = server_state!(call.borrowed(0));
    state.link_value(|it| &it.accept, call.argument(1));
    Ok(Value::Undefined)
}

fn create_socket(call: &Call<'_>) -> Completion {
    super::socket::create(call.borrowed(0))
}

fn listen(call: &Call<'_>) -> Completion {
    let server = call.this;
    let state = server_state!(server);
    let (options, callback) = normalize(call.arguments)?;
    if state.is_listening.get() {
        return Err(js::coded_error(
            ErrorKind::Error,
            "ERR_SERVER_ALREADY_LISTEN",
            "Listen method has been called more than once without closing.",
        ));
    }
    if let Some(callback) = callback {
        js::Method::member(server, js::site!("once"))?
            .call(&[js::string!("listening"), callback], "server.once")?;
    }
    let get = |site| js::get_v_at(&options, site);
    let flag = |site| Ok(js::to_boolean(&js::get_v_at(&options, site)?));
    let reuses_port = flag(js::site!("reusePort"))?;
    state
        .is_exclusive
        .set(reuses_port || flag(js::site!("exclusive"))?);
    state.is_only_v6.set(flag(js::site!("ipv6Only"))?);
    state.reuses_port.set(reuses_port);
    let mut backlog = get(js::site!("backlog"))?;
    if !js::to_boolean(&backlog) {
        let more = call.arguments.iter().skip(1).take(2);
        let own = more.into_iter().find(|it| matches!(it, Value::Number(_)));
        backlog = own.cloned().unwrap_or_default();
    }
    let backlog = if js::to_boolean(&backlog) {
        js::to_uint32(&backlog)?
    } else {
        BACKLOG
    };
    if listen_to_own(server, &options, backlog)? {
        return Ok(server.clone());
    }
    let first = call.borrowed(0);
    let port = get(js::site!("port"))?;
    let has_port = js::has_property_at(&options, js::site!("port"))?;
    let is_left_out =
        first.is_nullish() || first.as_callable().is_some() || (has_port && port.is_nullish());
    let path = get(js::site!("path"))?;
    let is_port = matches!(port, Value::Number(_) | Value::String(_));
    let uses_path = !is_left_out && !is_port && js::to_boolean(&path);
    let all = [
        get(js::site!("readableAll"))?,
        get(js::site!("writableAll"))?,
    ];
    if uses_path {
        let Value::String(path) = &path else {
            return Err(invalid_value("options", &options, "is invalid"));
        };
        if path.to_string().starts_with('\0') && all.iter().any(js::to_boolean) {
            let reason =
                "can not set readableAll or writableAllt to true when path is abstract unix socket";
            return Err(invalid_value("options", &options, reason));
        }
    } else if !is_left_out && !is_port {
        let reason = if has_port || js::has_property_at(&options, js::site!("path"))? {
            "is invalid"
        } else {
            "must have the property \"port\" or \"path\""
        };
        return Err(invalid_value("options", &options, reason));
    }
    let port = if is_left_out || uses_path {
        0
    } else {
        check_port(&port, "options.port")?
    };
    state.is_listening.set(true);
    let signal = get(js::site!("signal"))?;
    if js::to_boolean(&signal) {
        close_with(server, &signal)?;
    }
    if uses_path {
        listen_at(server, &path, all, backlog)?;
        return Ok(server.clone());
    }
    let host = get(js::site!("host"))?;
    if !js::to_boolean(&host) {
        listen_on(server, None, port, backlog)?;
        return Ok(server.clone());
    }
    let host = js::to_string(&host)?.to_string();
    if tcp::version_of(&host) != 0 {
        listen_on(server, Some(&host), port, backlog)?;
        return Ok(server.clone());
    }
    let own = server.clone();
    connect::first_address(&host, move |found| {
        if !state.is_listening.get() {
            return Ok(());
        }
        match found {
            Ok(address) => listen_on(&own, Some(&address), port, backlog),
            Err(error) => {
                state.is_listening.set(false);
                emit!(&own, "error", error).map(drop)
            }
        }
    });
    Ok(server.clone())
}

/// Closes a server once a signal aborts.
fn close_with(server: &Value, signal: &Value) -> Completion<()> {
    let is_aborted = js::get_v_at(signal, js::site!("aborted"))?;
    if js::to_boolean(&is_aborted) {
        let server = server.clone();
        js::next_tick(move || {
            js::Method::member(&server, js::site!("close"))?.call(&[], "server.close")
        });
        return Ok(());
    }
    let captured = js::captured([], [server], []);
    let close = js::function_create(FunctionKind::Method, &js::key!(""), 0, captured, |call| {
        let [server] = call.values();
        js::Method::member(server, js::site!("close"))?.call(&[], "server.close")
    });
    let once = js::object_literal(js::literal![js::key!("once")], [true.into()]);
    js::Method::member(signal, js::site!("addEventListener"))?.call(
        &[js::string!("abort"), close.into(), once.into()],
        "signal.addEventListener",
    )?;
    Ok(())
}

pub(crate) fn close(call: &Call<'_>) -> Completion {
    let (server, callback) = (call.this, call.borrowed(0));
    let state = server_state!(server);
    let handle = state.handle.get();
    if callback.as_callable().is_some() {
        let listener = if handle.is_undefined() {
            let captured = js::captured([], [callback], []);
            js::function_create(FunctionKind::Method, &js::key!(""), 0, captured, |call| {
                let [callback] = call.values();
                let message = "Server is not running.";
                let error = js::coded_error(ErrorKind::Error, "ERR_SERVER_NOT_RUNNING", message);
                js::call(callback, &Value::Undefined, &[error.into_value()])
            })
            .into()
        } else {
            callback.clone()
        };
        js::Method::member(server, js::site!("once"))?
            .call(&[js::string!("close"), listener], "server.once")?;
    }
    state.is_listening.set(false);
    state.link_value(|it| &it.handle, Value::Undefined);
    let shared = state.shared.get();
    if !shared.is_nullish() {
        js::call(&shared, &Value::Undefined, &[])?;
        state.link_value(|it| &it.shared, Value::Undefined);
    }
    close_in_others(server)?;
    match &handle {
        Value::Undefined => emit_close_if_done(server)?,
        Value::Object(_) => {
            js::Method::member(&handle, js::site!("close"))?.call(&[], "handle.close")?;
            emit_close_if_done(server)?;
        }
        _ => {
            let captured = js::captured([], [server], []);
            let done =
                js::function_create(FunctionKind::Method, &js::key!(""), 0, captured, |call| {
                    let [server] = call.values();
                    emit_close_if_done(server)?;
                    Ok(Value::Undefined)
                });
            tcp::close_handle(tcp::number(&handle), done.into());
        }
    }
    Ok(server.clone())
}

/// The lists of the sockets that a server gave to other processes, if there may be any.
fn others(server: &Value) -> Completion<Option<Vec<Value>>> {
    let has_others = js::get_v_at(server, js::site!("_usingWorkers"))?;
    if !js::to_boolean(&has_others) {
        return Ok(None);
    }
    js::create_list_from_array_like(&js::get_v_at(server, js::site!("_workers"))?).map(Some)
}

/// Has the server wait for the sockets that other processes have.
fn close_in_others(server: &Value) -> Completion<()> {
    let Some(lists) = others(server)? else {
        return Ok(());
    };
    // Until all of them have answered.
    count(server, 1.0)?;
    let left = Binding::new(lists.len().into());
    let captured = js::captured([&left], [server], []);
    let on_close = js::function_create(FunctionKind::Method, &js::key!(""), 0, captured, |call| {
        let ([left], [server]) = (call.captures(), call.values());
        let count = js::to_number(&left.value())? - 1.0;
        left.initialize(count.into());
        if count == 0.0 {
            js::put_value_at(server, js::site!("_connections"), 0.into())?;
            emit_close_if_done(server)?;
        }
        Ok(Value::Undefined)
    });
    for list in &lists {
        js::Method::member(list, js::site!("close"))?.call(&[(&on_close).into()], "list.close")?;
    }
    Ok(())
}

fn address(call: &Call<'_>) -> Completion {
    let handle = server_state!(call.this).handle.get();
    let name = || js::get_v_at(call.this, js::site!("_pipeName"));
    match &handle {
        // A closed server still has its path.
        Value::Undefined => {
            let name = name()?;
            Ok(if name.is_undefined() {
                Value::Null
            } else {
                name
            })
        }
        Value::Object(_) => {
            let own = js::get_v_at(&handle, js::site!("address"))?;
            if own.is_undefined() {
                return name();
            }
            let copy = Object::new();
            js::copy_data_properties(&copy, &own, &[])?;
            Ok(copy.into())
        }
        _ => match tcp::local_address(tcp::number(&handle)) {
            None => name(),
            Some(address) => {
                let keys = js::literal![js::key!("address"), js::key!("family"), js::key!("port")];
                let port = u32::from(address.port());
                let ip = address.ip().to_string();
                let values = [ip.into(), family_of(&address).into(), port.into()];
                Ok(js::object_literal(keys, values).into())
            }
        },
    }
}

fn get_connections(call: &Call<'_>) -> Completion {
    let (server, callback) = (call.this, call.argument(0));
    let total = js::get_v_at(server, js::site!("_connections"))?;
    let tell = |callback: Value, total: Value| {
        js::next_tick(move || js::call(&callback, &Value::Undefined, &[Value::Null, total]));
    };
    // The others know of the connections that they were given.
    let lists = others(server)?.unwrap_or_default();
    if lists.is_empty() {
        tell(callback, total);
        return Ok(server.clone());
    }
    let left = Binding::new(lists.len().into());
    let total = Binding::new(total);
    let captured = js::captured([&left, &total], [&callback], []);
    let on_count = js::function_create(FunctionKind::Method, &js::key!(""), 2, captured, |call| {
        let ([left, total], [callback]) = (call.captures(), call.values());
        let (error, callback) = (call.argument(0), callback.clone());
        if js::to_boolean(&error) {
            left.initialize((-1).into());
            js::next_tick(move || js::call(&callback, &Value::Undefined, &[error]));
            return Ok(Value::Undefined);
        }
        let sum = js::to_number(&total.value())? + js::to_number(call.borrowed(1))?;
        total.initialize(sum.into());
        let count = js::to_number(&left.value())? - 1.0;
        left.initialize(count.into());
        if count == 0.0 {
            let arguments = [Value::Null, sum.into()];
            js::next_tick(move || js::call(&callback, &Value::Undefined, &arguments));
        }
        Ok(Value::Undefined)
    });
    for list in &lists {
        js::Method::member(list, js::site!("getConnections"))?
            .call(&[(&on_count).into()], "list.getConnections")?;
    }
    Ok(server.clone())
}

/// `_setupWorker(list)`: adds a list of the sockets that another process has.
fn set_up_worker(call: &Call<'_>) -> Completion {
    let (server, list) = (call.this, call.borrowed(0));
    js::put_value_at(server, js::site!("_usingWorkers"), true.into())?;
    let workers = js::get_v_at(server, js::site!("_workers"))?;
    js::Method::member(&workers, js::site!("push"))?
        .call(std::slice::from_ref(list), "_workers.push")?;
    let captured = js::captured([], [&workers, list], []);
    let on_exit = js::function_create(FunctionKind::Method, &js::key!(""), 0, captured, |call| {
        let [workers, list] = call.values();
        let index = js::Method::member(workers, js::site!("indexOf"))?
            .call(std::slice::from_ref(list), "_workers.indexOf")?;
        js::Method::member(workers, js::site!("splice"))?
            .call(&[index, 1.into()], "_workers.splice")?;
        Ok(Value::Undefined)
    });
    js::Method::member(list, js::site!("once"))?
        .call(&[js::string!("exit"), on_exit.into()], "list.once")?;
    Ok(Value::Undefined)
}

fn refer(call: &Call<'_>, is_referenced: bool) -> Completion {
    let state = server_state!(call.this);
    state.is_unreferenced.set(!is_referenced);
    let handle = state.handle.get();
    if !handle.is_undefined() {
        refer_to(&handle, is_referenced)?;
    }
    Ok(call.this.clone())
}

fn dispose(call: &Call<'_>) -> Completion {
    let done = js::Deferred::default();
    if server_state!(call.this).handle.peek().is_undefined() {
        done.resolve(Value::Undefined);
        return Ok(done.promise());
    }
    let promise = done.promise();
    let close = js::native_closure("", move |call| {
        let error = call.argument(0);
        if js::to_boolean(&error) {
            done.reject(error);
        } else {
            done.resolve(Value::Undefined);
        }
        Ok(Value::Undefined)
    });
    js::Method::member(call.this, js::site!("close"))?.call(&[close], "server.close")?;
    Ok(promise)
}

pub(super) fn make_class() -> Completion<Class> {
    let parent = events::class()?;
    let (constructor, prototype) = js::native_class("Server", 2, Some(&parent), construct)?;
    define_methods(
        &prototype,
        &[
            ("_createSocket", 1, create_socket),
            ("listen", 0, listen),
            ("address", 0, address),
            ("getConnections", 1, get_connections),
            ("close", 1, close),
            ("_setupWorker", 1, set_up_worker),
            ("ref", 0, |call| refer(call, true)),
            ("unref", 0, |call| refer(call, false)),
        ],
    );
    prototype.define_accessor(
        "listening",
        |call| {
            let state = js::instance_behind::<ServerState>(&js::get_v_at(
                call.this,
                js::site!(symbol super::state::SERVER_STATE.with(Clone::clone)),
            )?);
            Ok(state
                .is_some_and(|it| !it.handle.peek().is_undefined())
                .into())
        },
        None,
        Attributes {
            writable: false,
            ..Attributes::ALL
        },
    );
    let dispose = js::native_method("", 0, dispose);
    prototype.define_value(Symbol::async_dispose(), dispose, Attributes::ALL);
    Ok(Class {
        constructor,
        prototype,
    })
}
