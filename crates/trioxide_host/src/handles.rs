//! `NativeHandle`: sockets that nothing here uses yet, or any more. They come from another process,
//! or go to one.

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, Value};

use crate::held;

/// `new NativeHandle(id, isPacket)`, where `native:held` has the socket by the `id`.
fn construct(call: &Call<'_>) -> Completion {
    let (_, prototype) = class()?;
    let made = Object::create(Some(js::prototype_for(call, &prototype)?));
    made.define_value("id", call.argument(0), Attributes::ALL);
    let is_packet = js::to_boolean(call.borrowed(1));
    made.define_value("isPacket", is_packet, Attributes::ALL);
    Ok(made.into())
}

/// Closes it, unless a socket was made of it.
fn close(call: &Call<'_>) -> Completion {
    held::take(&id_of(call.this)?)?;
    Ok(Value::Undefined)
}

fn class() -> Completion<(Object, Object)> {
    let class = crate::exports!({
        let (class, prototype) = js::native_class("NativeHandle", 1, None, construct)?;
        prototype.define_methods(&[("close", 0, close)]);
        class
    });
    let prototype = js::get_v_at(&(&class).into(), js::site!("prototype"))?;
    Ok((class, prototype.as_object().cloned().unwrap_or_default()))
}

/// One for what [`held`] has by a number.
pub(crate) fn native_handle(id: Value, is_packet: bool) -> Completion {
    let class = class()?.0.into();
    js::evaluate_new(&class, &[id, is_packet.into()], "NativeHandle")
}

pub(crate) fn is_native_handle(value: &Value) -> Completion<bool> {
    js::ordinary_has_instance(&class()?.0.into(), value)
}

/// The number that [`held`] has it by.
pub(crate) fn id_of(handle: &Value) -> Completion {
    js::get_v_at(handle, js::site!("id"))
}

/// `internal/handles`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        exports.define_value("NativeHandle", class()?.0, Attributes::ALL);
        exports
    });
    Ok(exports.into())
}
