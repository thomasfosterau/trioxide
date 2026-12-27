//! `BroadcastChannel` (<https://html.spec.whatwg.org/multipage/web-messaging.html>), between the
//! channels of the program. If that can have other threads, all of them have mailboxes.

use std::cell::RefCell;

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, Instance, JsString, Object, Throw, Value,
};

use super::{
    construct_with,
    end::{End, Letter, new_end, open_mailbox},
    global_class,
    handle::{Handle, Receive, give_handle, handle_of},
    port::{GETTER, define_handlers, next_message},
};
use crate::{
    common::{invalid_this, needs_new, object, show_as},
    mailbox,
};

thread_local! {
    /// The ends of the open channels with each name.
    static GROUPS: RefCell<Vec<(JsString, Vec<Instance<End>>)>> = const { RefCell::new(Vec::new()) };
}

fn missing(name: &str) -> Throw {
    let message = format!("The \"{name}\" argument must be specified");
    js::coded_error(ErrorKind::Type, "ERR_MISSING_ARGS", &message)
}

fn join(name: &JsString, end: &Instance<End>) {
    if let Some(mailbox) = end.mailbox.get() {
        return mailbox::join_group(&name.to_string(), mailbox);
    }
    GROUPS.with_borrow_mut(|groups| {
        if let Some((_, group)) = groups.iter_mut().find(|(own, _)| own == name) {
            group.push(end.clone());
        } else {
            groups.push((name.clone(), vec![end.clone()]));
        }
    });
}

fn leave(name: &JsString, end: &Instance<End>) {
    if let Some(mailbox) = end.mailbox.get() {
        return mailbox::leave_group(&name.to_string(), mailbox);
    }
    GROUPS.with_borrow_mut(|groups| {
        if let Some((_, group)) = groups.iter_mut().find(|(own, _)| own == name) {
            group.retain(|own| own != end);
        }
        groups.retain(|(_, group)| !group.is_empty());
    });
}

fn construct(call: &Call<'_>) -> Completion {
    needs_new(call, "BroadcastChannel")?;
    if call.arguments.is_empty() {
        return Err(missing("name"));
    }
    let parent = global_class(js::host_global_at(js::site!("EventTarget")))?;
    let new_target = call.new_target.unwrap_or(call.function);
    let channel = construct_with(&parent, &[], new_target)?;
    let name = js::to_string(call.borrowed(0))?;
    let end = if js::has_workers() {
        open_mailbox(mailbox::create(), None)
    } else {
        new_end()
    };
    join(&name, &end);
    let handle = give_handle(&channel, end, Some(name));
    handle.reference(true);
    handle.start();
    Ok(channel.into())
}

/// The handle of `this`, and its name.
fn check(call: &Call<'_>) -> Completion<(Instance<Handle>, JsString)> {
    handle_of(call.this, true)
        .and_then(|handle| Some((handle.clone(), handle.name.clone()?)))
        .ok_or_else(|| invalid_this("BroadcastChannel"))
}

fn close(call: &Call<'_>) -> Completion {
    let (handle, name) = check(call)?;
    if handle.is_open() {
        if let Some(end) = handle.end.get().object() {
            leave(&name, end);
        }
        handle.stop();
        handle.close();
    }
    Ok(Value::Undefined)
}

fn post_message(call: &Call<'_>) -> Completion {
    let (handle, name) = check(call)?;
    if call.arguments.is_empty() {
        return Err(missing("message"));
    }
    let end = handle.is_open().then_some(handle.end.get());
    let Some(end) = end.and_then(js::Nullable::into_object) else {
        let message = "BroadcastChannel is closed.";
        return Err(js::dom_exception("InvalidStateError", message));
    };
    let (mut copy, _) = js::structured_clone(call.borrowed(0), &[], None)?;
    if let Some(mailbox) = end.mailbox.get() {
        let ports = js::create_array_from_list([]);
        let content = js::create_array_from_list([copy, ports.into()]);
        mailbox::broadcast(mailbox, &content.into(), &name.to_string())?;
        return Ok(Value::Undefined);
    }
    let others = GROUPS.with_borrow(|groups| {
        let group = groups.iter().find(|(own, _)| *own == name);
        group.map(|(_, group)| group.clone()).unwrap_or_default()
    });
    let mut is_taken = false;
    for other in others.iter().filter(|other| **other != end) {
        if is_taken {
            copy = js::structured_clone(&copy, &[], None)?.0;
        }
        other.receive(Letter {
            value: copy.clone(),
            ..Letter::default()
        });
        is_taken = true;
    }
    Ok(Value::Undefined)
}

fn refer(call: &Call<'_>, is_referenced: bool) -> Completion {
    check(call)?.0.reference(is_referenced);
    Ok(call.this.clone())
}

fn show(call: &Call<'_>) -> Completion {
    let (handle, name) = check(call)?;
    if matches!(call.borrowed(0), Value::Number(depth) if depth.get() < 0.0) {
        return Ok("BroadcastChannel".into());
    }
    let shown = object([("name", name.into()), ("active", handle.is_open().into())]);
    show_as("BroadcastChannel", &shown, call)
}

/// `BroadcastChannel`, which is a global.
pub(crate) fn class() -> Completion<Object> {
    Ok(crate::exports!({
        let parent = js::host_global_at(js::site!("EventTarget"))?;
        let made = js::native_class("BroadcastChannel", 1, parent.as_object(), construct)?;
        let (class, prototype) = made;
        let custom = js::shared_symbol("nodejs.util.inspect.custom");
        prototype.define_symbol_method(custom, 2, show);
        prototype.define_accessor("name", |call| Ok(check(call)?.1.into()), None, GETTER);
        prototype.define_functions(&[("close", 0, close), ("postMessage", 1, post_message)]);
        prototype.define_methods(&[
            ("ref", 0, |call| refer(call, true)),
            ("unref", 0, |call| refer(call, false)),
        ]);
        define_handlers(&prototype);
        js::define_library_global("BroadcastChannel", &(&class).into(), Attributes::HIDDEN);
        class
    }))
}

#[cfg(feature = "worker_threads")]
pub(crate) fn is_channel(value: &Value) -> bool {
    handle_of(value, true).is_some()
}

/// The next message for a channel.
#[cfg(feature = "worker_threads")]
pub(crate) fn receive_broadcast(channel: &Value) -> Completion<Option<Value>> {
    handle_of(channel, true).map_or(Ok(None), |handle| next_message(&handle))
}

/// `BroadcastChannel`, which is a global.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(object([("BroadcastChannel", class()?.into())]).into())
}
