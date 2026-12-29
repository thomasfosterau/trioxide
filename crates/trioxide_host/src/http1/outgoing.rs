//! `http.OutgoingMessage`: what responses and the requests of a client share.
//!
//! As in Node its parts are properties that programs read and change, and `write`, `end` and
//! `_implicitHeader` are called by name, since many packages replace them.

use std::fmt::Write as _;

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, ErrorKind, FunctionKind, Instance, Object, Throw,
    Value,
};

use super::{
    classes, entries,
    head::{check_content, check_name, check_value},
    lower,
    state::{OutgoingState, OwnHeader, outgoing_of, own_outgoing},
};
use crate::{
    access::{call, get, is, put},
    buffer::{Encoding, byte_length},
    errors::invalid_type,
    events,
    functions::is_function,
    streams::{self, Class, constructed_by, emit},
};

type State = Instance<OutgoingState>;

/// `new OutgoingMessage(options)`.
fn construct(call: &Call<'_>) -> Completion {
    constructed_by(call, &classes()?.outgoing, |message, options| {
        start(message, options)?;
        Ok(())
    })
}

/// Does what the constructor does for a new message.
pub(crate) fn start(message: &Value, options: &Value) -> Completion<State> {
    let mark = if options.is_nullish() {
        Value::Undefined
    } else {
        get!(options, "highWaterMark")
    };
    let mark = if mark.is_nullish() {
        65536.0
    } else {
        js::to_number(&mark)?
    };
    start_with(message, mark)
}

pub(super) fn start_with(message: &Value, high_water_mark: f64) -> Completion<State> {
    events::start(message, &Value::Undefined)?;
    let state = OutgoingState::default();
    state.high_water_mark.set(high_water_mark);
    let state = state.put_into(message);
    js::put_values_at(
        message,
        js::run!(
            "outputSize",
            "writable",
            "destroyed",
            "chunkedEncoding",
            "shouldKeepAlive",
            "maxRequestsOnConnectionReached",
            "useChunkedEncodingByDefault",
            "sendDate",
            "strictContentLength",
            "finished",
            "socket",
            "_header"
        ),
        [
            0.into(),
            true.into(),
            false.into(),
            false.into(),
            true.into(),
            false.into(),
            true.into(),
            false.into(),
            false.into(),
            false.into(),
            Value::Null,
            Value::Null,
        ],
    )?;
    Ok(state)
}

/// Initializes a `ServerResponse` with all initial fields and request state in one shape
/// transition.
pub(super) fn start_response(
    message: &Value,
    high_water_mark: f64,
    request: Value,
    should_keep_alive: bool,
    use_chunked_by_default: bool,
) -> Completion<State> {
    events::start(message, &Value::Undefined)?;
    let state = OutgoingState::default();
    state.high_water_mark.set(high_water_mark);
    let state = state.put_into(message);
    js::put_values_at(
        message,
        js::run!(
            "outputSize",
            "writable",
            "destroyed",
            "chunkedEncoding",
            "shouldKeepAlive",
            "maxRequestsOnConnectionReached",
            "useChunkedEncodingByDefault",
            "sendDate",
            "strictContentLength",
            "finished",
            "socket",
            "_header",
            "req"
        ),
        [
            0.into(),
            true.into(),
            false.into(),
            false.into(),
            should_keep_alive.into(),
            false.into(),
            use_chunked_by_default.into(),
            true.into(),
            false.into(),
            false.into(),
            Value::Null,
            Value::Null,
            request,
        ],
    )?;
    Ok(state)
}

fn error(code: &str, message: &str) -> Throw {
    js::coded_error(ErrorKind::Error, code, message)
}

/// `ERR_HTTP_HEADERS_SENT`.
pub(crate) fn headers_sent(action: &str) -> Throw {
    let message = format!("Cannot {action} headers after they are sent to the client");
    error("ERR_HTTP_HEADERS_SENT", &message)
}

fn length_mismatch(written: f64, expected: Option<f64>) -> Throw {
    let expected = expected.unwrap_or(f64::NAN);
    let message = format!(
        "Response body's content-length of {written} byte(s) does not match the content-length of {expected} byte(s) set in header"
    );
    error("ERR_HTTP_CONTENT_LENGTH_MISMATCH", &message)
}

/// Calls `callback`, if there is one, and emits the error, both in a later tick.
fn fail_write(message: &Value, error: Value, callback: Option<Value>) {
    let message = message.clone();
    js::next_tick(move || {
        if let Some(callback) = callback {
            js::call(&callback, &Value::Undefined, std::slice::from_ref(&error))?;
        }
        emit!(&message, "error", error)
    });
}

fn call_later(callback: Option<Value>, argument: Option<Value>) {
    if let Some(callback) = callback {
        js::next_tick(move || js::call(&callback, &Value::Undefined, argument.as_slice()));
    }
}

/// Sends a part of the body. Returns `(has_room, sent_finisher)`.
fn write_body(
    message: &Value,
    state: &State,
    [chunk, encoding, callback]: [Value; 3],
    is_end: bool,
    end_done: Option<&Value>,
) -> Completion<(bool, bool)> {
    if matches!(chunk, Value::Null) {
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_STREAM_NULL_VALUES",
            "May not write null values to stream",
        ));
    }
    if !matches!(chunk, Value::String(_)) && !js::is_uint8_array(&chunk) {
        let expected = "of type string or an instance of Buffer or Uint8Array";
        return Err(invalid_type("chunk", expected, &chunk));
    }
    let done = is_function(&callback).then_some(callback);
    if is!(message, "finished") {
        let error = error("ERR_STREAM_WRITE_AFTER_END", "write after end").into_value();
        fail_write(message, error, done);
        return Ok((false, false));
    }
    if is!(message, "destroyed") {
        let text = "Cannot call write after a stream was destroyed";
        call_later(done, Some(error("ERR_STREAM_DESTROYED", text).into_value()));
        return Ok((false, false));
    }
    let length = match &chunk {
        Value::String(text) => {
            byte_length(text, Encoding::of_name(&encoding).unwrap_or(Encoding::Utf8))
        }
        chunk => js::with_bytes(chunk, <[u8]>::len).unwrap_or(0),
    };
    #[expect(clippy::cast_precision_loss, reason = "no chunk is that long")]
    let size = length as f64;
    if is!(message, "strictContentLength") {
        state.bytes_written.update(|count| count + size);
        let (written, expected) = (state.bytes_written.get(), state.content_length.get());
        let is_wrong = expected.is_some_and(|expected| {
            if is_end {
                written.to_bits() != expected.to_bits()
            } else {
                written > expected
            }
        });
        if is_wrong && !state.is_length_removed.get() && !state.is_bodyless.get() {
            return Err(length_mismatch(written, expected));
        }
    }
    if !is!(message, "_header") {
        if is_end && state.content_length.get().is_none() {
            state.content_length.set(Some(size));
        }
        call!(message, "_implicitHeader");
    }
    if state.is_bodyless.get() {
        if !is_end {
            call_later(done, None);
        }
        return Ok((true, false));
    }
    let is_chunked = is!(message, "chunkedEncoding");
    let socket = get!(message, "socket");
    if is_end && !is_chunked {
        let (written, expected) = (state.bytes_written.get(), state.content_length.get());
        if expected.is_some_and(|expected| expected.to_bits() != written.to_bits())
            && is!(message, "strictContentLength")
        {
            return Err(length_mismatch(written, expected));
        }
        if let Some(done) = end_done {
            call!(message, "once", js::string!("finish"), done.clone());
        }
        let is_single = state.is_head_sent.get()
            || (matches!(chunk, Value::String(_)) && is_plain_encoding(&encoding));
        if !is_single && js::to_boolean(&socket) && !is!(&socket, "writableCorked") {
            call!(&socket, "cork");
        }
        let has_room = send(message, state, [chunk, encoding, finisher(message)])?;
        return Ok((has_room, true));
    }
    if is_end {
        if js::to_boolean(&socket) && !is!(&socket, "writableCorked") {
            call!(&socket, "cork");
        }
    } else if js::to_boolean(&socket) && !is!(&socket, "writableCorked") {
        call!(&socket, "cork");
        if !state.uncork_pending.replace(true) {
            let state = state.clone();
            js::next_tick(move || {
                state.uncork_pending.set(false);
                if is!(&socket, "writableCorked") {
                    call!(&socket, "uncork");
                }
                Ok(Value::Undefined)
            });
        }
    }
    let done = done.unwrap_or_default();
    if length != 0 && is_chunked {
        let size = format!("{length:x}\r\n");
        send(
            message,
            state,
            [size.into(), js::string!("latin1"), Value::Undefined],
        )?;
        send(message, state, [chunk, encoding, Value::Undefined])?;
        let has_room = send(
            message,
            state,
            [js::string!("\r\n"), Value::Undefined, done],
        )?;
        return Ok((has_room, false));
    }
    let has_room = send(message, state, [chunk, encoding, done])?;
    Ok((has_room, false))
}

#[inline]
fn is_plain_encoding(encoding: &Value) -> bool {
    match encoding {
        Value::String(name) => matches!(name.as_ascii(), Some("" | "utf8" | "latin1")),
        encoding => !js::to_boolean(encoding),
    }
}

/// `_send(data, encoding, callback)`: sends data, after the head if that wasn't sent yet.
pub(crate) fn send(
    message: &Value,
    state: &State,
    [data, encoding, callback]: [Value; 3],
) -> Completion<bool> {
    if state.is_head_sent.replace(true) {
        return write_raw(message, state, [data, encoding, callback]);
    }
    let head = get!(message, "_header");
    let is_plain = is_plain_encoding(&encoding);
    if let Value::String(text) = &data
        && is_plain
    {
        // As in Node, headers that aren't ASCII then have the encoding of the body.
        let all = js::to_string(&head)?.concat(text);
        return write_raw(message, state, [all.into(), encoding, callback]);
    }
    write_raw(
        message,
        state,
        [head, js::string!("latin1"), Value::Undefined],
    )?;
    write_raw(message, state, [data, encoding, callback])
}

fn or_undefined(value: Value) -> Value {
    if js::to_boolean(&value) {
        value
    } else {
        Value::Undefined
    }
}

/// `_writeRaw(data, encoding, callback)`: writes to the socket, or keeps the data until it is the
/// turn of the message.
pub(super) fn write_raw(message: &Value, state: &State, data: [Value; 3]) -> Completion<bool> {
    let socket = get!(message, "socket");
    if js::to_boolean(&socket) {
        if is!(&socket, "destroyed") {
            return Ok(false);
        }
        if js::is_strictly_equal(&get!(&socket, "_httpMessage"), message)
            && is!(&socket, "writable")
        {
            return write_to(&socket, data);
        }
    }
    let size = match &data[0] {
        Value::String(text) => text.len(),
        data => js::with_bytes(data, <[u8]>::len).unwrap_or(0),
    };
    for it in &data {
        state.note(it);
    }
    state.waiting.borrow_mut().push(data);
    #[expect(clippy::cast_precision_loss, reason = "no chunk is that long")]
    let size = js::to_number(&get!(message, "outputSize"))? + size as f64;
    put!(message, "outputSize", size);
    Ok(size < state.high_water_mark.get())
}

fn write_to(socket: &Value, [data, encoding, callback]: [Value; 3]) -> Completion<bool> {
    let (encoding, callback) = (or_undefined(encoding), or_undefined(callback));
    Ok(js::to_boolean(&call!(
        socket, "write", data, encoding, callback
    )))
}

/// Sends what waited for the socket.
pub(crate) fn flush(message: &Value) -> Completion<()> {
    let state = own_outgoing!(message);
    let socket = get!(message, "socket");
    if !js::to_boolean(&socket) || !is!(&socket, "writable") {
        return Ok(());
    }
    let mut has_room = true;
    let waiting = state.waiting.take();
    if !waiting.is_empty() {
        put!(message, "outputSize", 0);
        call!(&socket, "cork");
        for data in waiting {
            has_room = write_to(&socket, data)?;
        }
        call!(&socket, "uncork");
    }
    if is!(message, "finished") {
        call!(message, "_finish");
    } else if has_room && state.needs_drain.replace(false) {
        emit!(message, "drain")?;
    }
    Ok(())
}

/// `write(chunk, encoding, callback)`.
fn write(call: &Call<'_>) -> Completion {
    let state = own_outgoing!(call.this);
    let given = if is_function(call.borrowed(1)) {
        [call.argument(0), Value::Undefined, call.argument(1)]
    } else {
        [call.argument(0), call.argument(1), call.argument(2)]
    };
    let (has_room, _) = write_body(call.this, &state, given, false, None)?;
    if !has_room {
        state.needs_drain.set(true);
    }
    Ok(has_room.into())
}

/// The function that gets told that the last part of a message was sent.
fn finisher(message: &Value) -> Value {
    let captured = js::captured([], [message], []);
    js::function_create(FunctionKind::Method, &js::key!(""), 0, captured, |call| {
        let [message] = call.values();
        emit_finish(message)?;
        Ok(Value::Undefined)
    })
    .into()
}

fn emit_finish(message: &Value) -> Completion<()> {
    let socket = get!(message, "socket");
    if !js::to_boolean(&socket) || !is!(&socket, "_hadError") {
        emit!(message, "finish")?;
    }
    Ok(())
}

/// `end(chunk, encoding, callback)`.
fn end(call: &Call<'_>) -> Completion {
    let message = call.this;
    let state = own_outgoing!(message);
    let given = [call.argument(0), call.argument(1), call.argument(2)];
    let [data, encoding, done] = match given {
        [done, ..] if is_function(&done) => [Value::Undefined, Value::Undefined, done],
        [data, done, _] if is_function(&done) => [data, Value::Undefined, done],
        given => given,
    };
    let done = is_function(&done).then_some(done);
    let socket = get!(message, "socket");
    let has_socket = js::to_boolean(&socket);
    let has_data = js::to_boolean(&data);
    let is_finished = is!(message, "finished");
    if has_data && is_finished {
        let error = error("ERR_STREAM_WRITE_AFTER_END", "write after end").into_value();
        fail_write(message, error, done);
        return Ok(message.clone());
    }
    if is_finished {
        if let Some(done) = done {
            if is!(message, "writableFinished") {
                let text = "Cannot call end after a stream was finished";
                let error = error("ERR_STREAM_ALREADY_FINISHED", text).into_value();
                js::call(&done, &Value::Undefined, &[error])?;
            } else {
                call!(message, "on", js::string!("finish"), done);
            }
        }
        return Ok(message.clone());
    }
    let sent_finisher = if has_data {
        write_body(
            message,
            &state,
            [data, encoding, Value::Undefined],
            true,
            done.as_ref(),
        )?
        .1
    } else {
        if !is!(message, "_header") {
            state.content_length.set(Some(0.0));
            call!(message, "_implicitHeader");
        }
        false
    };
    if !sent_finisher {
        if let Some(done) = done {
            call!(message, "once", js::string!("finish"), done);
        }
        let (written, expected) = (state.bytes_written.get(), state.content_length.get());
        if expected.is_some_and(|expected| expected.to_bits() != written.to_bits())
            && !state.is_bodyless.get()
            && is!(message, "strictContentLength")
        {
            return Err(length_mismatch(written, expected));
        }
        if !state.is_bodyless.get() && is!(message, "chunkedEncoding") {
            let text = format!("0\r\n{}\r\n", state.trailer.borrow());
            send(
                message,
                &state,
                [text.into(), js::string!("latin1"), finisher(message)],
            )?;
        } else if !state.is_head_sent.get() || has_data || is!(message, "writableLength") {
            let nothing = js::string!("");
            send(
                message,
                &state,
                [nothing, js::string!("latin1"), finisher(message)],
            )?;
        } else {
            let message = message.clone();
            js::next_tick(move || {
                emit_finish(&message)?;
                Ok(Value::Undefined)
            });
        }
    }
    if has_socket && is!(&socket, "writableCorked") {
        // Everything goes out at once.
        let writable = get!(&socket, "_writableState");
        if !writable.is_nullish() {
            put!(&writable, "corked", 1);
        }
        call!(&socket, "uncork");
    }
    state.corked.set(0.0);
    put!(message, "finished", true);
    if state.waiting.borrow().is_empty() {
        let socket = get!(message, "socket");
        if js::to_boolean(&socket) && js::is_strictly_equal(&get!(&socket, "_httpMessage"), message)
        {
            call!(message, "_finish");
        }
    }
    Ok(message.clone())
}

/// Emits `close` once.
pub(crate) fn emit_close(message: &Value) -> Completion<()> {
    if let Some(state) = outgoing_of!(message)
        && !state.is_closed.get()
    {
        put!(message, "destroyed", true);
        state.is_closed.set(true);
        emit!(message, "close")?;
    }
    Ok(())
}

/// The listener of sockets for `drain`, which is the drain of the message that a socket takes.
pub(crate) fn on_drain(call: &Call<'_>) -> Completion {
    let message = get!(call.this, "_httpMessage");
    if js::to_boolean(&message)
        && !is!(&message, "finished")
        && let Some(state) = outgoing_of!(&message)
        && state.needs_drain.replace(false)
    {
        emit!(&message, "drain")?;
    }
    Ok(Value::Undefined)
}

// Headers

/// The index that a name is, if it is one. As in every object, those come first.
fn index_of(name: &js::JsString) -> Option<u32> {
    let name = name.as_ascii()?;
    let is_index = name.starts_with(|it: char| it.is_ascii_digit())
        && (name.len() == 1 || !name.starts_with('0'));
    let index = name.parse().ok().filter(|_| is_index)?;
    (index != u32::MAX).then_some(index)
}

/// Gives a message a header instead of the one it has with this name.
pub(crate) fn set_out(state: &State, name: &Value, value: Value) -> Completion<()> {
    let key = lower(&js::to_string(name)?);
    let header = OwnHeader {
        key,
        name: name.clone(),
        value,
    };
    state.note(&header.value);
    let old = {
        let mut headers = state.headers.borrow_mut();
        let headers = headers.get_or_insert_with(|| Vec::with_capacity(8));
        if let Some(own) = headers.iter_mut().find(|own| own.key == header.key) {
            Some(std::mem::replace(own, header))
        } else {
            let place = index_of(&header.key).map_or(headers.len(), |index| {
                headers.partition_point(|own| index_of(&own.key).is_some_and(|own| own < index))
            });
            headers.insert(place, header);
            None
        }
    };
    drop(old);
    Ok(())
}

/// `setHeader(name, value)`.
fn set_header(call: &Call<'_>) -> Completion {
    if is!(call.this, "_header") {
        return Err(headers_sent("set"));
    }
    let (name, value) = (call.borrowed(0), call.borrowed(1));
    check_name(name, "Header name")?;
    check_value(name, value)?;
    set_out(&own_outgoing!(call.this), name, value.clone())?;
    Ok(call.this.clone())
}

/// `setHeaders(headers)`, of a `Headers` or a `Map`.
fn set_headers(call: &Call<'_>) -> Completion {
    if is!(call.this, "_header") {
        return Err(headers_sent("set"));
    }
    let headers = call.borrowed(0);
    if headers.is_nullish() || !is_function(&get!(headers, "keys")) || js::is_array(headers)? {
        return Err(invalid_type(
            "headers",
            "an instance of Headers or Map",
            headers,
        ));
    }
    for pair in js::iterable_to_list(headers, "headers")? {
        let (name, value) = (js::get_element_at(&pair, 0)?, js::get_element_at(&pair, 1)?);
        call!(call.this, "setHeader", name, value);
    }
    Ok(call.this.clone())
}

/// The value of a header that a message has.
pub(crate) fn header(state: &OutgoingState, key: &str) -> Option<Value> {
    let headers = state.headers.borrow();
    let mut own = headers.iter().flatten();
    own.find(|own| own.key.as_ascii() == Some(key))
        .map(|own| own.value.clone())
}

/// `appendHeader(name, value)`.
fn append_header(call: &Call<'_>) -> Completion {
    if is!(call.this, "_header") {
        return Err(headers_sent("append"));
    }
    let state = own_outgoing!(call.this);
    let (name, value) = (call.borrowed(0), call.borrowed(1));
    check_name(name, "Header name")?;
    check_value(name, value)?;
    let key = lower(&js::to_string(name)?);
    let Some(existing) = header(&state, key.as_ascii().unwrap_or_default()) else {
        set_out(&state, name, value.clone())?;
        return Ok(call.this.clone());
    };
    let mut values = Vec::new();
    for value in [&existing, value] {
        if js::is_array(value)? {
            values.extend(js::create_list_from_array_like(value)?);
        } else {
            values.push(value.clone());
        }
    }
    let values = Value::from(js::create_array_from_list(values));
    state.note(&values);
    let mut headers = state.headers.borrow_mut();
    if let Some(own) = headers.iter_mut().flatten().find(|own| own.key == key) {
        own.value = values;
    }
    Ok(call.this.clone())
}

/// The name that a method for a header got, in lower case.
fn key_of(name: &Value) -> Completion<js::JsString> {
    match name {
        Value::String(name) => Ok(lower(name)),
        name => Err(invalid_type("name", "of type string", name)),
    }
}

fn get_header(call: &Call<'_>) -> Completion {
    let key = key_of(call.borrowed(0))?;
    let state = own_outgoing!(call.this);
    Ok(header(&state, key.as_ascii().unwrap_or_default()).unwrap_or_default())
}

fn has_header(call: &Call<'_>) -> Completion {
    let key = key_of(call.borrowed(0))?;
    let state = own_outgoing!(call.this);
    Ok(header(&state, key.as_ascii().unwrap_or_default())
        .is_some()
        .into())
}

/// A list with a part of each header.
fn list(state: &OutgoingState, part: impl Fn(&OwnHeader) -> Value) -> Value {
    let headers = state.headers.borrow();
    let parts: Vec<Value> = headers.iter().flatten().map(part).collect();
    js::create_array_from_list(parts).into()
}

/// `getHeaders()`, without a prototype.
pub(crate) fn all_headers(state: &OutgoingState) -> Value {
    let all = Object::create(None);
    for own in state.headers.borrow().iter().flatten() {
        all.define_value(&own.key, own.value.clone(), Attributes::ALL);
    }
    all.into()
}

/// `removeHeader(name)`.
fn remove_header(call: &Call<'_>) -> Completion {
    let key = key_of(call.borrowed(0))?;
    if is!(call.this, "_header") {
        return Err(headers_sent("remove"));
    }
    let state = own_outgoing!(call.this);
    match key.as_ascii() {
        Some("connection") => state.is_connection_removed.set(true),
        Some("content-length") => state.is_length_removed.set(true),
        Some("transfer-encoding") => state.is_coding_removed.set(true),
        Some("date") => put!(call.this, "sendDate", false),
        _ => {}
    }
    let old = {
        let mut headers = state.headers.borrow_mut();
        headers.as_mut().and_then(|headers| {
            let index = headers.iter().position(|own| own.key == key)?;
            Some(headers.remove(index))
        })
    };
    drop(old);
    Ok(Value::Undefined)
}

/// `flushHeaders()`.
fn flush_headers(call: &Call<'_>) -> Completion {
    if !is!(call.this, "_header") {
        call!(call.this, "_implicitHeader");
    }
    let state = own_outgoing!(call.this);
    let nothing = [js::string!(""), Value::Undefined, Value::Undefined];
    send(call.this, &state, nothing)?;
    Ok(Value::Undefined)
}

/// `addTrailers(headers)`.
fn add_trailers(call: &Call<'_>) -> Completion {
    let given = call.borrowed(0);
    let state = own_outgoing!(call.this);
    let mut pairs = Vec::new();
    if js::is_array(given)? {
        for pair in js::create_list_from_array_like(given)? {
            pairs.push([js::get_element_at(&pair, 0)?, js::get_element_at(&pair, 1)?]);
        }
    } else {
        let given = entries(given)?.into_iter();
        pairs.extend(given.map(|(name, value)| [name.into(), value]));
    }
    let mut trailer = String::new();
    for [name, value] in &pairs {
        check_name(name, "Trailer name")?;
        check_content(name, value, "trailer")?;
        let (name, value) = (js::to_string(name)?, js::to_string(value)?);
        let _ = write!(trailer, "{name}: {value}\r\n");
    }
    *state.trailer.borrow_mut() = trailer;
    Ok(Value::Undefined)
}

// The rest

fn cork(call: &Call<'_>, change: f64) -> Completion {
    let state = own_outgoing!(call.this);
    state.corked.update(|count| count + change);
    let socket = get!(call.this, "socket");
    if !socket.is_nullish() {
        if change > 0.0 {
            call!(&socket, "cork");
        } else {
            call!(&socket, "uncork");
        }
    }
    Ok(Value::Undefined)
}

/// `setTimeout(delay, callback)`.
fn set_timeout(call: &Call<'_>) -> Completion {
    let (message, delay, callback) = (call.this, call.argument(0), call.borrowed(1));
    if js::to_boolean(callback) {
        call!(message, "on", js::string!("timeout"), callback.clone());
    }
    let socket = get!(message, "socket");
    if js::to_boolean(&socket) {
        call!(&socket, "setTimeout", delay);
    } else {
        let captured = js::captured([], [&delay], []);
        let listener =
            js::function_create(FunctionKind::Method, &js::key!(""), 1, captured, |call| {
                let [delay] = call.values();
                Ok(call!(call.borrowed(0), "setTimeout", delay.clone()))
            });
        call!(message, "once", js::string!("socket"), listener);
    }
    Ok(message.clone())
}

/// `destroy(error)`.
fn destroy(call: &Call<'_>) -> Completion {
    let (message, error) = (call.this, call.argument(0));
    if is!(message, "destroyed") {
        return Ok(message.clone());
    }
    put!(message, "destroyed", true);
    own_outgoing!(message).link_value(|it| &it.errored, error.clone());
    let socket = get!(message, "socket");
    if js::to_boolean(&socket) {
        call!(&socket, "destroy", error);
    } else {
        let captured = js::captured([], [&error], []);
        let listener =
            js::function_create(FunctionKind::Method, &js::key!(""), 1, captured, |call| {
                let [error] = call.values();
                Ok(call!(call.borrowed(0), "destroy", error.clone()))
            });
        call!(message, "once", js::string!("socket"), listener);
    }
    Ok(message.clone())
}

fn get_finished(call: &Call<'_>) -> Completion {
    let message = call.this;
    if !is!(message, "finished") || js::to_number(&get!(message, "outputSize"))? != 0.0 {
        return Ok(false.into());
    }
    let socket = get!(message, "socket");
    let is_sent =
        !js::to_boolean(&socket) || js::is_strictly_equal(&get!(&socket, "writableLength"), 0.0);
    Ok(is_sent.into())
}

/// A getter for a part of the socket, or of the message as long as it has none.
macro_rules! of_socket {
    ($name:literal, $part:ident) => {
        |call: &Call<'_>| {
            let socket = get!(call.this, "socket");
            if js::to_boolean(&socket) {
                return Ok(get!(&socket, $name));
            }
            Ok(own_outgoing!(call.this).$part.get().into())
        }
    };
}

fn get_length(call: &Call<'_>) -> Completion {
    let own = js::to_number(&get!(call.this, "outputSize"))?;
    let socket = get!(call.this, "socket");
    if !js::to_boolean(&socket) {
        return Ok(own.into());
    }
    Ok((own + js::to_number(&get!(&socket, "writableLength"))?).into())
}

fn get_needs_drain(call: &Call<'_>) -> Completion {
    let needs = !is!(call.this, "destroyed")
        && !is!(call.this, "finished")
        && own_outgoing!(call.this).needs_drain.get();
    Ok(needs.into())
}

fn define_accessors(prototype: &Object) {
    let shown = Attributes::ALL;
    // Some packages use these two of Node's.
    prototype.define_accessor(
        "_contentLength",
        |call| {
            let own = own_outgoing!(call.this).content_length.get();
            Ok(own.map_or(Value::Null, Value::from))
        },
        Some(|call| {
            let given = call.borrowed(0);
            let length = if given.is_nullish() {
                None
            } else {
                Some(js::to_number(given)?)
            };
            own_outgoing!(call.this).content_length.set(length);
            Ok(Value::Undefined)
        }),
        shown,
    );
    prototype.define_accessor(
        "_hasBody",
        |call| Ok((!own_outgoing!(call.this).is_bodyless.get()).into()),
        Some(|call| {
            let has_body = js::to_boolean(call.borrowed(0));
            own_outgoing!(call.this).is_bodyless.set(!has_body);
            Ok(Value::Undefined)
        }),
        shown,
    );
    prototype.define_accessor(
        "connection",
        |call| Ok(get!(call.this, "socket")),
        Some(|call| {
            put!(call.this, "socket", call.argument(0));
            Ok(Value::Undefined)
        }),
        shown,
    );
    let getters: [(&str, js::Code); 10] = [
        ("headersSent", |call| Ok(is!(call.this, "_header").into())),
        ("errored", |call| {
            let own = own_outgoing!(call.this).errored.get();
            Ok(if own.is_undefined() { Value::Null } else { own })
        }),
        ("closed", |call| {
            Ok(own_outgoing!(call.this).is_closed.get().into())
        }),
        ("writableEnded", |call| Ok(get!(call.this, "finished"))),
        ("writableFinished", get_finished),
        ("writableObjectMode", |_| Ok(false.into())),
        ("writableLength", get_length),
        (
            "writableHighWaterMark",
            of_socket!("writableHighWaterMark", high_water_mark),
        ),
        ("writableCorked", of_socket!("writableCorked", corked)),
        ("writableNeedDrain", get_needs_drain),
    ];
    for (name, get) in getters {
        prototype.define_accessor(name, get, None, shown);
    }
}

pub(super) fn make_class() -> Completion<Class> {
    let stream = streams::stream_class()?;
    let (constructor, prototype) =
        js::native_class("OutgoingMessage", 1, Some(&stream), construct)?;
    define_accessors(&prototype);
    prototype.define_functions(&[
        ("cork", 0, |call| cork(call, 1.0)),
        ("uncork", 0, |call| cork(call, -1.0)),
        ("setTimeout", 2, set_timeout),
        ("destroy", 1, destroy),
        ("setHeader", 2, set_header),
        ("setHeaders", 1, set_headers),
        ("appendHeader", 2, append_header),
        ("getHeader", 1, get_header),
        ("getHeaderNames", 0, |call| {
            let state = own_outgoing!(call.this);
            Ok(list(&state, |own| own.key.clone().into()))
        }),
        ("getRawHeaderNames", 0, |call| {
            let state = own_outgoing!(call.this);
            Ok(list(&state, |own| own.name.clone()))
        }),
        ("getHeaders", 0, |call| {
            let state = own_outgoing!(call.this);
            Ok(all_headers(&state))
        }),
        ("hasHeader", 1, has_header),
        ("removeHeader", 1, remove_header),
        ("flushHeaders", 0, flush_headers),
        ("addTrailers", 1, add_trailers),
        ("_implicitHeader", 0, |_| {
            let message = "The _implicitHeader() method is not implemented";
            Err(error("ERR_METHOD_NOT_IMPLEMENTED", message))
        }),
        ("write", 3, write),
        ("end", 3, end),
        ("_finish", 0, |call| emit!(call.this, "prefinish")),
        ("_send", 3, |call| {
            let data = [call.argument(0), call.argument(1), call.argument(2)];
            Ok(send(call.this, &own_outgoing!(call.this), data)?.into())
        }),
        ("_writeRaw", 3, |call| {
            let data = [call.argument(0), call.argument(1), call.argument(2)];
            Ok(write_raw(call.this, &own_outgoing!(call.this), data)?.into())
        }),
        ("_flush", 0, |call| {
            flush(call.this)?;
            Ok(Value::Undefined)
        }),
        ("pipe", 0, |call| {
            let error = error("ERR_STREAM_CANNOT_PIPE", "Cannot pipe, not readable");
            emit!(call.this, "error", error.into_value())
        }),
    ]);
    Ok(Class {
        constructor,
        prototype,
    })
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use trioxide_ecma::{self as js, Attributes, Object, Value};

    use super::{classes, start_with};
    use crate::access::{call, put};

    struct MockSocket {
        socket: Value,
        writes: Rc<Cell<usize>>,
        corks: Rc<Cell<usize>>,
        uncorks: Rc<Cell<usize>>,
    }

    fn mock_socket(message: &Value) -> MockSocket {
        let writes = Rc::new(Cell::new(0usize));
        let corks = Rc::new(Cell::new(0usize));
        let uncorks = Rc::new(Cell::new(0usize));
        let socket = Object::new();
        socket.define_value("writable", true, Attributes::ALL);
        socket.define_value("destroyed", false, Attributes::ALL);
        socket.define_value("writableCorked", false, Attributes::ALL);
        socket.define_value("_httpMessage", message.clone(), Attributes::ALL);
        let corks_fn = Rc::clone(&corks);
        socket.define_value(
            "cork",
            js::native_closure("cork", move |call| {
                corks_fn.update(|n| n + 1);
                put!(call.this, "writableCorked", true);
                Ok(Value::Undefined)
            }),
            Attributes::ALL,
        );
        let uncorks_fn = Rc::clone(&uncorks);
        socket.define_value(
            "uncork",
            js::native_closure("uncork", move |call| {
                uncorks_fn.update(|n| n + 1);
                put!(call.this, "writableCorked", false);
                Ok(Value::Undefined)
            }),
            Attributes::ALL,
        );
        let writes_fn = Rc::clone(&writes);
        socket.define_value(
            "write",
            js::native_closure("write", move |call| {
                writes_fn.update(|n| n + 1);
                let cb = call.borrowed(2);
                if cb.as_callable().is_some() {
                    js::call(cb, &Value::Undefined, &[])?;
                }
                Ok(true.into())
            }),
            Attributes::ALL,
        );
        MockSocket {
            socket: socket.into(),
            writes,
            corks,
            uncorks,
        }
    }

    fn new_message() -> js::Completion<(Value, MockSocket, Rc<Cell<usize>>)> {
        let class = &classes()?.outgoing;
        let obj = Object::create(Some(class.prototype.clone()));
        let message: Value = obj.into();
        start_with(&message, 65536.0)?;
        put!(
            &message,
            "_implicitHeader",
            js::native_closure("_implicitHeader", |call| {
                put!(call.this, "_header", "HTTP/1.1 200 OK\r\n\r\n");
                Ok(Value::Undefined)
            })
        );
        let finishes = Rc::new(Cell::new(0usize));
        let finishes_fn = Rc::clone(&finishes);
        let on_finish = js::native_closure("onFinish", move |_| {
            finishes_fn.update(|n| n + 1);
            Ok(Value::Undefined)
        });
        call!(&message, "on", js::string!("finish"), on_finish);
        let sock = mock_socket(&message);
        put!(&message, "socket", sock.socket.clone());
        Ok((message, sock, finishes))
    }

    #[test]
    fn outgoing_end_single_write_and_uncork_batching() {
        // 1. Single-string end("hello") writes headers+body in one call with zero cork/uncork.
        js::run_now(|| {
            let (message, sock, finishes) = new_message()?;
            let done_calls = Rc::new(Cell::new(0usize));
            let done_fn = Rc::clone(&done_calls);
            let done = js::native_closure("done", move |_| {
                done_fn.update(|n| n + 1);
                Ok(Value::Undefined)
            });
            call!(&message, "end", js::string!("hello"), done);
            assert_eq!(sock.writes.get(), 1);
            assert_eq!(sock.corks.get(), 0);
            assert_eq!(sock.uncorks.get(), 0);
            assert_eq!(finishes.get(), 1);
            assert_eq!(done_calls.get(), 1);
            Ok(Value::Undefined)
        });

        // 2. write("a"); write("b"); end("c") corks once and uncorks once synchronously.
        let sock_after = Rc::new(std::cell::RefCell::new(None));
        let sock_slot = Rc::clone(&sock_after);
        js::run_now(move || {
            let (message, sock, finishes) = new_message()?;
            let done_calls = Rc::new(Cell::new(0usize));
            let done_fn = Rc::clone(&done_calls);
            let done = js::native_closure("done", move |_| {
                done_fn.update(|n| n + 1);
                Ok(Value::Undefined)
            });
            call!(&message, "write", js::string!("a"));
            call!(&message, "write", js::string!("b"));
            call!(&message, "end", js::string!("c"), done);
            assert_eq!(sock.corks.get(), 1);
            assert_eq!(sock.uncorks.get(), 1);
            assert_eq!(finishes.get(), 1);
            assert_eq!(done_calls.get(), 1);
            *sock_slot.borrow_mut() = Some((sock.corks, sock.uncorks));
            Ok(Value::Undefined)
        });
        // Even after next_tick drained inside run_now, uncork count remains 1.
        let (corks, uncorks) = sock_after.borrow().clone().expect("recorded counts");
        assert_eq!((corks.get(), uncorks.get()), (1, 1));

        // 3. end(Buffer) with unsent head corks once, writes head+body (2 writes), uncorks once.
        js::run_now(|| {
            let (message, sock, finishes) = new_message()?;
            let body = crate::buffer::create(b"hi".to_vec());
            call!(&message, "end", body);
            assert_eq!(sock.writes.get(), 2);
            assert_eq!(sock.corks.get(), 1);
            assert_eq!(sock.uncorks.get(), 1);
            assert_eq!(finishes.get(), 1);
            Ok(Value::Undefined)
        });
    }
}
