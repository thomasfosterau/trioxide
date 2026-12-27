//! `NodeEventTarget`: an `EventTarget` with the methods of an emitter, whose listeners get the value
//! that an event is about.

use trioxide_ecma::{self as js, Call, Completion, Object, Value, events};

use super::message_event;
use crate::common::{construct_with, global_class};
use crate::{
    access::call as call_method,
    common::{needs_new, object},
    errors::{check_string, out_of_range},
};

thread_local! {
    /// How many listeners a target can have.
    static MOST: js::PrivateName = js::PrivateName::new("most");
}

const DEFAULT_MOST: f64 = 10.0;

fn construct(call: &Call<'_>) -> Completion {
    needs_new(call, "NodeEventTarget")?;
    let parent = global_class(js::host_global_at(js::site!("EventTarget")))?;
    let new_target = call.new_target.unwrap_or(call.function);
    Ok(construct_with(&parent, &[], new_target)?.into())
}

fn add_listener(call: &Call<'_>, is_once: bool) -> Completion {
    let kind = js::to_string(call.borrowed(0))?;
    events::add_value_listener(call.this, kind, call.argument(1), is_once)?;
    Ok(call.this.clone())
}

fn on(call: &Call<'_>) -> Completion {
    add_listener(call, false)
}

fn off(call: &Call<'_>) -> Completion {
    let [kind, listener, options] = [0, 1, 2].map(|index| call.argument(index));
    call_method!(call.this, "removeEventListener", kind, listener, options);
    Ok(call.this.clone())
}

fn emit(call: &Call<'_>) -> Completion {
    let kind = check_string(call.borrowed(0), "type")?;
    let value = call.borrowed(1);
    let had_listeners = events::listener_count(call.this, kind)? > 0;
    events::dispatch_value(call.this, kind, value, || {
        let name = kind.to_string();
        if matches!(&*name, "message" | "messageerror") {
            return message_event(&name, value, &[]);
        }
        let class = js::host_global_at(js::site!("CustomEvent"))?;
        let init = object([("detail", value.clone())]);
        js::evaluate_new(&class, &[kind.clone().into(), init.into()], "CustomEvent")
    })?;
    Ok(had_listeners.into())
}

fn set_max_listeners(call: &Call<'_>) -> Completion {
    let most = call.borrowed(0);
    if !matches!(most, Value::Number(most) if most.get() >= 0.0) {
        return Err(out_of_range("setMaxListeners", ">= 0", most));
    }
    if let Some(target) = call.this.as_object() {
        MOST.with(|name| target.set_private_field(name, most.clone()));
    }
    Ok(Value::Undefined)
}

#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn max_listeners(call: &Call<'_>) -> Completion {
    let own = call.this.as_object();
    let own = own.and_then(|target| MOST.with(|name| target.private_field(name)));
    Ok(own.unwrap_or_else(|| DEFAULT_MOST.into()))
}

pub(super) fn make_class() -> Completion<Object> {
    let parent = js::host_global_at(js::site!("EventTarget"))?;
    let (class, prototype) = js::native_class("NodeEventTarget", 0, parent.as_object(), construct)?;
    class.define_value("defaultMaxListeners", DEFAULT_MOST, js::Attributes::ALL);
    prototype.define_functions(&[
        ("setMaxListeners", 1, set_max_listeners),
        ("getMaxListeners", 0, max_listeners),
        ("eventNames", 0, |call| {
            let kinds = events::listener_types(call.this)?;
            Ok(js::create_array_from_list(kinds.into_iter().map(Value::from)).into())
        }),
        ("listenerCount", 1, |call| {
            let kind = js::to_string(call.borrowed(0))?;
            Ok(events::listener_count(call.this, &kind)?.into())
        }),
        ("off", 3, off),
        ("removeListener", 3, off),
        ("on", 2, on),
        ("addListener", 2, on),
        ("emit", 2, emit),
        ("once", 2, |call| add_listener(call, true)),
        ("removeAllListeners", 1, |call| {
            let kind = match call.borrowed(0) {
                Value::Undefined => None,
                kind => Some(js::to_string(kind)?),
            };
            events::remove_listeners(call.this, kind.as_ref())?;
            Ok(call.this.clone())
        }),
    ]);
    Ok(class)
}
