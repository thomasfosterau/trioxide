//! Message ports (<https://html.spec.whatwg.org/multipage/web-messaging.html>), as Node has them: a
//! port is an `EventTarget` with the methods of an emitter too. What is sent is cloned at once, and
//! waits for the event loop.

#[cfg(feature = "broadcast")]
pub mod broadcast;
mod end;
mod event_target;
mod handle;
mod port;

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Value};

pub(crate) use self::port::{create_port, is_port, ports_to_send, receive_message};
use crate::{
    common::{object, process},
    optional,
};

/// The classes of ports and their events.
#[derive(Clone)]
struct Classes {
    port: Object,
    port_prototype: Object,
    channel: Object,
    close_event: Object,
    message_event: Value,
    event_target: Object,
}

/// `new` of the class above one that is made with `new`, whose prototype the object gets.
fn construct_with(parent: &Object, arguments: &[Value], new_target: &Object) -> Completion<Object> {
    if !parent.is_constructor() {
        return Err(js::type_error("Super constructor is not a constructor"));
    }
    parent.construct(arguments, new_target)
}

fn global_class(name: Completion) -> Completion<Object> {
    let class = name?;
    let class = class.as_object().cloned();
    class.ok_or_else(|| js::type_error("Super constructor is not a constructor"))
}

/// The event that says that a port was closed.
fn make_close_event() -> Completion<Object> {
    let parent = js::host_global_at(js::site!("Event"))?;
    let (class, _) = js::native_class("MessagePortCloseEvent", 0, parent.as_object(), |call| {
        crate::common::needs_new(call, "MessagePortCloseEvent")?;
        let parent = global_class(js::host_global_at(js::site!("Event")))?;
        let new_target = call.new_target.unwrap_or(call.function);
        Ok(construct_with(&parent, &["close".into()], new_target)?.into())
    })?;
    Ok(class)
}

/// `new MessageChannel()`.
fn construct_channel(call: &Call<'_>) -> Completion {
    if call.new_target.is_none() {
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_CONSTRUCT_CALL_REQUIRED",
            "Cannot call constructor without `new`",
        ));
    }
    let prototype = js::get_v_at(&call.function.into(), js::site!("prototype"))?;
    let prototype = prototype.as_object().cloned().unwrap_or_default();
    let channel = Object::create(Some(js::prototype_for(call, &prototype)?));
    let (first, second) = port::create_pair()?;
    channel.define_value("port1", first, Attributes::ALL);
    channel.define_value("port2", second, Attributes::ALL);
    Ok(channel.into())
}

fn classes() -> Completion<Classes> {
    thread_local! {
        static CLASSES: std::cell::RefCell<Option<Classes>> = const { std::cell::RefCell::new(None) };
    }
    if let Some(classes) = CLASSES.with_borrow(Clone::clone) {
        return Ok(classes);
    }
    let node_event_target = event_target::make_class()?;
    let (port, port_prototype) = port::make_class(&node_event_target)?;
    let (channel, _) = js::native_class("MessageChannel", 0, None, construct_channel)?;
    let classes = Classes {
        port,
        port_prototype,
        channel,
        close_event: make_close_event()?,
        message_event: js::host_global_at(js::site!("MessageEvent"))?,
        event_target: global_class(js::host_global_at(js::site!("EventTarget")))?,
    };
    CLASSES.set(Some(classes.clone()));
    Ok(classes)
}

/// `new MessageEvent(type, { data, ports })`.
fn message_event(kind: &str, data: &Value, ports: Option<&[Value]>) -> Completion {
    let init = object([("data", data.clone())]);
    if let Some(ports) = ports {
        let ports = js::create_array_from_list(ports.iter().cloned());
        init.define_value("ports", ports, Attributes::ALL);
    }
    let arguments = [kind.into(), init.into()];
    js::evaluate_new(&classes()?.message_event, &arguments, "MessageEvent")
}

/// Warns that a port was sent through its own channel.
fn warn_lost() -> Completion<()> {
    let text = format!(
        "(node:{}) Warning: The target port was posted to itself, and the communication channel was \
         lost\n",
        std::process::id()
    );
    let stderr = js::get_v_at(&process()?, js::site!("stderr"))?;
    crate::common::write_to(&stderr, &text)
}

fn exports_object() -> Completion<Object> {
    Ok(crate::exports!({
        let classes = classes()?;
        let set_ports_within = js::native_method("setPortsWithin", 2, |call| {
            port::set_ports_within(call.borrowed(0), call.argument(1));
            Ok(Value::Undefined)
        });
        let exports = object([
            ("MessageChannel", Value::from(&classes.channel)),
            ("MessagePort", Value::from(&classes.port)),
            ("setPortsWithin", set_ports_within),
        ]);
        for (name, class) in [
            ("MessageChannel", &classes.channel),
            ("MessagePort", &classes.port),
        ] {
            js::define_library_global(name, &class.into(), Attributes::HIDDEN);
        }
        optional::provide_part("messaging/channel".into(), (&exports).into());
        let check = js::native_method("isPort", 1, |call| Ok(is_port(call.borrowed(0)).into()));
        optional::provide_part("messaging/is_port".into(), check);
        exports
    }))
}

/// `MessageChannel` and `MessagePort`, which are globals, and what the streams of the web need.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(exports_object()?.into())
}

/// The classes, once their globals are there.
pub(crate) fn exported() -> Completion<Value> {
    Ok(exports_object()?.into())
}
