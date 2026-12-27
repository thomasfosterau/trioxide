//! `internal/ipc/handles`: the sockets and servers that `send` gives to another process along with a
//! message.

use std::cell::{OnceCell, RefCell};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, JsString, Object, Throw, Value,
};

use super::{Channel, PASSING, Passing, not_sendable};
use crate::{
    access::{call, get, is, put},
    common::{closure, object},
    events, handles, net, optional,
};

/// The classes of the lists of sockets that belong to a server in another process than they are in.
struct Lists {
    sent: Object,
    received: Object,
}

fn lists() -> Completion<[Object; 2]> {
    thread_local!(static LISTS: OnceCell<Lists> = const { OnceCell::new() });
    if let Some(lists) =
        LISTS.with(|own| own.get().map(|it| [it.sent.clone(), it.received.clone()]))
    {
        return Ok(lists);
    }
    let parent = events::class()?;
    let new = |name: &str| {
        js::native_class(name, 2, Some(&parent), |_| {
            Err(js::type_error("Illegal constructor"))
        })
    };
    let sent = new("SentSockets")?.1;
    sent.define_methods(&[
        ("close", 1, |call| {
            request(
                call.this,
                ["NODE_SOCKET_NOTIFY_CLOSE", "NODE_SOCKET_ALL_CLOSED"],
                true,
                call.borrowed(0),
            )
        }),
        ("getConnections", 1, |call| {
            let callback = closure("", [call.borrowed(0)], |call| {
                let [callback] = call.values();
                let (error, reply) = (call.borrowed(0), call.borrowed(1));
                if js::to_boolean(error) {
                    js::call(callback, &Value::Undefined, std::slice::from_ref(error))
                } else {
                    js::call(
                        callback,
                        &Value::Undefined,
                        &[Value::Null, get!(reply, "count")],
                    )
                }
            });
            request(
                call.this,
                ["NODE_SOCKET_GET_COUNT", "NODE_SOCKET_COUNT"],
                false,
                &callback,
            )
        }),
    ]);
    let received = new("ReceivedSockets")?.1;
    received.define_methods(&[("add", 1, add)]);
    let made = Lists { sent, received };
    Ok(LISTS.with(|own| {
        let lists = own.get_or_init(|| made);
        [lists.sent.clone(), lists.received.clone()]
    }))
}

fn new_list(prototype: Object, target: &Value, key: &JsString) -> Completion {
    let list = Value::from(Object::create(Some(prototype)));
    events::start(&list, &Value::Undefined)?;
    put!(&list, "key", key.clone());
    put!(&list, "target", target.clone());
    Ok(list)
}

fn message_of(command: &str, key: &Value) -> Value {
    object([("cmd", command.into()), ("key", key.clone())]).into()
}

fn is_answer(message: &Value, command: &Value, key: &Value) -> Completion<bool> {
    let own = get!(message, "cmd");
    Ok(js::is_strictly_equal(&own, command) && js::is_strictly_equal(&get!(message, "key"), key))
}

/// Asks the other process about a server's sockets that it has. The callback gets an error or the
/// answer.
fn request(
    list: &Value,
    [question, answer]: [&'static str; 2],
    swallows_errors: bool,
    callback: &Value,
) -> Completion {
    let (target, key) = (get!(list, "target"), get!(list, "key"));
    // Both listeners remove the other one.
    let listeners = Value::from(Object::new());
    let on_close = closure("onClose", [&listeners, &target, callback], |call| {
        let [listeners, target, callback] = call.values();
        call!(
            target,
            "removeListener",
            "internalMessage",
            get!(listeners, "reply")
        );
        let error = js::coded_error(
            ErrorKind::Error,
            "ERR_CHILD_CLOSED_BEFORE_REPLY",
            "Child closed before reply received",
        );
        js::call(callback, &Value::Undefined, &[error.into_value()])
    });
    let captured = [&listeners, &target, callback, &key, &answer.into()];
    let on_reply = closure("onReply", captured, |call| {
        let [listeners, target, callback, key, answer] = call.values();
        let reply = call.borrowed(0);
        if !is_answer(reply, answer, key)? {
            return Ok(Value::Undefined);
        }
        call!(
            target,
            "removeListener",
            "disconnect",
            get!(listeners, "close")
        );
        call!(
            target,
            "removeListener",
            "internalMessage",
            get!(listeners, "reply")
        );
        js::call(callback, &Value::Undefined, &[Value::Null, reply.clone()])
    });
    put!(&listeners, "close", on_close.clone());
    put!(&listeners, "reply", on_reply.clone());
    if !is!(&target, "connected") {
        return js::call(&on_close, &Value::Undefined, &[]);
    }
    let message = message_of(question, &key);
    call!(&target, "_send", message, Value::Undefined, swallows_errors);
    call!(&target, "once", "disconnect", on_close);
    call!(&target, "on", "internalMessage", on_reply);
    Ok(Value::Undefined)
}

/// The sockets of a server that this process sent to another one, which knows if they're open.
fn sent_sockets(target: &Value, key: &JsString) -> Completion {
    let list = new_list(lists()?[0].clone(), target, key)?;
    let on_exit = closure("", [&list], |call| {
        let [list] = call.values();
        Ok(call!(list, "emit", "exit", list.clone()))
    });
    call!(target, "once", "exit", on_exit);
    Ok(list)
}

/// The sockets of a server in another process that this one got.
fn received_sockets(target: &Value, key: &JsString) -> Completion {
    let list = new_list(lists()?[1].clone(), target, key)?;
    put!(&list, "connections", 0);
    let on_message = closure("", [&list], |call| {
        let [list] = call.values();
        let (target, key) = (get!(list, "target"), get!(list, "key"));
        let message = call.borrowed(0);
        if is_answer(message, &"NODE_SOCKET_NOTIFY_CLOSE".into(), &key)? {
            let on_empty = closure("", [&target, &key], |call| {
                let [target, key] = call.values();
                if is!(target, "connected") {
                    let answer = message_of("NODE_SOCKET_ALL_CLOSED", key);
                    call!(target, "_send", answer, Value::Undefined, true);
                }
                Ok(Value::Undefined)
            });
            if js::is_strictly_equal(&get!(list, "connections"), 0.0) {
                js::call(&on_empty, &Value::Undefined, &[])?;
            } else {
                call!(list, "once", "empty", on_empty);
            }
        } else if is_answer(message, &"NODE_SOCKET_GET_COUNT".into(), &key)?
            && is!(&target, "connected")
        {
            let answer = message_of("NODE_SOCKET_COUNT", &key);
            put!(&answer, "count", get!(list, "connections"));
            call!(&target, "_send", answer);
        }
        Ok(Value::Undefined)
    });
    call!(target, "on", "internalMessage", on_message);
    Ok(list)
}

fn change_count(list: &Value, change: f64) -> Completion<f64> {
    let count = js::to_number(&get!(list, "connections"))? + change;
    put!(list, "connections", count);
    Ok(count)
}

/// `add(socket)` of the sockets that this process got.
fn add(call: &Call<'_>) -> Completion {
    change_count(call.this, 1.0)?;
    let on_close = closure("", [call.this], |call| {
        let [list] = call.values();
        if change_count(list, -1.0)?.total_cmp(&0.0).is_eq() {
            call!(list, "emit", "empty", list.clone());
        }
        Ok(Value::Undefined)
    });
    call!(call.borrowed(0), "once", "close", on_close);
    Ok(Value::Undefined)
}

/// The list of a server's key, which is made if there is none.
fn list_for(
    lists: &RefCell<Vec<(JsString, Value)>>,
    key: &JsString,
    make: impl FnOnce() -> Completion,
) -> Completion<(Value, bool)> {
    let find = || {
        let lists = lists.borrow();
        let found = lists.iter().find(|(own, _)| own == key);
        found.map(|(_, list)| list.clone())
    };
    if let Some(list) = find() {
        return Ok((list, false));
    }
    let list = make()?;
    lists.borrow_mut().push((key.clone(), list.clone()));
    Ok((list, true))
}

fn datagrams() -> Value {
    optional::part(&js::text!("dgram"))
}

fn is_instance_of(it: &Value, class: Object) -> Completion<bool> {
    js::instanceof_operator(it, &class.into())
}

fn kind_of(it: &Value) -> Completion<&'static str> {
    if is_instance_of(it, net::socket()?)? {
        return Ok("net.Socket");
    }
    if is_instance_of(it, net::server()?)? {
        return Ok("net.Server");
    }
    if handles::is_native_handle(it)? {
        let is_packet = is!(it, "isPacket");
        return Ok(if is_packet {
            "dgram.Native"
        } else {
            "net.Native"
        });
    }
    let datagrams = datagrams();
    if !datagrams.is_undefined() && js::to_boolean(&call!(&datagrams, "isSocket", it.clone())) {
        return Ok("dgram.Socket");
    }
    Err(not_sendable())
}

fn hold(
    kind: &'static str,
    it: &Value,
    message: &Object,
    stays_open: bool,
    channel: &Channel,
) -> Completion {
    match kind {
        "net.Server" => net::hold(it),
        "net.Socket" => {
            let own = net::hold(it)?;
            if own.is_undefined() {
                return Ok(own);
            }
            let server = get!(it, "server");
            if js::to_boolean(&server) {
                let key = get!(&server, "_connectionKey");
                message.define_value("key", key.clone(), Attributes::ALL);
                let target = channel.target.get();
                let key = js::to_string(&key)?;
                let make = || sent_sockets(&target, &key);
                let (list, is_new) = list_for(&channel.sent_sockets, &key, make)?;
                if is_new {
                    call!(&server, "_setupWorker", list);
                }
            }
            if !stays_open {
                net::detach(it)?;
            }
            Ok(own)
        }
        "dgram.Socket" => {
            message.define_value("dgramType", get!(it, "type"), Attributes::ALL);
            Ok(call!(&datagrams(), "hold", it.clone()))
        }
        // They are what goes along.
        _ => Ok(it.clone()),
    }
}

#[cold]
fn unknown_kind(kind: &str) -> Throw {
    js::type_error(&format!("Unknown kind of handle: {kind}"))
}

fn receive(message: &Value, id: &Value, emit: &Value, channel: &Channel) -> Completion<()> {
    let kind = js::to_string(&get!(message, "type"))?.to_string();
    let own = handles::native_handle(id.clone(), kind.starts_with("dgram."))?;
    let nothing = Value::Undefined;
    let give = |it: &Value| {
        closure("", [emit, it], |call| {
            let [emit, it] = call.values();
            js::call(emit, &Value::Undefined, std::slice::from_ref(it))
        })
    };
    match kind.as_str() {
        "net.Native" | "dgram.Native" => {
            js::call(emit, &nothing, &[own])?;
        }
        "net.Server" => {
            let server = js::evaluate_new(&net::server()?.into(), &[], "Server")?;
            call!(&server, "listen", own, give(&server));
        }
        "net.Socket" => {
            let socket = net::socket_of(&own)?;
            let key = get!(message, "key");
            if js::to_boolean(&key) {
                let key = js::to_string(&key)?;
                let target = channel.target.get();
                let make = || received_sockets(&target, &key);
                let (list, _) = list_for(&channel.received_sockets, &key, make)?;
                call!(&list, "add", socket.clone());
            }
            js::call(emit, &nothing, &[socket])?;
        }
        "dgram.Socket" => {
            let socket = call!(&datagrams(), "createSocket", get!(message, "dgramType"));
            call!(&socket, "bind", own, give(&socket));
        }
        kind => return Err(unknown_kind(kind)),
    }
    Ok(())
}

/// Lets channels send and receive sockets.
pub fn exports(_: &Call<'_>) -> Completion {
    PASSING.set(Some(Passing {
        kind_of,
        hold,
        receive,
    }));
    Ok(Object::new().into())
}
