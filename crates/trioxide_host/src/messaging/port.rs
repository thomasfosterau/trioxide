//! `MessagePort`.

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, Instance, Nullable, Object, Symbol, Throw,
    Value, events,
};

use super::{
    classes, construct_with,
    end::{End, Letter, new_channel, new_end, open_mailbox, prepare_to_leave},
    handle::{Handle, Receive, give_handle, handle_of},
    warn_lost,
};
use crate::{
    common::{closure, is_function, object},
    mailbox::Id,
};

thread_local! {
    /// Of another object that can move to other threads: a list of the ports that move with it.
    static PORTS_WITHIN: js::PrivateName = js::PrivateName::new("portsWithin");
}

/// For what has only a getter, or a setter too.
pub(super) const GETTER: Attributes = Attributes {
    writable: false,
    ..Attributes::ALL
};

fn handle_of_port(value: &Value) -> Option<Instance<Handle>> {
    handle_of(value, false)
}

fn check(call: &Call<'_>) -> Completion<Instance<Handle>> {
    handle_of_port(call.this).ok_or_else(|| js::type_error("Illegal invocation"))
}

pub(crate) fn is_port(value: &Value) -> bool {
    handle_of_port(value).is_some()
}

#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn nothing(_: &Call<'_>) -> Completion {
    Ok(Value::Undefined)
}

/// Hears of the listeners of a port, which only receives messages while something listens to them.
fn observe(call: &Call<'_>) -> Completion {
    let [handle] = call.values();
    let Some(handle) = js::instance_behind::<Handle>(handle) else {
        return Ok(Value::Undefined);
    };
    if js::is_text(call.borrowed(0), "message") {
        let count = js::to_number(call.borrowed(1))?;
        if count < 1.0 {
            handle.stop();
            handle.reference(false);
        } else if js::to_boolean(call.borrowed(2)) && count < 2.0 {
            handle.reference(true);
            handle.start();
        }
    }
    Ok(Value::Undefined)
}

fn new_port(end: Instance<End>) -> Completion {
    let classes = classes()?;
    let port = construct_with(&classes.event_target, &[], &classes.port)?;
    let handle = give_handle(&port, end, None);
    let port = port.into();
    // Node has these two, which count as listeners.
    let listener = js::native_method("nop", 0, nothing);
    for kind in ["newListener", "removeListener"] {
        events::add_value_listener(&port, kind.into(), listener.clone(), false)?;
    }
    let observer = closure("", [&js::face(&handle).into()], observe);
    events::observe(&port, observer)?;
    Ok(port)
}

/// The ports of a channel.
pub(super) fn create_pair() -> Completion<(Value, Value)> {
    let (first, second) = new_channel();
    Ok((new_port(first)?, new_port(second)?))
}

/// A port that reads one mailbox and writes to another.
pub(crate) fn create_port(mailbox: Id, far: Id) -> Completion {
    new_port(open_mailbox(mailbox, Some(far)))
}

fn not_iterable(name: &str) -> Throw {
    let message = format!("Optional {name} argument must be an iterable");
    js::coded_error(ErrorKind::Type, "ERR_INVALID_ARG_TYPE", &message)
}

fn is_iterable(value: &Value) -> Completion<bool> {
    let method = js::get_v_at(value, js::site!(symbol Symbol::iterator()))?;
    Ok(is_function(&method))
}

fn transfer_list(options: &Value) -> Completion<Vec<Value>> {
    if options.is_nullish() {
        return Ok(Vec::new());
    }
    if options.as_object().is_none() {
        return Err(not_iterable("transferList"));
    }
    if is_iterable(options)? {
        return js::iterable_to_list(options, "options");
    }
    let transfer = js::get_v_at(options, js::site!("transfer"))?;
    if transfer.is_undefined() {
        return Ok(Vec::new());
    }
    if !crate::common::is_object(&transfer) || !is_iterable(&transfer)? {
        return Err(not_iterable("options.transfer"));
    }
    js::iterable_to_list(&transfer, "transfer")
}

/// The handles of the ports that something is, or that it needs.
fn handles_of(value: &Value) -> Completion<Vec<Instance<Handle>>> {
    if let Some(handle) = handle_of_port(value) {
        return Ok(vec![handle]);
    }
    let ports = value.as_object();
    let ports = ports.and_then(|it| PORTS_WITHIN.with(|name| it.private_field(name)));
    let Some(ports) = ports else {
        return Ok(Vec::new());
    };
    let ports = js::create_list_from_array_like(&ports)?;
    Ok(ports.iter().filter_map(handle_of_port).collect())
}

fn all_handles_of(values: &[Value]) -> Completion<Vec<Instance<Handle>>> {
    let mut found = Vec::new();
    for value in values {
        found.extend(handles_of(value)?);
    }
    Ok(found)
}

/// Says that an object that can be transferred needs these ports.
pub(super) fn set_ports_within(object: &Value, ports: Value) {
    if let Some(object) = object.as_object() {
        PORTS_WITHIN.with(|name| object.set_private_field(name, ports));
    }
}

/// The ports among what was transferred. After this, all of it can be sent to another thread.
pub(crate) fn ports_to_send(moved: Vec<Value>) -> Completion<Vec<Value>> {
    prepare_to_leave(&all_handles_of(&moved)?)?;
    Ok(moved.into_iter().filter(is_port).collect())
}

/// The next message for a port.
pub(crate) fn receive_message(port: &Value) -> Completion<Option<Value>> {
    handle_of_port(port).map_or(Ok(None), |handle| next_message(&handle))
}

/// The next message for a port or a channel.
pub(super) fn next_message(handle: &Handle) -> Completion<Option<Value>> {
    let end = handle.end.get();
    match end.object() {
        Some(end) if end.count() > 0 && !end.is_closed_next() => Ok(Some(end.take()?.value)),
        _ => Ok(None),
    }
}

fn post_message(call: &Call<'_>) -> Completion {
    let handle = check(call)?;
    if call.arguments.is_empty() {
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_MISSING_ARGS",
            "Not enough arguments to MessagePort.postMessage",
        ));
    }
    let transfer = transfer_list(call.borrowed(1))?;
    let end = handle.is_open().then_some(handle.end.get());
    let end = end.and_then(Nullable::into_object);
    let is_lost = end.as_ref().is_some_and(|end| {
        let is_peer = |it: &Value| {
            let other = handle_of_port(it).map(|handle| handle.end.get());
            other.is_some_and(|other| other.object().is_some_and(|other| end.is_peer(other)))
        };
        transfer.iter().any(is_peer)
    });
    let (value, moved) = js::structured_clone(call.borrowed(0), &transfer, Some(call.this))?;
    if !handle.is_open() {
        return Ok(Value::Undefined);
    }
    let handles = all_handles_of(&moved)?;
    if is_lost {
        warn_lost()?;
        handles.iter().for_each(Receive::close);
        return Ok(true.into());
    }
    if let Some(end) = end {
        end.send(Letter {
            value,
            ports: moved.into_iter().filter(is_port).collect(),
            handles,
        })?;
    }
    Ok(true.into())
}

fn show(call: &Call<'_>) -> Completion {
    let Some(handle) = handle_of_port(call.this) else {
        return Ok(call.this.clone());
    };
    let shown = Object::create(Some(classes()?.port_prototype));
    if handle.is_closed.get() {
        shown.define_value("active", false, Attributes::ALL);
    } else {
        shown.define_value("active", true, Attributes::ALL);
        shown.define_value("refed", handle.is_referenced.get(), Attributes::ALL);
    }
    js::copy_data_properties(&shown, call.this, &[])?;
    Ok(shown.into())
}

/// How ports are transferred.
fn clone_steps() -> Object {
    let steps = object([("name", "MessagePort".into())]);
    steps.define_functions(&[
        ("transfer", 1, |call| {
            let Some(handle) = handle_of_port(call.borrowed(0)) else {
                return Ok(Value::Undefined);
            };
            if !handle.is_open() {
                let message = "MessagePort in transfer list is already detached";
                return Err(js::dom_exception("DataCloneError", message));
            }
            new_port(new_end())
        }),
        ("move", 2, |call| {
            let handles = [0, 1].map(|index| handle_of_port(call.borrowed(index)));
            if let [Some(own), Some(copy)] = handles {
                copy.take(&own);
            }
            Ok(Value::Undefined)
        }),
        ("send", 1, |call| {
            let mailboxes = handle_of_port(call.borrowed(0)).map(|handle| handle.leave());
            Ok(js::create_array_from_list(mailboxes.unwrap_or_default()).into())
        }),
        ("receive", 1, |call| {
            let mailboxes = js::create_list_from_array_like(call.borrowed(0))?;
            let [own, far] = &mailboxes[..] else {
                return Ok(Value::Undefined);
            };
            create_port(js::to_uint32(own)?, js::to_uint32(far)?)
        }),
    ]);
    steps
}

/// Defines the property `on…` for each type of events.
pub(super) fn define_handlers(prototype: &Object) {
    prototype.define_accessor(
        "onmessage",
        |call| events::event_handler(call.this, &"message".into()),
        Some(|call| {
            events::set_event_handler(call.this, "message".into(), call.argument(0))?;
            Ok(Value::Undefined)
        }),
        GETTER,
    );
    prototype.define_accessor(
        "onmessageerror",
        |call| events::event_handler(call.this, &"messageerror".into()),
        Some(|call| {
            events::set_event_handler(call.this, "messageerror".into(), call.argument(0))?;
            Ok(Value::Undefined)
        }),
        GETTER,
    );
}

pub(super) fn make_class(parent: &Object) -> Completion<(Object, Object)> {
    // Programs only get ports from channels.
    let (class, prototype) = js::native_class("MessagePort", 0, Some(parent), |_| {
        let message = "Constructor cannot be called";
        Err(js::coded_error(
            ErrorKind::Type,
            "ERR_CONSTRUCT_CALL_INVALID",
            message,
        ))
    })?;
    prototype.define_functions(&[
        ("postMessage", 0, post_message),
        ("start", 0, |call| {
            check(call)?.start();
            Ok(Value::Undefined)
        }),
        ("ref", 0, |call| {
            check(call)?.reference(true);
            Ok(Value::Undefined)
        }),
        ("unref", 0, |call| {
            check(call)?.reference(false);
            Ok(Value::Undefined)
        }),
        ("hasRef", 0, |call| {
            Ok(check(call)?.is_referenced.get().into())
        }),
    ]);
    define_handlers(&prototype);
    prototype.define_functions(&[("close", 1, |call| {
        let handle = check(call)?;
        if is_function(call.borrowed(0)) {
            events::add_value_listener(call.this, "close".into(), call.argument(0), true)?;
        }
        handle.close();
        Ok(Value::Undefined)
    })]);
    let show = js::native_method("[nodejs.util.inspect.custom]", 0, show);
    let custom = js::shared_symbol("nodejs.util.inspect.custom");
    prototype.define_value(custom, show, Attributes::NONE);
    js::set_clone_steps(&prototype, clone_steps().into());
    Ok((class, prototype))
}
