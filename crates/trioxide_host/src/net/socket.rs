//! `net.Socket`.

use std::{net::SocketAddr, time::Duration};

use trioxide_ecma::{
    self as js, Attributes, Call, Code, Completion, ErrorKind, FunctionKind, Instance, Object,
    Symbol, Value,
};

use super::{
    check_block_list, check_port, classes, connect, normalize, servers,
    state::{Names, SocketState, state_of},
};
use crate::{
    buffer,
    errors::{check_function, check_integer, check_string, failed_call, invalid_type},
    held,
    streams::{Class, constructed_by, duplex, emit, pause, resume, start_duplex, waiting_chunks},
    tcp,
};

pub(super) type State = Instance<SocketState>;

thread_local! {
    /// How `node:http` takes the data of a socket without a stream in between.
    pub(crate) static CONSUME: Symbol = Symbol::new(Some("kConsume".into()));
}

fn is_connecting(socket: &Value) -> Completion<bool> {
    let own = js::get_v_at(socket, js::site!("connecting"))?;
    Ok(js::to_boolean(&own))
}

fn set_connecting(socket: &Value, is_connecting: bool) -> Completion<()> {
    js::put_value_at(socket, js::site!("connecting"), is_connecting.into())
}

fn is_destroyed(socket: &Value) -> Completion<bool> {
    let own = js::get_v_at(socket, js::site!("destroyed"))?;
    Ok(js::to_boolean(&own))
}

fn read_nothing(socket: &Value) -> Completion<()> {
    js::Method::member(socket, js::site!("read"))?.call(&[0.into()], "socket.read")?;
    Ok(())
}

fn destroy_with(socket: &Value, error: Value) -> Completion<()> {
    js::Method::member(socket, js::site!("destroy"))?.call(&[error], "socket.destroy")?;
    Ok(())
}

fn once(socket: &Value, event: Value, listener: Value) -> Completion<()> {
    js::Method::member(socket, js::site!("once"))?.call(&[event, listener], "socket.once")?;
    Ok(())
}

/// A function that has a socket, for what happens to it.
fn function_with(socket: &Value, code: Code) -> Value {
    let captured = js::captured([], [socket], []);
    js::function_create(FunctionKind::Method, &js::key!(""), 1, captured, code).into()
}

/// The state of a socket that a method is called on.
macro_rules! own_state {
    ($call:expr) => {
        state_of!($call.this).ok_or_else(|| js::type_error("The value is not a net.Socket"))?
    };
}

/// `new Socket(options)`.
fn construct(call: &Call<'_>) -> Completion {
    constructed_by(call, &classes()?.socket, start)
}

/// Does what the constructor does for a new socket.
pub(crate) fn start(socket: &Value, options: &Value) -> Completion<()> {
    let own = Object::new();
    if !matches!(options, Value::Number(_)) {
        js::copy_data_properties(&own, options, &[])?;
    }
    let given: Value = (&own).into();
    let null = |site| js::put_value_at(socket, site, Value::Null);
    set_connecting(socket, false)?;
    js::put_value_at(socket, js::site!("_hadError"), false.into())?;
    null(js::site!("_parent"))?;
    null(js::site!("_host"))?;
    let state = SocketState::default().put_into(socket);
    let handle = js::get_v_at(&given, js::site!("handle"))?;
    if handle.is_nullish() {
        let fd = js::get_v_at(&given, js::site!("fd"))?;
        if !fd.is_undefined() {
            check_integer(&fd, "fd", 0.0, f64::from(i32::MAX))?;
            let own = held::hold_given(js::to_int32(&fd)?);
            if own.is_undefined() {
                let reason = js::create_array_from_list(["EINVAL".into(), (-22).into()]).into();
                return Err(cannot_open(&reason));
            }
            state.handle.set(opened(&own)?);
        }
    } else {
        state.handle.set(tcp::number(&handle));
    }
    if let Some(list) = check_block_list(&given)? {
        js::put_value_at(socket, js::site!("blockList"), list)?;
    }
    let half_open = js::get_v_at(&given, js::site!("allowHalfOpen"))?;
    for (name, value) in [
        ("allowHalfOpen", js::to_boolean(&half_open)),
        ("emitClose", false),
        ("autoDestroy", true),
        ("decodeStrings", false),
    ] {
        own.define_value(name, value, Attributes::ALL);
    }
    start_duplex(socket, &given)?;
    for site in [js::site!("server"), js::site!("_server")] {
        null(site)?;
    }
    js::Method::member(socket, js::site!("on"))?.call(
        &[js::string!("end"), classes()?.on_end.clone()],
        "socket.on",
    )?;
    if state.handle.get() != 0 {
        let is_paused = js::get_v_at(&given, js::site!("pauseOnCreate"))?;
        if !js::to_boolean(&is_paused) {
            read_nothing(socket)?;
        }
    }
    Ok(())
}

fn cannot_open(failure: &Value) -> js::Throw {
    match failed_call(failure, "open", Value::Undefined, Value::Undefined) {
        Ok(error) => js::Throw::new(error),
        Err(error) => error,
    }
}

/// The stream of a socket that [`held`] has.
pub(super) fn opened(held: &Value) -> Completion<u32> {
    tcp::open_held(held).map_err(|failure| cannot_open(&failure))
}

/// The listener of sockets for `end`.
pub(super) fn on_end(call: &Call<'_>) -> Completion {
    let half_open = js::get_v_at(call.this, js::site!("allowHalfOpen"))?;
    if !js::to_boolean(&half_open) {
        let write = classes()?.write_after_end.clone();
        js::put_value_at(call.this, js::site!("write"), write)?;
    }
    Ok(Value::Undefined)
}

/// `write` of a socket that the other side ended.
pub(super) fn write_after_end(call: &Call<'_>) -> Completion {
    let given = if call.borrowed(1).as_callable().is_some() {
        call.borrowed(1)
    } else {
        call.borrowed(2)
    };
    let message = "This socket has been ended by the other party";
    let error = js::coded_error(ErrorKind::Error, "EPIPE", message).into_value();
    if let Value::Object(error) = &error {
        error.define_value("code", "EPIPE", Attributes::ALL);
    }
    if given.as_callable().is_some() {
        let (done, error) = (given.clone(), error.clone());
        js::next_tick(move || js::call(&done, &Value::Undefined, &[error]));
    }
    destroy_with(call.this, error)?;
    Ok(false.into())
}

fn refresh(state: &State) {
    let timer = state.timer.peek();
    if !timer.is_undefined() {
        js::refresh_host_timer(timer);
    }
}

/// The same for the library.
pub(crate) fn refresh_timeout(socket: &Value) -> Completion<()> {
    if let Some(state) = state_of!(socket) {
        refresh(&state);
    }
    Ok(())
}

/// Takes what arrived: a buffer, `undefined` at the end, or an error.
fn on_read(call: &Call<'_>) -> Completion {
    let ([socket], data) = (call.values(), call.borrowed(0));
    let Some(state) = state_of!(socket) else {
        return Ok(Value::Undefined);
    };
    refresh(&state);
    let push = |data| js::Method::member(socket, js::site!("push"))?.call(&[data], "socket.push");
    if data.is_undefined() {
        push(Value::Null)?;
        read_nothing(socket)?;
        return Ok(Value::Undefined);
    }
    let Some(length) = js::with_bytes(data, <[u8]>::len) else {
        let error = failed_call(data, "read", Value::Undefined, Value::Undefined)?;
        destroy_with(socket, error)?;
        return Ok(Value::Undefined);
    };
    #[expect(clippy::cast_precision_loss, reason = "no chunk is that long")]
    state.bytes_read.update(|count| count + length as f64);
    let consume = state.consume.get();
    if !consume.is_nullish() {
        js::call(&consume, socket, std::slice::from_ref(data))?;
    } else if !js::to_boolean(&push(data.clone())?) {
        stop_reading(&state);
    }
    Ok(Value::Undefined)
}

fn start_reading(socket: &Value, state: &State) {
    if state.handle.get() != 0 && !state.is_reading.replace(true) {
        tcp::start_reading(state.handle.get(), || function_with(socket, on_read));
    }
}

fn stop_reading(state: &State) {
    if state.handle.get() != 0 && state.is_reading.replace(false) {
        tcp::stop_reading(state.handle.get());
    }
}

/// Reads on from a socket.
pub(crate) fn read_on(socket: &Value) -> Completion<()> {
    if let Some(state) = state_of!(socket) {
        start_reading(socket, &state);
    }
    Ok(())
}

/// Reads nothing more from a socket for now.
pub(crate) fn hold_reading(socket: &Value) -> Completion<()> {
    if let Some(state) = state_of!(socket) {
        stop_reading(&state);
    }
    Ok(())
}

/// Whether `consume_with` has an effect on a socket, which can be any stream of a program.
#[cfg(any(feature = "http1_client", feature = "http2"))]
pub(crate) fn can_consume(socket: &Value) -> Completion<bool> {
    js::has_property_at(socket, js::site!(symbol CONSUME.with(Clone::clone)))
}

/// Gives the data of a socket to `receive`, or back to its stream if that is null.
pub(crate) fn consume_with(socket: &Value, receive: Value) -> Completion<()> {
    let site = js::site!(symbol CONSUME.with(Clone::clone));
    js::put_value_at(socket, site, receive)
}

/// The same for the library.
pub(crate) fn has_pending(socket: &Value) -> Completion<bool> {
    let state = state_of!(socket);
    let handle = state.map_or(0, |state| state.handle.get());
    Ok(handle != 0 && tcp::has_pending(handle))
}

/// The descriptor of a socket, for another program, or -1.
#[cfg(feature = "child_process")]
pub(crate) fn descriptor(socket: &Value) -> Completion<i32> {
    let state = state_of!(socket);
    let handle = state.map_or(0, |state| state.handle.get());
    Ok(if handle == 0 {
        -1
    } else {
        tcp::descriptor(handle)
    })
}

/// The same for the library.
pub(crate) fn put_on(socket: &Value, inner: Value) -> Completion<()> {
    if let Some(state) = state_of!(socket) {
        state.link_value(|it| &it.inner, inner);
    }
    Ok(())
}

/// Gives the data that arrives for a socket to `receive`, whatever else a class on top of sockets
/// makes of `consume_with`.
#[cfg(feature = "tls")]
pub(crate) fn receive_with(socket: &Value, receive: Value) -> Completion<()> {
    if let Some(state) = state_of!(socket) {
        state.link_value(|it| &it.consume, receive);
    }
    Ok(())
}

/// Writes bytes to a socket's connection, and calls `callback` once they are gone.
#[cfg(feature = "tls")]
pub(crate) fn write_bytes(socket: &Value, bytes: Vec<u8>, callback: &Value) -> Completion {
    let Some(state) = state_of!(socket) else {
        return Ok(Value::Undefined);
    };
    count_written(&state, &bytes);
    send(socket, &state, bytes, callback)
}

/// Leaves the connection of a socket to another process.
#[cfg(feature = "ipc_handles")]
pub(crate) fn detach(socket: &Value) -> Completion<()> {
    let Some(state) = state_of!(socket) else {
        return Ok(());
    };
    names(&state)?;
    stop_reading(&state);
    tcp::close_handle(state.handle.replace(0), Value::Undefined);
    state.link_value(|it| &it.consume, Value::Undefined);
    js::Method::member(socket, js::site!("setTimeout"))?.call(&[0.into()], "socket.setTimeout")?;
    let server = state.server.get();
    if !server.is_undefined() {
        servers::count(&server, -1.0)?;
        state.link_value(|it| &it.server, Value::Undefined);
    }
    Ok(())
}

/// The socket of a connection that another process had.
#[cfg(feature = "ipc_handles")]
pub(crate) fn socket_of(native: &Value) -> Completion {
    let handle = opened(&crate::handles::id_of(native)?)?;
    let keys = js::literal![
        js::key!("handle"),
        js::key!("readable"),
        js::key!("writable")
    ];
    let options = js::object_literal(keys, [handle.into(), true.into(), true.into()]);
    create(&options.into())
}

/// `new Socket(options)`, for the code of a module.
pub(super) fn create(options: &Value) -> Completion {
    let class = (&classes()?.socket.constructor).into();
    js::evaluate_new(&class, std::slice::from_ref(options), "Socket")
}

fn parts_of(address: Option<SocketAddr>) -> [Value; 3] {
    address.map_or_else(Default::default, |address| {
        [
            address.ip().to_string().into(),
            u32::from(address.port()).into(),
            family_of(&address).into(),
        ]
    })
}

pub(super) const fn family_of(address: &SocketAddr) -> &'static str {
    if address.is_ipv4() { "IPv4" } else { "IPv6" }
}

/// The addresses of a socket, which it keeps once its connection is closed.
pub(super) fn names(state: &State) -> Completion<Names> {
    let inner = state.inner.get();
    if !inner.is_undefined() {
        return Ok(Names {
            local: [
                js::get_v_at(&inner, js::site!("localAddress"))?,
                js::get_v_at(&inner, js::site!("localPort"))?,
                js::get_v_at(&inner, js::site!("localFamily"))?,
            ],
            peer: [
                js::get_v_at(&inner, js::site!("remoteAddress"))?,
                js::get_v_at(&inner, js::site!("remotePort"))?,
                js::get_v_at(&inner, js::site!("remoteFamily"))?,
            ],
        });
    }
    let handle = state.handle.get();
    if state.names.borrow().is_none() {
        if handle == 0 {
            return Ok(Names::default());
        }
        *state.names.borrow_mut() = Some(Names {
            local: parts_of(tcp::local_address(handle)),
            peer: parts_of(tcp::peer_address(handle)),
        });
    }
    Ok(state.names.borrow().clone().unwrap_or_default())
}

fn closed(code: &str, message: &str) -> Value {
    js::coded_error(ErrorKind::Error, code, message).into_value()
}

/// Writes bytes, and calls `callback` once they are gone.
fn send(socket: &Value, state: &State, bytes: Vec<u8>, callback: &Value) -> Completion {
    if is_connecting(socket)? {
        state.note(callback);
        let is_first = {
            let mut waiting = state.waiting.borrow_mut();
            waiting.push((bytes, callback.clone()));
            waiting.len() == 1
        };
        if is_first {
            once(
                socket,
                js::string!("connect"),
                classes()?.send_waiting.clone(),
            )?;
        }
        return Ok(Value::Undefined);
    }
    let handle = state.handle.get();
    if handle == 0 {
        let error = closed("ERR_SOCKET_CLOSED", "Socket is closed");
        return js::call(callback, &Value::Undefined, &[error]);
    }
    refresh(state);
    let is_done = tcp::send(handle, bytes, || {
        let captured = js::captured([], [socket, callback], []);
        js::function_create(FunctionKind::Method, &js::key!(""), 1, captured, on_sent).into()
    });
    if is_done {
        return js::call(callback, &Value::Undefined, &[]);
    }
    Ok(Value::Undefined)
}

fn on_sent(call: &Call<'_>) -> Completion {
    let ([socket, callback], failure) = (call.values(), call.borrowed(0));
    let call = |arguments: &[Value]| js::call(callback, &Value::Undefined, arguments);
    if is_destroyed(socket)? {
        let error = closed("ERR_SOCKET_CLOSED_BEFORE_CONNECTION", "Socket closed");
        return call(&[error]);
    }
    if let Some(state) = state_of!(socket) {
        refresh(&state);
    }
    if failure.is_undefined() {
        return call(&[]);
    }
    call(&[failed_call(
        failure,
        "write",
        Value::Undefined,
        Value::Undefined,
    )?])
}

/// The listener for `connect` of a socket that something was written to before.
pub(super) fn send_waiting(call: &Call<'_>) -> Completion {
    let state = own_state!(call);
    for (bytes, callback) in state.waiting.take() {
        send(call.this, &state, bytes, &callback)?;
    }
    Ok(Value::Undefined)
}

/// Gives a socket its connection.
pub(super) fn on_connect(socket: &Value, handle: u32) -> Completion<()> {
    let Some(state) = state_of!(socket) else {
        return Ok(());
    };
    state.handle.set(handle);
    set_connecting(socket, false)?;
    if state.no_delay.get() {
        js::Method::member(socket, js::site!("setNoDelay"))?
            .call(&[true.into()], "socket.setNoDelay")?;
    }
    if let Some(delay) = state.keep_alive.get() {
        js::Method::member(socket, js::site!("setKeepAlive"))?
            .call(&[true.into(), delay.into()], "socket.setKeepAlive")?;
    }
    if state.is_unreferenced.get() {
        tcp::refer_to(handle, false);
    }
    refresh(&state);
    emit!(socket, "connect")?;
    emit!(socket, "ready")?;
    let is_paused =
        js::Method::member(socket, js::site!("isPaused"))?.call(&[], "socket.isPaused")?;
    if !js::to_boolean(&is_paused) {
        read_nothing(socket)?;
    }
    Ok(())
}

pub(crate) fn read(call: &Call<'_>) -> Completion {
    let state = own_state!(call);
    if is_connecting(call.this)? {
        once(
            call.this,
            js::string!("connect"),
            classes()?.read_later.clone(),
        )?;
    } else {
        start_reading(call.this, &state);
    }
    Ok(Value::Undefined)
}

/// The listener for `connect` of a socket that was read before.
pub(super) fn read_later(call: &Call<'_>) -> Completion {
    js::Method::member(call.this, js::site!("_read"))?.call(&[], "socket._read")
}

fn count_written_len(state: &State, len: usize) {
    #[expect(clippy::cast_precision_loss, reason = "nobody writes that much")]
    let length = len as f64;
    state.bytes_written.update(|count| count + length);
}

fn count_written(state: &State, bytes: &[u8]) {
    count_written_len(state, bytes.len());
}

fn on_sent_callback(socket: &Value, callback: &Value) -> Value {
    let captured = js::captured([], [socket, callback], []);
    js::function_create(FunctionKind::Method, &js::key!(""), 1, captured, on_sent).into()
}

fn write(call: &Call<'_>) -> Completion {
    let state = own_state!(call);
    let (chunk, encoding, callback) = (call.borrowed(0), call.borrowed(1), call.borrowed(2));
    if !is_connecting(call.this)? {
        let handle = state.handle.get();
        if handle == 0 {
            let error = closed("ERR_SOCKET_CLOSED", "Socket is closed");
            return js::call(callback, &Value::Undefined, &[error]);
        }
        let sent = js::with_bytes(chunk, |slice| {
            refresh(&state);
            let is_done = tcp::send_slice(handle, slice, || on_sent_callback(call.this, callback));
            (slice.len(), is_done)
        })
        .or_else(|| {
            let Value::String(text) = chunk else {
                return None;
            };
            let ascii = text.as_ascii()?;
            if !matches!(
                buffer::Encoding::of_name(encoding),
                None | Some(
                    buffer::Encoding::Utf8 | buffer::Encoding::Latin1 | buffer::Encoding::Ascii
                )
            ) {
                return None;
            }
            refresh(&state);
            let is_done = tcp::send_slice(handle, ascii.as_bytes(), || {
                on_sent_callback(call.this, callback)
            });
            Some((ascii.len(), is_done))
        });
        if let Some((len, is_done)) = sent {
            count_written_len(&state, len);
            if is_done {
                return js::call(callback, &Value::Undefined, &[]);
            }
            return Ok(Value::Undefined);
        }
    }
    let mut bytes = Vec::new();
    buffer::append(&mut bytes, chunk, encoding);
    count_written(&state, &bytes);
    send(call.this, &state, bytes, callback)
}

fn write_all(call: &Call<'_>) -> Completion {
    let state = own_state!(call);
    let list = js::create_list_from_array_like(call.borrowed(0))?;
    let mut pairs = Vec::with_capacity(list.len());
    let mut total = 0usize;
    for entry in list {
        let chunk = js::get_v_at(&entry, js::site!("chunk"))?;
        let encoding = js::get_v_at(&entry, js::site!("encoding"))?;
        total += match &chunk {
            Value::String(text) => text.len(),
            _ => js::with_bytes(&chunk, <[u8]>::len).unwrap_or(0),
        };
        pairs.push((chunk, encoding));
    }
    let mut bytes = Vec::with_capacity(total);
    for (chunk, encoding) in &pairs {
        buffer::append(&mut bytes, chunk, encoding);
    }
    count_written(&state, &bytes);
    send(call.this, &state, bytes, call.borrowed(1))
}

fn finish(call: &Call<'_>) -> Completion {
    finish_writing(call.this, call.borrowed(0))
}

/// `_final`: ends the socket's side of the connection.
pub(crate) fn finish_writing(socket: &Value, callback: &Value) -> Completion {
    let state = state_of!(socket).ok_or_else(|| js::type_error("The value is not a net.Socket"))?;
    let captured = js::captured([], [socket, callback], []);
    if is_connecting(socket)? {
        let finish =
            js::function_create(FunctionKind::Method, &js::key!(""), 0, captured, |call| {
                let [socket, callback] = call.values();
                js::Method::member(socket, js::site!("_final"))?
                    .call(std::slice::from_ref(callback), "socket._final")
            });
        once(socket, js::string!("connect"), finish.into())?;
        return Ok(Value::Undefined);
    }
    let handle = state.handle.get();
    let is_done = handle == 0
        || tcp::shutdown(handle, || {
            js::function_create(
                FunctionKind::Method,
                &js::key!(""),
                1,
                captured,
                on_shutdown,
            )
            .into()
        });
    if is_done {
        js::call(callback, &Value::Undefined, &[])?;
    }
    Ok(Value::Undefined)
}

fn on_shutdown(call: &Call<'_>) -> Completion {
    let ([socket, callback], failure) = (call.values(), call.borrowed(0));
    // The other side may have closed the connection already.
    let is_over = failure.is_undefined()
        || is_destroyed(socket)?
        || js::is_text(&js::get_element_at(failure, 0)?, "ENOTCONN");
    if is_over {
        return js::call(callback, &Value::Undefined, &[]);
    }
    let error = failed_call(failure, "shutdown", Value::Undefined, Value::Undefined)?;
    js::call(callback, &Value::Undefined, &[error])
}

fn emit_close(socket: &Value, had_error: bool) -> Completion {
    emit!(socket, "close", had_error.into())
}

pub(crate) fn destroy(call: &Call<'_>) -> Completion {
    let (socket, error, callback) = (call.this, call.borrowed(0), call.borrowed(1));
    let state = own_state!(call);
    let was_connecting = is_connecting(socket)?;
    set_connecting(socket, false)?;
    connect::stop(&state);
    clear_timer(&state);
    let had_error = js::to_boolean(error);
    let is_open = state.handle.get() != 0;
    if is_open {
        names(&state)?;
        let given = had_error.into();
        let captured = js::captured([], [socket, &given], []);
        let emit = js::function_create(FunctionKind::Method, &js::key!(""), 0, captured, |call| {
            let [socket, had_error] = call.values();
            emit_close(socket, js::to_boolean(had_error))
        });
        tcp::close_handle(state.handle.replace(0), emit.into());
    }
    js::call(callback, &Value::Undefined, std::slice::from_ref(error))?;
    if !is_open {
        let socket = socket.clone();
        let emit = move || emit_close(&socket, had_error);
        // Node has a handle from the start of a connection, which takes until later to close.
        if was_connecting {
            js::set_immediate(emit);
        } else {
            js::next_tick(emit);
        }
    }
    let server = state.server.get();
    if !server.is_undefined() {
        state.link_value(|it| &it.server, Value::Undefined);
        servers::count(&server, -1.0)?;
        servers::emit_close_if_done(&server)?;
    }
    Ok(Value::Undefined)
}

fn clear_timer(state: &State) {
    let timer = state.timer.get();
    if !timer.is_undefined() {
        js::clear_host_timer(&timer);
        state.link_value(|it| &it.timer, Value::Undefined);
    }
}

fn destroy_soon(call: &Call<'_>) -> Completion {
    let socket = call.this;
    let writable = js::get_v_at(socket, js::site!("writable"))?;
    if js::to_boolean(&writable) {
        js::Method::member(socket, js::site!("end"))?.call(&[], "socket.end")?;
    }
    let is_finished = js::get_v_at(socket, js::site!("writableFinished"))?;
    let destroy = js::Method::member(socket, js::site!("destroy"))?;
    if js::to_boolean(&is_finished) {
        destroy.call(&[], "socket.destroy")?;
    } else {
        let destroy = js::get_v_at(socket, js::site!("destroy"))?;
        once(socket, js::string!("finish"), destroy)?;
    }
    Ok(Value::Undefined)
}

fn reset_and_destroy(call: &Call<'_>) -> Completion {
    let handle = own_state!(call).handle.get();
    let error = if handle == 0 {
        closed("ERR_SOCKET_CLOSED", "Socket is closed")
    } else {
        tcp::reset(handle);
        Value::Undefined
    };
    js::Method::member(call.this, js::site!("destroy"))?.call(&[error], "socket.destroy")
}

fn connect(call: &Call<'_>) -> Completion {
    let (options, callback) = normalize(call.arguments)?;
    connect_with(call.this, &options, callback)?;
    Ok(call.this.clone())
}

fn connect_with(socket: &Value, options: &Value, callback: Option<Value>) -> Completion<()> {
    let state = state_of!(socket).ok_or_else(|| js::type_error("The value is not a net.Socket"))?;
    let path = js::get_v_at(options, js::site!("path"))?;
    let has_path = js::to_boolean(&path);
    let port = js::get_v_at(options, js::site!("port"))?;
    let mut target = None;
    if has_path {
        check_string(&path, "options.path")?;
    } else {
        if port.is_undefined() {
            return Err(js::coded_error(
                ErrorKind::Type,
                "ERR_MISSING_ARGS",
                "The \"options\" or \"port\" or \"path\" argument must be specified",
            ));
        }
        let port = check_port(&port, "Port")?;
        let host = js::get_v_at(options, js::site!("host"))?;
        let host = if js::to_boolean(&host) {
            check_string(&host, "options.host")?.to_string()
        } else {
            "localhost".to_owned()
        };
        target = Some((host, port));
    }
    if is_destroyed(socket)? {
        for site in [js::site!("_readableState"), js::site!("_writableState")] {
            let state = js::get_v_at(socket, site)?;
            js::put_value_at(&state, js::site!("destroyed"), false.into())?;
        }
    }
    if let Some(callback) = callback {
        once(socket, js::string!("connect"), callback)?;
    }
    set_connecting(socket, true)?;
    if js::to_boolean(&js::get_v_at(options, js::site!("noDelay"))?) {
        state.no_delay.set(true);
    }
    if js::to_boolean(&js::get_v_at(options, js::site!("keepAlive"))?) {
        let delay = js::get_v_at(options, js::site!("keepAliveInitialDelay"))?;
        let delay = if delay.is_nullish() {
            0.0
        } else {
            js::to_number(&delay)?
        };
        state.keep_alive.set(Some(delay));
    }
    match target {
        Some((host, port)) => connect::connect_to(socket, &host, port, options),
        None => connect::connect_to_path(socket, &state, &path),
    }
}

/// `connect(…)`: a new socket that connects.
pub(super) fn connect_new(call: &Call<'_>) -> Completion {
    connect_by(call.arguments)
}

/// The same for the library.
pub(crate) fn connect_by(arguments: &[Value]) -> Completion {
    let (options, callback) = normalize(arguments)?;
    let socket = create(&options)?;
    let timeout = js::get_v_at(&options, js::site!("timeout"))?;
    if js::to_boolean(&timeout) {
        js::Method::member(&socket, js::site!("setTimeout"))?
            .call(&[timeout], "socket.setTimeout")?;
    }
    let arguments: Vec<_> = std::iter::once(options).chain(callback).collect();
    js::Method::member(&socket, js::site!("connect"))?.call(&arguments, "socket.connect")
}

fn set_timeout(call: &Call<'_>) -> Completion {
    let (socket, state) = (call.this, own_state!(call));
    if is_destroyed(socket)? {
        return Ok(socket.clone());
    }
    let Value::Number(delay) = call.borrowed(0) else {
        return Err(invalid_type("msecs", "of type number", call.borrowed(0)));
    };
    js::put_value_at(socket, js::site!("timeout"), call.argument(0))?;
    clear_timer(&state);
    let callback = call.borrowed(1);
    let has_callback = !callback.is_undefined();
    if has_callback {
        check_function(callback, "callback")?;
    }
    let delay = delay.get();
    if delay == 0.0 {
        if has_callback {
            js::Method::member(socket, js::site!("removeListener"))?.call(
                &[js::string!("timeout"), callback.clone()],
                "socket.removeListener",
            )?;
        }
        return Ok(socket.clone());
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "in range"
    )]
    let delay = if (1.0..=f64::from(i32::MAX)).contains(&delay) {
        delay as u64
    } else {
        1
    };
    let on_timeout = function_with(socket, |call| {
        let [socket] = call.values();
        emit!(socket, "timeout")
    });
    state.link_value(|it| &it.timer, js::set_host_timer(on_timeout, delay));
    if has_callback {
        once(socket, js::string!("timeout"), callback.clone())?;
    }
    Ok(socket.clone())
}

pub(crate) fn set_no_delay(call: &Call<'_>) -> Completion {
    let state = own_state!(call);
    let is_on = call.borrowed(0).is_undefined() || js::to_boolean(call.borrowed(0));
    if state.handle.get() == 0 {
        state.no_delay.set(is_on);
    } else {
        tcp::set_no_delay(state.handle.get(), is_on);
    }
    Ok(call.this.clone())
}

pub(crate) fn set_keep_alive(call: &Call<'_>) -> Completion {
    let state = own_state!(call);
    let is_on = js::to_boolean(call.borrowed(0));
    let delay = match call.borrowed(1) {
        Value::Undefined => 0.0,
        delay => js::to_number(delay)?,
    };
    if state.handle.get() == 0 {
        state.keep_alive.set(is_on.then_some(delay));
    } else {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "saturates"
        )]
        let seconds = (delay / 1000.0) as u64;
        tcp::set_keep_alive(state.handle.get(), is_on, Duration::from_secs(seconds));
    }
    Ok(call.this.clone())
}

fn address(call: &Call<'_>) -> Completion {
    let names = match state_of!(call.this) {
        Some(state) => names(&state)?,
        None => Names::default(),
    };
    let [address, port, family] = names.local;
    if address.is_undefined() {
        return Ok(Object::new().into());
    }
    let keys = js::literal![js::key!("address"), js::key!("family"), js::key!("port")];
    Ok(js::object_literal(keys, [address, family, port]).into())
}

pub(crate) fn refer(call: &Call<'_>, is_referenced: bool) -> Completion {
    let state = own_state!(call);
    state.is_unreferenced.set(!is_referenced);
    if state.handle.get() != 0 {
        tcp::refer_to(state.handle.get(), is_referenced);
    }
    Ok(call.this.clone())
}

fn pause_socket(call: &Call<'_>) -> Completion {
    let state = own_state!(call);
    if state.consume.peek().is_nullish() && !is_destroyed(call.this)? && !is_connecting(call.this)?
    {
        stop_reading(&state);
    }
    pause(call)
}

pub(crate) fn resume_socket(call: &Call<'_>) -> Completion {
    let state = own_state!(call);
    if state.consume.peek().is_nullish() && !is_connecting(call.this)? {
        start_reading(call.this, &state);
    }
    resume(call)
}

pub(crate) fn get_pending(call: &Call<'_>) -> Completion {
    let Some(state) = state_of!(call.this) else {
        return Ok(true.into());
    };
    Ok((state.handle.get() == 0 || is_connecting(call.this)?).into())
}

fn get_ready_state(call: &Call<'_>) -> Completion {
    if is_connecting(call.this)? {
        return Ok("opening".into());
    }
    let readable = js::to_boolean(&js::get_v_at(call.this, js::site!("readable"))?);
    let writable = js::to_boolean(&js::get_v_at(call.this, js::site!("writable"))?);
    Ok(match (readable, writable) {
        (true, true) => "open",
        (true, false) => "readOnly",
        (false, true) => "writeOnly",
        (false, false) => "closed",
    }
    .into())
}

fn get_bytes_read(call: &Call<'_>) -> Completion {
    let state = state_of!(call.this);
    Ok(state.map_or(0.0, |state| state.bytes_read.get()).into())
}

fn get_bytes_dispatched(call: &Call<'_>) -> Completion {
    let state = state_of!(call.this);
    Ok(state.map_or(0.0, |state| state.bytes_written.get()).into())
}

/// `node:tty` writes by itself.
fn set_bytes_dispatched(call: &Call<'_>) -> Completion {
    let count = js::to_number(call.borrowed(0))?;
    if let Some(state) = state_of!(call.this) {
        state.bytes_written.set(count);
    }
    Ok(Value::Undefined)
}

fn get_bytes_written(call: &Call<'_>) -> Completion {
    let state = state_of!(call.this);
    let written = state.map_or(0.0, |state| state.bytes_written.get());
    let mut waiting = Vec::new();
    for (chunk, encoding) in waiting_chunks(call.this)? {
        buffer::append(&mut waiting, &chunk, &encoding);
    }
    #[expect(clippy::cast_precision_loss, reason = "nobody writes that much")]
    let waiting = waiting.len() as f64;
    Ok((written + waiting).into())
}

/// A getter for a part of an address.
macro_rules! name {
    ($side:ident, $index:literal) => {
        |call: &Call<'_>| {
            let Some(state) = state_of!(call.this) else {
                return Ok(Value::Undefined);
            };
            let [own, ..] = {
                let mut names = names(&state)?.$side;
                names.rotate_left($index);
                names
            };
            Ok(own)
        }
    };
}

fn get_consume(call: &Call<'_>) -> Completion {
    let state = state_of!(call.this);
    let consume = state.map(|state| state.consume.get()).unwrap_or_default();
    Ok(if consume.is_undefined() {
        Value::Null
    } else {
        consume
    })
}

fn set_consume(call: &Call<'_>) -> Completion {
    if let Some(state) = state_of!(call.this) {
        state.link_value(|it| &it.consume, call.argument(0));
    }
    Ok(Value::Undefined)
}

/// Defines methods, which have no name of their own in Node.
pub(crate) fn define_methods(prototype: &Object, methods: &[(&str, u32, Code)]) {
    for (name, length, code) in methods {
        let method = js::native_method("", *length, *code);
        prototype.define_value(*name, method, Attributes::ALL);
    }
}

pub(super) fn make_class() -> Completion<Class> {
    let (constructor, prototype) = js::native_class("Socket", 1, Some(&duplex()?), construct)?;
    define_methods(
        &prototype,
        &[
            ("_final", 1, finish),
            ("setNoDelay", 1, set_no_delay),
            ("setKeepAlive", 2, set_keep_alive),
            ("address", 0, address),
            ("_read", 1, read),
            ("resetAndDestroy", 0, reset_and_destroy),
            ("pause", 0, pause_socket),
            ("resume", 0, resume_socket),
            ("destroySoon", 0, destroy_soon),
            ("_destroy", 2, destroy),
            ("_writev", 2, write_all),
            ("_write", 3, write),
            ("connect", 0, connect),
            ("ref", 0, |call| refer(call, true)),
            ("unref", 0, |call| refer(call, false)),
        ],
    );
    let set_timeout = js::native_method("setStreamTimeout", 2, set_timeout);
    prototype.define_value("setTimeout", set_timeout, Attributes::ALL);
    let pending = [
        ("pending", get_pending as Code, Attributes::CONFIGURABLE),
        ("readyState", get_ready_state, Attributes::NONE),
        ("bytesRead", get_bytes_read, Attributes::ENUMERABLE),
        ("bytesWritten", get_bytes_written, Attributes::ENUMERABLE),
        ("remoteAddress", name!(peer, 0), Attributes::ENUMERABLE),
        ("remotePort", name!(peer, 1), Attributes::ENUMERABLE),
        ("remoteFamily", name!(peer, 2), Attributes::ENUMERABLE),
        ("localAddress", name!(local, 0), Attributes::ENUMERABLE),
        ("localPort", name!(local, 1), Attributes::ENUMERABLE),
        ("localFamily", name!(local, 2), Attributes::ENUMERABLE),
    ];
    for (name, get, attributes) in pending {
        prototype.define_accessor(name, get, None, attributes);
    }
    prototype.define_accessor(
        "_bytesDispatched",
        get_bytes_dispatched,
        Some(set_bytes_dispatched),
        Attributes::ENUMERABLE,
    );
    let consume = CONSUME.with(Clone::clone);
    prototype.define_accessor(consume, get_consume, Some(set_consume), Attributes::HIDDEN);
    Ok(Class {
        constructor,
        prototype,
    })
}
