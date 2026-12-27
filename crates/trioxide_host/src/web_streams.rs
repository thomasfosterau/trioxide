//! The streams of the web platform (<https://streams.spec.whatwg.org>), with Node's errors:
//! `ReadableStream`, `WritableStream`, `TransformStream` and what belongs to them.
//!
//! What the standard calls internal slots are fields of structs, which stand behind the objects of
//! programs. A stream has what the standard keeps in its reader or writer and in its controller too,
//! so that pipes, loops and streams of the library need none of these objects. Those are made once
//! the program asks for them.

mod bytes;
pub(crate) mod common;
mod iterate;
pub(crate) mod pipe;
pub(crate) mod readable;
pub(crate) mod reader;
pub(crate) mod tee;
pub(crate) mod transform;
pub(crate) mod writable;

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, Value};

use crate::{access::call, optional::required_part};

/// The clone steps of a class of streams, which can only be transferred, if the program has what
/// that needs (`web_transfer`).
fn untransferable(name: &'static str) -> Value {
    let steps = Object::new();
    steps.define_value("name", name, Attributes::ALL);
    steps.define_functions(&[
        ("transfer", 1, |call| {
            let steps = transfer_steps(call)?;
            Ok(call!(&steps, "transfer", call.argument(0)))
        }),
        ("move", 2, |call| {
            let steps = transfer_steps(call)?;
            Ok(call!(&steps, "move", call.argument(0), call.argument(1)))
        }),
        ("send", 1, |call| {
            let steps = transfer_steps(call)?;
            Ok(call!(&steps, "send", call.argument(0)))
        }),
        ("receive", 1, |call| {
            let steps = transfer_steps(call)?;
            Ok(call!(&steps, "receive", call.argument(0)))
        }),
    ]);
    steps.into()
}

fn transfer_steps(call: &Call<'_>) -> Completion {
    let all = required_part(
        &js::text!("streams/transfer"),
        "streams that can be transferred",
    )?;
    let name = js::get_v_at(call.this, js::site!("name"))?;
    js::get_v(&all, &js::to_property_key(&name)?)
}

/// The classes that programs can use, with their names.
pub(crate) fn classes() -> [(&'static str, Object); 11] {
    let of = |class: &'static std::thread::LocalKey<common::Class>| {
        class.with(|it| it.constructor.clone())
    };
    [
        ("ReadableStream", of(&readable::STREAMS)),
        ("ReadableStreamDefaultReader", of(&reader::READERS)),
        ("ReadableStreamBYOBReader", of(&reader::BYOB_READERS)),
        ("ReadableStreamBYOBRequest", of(&bytes::REQUESTS)),
        ("ReadableByteStreamController", of(&bytes::CONTROLLERS)),
        (
            "ReadableStreamDefaultController",
            of(&readable::CONTROLLERS),
        ),
        ("TransformStream", of(&transform::STREAMS)),
        (
            "TransformStreamDefaultController",
            of(&transform::CONTROLLERS),
        ),
        ("WritableStream", of(&writable::STREAMS)),
        (
            "WritableStreamDefaultController",
            of(&writable::CONTROLLERS),
        ),
        ("WritableStreamDefaultWriter", of(&writable::WRITERS)),
    ]
}

pub use readable::exports as readable_exports;
pub use writable::exports as writable_exports;

/// `internal/streams/transform`: the class, for modules in JavaScript.
pub fn transform_exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        let class = transform::STREAMS.with(|it| it.constructor.clone());
        exports.define_value("TransformStream", class, Attributes::ALL);
        exports
    });
    Ok(exports.into())
}
