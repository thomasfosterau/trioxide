//! Streams that go from one side to the other.

use std::rc::Rc;

use trioxide_ecma::{self as js, Completion, Deferred, Links, Object, Value};
use worker::wasm_bindgen::JsValue;

use super::{
    engine::{self, Once, function, get, invoke, listen},
    proxy::{handle_of, keep_handle},
    to_engine::{from_promise, to_engine},
    to_program::to_program,
};
use crate::web_streams::{
    common::promised,
    readable::{self, Reads, Request, Source, Stream},
    reader,
    writable::{self, Sink},
};

/// A stream that reads from one of the engine's once something reads from it.
pub(super) fn to_readable(object: &JsValue, is_of_bytes: bool) -> Stream {
    let reader = Rc::new(Once::default());
    let (own, pulled) = (object.clone(), Rc::clone(&reader));
    let pull = js::native_closure("pull", move |call| {
        promised(pull(&own, &pulled, call.argument(0), is_of_bytes))
    });
    let own = object.clone();
    let cancel = js::native_closure("cancel", move |call| {
        let from = reader.get().unwrap_or_else(|| own.clone());
        let cancelled = to_engine(call.borrowed(0))
            .and_then(|reason| invoke(&from, "cancel", &[reason]))
            .and_then(|promise| listen(&promise, |_| Ok(Value::Undefined)));
        promised(cancelled)
    });
    let source = Source::Own { pull, cancel };
    let stream = readable::create(source, 0.0, Value::Undefined, is_of_bytes);
    keep_handle(&js::face(&stream), object);
    stream
}

fn pull(object: &JsValue, reader: &Once, controller: Value, is_of_bytes: bool) -> Completion {
    let reader = reader.get_or(|| invoke(object, "getReader", &[]))?;
    listen(&invoke(&reader, "read", &[])?, move |result| {
        let Some(stream) = readable::controlled_by(&controller) else {
            return Ok(Value::Undefined);
        };
        if get(&result, "done")?.is_truthy() {
            readable::close(&stream)?;
            if is_of_bytes {
                readable::respond_to_close(&stream)?;
            }
            return Ok(Value::Undefined);
        }
        let chunk = to_program(get(&result, "value")?)?;
        let is_empty = is_of_bytes && js::with_bytes(&chunk, <[u8]>::is_empty) == Some(true);
        if !is_empty {
            readable::enqueue(&stream, chunk)?;
        }
        Ok(Value::Undefined)
    })
}

/// A stream that writes to one of the engine's.
pub(super) fn to_writable(object: &JsValue) -> Completion<Object> {
    let writer = Rc::new(Once::default());
    let method = |name: &'static str, count: usize| {
        let (object, writer) = (object.clone(), Rc::clone(&writer));
        Some(js::native_closure(name, move |call| {
            let write = || {
                let writer = writer.get_or(|| invoke(&object, "getWriter", &[]))?;
                let arguments = call.arguments.iter().take(count).map(to_engine);
                let arguments = arguments.collect::<Completion<Vec<_>>>()?;
                listen(&invoke(&writer, name, &arguments)?, to_program)
            };
            promised(write())
        }))
    };
    let sink = Sink::Functions {
        object: Value::Undefined,
        write: method("write", 1),
        close: method("close", 0),
        abort: method("abort", 1),
    };
    let stream = writable::create(sink, 1.0, Value::Undefined, &Value::Undefined)?;
    let own = js::face(&stream);
    keep_handle(&own, object);
    Ok(own)
}

/// The engine's stream for one of the program's, which nothing else can read from then.
pub(super) fn from_readable(stream: &Stream) -> Completion<JsValue> {
    if let Some(known) = handle_of(&js::face(stream).into())
        && !stream.is_disturbed()
        && !stream.is_locked()
    {
        // Nothing has read from the engine's own, so it can go on without the program.
        reader::lock(stream, false)?;
        return Ok(known);
    }
    reader::lock(stream, false)?;
    let (pulled, cancelled) = (stream.clone(), stream.clone());
    let pull = function(move |_, arguments| {
        let passed = Deferred::new();
        let result = from_promise(&passed.promise());
        let controller = arguments.get(0);
        let passing = Passing { controller, passed };
        readable::read(&pulled, Request::Own(Box::new(passing)));
        result
    });
    let cancel = function(move |_, arguments| {
        let reason = to_program(arguments.get(0))?;
        from_promise(&readable::cancel(&cancelled, reason))
    });
    let source = engine::object(&[("pull", pull), ("cancel", cancel)]);
    let strategy = engine::object(&[("highWaterMark", 0.into())]);
    engine::make("ReadableStream", &[source, strategy])
}

/// Passes a chunk on to the engine.
struct Passing {
    controller: JsValue,
    passed: Deferred,
}

impl Reads for Passing {
    fn chunk(&self, value: Value) {
        let passed = to_engine(&value).and_then(|it| invoke(&self.controller, "enqueue", &[it]));
        self.passed.settle(passed.map(|_| Value::Undefined));
    }

    fn close(&self) {
        let closed = invoke(&self.controller, "close", &[]);
        self.passed.settle(closed.map(|_| Value::Undefined));
    }

    fn error(&self, error: Value) {
        self.passed.reject(error);
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.any(&self.passed.promise());
    }
}
