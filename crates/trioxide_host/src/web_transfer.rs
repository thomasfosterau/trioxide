//! Web streams that move to another port or thread (Streams Standard §8.2, "Transferable streams").
//! The original stays where it is, and what goes through it goes through a pair of message ports
//! too.

use std::cell::{Cell, RefCell};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Cyclic, Deferred, Header, Instance, Kept, Links,
    Nullable, Object, Value, ValueLink,
};

use crate::{
    access::{call, get, put},
    functions::{closure, function_of},
    optional::{provide_part, required_part},
    web_streams::{
        pipe::{Prevented, pipe},
        readable::{self, Readable, Source, State},
        transform::{self, Transform},
        writable::{self, Sink, Writable},
    },
};

/// `{ type, value }`, as the two ends send it.
fn message(kind: &str, value: Value) -> Value {
    let keys = js::literal![js::key!("type"), js::key!("value")];
    js::object_literal(keys, [kind.into(), value]).into()
}

/// `PackAndPostMessageHandlingError`.
fn post(port: &Value, kind: &str, value: Value) -> Completion<()> {
    let sent = || -> Completion<()> {
        call!(port, "postMessage", message(kind, value));
        Ok(())
    };
    if let Err(throw) = sent() {
        call!(port, "postMessage", message("error", throw.value().clone()));
        return Err(throw);
    }
    Ok(())
}

/// Says why this end is over, and closes the port.
fn end(port: &Value, reason: Value) -> Completion {
    let posted = post(port, "error", reason);
    call!(port, "close");
    posted.map(|()| Value::Undefined)
}

/// Listens to a port. Both functions belong to `stream`: `on_message` gets what the other end sent,
/// and `fail` an error.
fn listen(port: &Value, on_message: Value, fail: &Value) -> Completion<()> {
    put!(port, "onmessage", on_message);
    let on_error = closure([port, fail], |call| {
        let [port, fail] = call.values();
        let text = "Internal transferred ReadableStream error";
        let error = js::dom_exception("DataCloneError", text).into_value();
        call!(port, "postMessage", message("error", error.clone()));
        js::call(fail, &Value::Undefined, &[error])?;
        call!(port, "close");
        Ok(Value::Undefined)
    });
    put!(port, "onmessageerror", on_error);
    // Only one that is in use keeps the program running.
    call!(port, "unref");
    Ok(())
}

/// What a message says: its type, and its value.
fn read_message(call: &Call<'_>) -> Completion<(js::JsString, Value)> {
    let data = get!(call.borrowed(0), "data");
    Ok((js::to_string(&get!(&data, "type"))?, get!(&data, "value")))
}

/// `SetUpCrossRealmTransformReadable`: a stream of what comes from a port. One that `is_used` keeps
/// the program running once something reads it.
fn read_from(port: &Value, is_used: bool, mark: f64) -> Completion<readable::Stream> {
    let pull = closure([port, &is_used.into()], |call| {
        let [port, is_used] = call.values();
        if js::to_boolean(is_used) {
            call!(port, "ref");
        }
        call!(port, "postMessage", message("pull", Value::Undefined));
        Ok(Value::Undefined)
    });
    let cancel = closure([port], |call| {
        let [port] = call.values();
        end(port, call.argument(0))
    });
    let source = Source::Own { pull, cancel };
    let stream = readable::create(source, mark, Value::Undefined, false);
    let own = js::face(&stream).into();
    let on_message = closure([port, &own], |call| {
        let [port, own] = call.values();
        let stream = js::instance_behind::<Readable>(own).expect("the library made it");
        let (kind, value) = read_message(call)?;
        match kind.as_ascii() {
            Some("chunk") => {
                readable::enqueue(&stream, value)?;
                return Ok(Value::Undefined);
            }
            Some("close") => readable::close(&stream)?,
            _ => readable::fail(&stream, value),
        }
        call!(port, "close");
        Ok(Value::Undefined)
    });
    let fail = closure([&own], |call| {
        let [own] = call.values();
        if let Some(stream) = js::instance_behind(own) {
            readable::fail(&stream, call.argument(0));
        }
        Ok(Value::Undefined)
    });
    listen(port, on_message, &fail)?;
    Ok(stream)
}

/// What sends the chunks of a stream to a port.
struct Sender {
    header: Header,
    port: ValueLink,
    is_used: bool,
    /// Whether the other end has asked for a chunk.
    is_wanted: Cell<bool>,
    /// The chunk that waits for that, and the promise of its write.
    chunk: ValueLink,
    waiting: RefCell<Option<Deferred>>,
}

impl Cyclic for Sender {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.value(&self.port);
        links.value(&self.chunk);
        if let Some(waiting) = &*self.waiting.borrow() {
            links.any(&waiting.promise());
        }
    }
}

impl Sender {
    /// Sends the chunk that waits, if the other end wants one.
    fn go_on(&self) {
        if !self.is_wanted.get() {
            return;
        }
        let Some(waiting) = self.waiting.take() else {
            return;
        };
        self.is_wanted.set(false);
        let port = self.port.get();
        let send = || -> Completion {
            if let Err(throw) = post(&port, "chunk", self.chunk.take()) {
                call!(&port, "close");
                return Err(throw);
            }
            Ok(Value::Undefined)
        };
        waiting.settle(send());
    }
}

/// `SetUpCrossRealmTransformWritable`: a stream that sends its chunks to a port.
fn write_to(port: &Value, is_used: bool) -> Completion<writable::Stream> {
    let sender = Instance::new(Sender {
        header: Header::new(),
        port: ValueLink::new(port.clone()),
        is_used,
        is_wanted: Cell::default(),
        chunk: ValueLink::default(),
        waiting: RefCell::default(),
    });
    let write = function_of(&js::key!("write"), 1, &sender, |call| {
        let [sender] = call.instances();
        let sender: &Instance<Sender> = sender.instance();
        if sender.is_used {
            call!(&sender.port.get(), "ref");
        }
        sender.link_value(|it| &it.chunk, call.argument(0));
        let waiting = Deferred::new();
        let promise = waiting.promise();
        *sender.waiting.borrow_mut() = Some(waiting);
        sender.go_on();
        Ok(promise)
    });
    let close = closure([port], |call| {
        let [port] = call.values();
        call!(port, "postMessage", message("close", Value::Undefined));
        call!(port, "close");
        Ok(Value::Undefined)
    });
    let abort = closure([port], |call| {
        let [port] = call.values();
        end(port, call.argument(0))
    });
    let sink = Sink::Functions {
        object: Value::Undefined,
        write: Some(write),
        close: Some(close),
        abort: Some(abort),
    };
    let stream = writable::create(sink, 1.0, Value::Undefined, &Value::Undefined)?;
    let own: Value = js::face(&stream).into();
    let kept = Kept::of_cyclic(&Nullable::of(sender));
    let on_message = js::function_create(
        js::FunctionKind::Method,
        &js::key!("onmessage"),
        1,
        js::captured([], [&own], [kept]),
        |call| {
            let ([own], [sender]) = (call.values(), call.instances());
            let (kind, value) = read_message(call)?;
            if kind.as_ascii() == Some("error")
                && let Some(stream) = js::instance_behind(own)
            {
                writable::fail(&stream, value);
            }
            let sender: &Instance<Sender> = sender.instance();
            sender.is_wanted.set(true);
            sender.go_on();
            Ok(Value::Undefined)
        },
    );
    let fail = closure([&own], |call| {
        let [own] = call.values();
        if let Some(stream) = js::instance_behind(own) {
            writable::fail(&stream, call.argument(0));
        }
        Ok(Value::Undefined)
    });
    listen(port, on_message.into(), &fail)?;
    Ok(stream)
}

/// What the module of message ports provides.
fn channel() -> Completion {
    required_part(
        &js::text!("messaging/channel"),
        "streams that can be transferred",
    )
}

/// Remembers the ports of what a stream is transferred to: the one it uses, and that of the original
/// until that has it.
fn link<T: js::Faced>(
    stream: &Instance<T>,
    ports: fn(&T) -> &ValueLink,
    port: &Value,
    original: Value,
) -> Completion {
    let object: Value = js::face(stream).into();
    let within = js::create_array_from_list([port.clone()]);
    call!(&channel()?, "setPortsWithin", object.clone(), within);
    let both = js::create_array_from_list([port.clone(), original]);
    stream.link_value(ports, both.into());
    Ok(object)
}

fn link_readable(port: &Value, original: Value) -> Completion {
    let stream = read_from(port, true, 0.0)?;
    link(&stream, |it| &it.ports, port, original)
}

fn link_writable(port: &Value, original: Value) -> Completion {
    let stream = write_to(port, true)?;
    link(&stream, |it| &it.ports, port, original)
}

fn transfer(name: &str, is_locked: bool, make: fn(&Value, Value) -> Completion) -> Completion {
    if is_locked {
        let message = format!("Cannot transfer a locked {name}");
        return Err(js::dom_exception("DataCloneError", &message));
    }
    let class = get!(&channel()?, "MessageChannel");
    let ports = js::evaluate_new(&class, &[], "MessageChannel")?;
    make(&get!(&ports, "port2"), get!(&ports, "port1"))
}

fn transfer_readable(stream: &Readable) -> Completion {
    transfer("ReadableStream", stream.is_locked(), link_readable)
}

fn transfer_writable(stream: &Writable) -> Completion {
    transfer("WritableStream", stream.is_locked(), link_writable)
}

/// The ports that [`link`] remembered.
fn port_of(ports: &ValueLink, index: usize) -> Completion {
    let key = if index == 0 { "0" } else { "1" };
    js::get_v(&ports.get(), &key.into())
}

fn move_readable(stream: &readable::Stream, copy: &Readable) -> Completion<()> {
    let destination = write_to(&port_of(&copy.ports, 1)?, false)?;
    let done = pipe(
        stream,
        &destination,
        Prevented::default(),
        &Value::Undefined,
    )?;
    js::set_handled(&done);
    Ok(())
}

fn move_writable(stream: &writable::Stream, copy: &Writable) -> Completion<()> {
    let source = read_from(&port_of(&copy.ports, 1)?, false, 1.0)?;
    let done = pipe(&source, stream, Prevented::default(), &Value::Undefined)?;
    js::set_handled(&done);
    Ok(())
}

fn readable_of(value: &Value) -> readable::Stream {
    js::instance_behind(value).expect("only called with its own objects")
}

fn writable_of(value: &Value) -> writable::Stream {
    js::instance_behind(value).expect("only called with its own objects")
}

fn transform_of(value: &Value) -> Instance<Transform> {
    js::instance_behind(value).expect("only called with its own objects")
}

/// What another thread makes a stream of: its port, or what ended it before anyone had it.
fn description(name: &str, value: Value) -> Object {
    let object = Object::new();
    object.define_value(name, value, Attributes::ALL);
    object
}

fn readable_steps() -> Object {
    let steps = Object::new();
    steps.define_functions(&[
        ("transfer", 1, |call| {
            transfer_readable(&readable_of(call.borrowed(0)))
        }),
        ("move", 2, |call| {
            let copy = readable_of(call.borrowed(1));
            move_readable(&readable_of(call.borrowed(0)), &copy)?;
            Ok(Value::Undefined)
        }),
        ("send", 1, |call| {
            let stream = readable_of(call.borrowed(0));
            Ok(match stream.state.get() {
                State::Readable => description("port", port_of(&stream.ports, 0)?),
                State::Closed => description("isClosed", true.into()),
                State::Errored => description("error", stream.error.get()),
            }
            .into())
        }),
        ("receive", 1, |call| {
            let data = call.borrowed(0);
            let port = get!(data, "port");
            if !port.is_undefined() {
                return link_readable(&port, Value::Undefined);
            }
            let stream = readable::create(Source::Nothing, 1.0, Value::Undefined, false);
            if js::to_boolean(&get!(data, "isClosed")) {
                readable::close(&stream)?;
            } else {
                readable::fail(&stream, get!(data, "error"));
            }
            Ok(js::face(&stream).into())
        }),
    ]);
    steps
}

fn writable_steps() -> Object {
    let steps = Object::new();
    steps.define_functions(&[
        ("transfer", 1, |call| {
            transfer_writable(&writable_of(call.borrowed(0)))
        }),
        ("move", 2, |call| {
            let copy = writable_of(call.borrowed(1));
            move_writable(&writable_of(call.borrowed(0)), &copy)?;
            Ok(Value::Undefined)
        }),
        ("send", 1, |call| {
            let stream = writable_of(call.borrowed(0));
            Ok(if stream.is_writable() {
                description("port", port_of(&stream.ports, 0)?)
            } else {
                description("error", stream.any_error())
            }
            .into())
        }),
        ("receive", 1, |call| {
            let data = call.borrowed(0);
            let port = get!(data, "port");
            if !port.is_undefined() {
                return link_writable(&port, Value::Undefined);
            }
            let nothing = Value::Undefined;
            let stream = writable::create(Sink::Nothing, 1.0, Value::Undefined, &nothing)?;
            writable::fail(&stream, get!(data, "error"));
            Ok(js::face(&stream).into())
        }),
    ]);
    steps
}

fn transform_steps() -> Object {
    let steps = Object::new();
    steps.define_functions(&[
        ("transfer", 1, |call| {
            let stream = transform_of(call.borrowed(0));
            let readable = readable_of(&transfer_readable(&stream.readable())?);
            let writable = writable_of(&transfer_writable(&stream.writable())?);
            let ports = [port_of(&readable.ports, 0)?, port_of(&writable.ports, 0)?];
            let copy: Value = js::face(&transform::join(&readable, &writable)).into();
            let ports = js::create_array_from_list(ports);
            call!(&channel()?, "setPortsWithin", copy.clone(), ports);
            Ok(copy)
        }),
        ("move", 2, |call| {
            let stream = transform_of(call.borrowed(0));
            let copy = transform_of(call.borrowed(1));
            move_readable(&stream.readable(), &copy.readable())?;
            move_writable(&stream.writable(), &copy.writable())?;
            Ok(Value::Undefined)
        }),
        ("send", 1, |call| {
            let stream = transform_of(call.borrowed(0));
            let object = description("readable", stream.readable_object());
            object.define_value("writable", stream.writable_object(), Attributes::ALL);
            Ok(object.into())
        }),
        ("receive", 1, |call| {
            let data = call.borrowed(0);
            let readable = readable_of(&get!(data, "readable"));
            let writable = writable_of(&get!(data, "writable"));
            Ok(js::face(&transform::join(&readable, &writable)).into())
        }),
    ]);
    steps
}

/// `internal/streams/transfer`, which is only the optional part that says how streams move. It makes
/// their classes too, because the data that a thread starts with is read before anything uses them.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let steps = Object::new();
        steps.define_value("ReadableStream", readable_steps(), Attributes::ALL);
        steps.define_value("WritableStream", writable_steps(), Attributes::ALL);
        steps.define_value("TransformStream", transform_steps(), Attributes::ALL);
        provide_part(js::text!("streams/transfer"), steps.into());
        super::web_streams::classes();
        Object::new()
    });
    Ok(exports.into())
}
