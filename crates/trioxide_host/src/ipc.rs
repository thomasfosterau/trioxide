//! The channel between a process and the one that started it: messages as lines of JSON, as Node has
//! them, so that compiled programs and Node understand each other.
//!
//! A socket goes along with a message. The next one only goes once the other process says that it
//! has the first, and messages in between wait, which keeps their order.

#[cfg(feature = "ipc_handles")]
pub mod handles;
mod state;

use std::cell::{Cell, OnceCell};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, Instance, JsString, Object, Symbol, Throw,
    Value,
};

use self::state::{ChannelState, Unanswered, channel_state};
use crate::{
    access::{call, get, is, put},
    common::{closure, is_function, object, process},
    errors::{check_object, failed_call, invalid_type},
    events, held, tcp,
};

type Channel = Instance<ChannelState>;

/// How much may wait before `send` says to stop.
const MOST_WAITING: usize = 65536 * 2;
/// How often a socket is sent again that didn't arrive.
const MOST_RETRIES: u32 = 3;

/// Sockets that go along with messages, which only some programs have.
#[derive(Clone, Copy)]
struct Passing {
    /// The name of the kind of something that a program sends. Throws if it has none.
    kind_of: fn(&Value) -> Completion<&'static str>,
    /// Another descriptor for the same thing, or `undefined` if it's closed. Adds to the message
    /// what the other process has to know.
    hold: fn(&'static str, &Value, &Object, bool, &Channel) -> Completion,
    /// Gives the socket of a message to a function, given its number.
    receive: fn(&Value, &Value, &Value, &Channel) -> Completion<()>,
}

thread_local! {
    static PASSING: Cell<Option<Passing>> = const { Cell::new(None) };
    static PENDING: Symbol = Symbol::new(Some("kPendingMessages".into()));
}

/// The class of `process.channel`.
fn class() -> Completion<(Object, Object)> {
    thread_local!(static CLASS: OnceCell<(Object, Object)> = const { OnceCell::new() });
    if let Some(class) = CLASS.with(|own| own.get().cloned()) {
        return Ok(class);
    }
    let made = js::native_class("Control", 1, Some(&events::class()?), |_| {
        Err(js::type_error("Illegal constructor"))
    })?;
    made.1.define_methods(&[
        ("refCounted", 0, |call| {
            add_reference(&channel_state!(call.this));
            Ok(Value::Undefined)
        }),
        ("unrefCounted", 0, |call| {
            remove_reference(call.this)?;
            Ok(Value::Undefined)
        }),
        ("ref", 0, |call| {
            refer(&channel_state!(call.this), true);
            Ok(Value::Undefined)
        }),
        ("unref", 0, |call| {
            refer(&channel_state!(call.this), false);
            Ok(Value::Undefined)
        }),
    ]);
    Ok(CLASS.with(|own| own.get_or_init(|| made).clone()))
}

fn refer(state: &Channel, wanted: bool) {
    state.is_explicit.set(true);
    tcp::refer_to(state.stream.get(), wanted);
}

fn add_reference(state: &Channel) {
    state.references.update(|count| count + 1);
    if state.references.get() == 1 && !state.is_explicit.get() {
        tcp::refer_to(state.stream.get(), true);
    }
}

fn remove_reference(control: &Value) -> Completion<()> {
    let state = channel_state!(control);
    state.references.update(|count| count - 1);
    if state.references.get() == 0 && !state.is_explicit.get() {
        tcp::refer_to(state.stream.get(), false);
        call!(control, "emit", "unref");
    }
    Ok(())
}

fn command(name: &str) -> Value {
    object([("cmd", name.into())]).into()
}

/// The `cmd` of a message, if it has one.
fn command_of(message: &Value) -> Completion<Option<String>> {
    if message.as_object().is_none() {
        return Ok(None);
    }
    Ok(match get!(message, "cmd") {
        Value::String(command) => Some(command.to_string()),
        _ => None,
    })
}

fn is_internal(message: &Value) -> Completion<bool> {
    let command = command_of(message)?;
    let rest = command.as_deref().and_then(|own| own.strip_prefix("NODE_"));
    Ok(rest.is_some_and(|rest| !rest.is_empty()))
}

fn has_listeners(target: &Value) -> Completion<bool> {
    let count = call!(target, "listenerCount", "message");
    Ok(js::to_number(&count)? > 0.0)
}

fn pending() -> js::PropertyKey {
    PENDING.with(Clone::clone).into()
}

/// Gives the program a message, or keeps it until something listens.
fn deliver(target: &Value, message: Value, socket: Value) -> Completion<()> {
    let is_own = is_internal(&message)?;
    if is_own || has_listeners(target)? {
        let event = if is_own { "internalMessage" } else { "message" };
        call!(target, "emit", event, message, socket);
        return Ok(());
    }
    let control = get!(target, "channel");
    if js::to_boolean(&control) {
        let waiting = js::get_v(&control, &pending())?;
        let one = js::create_array_from_list([message, socket]);
        call!(&waiting, "push", one);
    }
    Ok(())
}

fn receive(state: &Channel, message: Value, socket: Value) -> Completion<()> {
    let target = state.target.get();
    if is!(&target, "channel") {
        js::next_tick(move || {
            deliver(&target, message, socket)?;
            Ok(Value::Undefined)
        });
    }
    Ok(())
}

impl ChannelState {
    fn close_stream(&self) {
        if self.is_open.replace(false) {
            tcp::close_handle(self.stream.get(), Value::Undefined);
        }
    }

    fn drop_unanswered(&self) -> Completion<()> {
        let old = self.unanswered.take();
        old.map_or(Ok(()), |old| release(&old.own))
    }
}

/// Closes the descriptor of a `NativeHandle`.
fn release(handle: &Value) -> Completion<()> {
    held::take(&get!(handle, "id"))?;
    Ok(())
}

/// Goes on once the other process said whether it has the socket that was sent last.
fn on_answer(control: &Value, is_received: bool) -> Completion<()> {
    let state = channel_state!(control);
    let target = state.target.get();
    if is_received {
        state.drop_unanswered()?;
    } else {
        let is_lost = state.unanswered.borrow_mut().as_mut().is_some_and(|sent| {
            sent.retries += 1;
            sent.retries > MOST_RETRIES
        });
        if is_lost {
            state.drop_unanswered()?;
            let warning = "Handle did not reach the receiving process correctly";
            let kind = "SentHandleNotReceivedWarning";
            call!(&process()?, "emitWarning", warning, kind);
        }
    }
    let next = state.queue.take().unwrap_or_default();
    let again = state.unanswered.borrow().as_ref().map(|sent| {
        (
            sent.text.clone(),
            sent.own.clone(),
            sent.options.clone(),
            sent.callback.clone(),
        )
    });
    if let Some((text, own, options, callback)) = again {
        state.queue.replace(Some(Vec::new()));
        transmit(control, &text, Some(&own), &options, &callback)?;
    }
    for [message, sent, options, callback] in next {
        call!(&target, "_send", message, sent, options, callback);
    }
    let is_done = state.queue.borrow().is_none();
    if is_done && !is!(&target, "connected") && is!(&target, "channel") {
        call!(&target, "_disconnect");
    }
    Ok(())
}

/// The listener for messages that Node itself sends.
fn on_internal(call: &Call<'_>) -> Completion {
    let [control] = call.values();
    let state = channel_state!(control);
    let target = state.target.get();
    let (message, own) = (call.borrowed(0), call.borrowed(1));
    let command_name = command_of(message)?.unwrap_or_default();
    match command_name.as_str() {
        "NODE_HANDLE_ACK" => on_answer(control, true)?,
        "NODE_HANDLE_NACK" => on_answer(control, false)?,
        "NODE_HANDLE" if is!(&target, "channel") => {
            let answer = if own.is_undefined() {
                "NODE_HANDLE_NACK"
            } else {
                "NODE_HANDLE_ACK"
            };
            call!(&target, "_send", command(answer), Value::Null, true);
            if own.is_undefined() {
                return Ok(Value::Undefined);
            }
            let content = get!(message, "msg");
            let Some(passing) = PASSING.get() else {
                held::take(own)?;
                receive(&state, content, Value::Undefined)?;
                return Ok(Value::Undefined);
            };
            let emit = closure("", [control, &content], |call| {
                let [control, content] = call.values();
                receive(&channel_state!(control), content.clone(), call.argument(0))?;
                Ok(Value::Undefined)
            });
            (passing.receive)(message, own, &emit, &state)?;
        }
        _ => {}
    }
    Ok(Value::Undefined)
}

/// The end of the channel.
fn on_end(state: &Channel) -> Completion {
    let target = state.target.get();
    let has_queue = state.queue.take().is_some();
    if is!(&target, "connected") {
        call!(&target, "disconnect");
    } else if has_queue {
        call!(&target, "_disconnect");
    }
    state.close_stream();
    put!(&target, "channel", Value::Null);
    let on_close = state.on_close.get();
    if is_function(&on_close) {
        js::call(&on_close, &Value::Undefined, &[])?;
    }
    Ok(Value::Undefined)
}

/// Reads the lines that arrive.
fn on_data(call: &Call<'_>) -> Completion {
    let [control] = call.values();
    let state = channel_state!(control);
    // At most one comes at a time, with the first byte of its message.
    if !call.borrowed(1).is_undefined() {
        state.received.replace(call.argument(1));
    }
    let arrived = js::with_bytes(call.borrowed(0), |data| {
        let mut all = state.rest.take();
        all.extend_from_slice(data);
        let end = all.iter().rposition(|byte| *byte == b'\n');
        state
            .rest
            .replace(all.split_off(end.map_or(0, |end| end + 1)));
        all
    });
    let Some(arrived) = arrived else {
        return on_end(&state);
    };
    let json = js::host_global_at(js::site!("JSON"))?;
    let lines = arrived
        .strip_suffix(b"\n")
        .map(|all| all.split(|byte| *byte == b'\n'));
    for line in lines.into_iter().flatten() {
        let message = call!(&json, "parse", String::from_utf8_lossy(line).into_owned());
        let is_socket = command_of(&message)?.is_some_and(|name| name == "NODE_HANDLE");
        let own = if is_socket {
            state.received.take()
        } else {
            Value::Undefined
        };
        receive(&state, message, own)?;
    }
    Ok(Value::Undefined)
}

/// Gives the program what came before anything listened.
#[expect(clippy::unnecessary_wraps, reason = "as all functions")]
fn on_new_listener(call: &Call<'_>) -> Completion {
    let [target] = call.values();
    let target = target.clone();
    js::next_tick(move || {
        let control = get!(&target, "channel");
        if !js::to_boolean(&control) || !has_listeners(&target)? {
            return Ok(Value::Undefined);
        }
        let messages = js::get_v(&control, &pending())?;
        js::put_value(&control, &pending(), js::create_array_from_list([]).into())?;
        for one in js::create_list_from_array_like(&messages)? {
            let mut arguments = vec!["message".into()];
            arguments.extend(js::create_list_from_array_like(&one)?);
            js::Method::member(&target, js::site!("emit"))?.call(&arguments, "target.emit")?;
        }
        Ok(Value::Undefined)
    });
    Ok(Value::Undefined)
}

#[cold]
fn coded(code: &str, message: &str) -> Throw {
    js::coded_error(ErrorKind::Error, code, message)
}

/// `send(message, socket, options, callback)`.
fn send(call: &Call<'_>) -> Completion {
    let this = call.this;
    let (mut sent, mut given, mut callback) =
        (call.argument(1), call.argument(2), call.argument(3));
    if is_function(&sent) {
        callback = std::mem::take(&mut sent);
        given = Value::Undefined;
    } else if is_function(&given) {
        callback = std::mem::take(&mut given);
    } else if !given.is_undefined() {
        check_object(&given, "options")?;
    }
    if is!(this, "connected") {
        let options = object([("swallowErrors", false.into())]);
        js::copy_data_properties(&options, &given, &[])?;
        return Ok(call!(
            this,
            "_send",
            call.argument(0),
            sent,
            options,
            callback
        ));
    }
    let error = coded("ERR_IPC_CHANNEL_CLOSED", "Channel closed").into_value();
    let this = this.clone();
    js::next_tick(move || {
        if is_function(&callback) {
            js::call(&callback, &Value::Undefined, &[error])
        } else {
            Ok(call!(&this, "emit", "error", error))
        }
    });
    Ok(false.into())
}

/// Lets a message wait, and returns whether it's the only one.
fn enqueue(state: &Channel, arguments: [Value; 4]) -> Option<bool> {
    let mut queue = state.queue.borrow_mut();
    let queue = queue.as_mut()?;
    queue.push(arguments);
    Some(queue.len() == 1)
}

/// `_send(message, socket, options, callback)`, where the options can be only `swallowErrors`.
fn send_now(call: &Call<'_>) -> Completion {
    let [control] = call.values();
    let state = channel_state!(control);
    let (mut message, sent, callback) = (call.argument(0), call.borrowed(1), call.argument(3));
    match &message {
        Value::Undefined => {
            return Err(js::coded_error(
                ErrorKind::Type,
                "ERR_MISSING_ARGS",
                "The \"message\" argument must be specified",
            ));
        }
        Value::String(_) | Value::Number(_) | Value::Boolean(_) | Value::Null => {}
        Value::Object(own) if !own.is_callable() => {}
        other => {
            let expected = "one of type string, object, number, or boolean";
            return Err(invalid_type("message", expected, other));
        }
    }
    let options = match call.argument(2) {
        own @ Value::Boolean(_) => object([("swallowErrors", own)]).into(),
        own => own,
    };
    let given = [
        message.clone(),
        sent.clone(),
        options.clone(),
        callback.clone(),
    ];
    let mut own = Value::Undefined;
    let mut kind = "";
    let mut stays_open = false;
    if js::to_boolean(sent) {
        let passing = PASSING.get().ok_or_else(not_sendable)?;
        kind = (passing.kind_of)(sent)?;
        if let Some(is_first) = enqueue(&state, given) {
            return Ok(is_first.into());
        }
        stays_open = !options.is_nullish() && is!(&options, "keepOpen");
        let wrapped = object([
            ("cmd", "NODE_HANDLE".into()),
            ("type", kind.into()),
            ("msg", message.clone()),
        ]);
        own = (passing.hold)(kind, sent, &wrapped, stays_open, &state)?;
        // Otherwise it was sent before, or closed.
        if !own.is_undefined() {
            message = wrapped.into();
        }
    } else {
        let command = command_of(&message)?;
        let is_answer = matches!(
            command.as_deref(),
            Some("NODE_HANDLE_ACK" | "NODE_HANDLE_NACK")
        );
        let [message, _, options, callback] = given;
        if !is_answer
            && let Some(is_first) = enqueue(&state, [message, Value::Null, options, callback])
        {
            return Ok(is_first.into());
        }
    }
    let json = js::host_global_at(js::site!("JSON"))?;
    let text = js::to_string(&call!(&json, "stringify", message))?;
    let text = text.concat(&"\n".into());
    let has_own = !own.is_undefined();
    if has_own {
        state.queue.replace(Some(Vec::new()));
    }
    let has_room = transmit(control, &text, has_own.then_some(&own), &options, &callback)?;
    if has_own && kind == "net.Socket" && !stays_open {
        state.unanswered.replace(Some(Unanswered {
            text,
            own,
            options,
            callback,
            retries: 0,
        }));
    } else if has_own && !kind.ends_with(".Native") {
        // The others still belong to who sent them.
        release(&own)?;
    }
    Ok(has_room.into())
}

#[cold]
fn not_sendable() -> Throw {
    js::coded_error(
        ErrorKind::Type,
        "ERR_INVALID_HANDLE_TYPE",
        "This handle type cannot be sent",
    )
}

/// Writes a message, maybe with a socket. Returns whether there is room for more.
fn transmit(
    control: &Value,
    text: &JsString,
    own: Option<&Value>,
    options: &Value,
    callback: &Value,
) -> Completion<bool> {
    let state = channel_state!(control);
    let size = text.len();
    let bytes = text.to_string().into_bytes();
    let written = || {
        #[expect(clippy::cast_precision_loss, reason = "no text is as long")]
        let size = (size as f64).into();
        closure("", [control, options, callback, &size], on_written)
    };
    let is_done = match own {
        None => tcp::send(state.stream.get(), bytes, written),
        Some(own) => {
            let id = get!(own, "id");
            tcp::send_with(state.stream.get(), bytes, &id, written)?
        }
    };
    if !is_done {
        state.waiting.update(|waiting| waiting + size);
        add_reference(&state);
    } else if is_function(callback) {
        let callback = callback.clone();
        js::next_tick(move || js::call(&callback, &Value::Undefined, &[Value::Null]));
    }
    Ok(state.waiting.get() < MOST_WAITING)
}

/// What happens once a message is written that couldn't be at once.
fn on_written(call: &Call<'_>) -> Completion {
    let [control, options, callback, size] = call.values();
    let state = channel_state!(control);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it's the size of a text"
    )]
    let size = js::to_number(size)? as usize;
    state.waiting.update(|waiting| waiting.saturating_sub(size));
    remove_reference(control)?;
    let target = state.target.get();
    let failure = call.borrowed(0);
    let nothing = Value::Undefined;
    if failure.is_undefined() || !is!(&target, "connected") {
        if is_function(callback) {
            js::call(callback, &nothing, &[Value::Null])?;
        }
    } else if options.is_nullish() || !is!(options, "swallowErrors") {
        let error = failed_call(failure, "write", Value::Undefined, Value::Undefined)?;
        if is_function(callback) {
            js::call(callback, &nothing, &[error])?;
        } else {
            call!(&target, "emit", "error", error);
        }
    }
    Ok(Value::Undefined)
}

/// `disconnect()`.
fn disconnect(call: &Call<'_>) -> Completion {
    let [control] = call.values();
    let this = call.this;
    if !is!(this, "connected") {
        let message = "IPC channel is already disconnected";
        let error = coded("ERR_IPC_DISCONNECTED", message).into_value();
        call!(this, "emit", "error", error);
        return Ok(Value::Undefined);
    }
    put!(this, "connected", false);
    let is_idle = channel_state!(control).queue.borrow().is_none();
    if is_idle {
        call!(this, "_disconnect");
    }
    Ok(Value::Undefined)
}

/// `_disconnect()`.
fn disconnect_now(call: &Call<'_>) -> Completion {
    let [control] = call.values();
    let state = channel_state!(control);
    put!(call.this, "channel", Value::Null);
    state.drop_unanswered()?;
    let control = control.clone();
    js::next_tick(move || {
        let state = channel_state!(&control);
        // What was sent before still arrives.
        let finish = closure("", [&control], |call| {
            let [control] = call.values();
            let state = channel_state!(control);
            state.close_stream();
            Ok(call!(&state.target.get(), "emit", "disconnect"))
        });
        if state.waiting.get() == 0 {
            js::call(&finish, &Value::Undefined, &[])
        } else {
            Ok(call!(&control, "once", "unref", finish))
        }
    });
    Ok(Value::Undefined)
}

/// Gives `target`, a child or `process`, the channel of a descriptor. `on_close` is `undefined` or a
/// function for its end.
pub(crate) fn set_up(target: &Value, descriptor: i32, on_close: Value) -> Completion {
    let stream = tcp::number(&tcp::open_descriptor(descriptor));
    let control = Value::from(Object::create(Some(class()?.1)));
    events::start(&control, &Value::Undefined)?;
    if let Some(own) = control.as_object() {
        let nothing = js::create_array_from_list([]);
        own.define_value(pending(), &nothing, Attributes::ALL);
    }
    let state = ChannelState::default();
    state.stream.set(stream);
    state.is_open.set(true);
    let state = state.put_into(&control);
    state.link_value(|it| &it.target, target.clone());
    state.link_value(|it| &it.on_close, on_close);
    put!(target, "channel", control.clone());
    put!(target, "connected", true);

    let on_message = closure("", [&control], on_internal);
    call!(target, "on", "internalMessage", on_message);
    tcp::expect_descriptors(stream);
    tcp::start_reading(stream, || closure("", [&control], on_data));
    let on_listener = closure("", [target], on_new_listener);
    call!(target, "on", "newListener", on_listener);

    let methods: [(&str, u32, js::Code); 4] = [
        ("send", 4, send),
        ("_send", 4, send_now),
        ("disconnect", 0, disconnect),
        ("_disconnect", 0, disconnect_now),
    ];
    for (name, length, code) in methods {
        let captured = js::captured([], [&control], []);
        let kind = js::FunctionKind::Method;
        let method = js::function_create(kind, &name.into(), length, captured, code);
        js::put_value(target, &name.into(), method.into())?;
    }
    Ok(control)
}

/// `internal/process/channel`: `process.send` and what goes with it, in a program that another one
/// started with a channel. Adds a function that sets it up.
pub fn process_channel(_: &Call<'_>) -> Completion {
    let start = js::native_method("", 0, |_| {
        let process = process()?;
        let env = get!(&process, "env");
        let descriptor = get!(&env, "NODE_CHANNEL_FD");
        if descriptor.is_undefined() {
            return Ok(descriptor);
        }
        for name in ["NODE_CHANNEL_FD", "NODE_CHANNEL_SERIALIZATION_MODE"] {
            js::delete_property(&env, &name.into())?;
        }
        let descriptor = js::to_int32(&descriptor)?;
        let control = set_up(&process, descriptor, Value::Undefined)?;
        call!(&control, "refCounted");
        call!(&control, "unrefCounted");
        let listener = |code| closure("", [&control], code);
        let on_added = listener(|call| {
            let [control] = call.values();
            if is_for_messages(call.borrowed(0)) {
                call!(control, "refCounted");
            }
            Ok(Value::Undefined)
        });
        let on_removed = listener(|call| {
            let [control] = call.values();
            if is_for_messages(call.borrowed(0)) {
                call!(control, "unrefCounted");
            }
            Ok(Value::Undefined)
        });
        call!(&process, "on", "newListener", on_added);
        call!(&process, "on", "removeListener", on_removed);
        Ok(Value::Undefined)
    });
    crate::optional::provide_part("process/channel".into(), start);
    Ok(Object::new().into())
}

/// Whether listeners for an event want messages, and so keep the program running.
fn is_for_messages(event: &Value) -> bool {
    js::is_text(event, "message") || js::is_text(event, "disconnect")
}
