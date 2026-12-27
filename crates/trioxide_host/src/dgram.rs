//! `node:dgram`, over UDP sockets on Tokio.
//!
//! As in Node, sockets are ordinary objects that call their own `bind`, `send`, `close` and `emit`
//! by name.

mod state;

use std::rc::Rc;

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, Instance, Object, Symbol, Throw, Value,
};

use self::state::{Binding, Connecting, SocketState, socket_state};
use crate::{
    buffer,
    common::{closure, is_function, made_by},
    dns,
    errors::{
        check_function, check_integer, check_number, check_string, describe, describe_received,
        described, failed_call, invalid_type,
    },
    events, handles, held, optional,
    udp::{self, Handle, Name, Outcome, Place, Setting, Sharing},
};

const VIEWS: &str = "of type string or an instance of Buffer, TypedArray, or DataView";
const LARGEST_SIZE: f64 = u32::MAX as f64;

/// Listeners that all sockets share.
struct Shared {
    /// The two that `bind` adds for the callback it's given.
    on_bound: Value,
    on_not_bound: Value,
    /// The two for what waits until a socket is bound.
    run_waiting: Value,
    drop_waiting: Value,
}

fn shared() -> Rc<Shared> {
    thread_local!(static SHARED: Rc<Shared> = Rc::new(Shared {
        on_bound: js::native_method("onListening", 0, on_bound),
        on_not_bound: js::native_method("removeListeners", 0, on_not_bound),
        run_waiting: js::native_method("onListenSuccess", 0, run_waiting),
        drop_waiting: js::native_method("onListenError", 0, drop_waiting),
    }));
    SHARED.with(Clone::clone)
}

macro_rules! emit {
    ($socket:expr, $name:literal $(, $argument:expr)*) => {
        js::Method::member($socket, js::site!("emit"))?
            .call(&[js::string!($name) $(, $argument)*], "socket.emit")
    };
}

/// `socket.on(event, listener)`, or another method that takes the same.
macro_rules! listen {
    ($socket:expr, $method:literal, $event:expr, $listener:expr) => {
        js::Method::member($socket, js::site!($method))?
            .call(&[$event, $listener.clone()], concat!("socket.", $method))?
    };
}

fn error(kind: ErrorKind, code: &str, message: &str) -> Throw {
    js::coded_error(kind, code, message)
}

fn not_running() -> Throw {
    error(
        ErrorKind::Error,
        "ERR_SOCKET_DGRAM_NOT_RUNNING",
        "Not running",
    )
}

fn is_connected() -> Throw {
    let code = "ERR_SOCKET_DGRAM_IS_CONNECTED";
    error(ErrorKind::Error, code, "Already connected")
}

fn not_connected() -> Throw {
    let code = "ERR_SOCKET_DGRAM_NOT_CONNECTED";
    error(ErrorKind::Error, code, "Not connected")
}

fn check_open(state: &Instance<SocketState>) -> Completion<()> {
    if state.is_open.get() {
        Ok(())
    } else {
        Err(not_running())
    }
}

/// A Number or a text of one, from 1 to 65535.
fn check_port(port: &Value) -> Completion<u16> {
    let is_number = match port {
        Value::Number(_) => true,
        Value::String(text) => !text.to_string().trim().is_empty(),
        _ => false,
    };
    if is_number && let Some(port) = port_of(js::to_number(port)?).filter(|port| *port != 0) {
        return Ok(port);
    }
    let message = format!(
        "Port should be > 0 and < 65536.{}.",
        describe_received(port)?
    );
    Err(error(ErrorKind::Range, "ERR_SOCKET_BAD_PORT", &message))
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "checked before"
)]
fn port_of(number: f64) -> Option<u16> {
    let is_port = number.fract() == 0.0 && (0.0..=65535.0).contains(&number);
    is_port.then_some(number as u16)
}

/// The error of an operation at an address, which Node names in its message.
fn address_error(failure: &Value, syscall: &str, address: &Value, port: &Value) -> Completion {
    let code = js::get_element_at(failure, 0)?;
    let mut text = format!("{syscall} {}", js::to_string(&code)?);
    if js::to_boolean(port) && js::to_number(port)? > 0.0 {
        text = format!(
            "{text} {}:{}",
            js::to_string(address)?,
            js::to_string(port)?
        );
    } else if js::to_boolean(address) {
        text = format!("{text} {}", js::to_string(address)?);
    }
    let error = js::error_object(ErrorKind::Error, &text);
    for (name, value) in [
        ("errno", js::get_element_at(failure, 1)?),
        ("code", code),
        ("syscall", syscall.into()),
        ("address", address.clone()),
    ] {
        error.define_value(name, value, Attributes::ALL);
    }
    if js::to_boolean(port) {
        error.define_value("port", port.clone(), Attributes::ALL);
    }
    Ok(error.into())
}

/// The error of a call of the system for a socket.
fn call_error(failure: &Value, syscall: &str) -> Completion {
    failed_call(failure, syscall, Value::Undefined, Value::Undefined)
}

/// Throws the error of a call of the system, if it had one.
fn checked<T>(result: Outcome<T>, syscall: &str) -> Completion<T> {
    match result {
        Ok(value) => Ok(value),
        Err(failure) => Err(Throw::new(call_error(&failure, syscall)?)),
    }
}

/// A listener for `callback`, which takes nothing.
fn later(callback: impl FnOnce() -> Completion + 'static) {
    js::next_tick(callback);
}

/// `new Socket(type, listener)`.
fn construct(call: &Call<'_>) -> Completion {
    let made = made_by(call, &class()?)?;
    start(&made, call.borrowed(0), call.borrowed(1))?;
    Ok(made)
}

/// `createSocket(type, listener)`.
fn create_socket(call: &Call<'_>) -> Completion {
    js::evaluate_new(&class()?.into(), call.arguments, "Socket")
}

/// Does what the constructor does for a new socket.
fn start(socket: &Value, given: &Value, listener: &Value) -> Completion<()> {
    events::start(socket, &Value::Undefined)?;
    let empty = Value::Undefined;
    let has_options = given.as_object().is_some_and(|it| !it.is_callable());
    let get = |site| {
        if has_options {
            js::get_v_at(given, site)
        } else {
            Ok(empty.clone())
        }
    };
    let kind = if has_options {
        js::get_v_at(given, js::site!("type"))?
    } else {
        given.clone()
    };
    let is_on = |value: Completion| value.map(|value| js::to_boolean(&value));
    let state = SocketState::default();
    state.is_only_v6.set(is_on(get(js::site!("ipv6Only")))?);
    let mut lookup = get(js::site!("lookup"))?;
    if lookup.is_undefined() {
        lookup = js::get_v_at(&dns::exports_object()?.into(), js::site!("lookup"))?;
    }
    let receive_size = get(js::site!("recvBufferSize"))?;
    state
        .reuses_address
        .set(is_on(get(js::site!("reuseAddr")))?);
    state.reuses_port.set(is_on(get(js::site!("reusePort")))?);
    let send_size = get(js::site!("sendBufferSize"))?;
    let signal = get(js::site!("signal"))?;
    for (size, name, own) in [
        (receive_size, "options.recvBufferSize", &state.receive_size),
        (send_size, "options.sendBufferSize", &state.send_size),
    ] {
        if js::to_boolean(&size) {
            own.set(check_integer(&size, name, 0.0, LARGEST_SIZE)?);
        }
    }
    check_function(&lookup, "lookup")?;
    let is_v4 = js::is_strictly_equal(&kind, &js::string!("udp4"));
    if !is_v4 && !js::is_strictly_equal(&kind, &js::string!("udp6")) {
        return Err(error(
            ErrorKind::Type,
            "ERR_SOCKET_BAD_TYPE",
            "Bad socket type specified. Valid types are: udp4, udp6",
        ));
    }
    js::put_value_at(socket, js::site!("type"), kind)?;
    if is_function(listener) {
        listen!(socket, "on", js::string!("message"), listener);
    }
    state.is_v4.set(is_v4);
    state.is_open.set(true);
    state.is_referenced.set(true);
    let state = state.put_into(socket);
    state.link_value(|it| &it.lookup, lookup);
    if signal.is_undefined() {
        return Ok(());
    }
    close_with(socket, &signal)
}

/// Closes a socket once a signal aborts.
fn close_with(socket: &Value, signal: &Value) -> Completion<()> {
    if signal.as_object().is_none_or(Object::is_callable)
        || !js::has_property(signal, &js::string!("aborted"))?
    {
        let expected = "an instance of AbortSignal";
        return Err(invalid_type("options.signal", expected, signal));
    }
    let abort = closure("onAborted", [socket], |call| {
        let [socket] = call.values();
        if socket_state!(socket).is_open.get() {
            js::Method::member(socket, js::site!("close"))?.call(&[], "socket.close")?;
        }
        Ok(Value::Undefined)
    });
    if js::to_boolean(&js::get_v_at(signal, js::site!("aborted"))?) {
        js::call(&abort, socket, &[])?;
        return Ok(());
    }
    let listening = events::on_abort(signal, abort)?;
    let dispose = closure("", [&listening], |call| {
        let [listening] = call.values();
        events::dispose(listening)
    });
    listen!(socket, "once", js::string!("close"), dispose);
    Ok(())
}

/// Finds the address of a host, or that of this computer without one, with the function that the
/// socket was given.
fn look_up(state: &Instance<SocketState>, host: &Value, found: Value) -> Completion<()> {
    let (own, family) = if state.is_v4.get() {
        (js::string!("127.0.0.1"), 4)
    } else {
        (js::string!("::1"), 6)
    };
    let host = if js::to_boolean(host) {
        host.clone()
    } else {
        own
    };
    let lookup = state.lookup.get();
    js::call(&lookup, &Value::Undefined, &[host, family.into(), found])?;
    Ok(())
}

/// Makes the system's socket.
fn open(state: &Instance<SocketState>, ip: &str, port: Option<u16>) -> Outcome<()> {
    let sharing = Sharing {
        reuses_address: state.reuses_address.get(),
        reuses_port: state.reuses_port.get(),
        is_only_v6: state.is_only_v6.get(),
    };
    take(state, udp::bind(Place { ip, port }, sharing)?);
    Ok(())
}

fn take(state: &Instance<SocketState>, own: Rc<Handle>) {
    if !state.is_referenced.get() {
        own.refer(false);
    }
    if let Some(old) = state.handle.replace(Some(own)) {
        old.close();
    }
}

/// Uses a socket that has an address, by its number in [`held`].
fn start_with(socket: &Value, id: &Value, on_close: Value) -> Completion<()> {
    let state = socket_state!(socket);
    match udp::bind_held(id)? {
        Ok(own) => {
            state.link_value(|it| &it.on_close, on_close);
            take(&state, own);
            receive(socket)
        }
        Err(failure) => {
            state.binding.set(Binding::None);
            emit!(socket, "error", call_error(&failure, "open")?)?;
            Ok(())
        }
    }
}

/// Has the process that started this one bind a socket, if they are of a `node:cluster`.
fn bind_elsewhere(
    socket: &Value,
    [address, port, descriptor]: [Value; 3],
    is_exclusive: bool,
) -> Completion<bool> {
    let cluster = optional::part(&js::text!("cluster"));
    if cluster.is_undefined() || is_exclusive {
        return Ok(false);
    }
    let is_worker = js::get_v_at(&cluster, js::site!("isWorker"))?;
    if !js::is_strictly_equal(&is_worker, true) {
        return Ok(false);
    }
    let state = socket_state!(socket);
    let flags = i32::from(state.is_only_v6.get()) | (i32::from(state.reuses_address.get()) << 2);
    let query = Object::new();
    for (name, value) in [
        ("address", address),
        ("port", port),
        ("fd", descriptor),
        ("addressType", js::get_v_at(socket, js::site!("type"))?),
        ("flags", flags.into()),
    ] {
        query.define_value(name, value, Attributes::ALL);
    }
    let callback = closure("", [socket], |call| {
        let [socket] = call.values();
        let (error, own) = (call.borrowed(0), call.borrowed(1));
        let state = socket_state!(socket);
        if js::to_boolean(error) {
            state.binding.set(Binding::None);
            emit!(socket, "error", error.clone())?;
        } else if state.is_open.get() {
            start_with(socket, &handles::id_of(own)?, call.argument(2))?;
        } else {
            js::Method::member(own, js::site!("close"))?.call(&[], "handle.close")?;
        }
        Ok(Value::Undefined)
    });
    js::Method::member(&cluster, js::site!("_getServer"))?.call(
        &[socket.clone(), query.into(), callback],
        "cluster._getServer",
    )?;
    Ok(true)
}

/// Starts to receive packets.
fn receive(socket: &Value) -> Completion<()> {
    let state = socket_state!(socket);
    state.binding.set(Binding::Bound);
    let received = closure("", [socket], |call| {
        let [socket] = call.values();
        let data = call.borrowed(0);
        if data.is_undefined() {
            return emit!(socket, "error", call_error(call.borrowed(1), "recvmsg")?);
        }
        let size = js::with_bytes(data, <[u8]>::len).unwrap_or(0);
        let from = address_of([call.argument(1), call.argument(2), call.argument(3)]);
        from.define_value("size", size, Attributes::ALL);
        emit!(socket, "message", data.clone(), from.into())
    });
    if let Some(own) = &*state.handle.borrow() {
        udp::receive(own, received);
    }
    for (size, is_receiving) in [(&state.receive_size, true), (&state.send_size, false)] {
        if size.get() > 0.0 {
            buffer_size(&state, size.get(), is_receiving)?;
        }
    }
    emit!(socket, "listening")?;
    Ok(())
}

fn address_of([address, family, port]: Name) -> Object {
    let keys = js::literal![js::key!("address"), js::key!("family"), js::key!("port")];
    js::object_literal(keys, [address, family, port])
}

/// Sets the size of what the system keeps for a socket, unless it's 0. Returns the size.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "it's checked"
)]
fn buffer_size(state: &Instance<SocketState>, size: f64, is_receiving: bool) -> Completion {
    if size.fract() != 0.0 || !(0.0..=LARGEST_SIZE).contains(&size) {
        return Err(error(
            ErrorKind::Type,
            "ERR_SOCKET_BAD_BUFFER_SIZE",
            "Buffer size must be a positive integer",
        ));
    }
    let failure = match state.of_handle(|own| own.buffer_size(size as usize, is_receiving)) {
        Ok(size) => return Ok(size.into()),
        Err(failure) => failure,
    };
    let code = js::get_element_at(&failure, 0)?;
    let syscall = if is_receiving {
        "uv_recv_buffer_size"
    } else {
        "uv_send_buffer_size"
    };
    let info = Object::new();
    for (name, value) in [
        ("errno", js::get_element_at(&failure, 1)?),
        (
            "message",
            describe(&js::to_string(&code)?.to_string()).into(),
        ),
        ("code", code),
        ("syscall", syscall.into()),
    ] {
        info.define_value(name, value, Attributes::ALL);
    }
    let prefix = "Could not get or set buffer size";
    Err(Throw::new(described(
        "ERR_SOCKET_BUFFER_SIZE",
        prefix,
        &info.into(),
    )?))
}

/// Does something once a socket is bound, or never if that fails.
fn wait(socket: &Value, state: &Instance<SocketState>, action: Value) -> Completion<()> {
    if state.waiting.borrow().is_none() {
        state.waiting.replace(Some(Vec::new()));
        let shared = shared();
        let monitor = events::error_monitor();
        listen!(socket, "once", monitor, shared.drop_waiting);
        listen!(socket, "once", js::string!("listening"), shared.run_waiting);
    }
    if let Some(waiting) = &mut *state.waiting.borrow_mut() {
        waiting.push(action);
    }
    Ok(())
}

fn run_waiting(call: &Call<'_>) -> Completion {
    let shared = shared();
    let monitor = events::error_monitor();
    listen!(call.this, "removeListener", monitor, shared.drop_waiting);
    let waiting = socket_state!(call.this).waiting.take();
    for action in waiting.unwrap_or_default() {
        js::call(&action, &Value::Undefined, &[])?;
    }
    Ok(Value::Undefined)
}

fn drop_waiting(call: &Call<'_>) -> Completion {
    let shared = shared();
    let listening = js::string!("listening");
    listen!(call.this, "removeListener", listening, shared.run_waiting);
    let _dropped = socket_state!(call.this).waiting.take();
    Ok(Value::Undefined)
}

fn on_not_bound(call: &Call<'_>) -> Completion {
    let shared = shared();
    let failed = js::string!("error");
    listen!(call.this, "removeListener", failed, shared.on_not_bound);
    let listening = js::string!("listening");
    listen!(call.this, "removeListener", listening, shared.on_bound);
    Ok(Value::Undefined)
}

fn on_bound(call: &Call<'_>) -> Completion {
    on_not_bound(call)?;
    let state = socket_state!(call.this);
    let callback = state.on_bound.get();
    state.link_value(|it| &it.on_bound, Value::Undefined);
    js::call(&callback, call.this, &[])
}

/// `bind(port, address, callback)`, `bind(options, callback)` or `bind(handle)`.
fn bind(call: &Call<'_>) -> Completion {
    let socket = call.this;
    let state = socket_state!(socket);
    check_open(&state)?;
    if state.binding.get() != Binding::None {
        let code = "ERR_SOCKET_ALREADY_BOUND";
        return Err(error(ErrorKind::Error, code, "Socket is already bound"));
    }
    state.binding.set(Binding::Started);
    if let Some(callback) = call.arguments.last().filter(|it| is_function(it)) {
        state.link_value(|it| &it.on_bound, callback.clone());
        let shared = shared();
        listen!(socket, "on", js::string!("error"), shared.on_not_bound);
        listen!(socket, "on", js::string!("listening"), shared.on_bound);
    }
    let mut is_exclusive = state.reuses_port.get();
    let (mut port, mut address) = (call.argument(0), call.argument(1));
    if port.as_object().is_some_and(|it| !it.is_callable()) {
        let options = port;
        if handles::is_native_handle(&options)? {
            start_with(socket, &handles::id_of(&options)?, Value::Undefined)?;
            return Ok(socket.clone());
        }
        let exclusive = js::to_boolean(&js::get_v_at(&options, js::site!("exclusive"))?);
        let descriptor = js::get_v_at(&options, js::site!("fd"))?;
        if let Value::Number(number) = &descriptor
            && js::is_integer(number.get())
            && number.get() > 0.0
        {
            let query = [Value::Null, Value::Null, descriptor.clone()];
            if bind_elsewhere(socket, query, exclusive)? {
                return Ok(socket.clone());
            }
            let id = held::hold_given(js::to_int32(&descriptor)?);
            if id.is_undefined() {
                return Err(Throw::new(call_error(&udp::not_valid(), "open")?));
            }
            start_with(socket, &id, Value::Undefined)?;
            return Ok(socket.clone());
        }
        is_exclusive |= exclusive;
        address = js::get_v_at(&options, js::site!("address"))?;
        port = js::get_v_at(&options, js::site!("port"))?;
    } else if is_function(&address) {
        address = Value::Undefined;
    }
    if is_function(&port) || !js::to_boolean(&port) {
        port = 0.into();
    }
    if !js::to_boolean(&address) {
        address = if state.is_v4.get() { "0.0.0.0" } else { "::" }.into();
    }
    let found = closure("", [socket, &port, &is_exclusive.into()], |call| {
        let [socket, port, is_exclusive] = call.values();
        bind_at(socket, port, js::to_boolean(is_exclusive), call)?;
        Ok(Value::Undefined)
    });
    look_up(&state, &address, found)?;
    Ok(socket.clone())
}

/// Binds a socket once the address is known, which `call` was given.
fn bind_at(socket: &Value, port: &Value, is_exclusive: bool, call: &Call<'_>) -> Completion<()> {
    let state = socket_state!(socket);
    if !state.is_open.get() {
        return Ok(());
    }
    let (error, ip) = (call.borrowed(0), call.borrowed(1));
    if js::to_boolean(error) {
        state.binding.set(Binding::None);
        emit!(socket, "error", error.clone())?;
        return Ok(());
    }
    if bind_elsewhere(
        socket,
        [ip.clone(), port.clone(), (-1).into()],
        is_exclusive,
    )? {
        return Ok(());
    }
    // Joining a group has made one.
    let is_made = state.handle.borrow().is_some();
    if !is_made {
        let number = port_of(js::to_number(port)?);
        if let Err(failure) = open(&state, &js::to_string(ip)?.to_string(), number) {
            state.binding.set(Binding::None);
            emit!(socket, "error", address_error(&failure, "bind", ip, port)?)?;
            return Ok(());
        }
    }
    receive(socket)
}

/// Binds a socket that is about to send to any port.
fn bind_to_any(socket: &Value) -> Completion<()> {
    let keys = js::literal![js::key!("port"), js::key!("exclusive")];
    let options = js::object_literal(keys, [0.into(), true.into()]);
    js::Method::member(socket, js::site!("bind"))?
        .call(&[options.into(), Value::Null], "socket.bind")?;
    Ok(())
}

/// `connect(port, address, callback)`.
fn connect(call: &Call<'_>) -> Completion {
    let port = check_port(call.borrowed(0))?;
    let (mut address, mut callback) = (call.argument(1), call.argument(2));
    if is_function(&address) {
        callback = std::mem::replace(&mut address, "".into());
    } else if address.is_nullish() {
        address = "".into();
    }
    check_string(&address, "address")?;
    let state = socket_state!(call.this);
    if state.connecting.get() != Connecting::None {
        return Err(is_connected());
    }
    state.connecting.set(Connecting::Started);
    if state.binding.get() == Binding::None {
        bind_to_any(call.this)?;
    }
    let values = [call.this, &u32::from(port).into(), &address, &callback];
    let run = closure("", values, |call| {
        let [socket, port, address, callback] = call.values();
        if js::to_boolean(callback) {
            listen!(socket, "once", js::string!("connect"), callback);
        }
        let found = closure("", [socket, port, address, callback], connect_at);
        look_up(&socket_state!(socket), address, found)?;
        Ok(Value::Undefined)
    });
    if state.binding.get() == Binding::Bound {
        js::call(&run, &Value::Undefined, &[])?;
    } else {
        wait(call.this, &state, run)?;
    }
    Ok(Value::Undefined)
}

/// Connects a socket once the address is known.
fn connect_at(call: &Call<'_>) -> Completion {
    let [socket, port, address, callback] = call.values();
    let state = socket_state!(socket);
    if !state.is_open.get() {
        return Ok(Value::Undefined);
    }
    let mut error = call.argument(0);
    if !js::to_boolean(&error) {
        let ip = js::to_string(call.borrowed(1))?.to_string();
        let to = Place {
            ip: &ip,
            port: port_of(js::to_number(port)?),
        };
        error = match state.of_handle(|own| own.connect(Some(to))) {
            Ok(()) => Value::Undefined,
            Err(failure) => address_error(&failure, "connect", address, port)?,
        };
    }
    let is_failed = js::to_boolean(&error);
    state.connecting.set(if is_failed {
        Connecting::None
    } else {
        Connecting::Done
    });
    let (socket, callback) = (socket.clone(), callback.clone());
    later(move || {
        if !is_failed {
            emit!(&socket, "connect")
        } else if js::to_boolean(&callback) {
            let name = js::string!("connect");
            listen!(&socket, "removeListener", name, callback);
            js::call(&callback, &Value::Undefined, &[error])
        } else {
            emit!(&socket, "error", error)
        }
    });
    Ok(Value::Undefined)
}

/// `disconnect()`.
fn disconnect(call: &Call<'_>) -> Completion {
    let state = socket_state!(call.this);
    if state.connecting.get() != Connecting::Done {
        return Err(not_connected());
    }
    checked(state.of_handle(|own| own.connect(None)), "connect")?;
    state.connecting.set(Connecting::None);
    Ok(Value::Undefined)
}

/// Any Number.
fn check_any_number(value: &Value, name: &str) -> Completion<()> {
    if let Value::Number(_) = value {
        return Ok(());
    }
    check_number(value, name, f64::NEG_INFINITY, f64::INFINITY).map(|_| ())
}

/// `sendto(buffer, offset, length, port, address, callback)`.
fn send_to(call: &Call<'_>) -> Completion {
    check_any_number(call.borrowed(1), "offset")?;
    check_any_number(call.borrowed(2), "length")?;
    check_any_number(call.borrowed(3), "port")?;
    check_string(call.borrowed(4), "address")?;
    let arguments: Vec<_> = (0..6).map(|index| call.argument(index)).collect();
    js::Method::member(call.this, js::site!("send"))?.call(&arguments, "socket.send")?;
    Ok(Value::Undefined)
}

fn size_of(view: &Value) -> usize {
    js::with_bytes(view, <[u8]>::len).unwrap_or(0)
}

fn is_view(value: &Value) -> bool {
    js::viewed_part(value).is_some()
}

fn bytes_of(text: &js::JsString) -> Value {
    buffer::create(buffer::encode(text, buffer::Encoding::Utf8))
}

/// The part of a message that a program gives by its offset and length.
fn part_of(data: &Value, offset: &Value, length: &Value) -> Completion {
    let made;
    let data = match data {
        Value::String(text) => {
            made = bytes_of(text);
            &made
        }
        view if is_view(view) => view,
        other => return Err(invalid_type("buffer", VIEWS, other)),
    };
    let (offset, length) = (js::to_uint32(offset)?, js::to_uint32(length)?);
    let size = size_of(data);
    let outside = if offset as usize > size {
        Some("offset")
    } else if offset as usize + length as usize > size {
        Some("length")
    } else {
        None
    };
    if let Some(name) = outside {
        let message = format!("\"{name}\" is outside of buffer bounds");
        return Err(error(
            ErrorKind::Range,
            "ERR_BUFFER_OUT_OF_BOUNDS",
            &message,
        ));
    }
    let start = js::to_number(&js::get_v_at(data, js::site!("byteOffset"))?)? + f64::from(offset);
    let whole = js::get_v_at(data, js::site!("buffer"))?;
    js::Method::member(&buffer::constructor().into(), js::site!("from"))?
        .call(&[whole, start.into(), length.into()], "Buffer.from")
}

/// The parts of a message.
fn parts_of(data: &Value) -> Completion<Vec<Value>> {
    match data {
        Value::String(text) => Ok(vec![bytes_of(text)]),
        view if is_view(view) => Ok(vec![view.clone()]),
        list if js::is_array(list)? => {
            let parts = js::create_list_from_array_like(list)?;
            let parts: Vec<_> = parts
                .into_iter()
                .map(|part| match &part {
                    Value::String(text) => bytes_of(text),
                    _ => part,
                })
                .collect();
            if parts.iter().all(is_view) {
                Ok(parts)
            } else {
                Err(invalid_type("buffer list arguments", VIEWS, data))
            }
        }
        other => Err(invalid_type("buffer", VIEWS, other)),
    }
}

/// A message, where to send it and what to call then.
struct Message {
    data: Value,
    port: Value,
    address: Value,
    callback: Value,
}

impl Message {
    /// Reads the arguments of `send`, some of which may be left out.
    fn read(call: &Call<'_>, is_connected_to_one: bool) -> Completion<Self> {
        let data = call.borrowed(0);
        let (offset, length) = (call.borrowed(1), call.borrowed(2));
        let mut own = Self {
            data: data.clone(),
            port: call.argument(3),
            address: call.argument(4),
            callback: call.argument(5),
        };
        let has_port = js::to_boolean(&own.port) && !is_function(&own.port);
        if is_connected_to_one {
            if let Value::Number(_) = length {
                own.data = part_of(data, offset, length)?;
                if is_function(&own.port) {
                    own.callback = std::mem::take(&mut own.port);
                }
            } else {
                own.callback = offset.clone();
            }
            if js::to_boolean(&own.port) || js::to_boolean(&own.address) {
                return Err(is_connected());
            }
        } else if js::to_boolean(&own.address) || has_port {
            own.data = part_of(data, offset, length)?;
        } else {
            own.callback = std::mem::replace(&mut own.port, offset.clone());
            own.address = length.clone();
        }
        Ok(own)
    }
}

/// `send(message, offset, length, port, address, callback)`, where the message can be a list, and
/// all but the message can be left out.
fn send(call: &Call<'_>) -> Completion {
    let state = socket_state!(call.this);
    let is_direct = state.connecting.get() == Connecting::Done;
    let Message {
        data,
        mut port,
        mut address,
        mut callback,
    } = Message::read(call, is_direct)?;
    let parts = parts_of(&data)?;
    if !is_direct {
        port = u32::from(check_port(&port)?).into();
    }
    if !is_function(&callback) {
        callback = Value::Undefined;
    }
    if is_function(&address) {
        callback = std::mem::take(&mut address);
    } else if !address.is_nullish() {
        check_string(&address, "address")?;
    }
    check_open(&state)?;
    if state.binding.get() == Binding::None {
        bind_to_any(call.this)?;
    }
    let list = js::create_array_from_list(parts.iter().cloned()).into();
    if state.binding.get() != Binding::Bound {
        let values = [call.this, &list, &port, &address, &callback];
        let action = closure("", values, |call| {
            let [socket, list, port, address, callback] = call.values();
            let arguments = [list, port, address, callback].map(Clone::clone);
            js::Method::member(socket, js::site!("send"))?.call(&arguments, "socket.send")
        });
        wait(call.this, &state, action)?;
        return Ok(Value::Undefined);
    }
    if is_direct {
        transmit(call.this, &list, None, [&address, &port, &callback])?;
        return Ok(Value::Undefined);
    }
    let values = [call.this, &list, &address, &port, &callback];
    let found = closure("", values, |call| {
        let [socket, list, address, port, callback] = call.values();
        let error = call.argument(0);
        if js::to_boolean(&error) {
            let (socket, callback) = (socket.clone(), callback.clone());
            later(move || {
                if callback.is_undefined() {
                    emit!(&socket, "error", error)
                } else {
                    js::call(&callback, &Value::Undefined, &[error])
                }
            });
        } else if socket_state!(socket).is_open.get() {
            let ip = js::to_string(call.borrowed(1))?.to_string();
            transmit(socket, list, Some(&ip), [address, port, callback])?;
        }
        Ok(Value::Undefined)
    });
    look_up(&state, &address, found)?;
    Ok(Value::Undefined)
}

/// Sends the parts of a message as a packet.
fn transmit(
    socket: &Value,
    list: &Value,
    ip: Option<&str>,
    [address, port, callback]: [&Value; 3],
) -> Completion<()> {
    let mut bytes = Vec::new();
    for part in js::create_list_from_array_like(list)? {
        js::with_bytes(&part, |part| bytes.extend_from_slice(part));
    }
    let size = bytes.len().into();
    let finish = closure("", [callback, &size, address, port], |call| {
        let [callback, size, address, port] = call.values();
        if callback.is_undefined() {
            return Ok(Value::Undefined);
        }
        let failure = call.borrowed(0);
        let given = if failure.is_undefined() {
            vec![Value::Null, size.clone()]
        } else {
            vec![address_error(failure, "send", address, port)?]
        };
        js::call(callback, &Value::Undefined, &given)?;
        Ok(Value::Undefined)
    });
    let to = match ip {
        Some(ip) => Some(Place {
            ip,
            port: port_of(js::to_number(port)?),
        }),
        None => None,
    };
    let state = socket_state!(socket);
    let own = state.handle.borrow().clone();
    let sent = match own {
        Some(own) => udp::send(&own, bytes, to, finish.clone()),
        None => Some(Err(udp::not_open())),
    };
    if let Some(result) = sent {
        let failure = result.err().unwrap_or_default();
        later(move || js::call(&finish, &Value::Undefined, &[failure]));
    }
    Ok(())
}

/// `close(callback)`.
fn close(call: &Call<'_>) -> Completion {
    let state = socket_state!(call.this);
    let callback = call.borrowed(0);
    if is_function(callback) {
        listen!(call.this, "on", js::string!("close"), callback);
    }
    if let Some(waiting) = &mut *state.waiting.borrow_mut() {
        waiting.push(closure("", [call.this], |call| {
            let [socket] = call.values();
            js::Method::member(socket, js::site!("close"))?.call(&[], "socket.close")
        }));
        return Ok(call.this.clone());
    }
    check_open(&state)?;
    state.is_open.set(false);
    if let Some(own) = state.handle.take() {
        own.close();
    }
    let on_close = state.on_close.get();
    if !on_close.is_nullish() {
        js::call(&on_close, &Value::Undefined, &[])?;
    }
    let socket = call.this.clone();
    later(move || emit!(&socket, "close"));
    Ok(call.this.clone())
}

fn dispose(call: &Call<'_>) -> Completion {
    let done = js::Deferred::default();
    let promise = done.promise();
    if socket_state!(call.this).is_open.get() {
        let close = js::native_closure("", move |_| {
            done.resolve(Value::Undefined);
            Ok(Value::Undefined)
        });
        js::Method::member(call.this, js::site!("close"))?.call(&[close], "socket.close")?;
    } else {
        done.resolve(Value::Undefined);
    }
    Ok(promise)
}

fn address(call: &Call<'_>) -> Completion {
    let state = socket_state!(call.this);
    check_open(&state)?;
    let name = state.of_handle(|own| own.local().ok_or_else(udp::not_open));
    Ok(address_of(checked(name, "getsockname")?).into())
}

fn remote_address(call: &Call<'_>) -> Completion {
    let state = socket_state!(call.this);
    check_open(&state)?;
    if state.connecting.get() != Connecting::Done {
        return Err(not_connected());
    }
    let name = state.of_handle(|own| own.peer().ok_or_else(udp::not_open));
    Ok(address_of(checked(name, "getpeername")?).into())
}

/// Sets an option. As in Node, one can only once there's a socket of the system's.
fn set(call: &Call<'_>, setting: Setting<'_>, syscall: &str) -> Completion<()> {
    let state = socket_state!(call.this);
    check_open(&state)?;
    checked(state.of_handle(|own| own.set(setting)), syscall)
}

fn set_broadcast(call: &Call<'_>) -> Completion {
    let is_on = js::to_boolean(call.borrowed(0));
    set(call, Setting::Broadcast(is_on), "setBroadcast")?;
    Ok(Value::Undefined)
}

fn set_ttl(call: &Call<'_>) -> Completion {
    check_any_number(call.borrowed(0), "ttl")?;
    let ttl = js::to_int32(call.borrowed(0))?;
    set(call, Setting::Ttl(ttl), "setTTL")?;
    Ok(call.argument(0))
}

fn set_multicast_ttl(call: &Call<'_>) -> Completion {
    check_any_number(call.borrowed(0), "ttl")?;
    let ttl = js::to_int32(call.borrowed(0))?;
    set(call, Setting::MulticastTtl(ttl), "setMulticastTTL")?;
    Ok(call.argument(0))
}

fn set_multicast_loopback(call: &Call<'_>) -> Completion {
    let is_on = js::to_boolean(call.borrowed(0));
    set(call, Setting::Loopback(is_on), "setMulticastLoopback")?;
    Ok(call.argument(0))
}

fn set_multicast_interface(call: &Call<'_>) -> Completion {
    check_open(&socket_state!(call.this))?;
    let address = check_string(call.borrowed(0), "interfaceAddress")?.to_string();
    set(call, Setting::Interface(&address), "setMulticastInterface")?;
    Ok(Value::Undefined)
}

/// Joins or leaves a multicast group.
fn change_membership(
    call: &Call<'_>,
    is_joining: bool,
    [group, through]: [&Value; 2],
    source: Option<&str>,
    syscall: &str,
) -> Completion {
    let state = socket_state!(call.this);
    let is_made = state.handle.borrow().is_some();
    if !is_made {
        let any = if state.is_v4.get() { "0.0.0.0" } else { "::" };
        let _is_open = open(&state, any, Some(0));
    }
    let group = js::to_string(group)?.to_string();
    let through = if through.is_nullish() {
        String::new()
    } else {
        js::to_string(through)?.to_string()
    };
    let changed =
        state.of_handle(|own| own.change_membership(is_joining, &group, &through, source));
    checked(changed, syscall)?;
    Ok(Value::Undefined)
}

fn change_any(call: &Call<'_>, is_joining: bool, syscall: &str) -> Completion {
    check_open(&socket_state!(call.this))?;
    let given = [call.borrowed(0), call.borrowed(1)];
    if !js::to_boolean(given[0]) {
        let message = "The \"multicastAddress\" argument must be specified";
        return Err(error(ErrorKind::Type, "ERR_MISSING_ARGS", message));
    }
    change_membership(call, is_joining, given, None, syscall)
}

fn change_of_source(call: &Call<'_>, is_joining: bool, syscall: &str) -> Completion {
    check_open(&socket_state!(call.this))?;
    let source = check_string(call.borrowed(0), "sourceAddress")?.to_string();
    check_string(call.borrowed(1), "groupAddress")?;
    let given = [call.borrowed(1), call.borrowed(2)];
    change_membership(call, is_joining, given, Some(&source), syscall)
}

fn refer(call: &Call<'_>, is_referenced: bool) -> Completion {
    let state = socket_state!(call.this);
    state.is_referenced.set(is_referenced);
    if let Some(own) = &*state.handle.borrow() {
        own.refer(is_referenced);
    }
    Ok(call.this.clone())
}

fn set_buffer_size(call: &Call<'_>, is_receiving: bool) -> Completion {
    let size = match call.borrowed(0) {
        Value::Number(size) => size.get(),
        _ => f64::NAN,
    };
    buffer_size(&socket_state!(call.this), size, is_receiving)?;
    Ok(Value::Undefined)
}

fn get_buffer_size(call: &Call<'_>, is_receiving: bool) -> Completion {
    buffer_size(&socket_state!(call.this), 0.0, is_receiving)
}

/// How many bytes and packets wait to be sent.
fn queued(call: &Call<'_>) -> Completion<[usize; 2]> {
    let state = socket_state!(call.this);
    let own = state.handle.borrow();
    Ok(own.as_ref().map_or([0, 0], |own| own.queued()))
}

fn class() -> Completion<Object> {
    Ok(crate::exports!({
        let parent = events::class()?;
        let (class, prototype) = js::native_class("Socket", 2, Some(&parent), construct)?;
        prototype.define_functions(&[
            ("bind", 2, bind),
            ("connect", 3, connect),
            ("disconnect", 0, disconnect),
            ("sendto", 6, send_to),
            ("send", 6, send),
            ("close", 1, close),
            ("address", 0, address),
            ("remoteAddress", 0, remote_address),
            ("setBroadcast", 1, set_broadcast),
            ("setTTL", 1, set_ttl),
            ("setMulticastTTL", 1, set_multicast_ttl),
            ("setMulticastLoopback", 1, set_multicast_loopback),
            ("setMulticastInterface", 1, set_multicast_interface),
            ("addMembership", 2, |call| {
                change_any(call, true, "addMembership")
            }),
            ("dropMembership", 2, |call| {
                change_any(call, false, "dropMembership")
            }),
            ("addSourceSpecificMembership", 3, |call| {
                change_of_source(call, true, "addSourceSpecificMembership")
            }),
            ("dropSourceSpecificMembership", 3, |call| {
                change_of_source(call, false, "dropSourceSpecificMembership")
            }),
            ("ref", 0, |call| refer(call, true)),
            ("unref", 0, |call| refer(call, false)),
            ("setRecvBufferSize", 1, |call| set_buffer_size(call, true)),
            ("setSendBufferSize", 1, |call| set_buffer_size(call, false)),
            ("getRecvBufferSize", 0, |call| get_buffer_size(call, true)),
            ("getSendBufferSize", 0, |call| get_buffer_size(call, false)),
            ("getSendQueueSize", 0, |call| Ok(queued(call)?[0].into())),
            ("getSendQueueCount", 0, |call| Ok(queued(call)?[1].into())),
        ]);
        let dispose = js::native_method("", 0, dispose);
        prototype.define_value(Symbol::async_dispose(), dispose, Attributes::ALL);
        class
    }))
}

/// What other processes and the modules that pass sockets to them use.
fn part() -> Object {
    let part = Object::new();
    part.define_functions(&[
        ("bind", 3, bind_for_others),
        ("createSocket", 2, create_socket),
        ("hold", 1, hold),
        ("isSocket", 1, |call| {
            let class = class()?.into();
            Ok(js::ordinary_has_instance(&class, call.borrowed(0))?.into())
        }),
    ]);
    part
}

/// `hold(socket)`: a handle of the same socket for another process, or `undefined`.
fn hold(call: &Call<'_>) -> Completion {
    let state = socket_state!(call.borrowed(0));
    let own = state
        .handle
        .borrow()
        .as_ref()
        .and_then(|own| udp::hold(own));
    own.map_or(Ok(Value::Undefined), |id| handles::native_handle(id, true))
}

/// `bind(address, port, flags)`: a socket with an address that other processes use, or an error.
fn bind_for_others(call: &Call<'_>) -> Completion {
    let ip = js::to_string(call.borrowed(0))?.to_string();
    let port = port_of(js::to_number(call.borrowed(1))?);
    let flags = js::to_int32(call.borrowed(2))?;
    let sharing = Sharing {
        reuses_address: flags & 4 != 0,
        reuses_port: false,
        is_only_v6: flags & 1 != 0,
    };
    match udp::hold_bound(Place { ip: &ip, port }, sharing) {
        Ok(id) => handles::native_handle(id, true),
        Err(failure) => Ok(failure),
    }
}

/// `node:dgram`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        optional::provide_part(js::text!("dgram"), part().into());
        let exports = Object::new();
        exports.define_functions(&[("createSocket", 2, create_socket)]);
        exports.define_value("Socket", class()?, Attributes::ALL);
        exports
    });
    Ok(exports.into())
}
