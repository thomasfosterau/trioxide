//! A worker of a `node:cluster`: its servers are those of the process that started it.

use std::cell::{Cell, RefCell};

use trioxide_ecma::{self as js, Attributes, Call, Completion, FunctionKind, Object, Value};

use super::{class, internal, send};
use crate::{
    access::{call, get, is, put},
    child_process::numbered_error,
    common::{closure, is_function, object, process},
    path,
};

/// How many servers there were at an address, and which are left.
#[derive(Default)]
struct Indexes {
    next: u32,
    left: Vec<u32>,
}

thread_local! {
    /// The servers by their keys, with what accepts connections for those that get them from the
    /// first process.
    static SERVERS: RefCell<Vec<(String, Value)>> = const { RefCell::new(Vec::new()) };
    static INDEXES: RefCell<Vec<(String, Indexes)>> = const { RefCell::new(Vec::new()) };
    /// How many servers have to close before the worker leaves.
    static LEFT: Cell<usize> = const { Cell::new(0) };
}

/// The longest that a timer can wait.
const LONGEST: u64 = i32::MAX as u64;

fn tell(message: &Object, callback: Value) -> Completion {
    send(&process()?, message, Value::Null, callback)
}

fn server_of(key: &str) -> Option<Value> {
    SERVERS.with_borrow(|servers| {
        let found = servers.iter().find(|(own, _)| own == key);
        found.map(|(_, server)| server.clone())
    })
}

fn forget_server(key: &str) {
    SERVERS.with_borrow_mut(|servers| servers.retain(|(own, _)| own != key));
}

fn remember(key: String, server: Value) {
    forget_server(&key);
    SERVERS.with_borrow_mut(|servers| servers.push((key, server)));
}

pub(super) fn set_up(cluster: &Value) -> Completion<()> {
    let (worker, prototype) = class()?;
    put!(cluster, "isWorker", true);
    put!(cluster, "isMaster", false);
    put!(cluster, "isPrimary", false);
    put!(cluster, "worker", Value::Null);
    put!(cluster, "Worker", worker);
    put!(cluster, "_setupWorker", js::native_method("", 0, start));
    let own = closure("", [cluster], get_server);
    put!(cluster, "_getServer", own);
    prototype.define_functions(&[
        ("disconnect", 0, |call| {
            let state = get!(call.this, "state");
            if !js::is_text(&state, "disconnecting") && !js::is_text(&state, "destroying") {
                put!(call.this, "state", "disconnecting");
                leave(call.this, false)?;
            }
            Ok(call.this.clone())
        }),
        ("destroy", 0, |call| {
            let worker = call.this;
            if js::is_text(&get!(worker, "state"), "destroying") {
                return Ok(Value::Undefined);
            }
            put!(worker, "exitedAfterDisconnect", true);
            let process = process()?;
            if !js::to_boolean(&call!(worker, "isConnected")) {
                call!(&process, "exit", 0);
            }
            put!(worker, "state", "destroying");
            say_leaving()?;
            let exit = js::native_method("", 0, |_| Ok(call!(&self::process()?, "exit", 0)));
            call!(&process, "once", "disconnect", exit);
            Ok(Value::Undefined)
        }),
    ]);
    Ok(())
}

/// Tells the first process that this one leaves because it wants to, and then disconnects.
fn say_leaving() -> Completion<()> {
    let disconnect = js::native_method("", 0, |_| Ok(call!(&process()?, "disconnect")));
    tell(
        &object([("act", "exitedAfterDisconnect".into())]),
        disconnect,
    )?;
    Ok(())
}

/// `cluster._setupWorker()`.
fn start(call: &Call<'_>) -> Completion {
    let process = process()?;
    let id = js::to_int32(&get!(&get!(&process, "env"), "NODE_UNIQUE_ID"))?;
    let options = object([
        ("id", id.into()),
        ("process", process.clone()),
        ("state", "online".into()),
    ]);
    let worker = js::evaluate_new(&class()?.0.into(), &[options.into()], "Worker")?;
    put!(call.this, "worker", worker.clone());
    let on_disconnect = closure("", [&worker], |call| {
        let [worker] = call.values();
        call!(worker, "emit", "disconnect");
        // The first process is gone, say.
        if !is!(worker, "exitedAfterDisconnect") {
            call!(&self::process()?, "exit", 0);
        }
        Ok(Value::Undefined)
    });
    call!(&process, "once", "disconnect", on_disconnect);
    let on_message = js::native_method("", 2, |call| {
        let (message, handle) = (call.borrowed(0), call.borrowed(1));
        let act = get!(message, "act");
        if js::is_text(&act, "newconn") {
            on_connection(message, handle)?;
        } else if js::is_text(&act, "disconnect") {
            leave(call.this, true)?;
        }
        Ok(Value::Undefined)
    });
    call!(
        &process,
        "on",
        "internalMessage",
        internal(&worker, &on_message)
    );
    tell(&object([("act", "online".into())]), Value::Undefined)?;
    Ok(Value::Undefined)
}

/// Gives a server a connection, unless it has enough.
fn on_connection(message: &Value, connection: &Value) -> Completion<()> {
    let server = server_of(&js::to_string(&get!(message, "key"))?.to_string());
    let mut is_accepted = server.is_some();
    if let Some(server) = &server {
        let owner = get!(server, "owner");
        if !owner.is_nullish() {
            let most = get!(&owner, "maxConnections");
            let is_full = !most.is_nullish()
                && js::to_number(&get!(&owner, "_connections"))? >= js::to_number(&most)?;
            is_accepted = !is_full || is!(&owner, "dropMaxConnection");
        }
    }
    let answer = object([
        ("ack", get!(message, "seq")),
        ("accepted", is_accepted.into()),
    ]);
    tell(&answer, Value::Undefined)?;
    match server.filter(|_| is_accepted) {
        Some(server) => call!(&server, "accept", connection.clone()),
        None => call!(connection, "close"),
    };
    Ok(())
}

/// `cluster._getServer(server, options, callback)`: finds a server's socket. `callback` gets an
/// error, or a handle and what to call when the server closes it.
fn get_server(call: &Call<'_>) -> Completion {
    let [cluster] = call.values();
    let (server, options, callback) = (call.borrowed(0), call.borrowed(1), call.borrowed(2));
    let (mut address, port) = (get!(options, "address"), get!(options, "port"));
    if matches!(address, Value::String(_)) && js::to_number(&port)? < 0.0 {
        address = path::resolved(&[address])?.into();
    }
    let mut place = String::new();
    let (kind, descriptor) = (get!(options, "addressType"), get!(options, "fd"));
    for part in [&address, &port, &kind, &descriptor] {
        if !part.is_nullish() {
            place.push_str(&js::to_string(part)?.to_string());
        }
        place.push(':');
    }
    let index = INDEXES.with_borrow_mut(|all| {
        let position = all.iter().position(|(own, _)| *own == place);
        let position = position.unwrap_or_else(|| {
            all.push((place.clone(), Indexes::default()));
            all.len() - 1
        });
        let own = &mut all[position].1;
        let index = own.next;
        own.next += 1;
        own.left.push(index);
        index
    });
    let data = if js::to_boolean(&get!(server, "_getServerData")) {
        call!(server, "_getServerData")
    } else {
        Value::Null
    };
    let message = object([
        ("act", "queryServer".into()),
        ("index", index.into()),
        ("data", data),
    ]);
    js::copy_data_properties(&message, options, &[])?;
    message.define_value("address", address, Attributes::ALL);
    let place = Value::from(place);
    let message_value = Value::from(&message);
    let captured = [server, options, callback, &place, &index.into()];
    tell(&message, closure("", captured, on_answer))?;

    let captured = [cluster, server, options, &place, &message_value];
    let on_listening = closure("", captured, |call| {
        let [cluster, server, options, place, message] = call.values();
        let place = js::to_string(place)?.to_string();
        if !INDEXES.with_borrow(|all| all.iter().any(|(own, _)| *own == place)) {
            return Ok(Value::Undefined);
        }
        put!(&get!(cluster, "worker"), "state", "listening");
        let at = call!(server, "address");
        let mut port = if at.is_nullish() {
            Value::Undefined
        } else {
            get!(&at, "port")
        };
        if !js::to_boolean(&port) {
            port = get!(options, "port");
        }
        let own = Object::new();
        js::copy_data_properties(&own, message, &[])?;
        own.define_value("act", "listening", Attributes::ALL);
        own.define_value("port", port, Attributes::ALL);
        tell(&own, Value::Undefined)
    });
    call!(server, "once", "listening", on_listening);
    Ok(Value::Undefined)
}

/// What the first process says about a server.
fn on_answer(call: &Call<'_>) -> Completion {
    let [server, options, callback, place, index] = call.values();
    let (reply, handle) = (call.borrowed(0), call.borrowed(1));
    let nothing = &Value::Undefined;
    if is_function(&get!(server, "_setServerData")) {
        call!(server, "_setServerData", get!(reply, "data"));
    }
    let number = get!(reply, "errno");
    if js::to_boolean(&number) {
        let error = error_at(js::to_int32(&number)?, options)?;
        return js::call(callback, nothing, &[error]);
    }
    let key = get!(reply, "key");
    let forget = closure("", [&key, place, index], |call| {
        let [key, place, index] = call.values();
        tell(
            &object([("act", "close".into()), ("key", key.clone())]),
            Value::Undefined,
        )?;
        forget_server(&js::to_string(key)?.to_string());
        let (place, index) = (js::to_string(place)?.to_string(), js::to_uint32(index)?);
        INDEXES.with_borrow_mut(|all| {
            for (own, indexes) in all.iter_mut() {
                if *own == place {
                    indexes.left.retain(|own| *own != index);
                }
            }
            all.retain(|(own, indexes)| *own != place || !indexes.left.is_empty());
        });
        Ok(Value::Undefined)
    });
    let key = js::to_string(&key)?.to_string();
    if js::to_boolean(handle) {
        remember(key, object([("owner", server.clone())]).into());
        return js::call(callback, nothing, &[Value::Null, handle.clone(), forget]);
    }
    let name = get!(reply, "sockname");
    let own = create_handle(&name, &forget)?;
    remember(key, own.clone());
    let port = get!(options, "port");
    let is_taken = js::to_boolean(&name)
        && js::to_number(&port)? > 0.0
        && !js::is_strictly_equal(&get!(&name, "port"), &port);
    let error = if is_taken {
        // EADDRINUSE
        error_at(-98, options)?
    } else {
        Value::Null
    };
    js::call(callback, nothing, &[error, own])
}

/// What stands for the socket of a server that gets its connections from the first process.
fn create_handle(address: &Value, closed: &Value) -> Completion {
    let handle = Value::from(object([
        ("address", address.clone()),
        ("owner", Value::Null),
    ]));
    // A timer that starts again keeps the program running while it's open.
    let again = js::native_method("", 0, |call| Ok(call!(call.this, "refresh")));
    let timer = js::set_host_timer(again, LONGEST);
    call!(&timer, "ref");
    let methods: [(&str, js::Code); 3] = [
        ("ref", |call| {
            let [timer, _] = call.values();
            Ok(call!(timer, "ref"))
        }),
        ("unref", |call| {
            let [timer, _] = call.values();
            Ok(call!(timer, "unref"))
        }),
        ("close", |call| {
            let [timer, closed] = call.values();
            if !is!(call.this, "isClosed") {
                put!(call.this, "isClosed", true);
                js::clear_host_timer(timer);
                js::call(closed, &Value::Undefined, &[])?;
            }
            Ok(Value::Undefined)
        }),
    ];
    for (name, code) in methods {
        let captured = js::captured([], [&timer, closed], []);
        let method = js::function_create(FunctionKind::Method, &name.into(), 0, captured, code);
        js::put_value(&handle, &name.into(), method.into())?;
    }
    Ok(handle)
}

fn error_at(number: i32, options: &Value) -> Completion {
    let (address, port) = (get!(options, "address"), get!(options, "port"));
    let error = numbered_error(number, "bind").into();
    let mut message = js::to_string(&get!(&error, "message"))?.to_string();
    if !port.is_nullish() && js::to_number(&port)? > 0.0 {
        message = format!(
            "{message} {}:{}",
            js::to_string(&address)?,
            js::to_string(&port)?
        );
    } else if js::to_boolean(&address) {
        message = format!("{message} {}", js::to_string(&address)?);
    }
    put!(&error, "message", message);
    put!(&error, "address", address);
    if js::to_boolean(&port) {
        put!(&error, "port", port);
    }
    Ok(error)
}

/// Closes the servers and then the channel. `is_asked` is whether the first process said to.
fn leave(worker: &Value, is_asked: bool) -> Completion<()> {
    put!(worker, "exitedAfterDisconnect", true);
    let servers = SERVERS.with_borrow_mut(std::mem::take);
    LEFT.set(servers.len() + 1);
    let check = closure("", [&is_asked.into()], |call| {
        let [is_asked] = call.values();
        LEFT.update(|left| left.saturating_sub(1));
        if LEFT.get() == 0 {
            if js::to_boolean(is_asked) {
                call!(&process()?, "disconnect");
            } else {
                say_leaving()?;
            }
        }
        Ok(Value::Undefined)
    });
    for (_, server) in servers {
        call!(&get!(&server, "owner"), "close", check.clone());
    }
    js::call(&check, &Value::Undefined, &[])?;
    Ok(())
}
