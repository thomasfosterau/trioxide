//! The readable side of streams.

use trioxide_ecma::{self as js, Call, Completion, FunctionKind, StringBuilder, Value};

use super::{
    Readable, emit, fail, failure, has_listeners, is_nullish, length_of, not_a_stream, readable_of,
    state::{Flow, ReadableState},
    to_buffer, writable_of,
};
use crate::buffer;

/// `readable_state(options, isDuplex)`: a new `_readableState`.
pub fn readable_state(call: &Call<'_>) -> Completion {
    let state = ReadableState::create(call.borrowed(0), js::to_boolean(call.borrowed(1)))?;
    Ok(js::face(&state).into())
}

/// `push(chunk, encoding)`.
pub fn push(call: &Call<'_>) -> Completion {
    let state = readable_of!(call.this).ok_or_else(not_a_stream)?;
    Ok(add(call.this, &state, call.argument(0), call.borrowed(1), false)?.into())
}

/// `unshift(chunk, encoding)`.
pub fn unshift(call: &Call<'_>) -> Completion {
    let state = readable_of!(call.this).ok_or_else(not_a_stream)?;
    Ok(add(call.this, &state, call.argument(0), call.borrowed(1), true)?.into())
}

/// Text as bytes, or in the encoding that the stream has.
fn encoded(state: &Readable, text: Value, encoding: &Value, is_first: bool) -> Completion {
    let own = if js::to_boolean(encoding) {
        encoding.clone()
    } else {
        js::string!("utf8")
    };
    if js::is_strictly_equal(state.encoding.peek(), &own) {
        return Ok(text);
    }
    let bytes = super::writable::bytes_of(&text, &own)?;
    if is_first && js::to_boolean(state.encoding.peek()) {
        return js::Method::member(&bytes, js::site!("toString"))?
            .call(&[state.encoding.get()], "chunk.toString");
    }
    Ok(bytes)
}

/// Adds a chunk to the start or the end of a stream's buffer. Returns whether it wants more.
fn add(
    stream: &Value,
    state: &Readable,
    mut chunk: Value,
    encoding: &Value,
    is_first: bool,
) -> Completion<bool> {
    let object_mode = state.object_mode.get();
    if !object_mode {
        if matches!(chunk, Value::String(_)) {
            chunk = encoded(state, chunk, encoding, is_first)?;
        } else if !is_nullish(&chunk) {
            let Some(buffer) = to_buffer(&chunk)? else {
                fail(stream, failure!("wrongChunk", chunk)?.into_value(), false)?;
                return Ok(false);
            };
            chunk = buffer;
        }
    }
    if matches!(chunk, Value::Null) {
        state.reading.set(false);
        on_end(stream, state)?;
        return Ok(false);
    }
    let is_empty = !object_mode && (chunk.is_undefined() || length_of(&chunk, false)? == 0.0);
    let is_over = || state.destroyed.get() || js::to_boolean(state.errored.peek());
    if is_empty {
        if !is_first {
            state.reading.set(false);
            maybe_read_more(stream, state);
        }
    } else if is_first {
        if state.end_emitted.get() {
            fail(stream, failure!("unshiftAfterEnd")?.into_value(), false)?;
        } else if is_over() {
            return Ok(false);
        } else {
            add_chunk(stream, state, chunk, true)?;
        }
    } else if state.ended.get() {
        fail(stream, failure!("pushAfterEnd")?.into_value(), false)?;
    } else if is_over() {
        return Ok(false);
    } else {
        state.reading.set(false);
        if js::to_boolean(state.decoder.peek()) && !matches!(chunk, Value::String(_)) {
            chunk = decode(state, chunk)?;
            if length_of(&chunk, false)? == 0.0 {
                maybe_read_more(stream, state);
            } else {
                add_chunk(stream, state, chunk, false)?;
            }
        } else {
            add_chunk(stream, state, chunk, false)?;
        }
    }
    let length = state.length.get();
    Ok(!state.ended.get() && (length < state.high_water_mark.get() || length == 0.0))
}

/// `state.decoder.write(chunk)`.
fn decode(state: &Readable, chunk: Value) -> Completion {
    js::Method::member(&state.decoder.get(), js::site!("write"))?.call(&[chunk], "decoder.write")
}

fn add_chunk(stream: &Value, state: &Readable, chunk: Value, is_first: bool) -> Completion<()> {
    let is_wanted = state.flowing.get() == Flow::Flowing
        && state.length.get() == 0.0
        && !state.sync.get()
        && has_listeners!(stream, "data");
    if is_wanted {
        ReadableState::forget_writers(state);
        state.data_emitted.set(true);
        emit!(stream, "data", chunk)?;
    } else {
        let length = length_of(&chunk, state.object_mode.get())?;
        state.length.update(|own| own + length);
        store(state, chunk, is_first);
        if state.need_readable.get() {
            emit_readable(stream, state);
        }
    }
    maybe_read_more(stream, state);
    Ok(())
}

fn store(state: &Readable, chunk: Value, is_first: bool) {
    // Text and bytes lead nowhere.
    if state.object_mode.get() {
        state.note(&chunk);
    }
    let mut buffer = state.buffer.0.borrow_mut();
    if is_first {
        buffer.push_front(chunk);
    } else {
        buffer.push_back(chunk);
    }
}

fn on_end(stream: &Value, state: &Readable) -> Completion<()> {
    if state.ended.get() {
        return Ok(());
    }
    let decoder = state.decoder.get();
    if !is_nullish(&decoder) {
        let rest = js::Method::member(&decoder, js::site!("end"))?.call(&[], "decoder.end")?;
        if js::to_boolean(&rest) {
            let length = length_of(&rest, state.object_mode.get())?;
            store(state, rest, false);
            state.length.update(|own| own + length);
        }
    }
    state.ended.set(true);
    if state.sync.get() {
        emit_readable(stream, state);
        return Ok(());
    }
    state.need_readable.set(false);
    state.emitted_readable.set(true);
    emit_readable_now(stream, state)
}

fn emit_readable(stream: &Value, state: &Readable) {
    state.need_readable.set(false);
    if state.emitted_readable.replace(true) {
        return;
    }
    let (stream, state) = (stream.clone(), state.clone());
    js::next_tick(move || {
        emit_readable_now(&stream, &state)?;
        Ok(Value::Undefined)
    });
}

fn emit_readable_now(stream: &Value, state: &Readable) -> Completion<()> {
    if !state.destroyed.get()
        && !js::to_boolean(state.errored.peek())
        && (state.length.get() != 0.0 || state.ended.get())
    {
        emit!(stream, "readable")?;
        state.emitted_readable.set(false);
    }
    state.need_readable.set(
        state.flowing.get() != Flow::Flowing
            && !state.ended.get()
            && state.length.get() <= state.high_water_mark.get(),
    );
    flow(stream, state)
}

fn maybe_read_more(stream: &Value, state: &Readable) {
    if state.reading_more.get() || !state.constructed.get() {
        return;
    }
    state.reading_more.set(true);
    let (stream, state) = (stream.clone(), state.clone());
    js::next_tick(move || {
        read_more_now(&stream, &state)?;
        Ok(Value::Undefined)
    });
}

/// `stream.read(…)`.
macro_rules! read_from {
    ($stream:expr $(, $size:expr)?) => {
        js::Method::member($stream, js::site!("read"))?.call(&[$($size.into())?], "stream.read")
    };
}

fn read_more_now(stream: &Value, state: &Readable) -> Completion<()> {
    while !state.reading.get()
        && !state.ended.get()
        && (state.length.get() < state.high_water_mark.get()
            || (state.flowing.get() == Flow::Flowing && state.length.get() == 0.0))
    {
        let length = state.length.get();
        read_from!(stream, 0)?;
        if js::is_strictly_equal(length, state.length.get()) {
            break;
        }
    }
    state.reading_more.set(false);
    Ok(())
}

/// `read_more(stream)`: once a stream is constructed, does what waited for that.
pub fn read_more(call: &Call<'_>) -> Completion {
    let stream = call.borrowed(0);
    if let Some(state) = readable_of!(stream)
        && state.need_readable.get()
    {
        read_more_now(stream, &state)?;
    }
    Ok(Value::Undefined)
}

/// How much `read(n)` returns. NaN stands for everything.
fn amount(n: f64, state: &Readable) -> Completion<f64> {
    let length = state.length.get();
    if n <= 0.0 || (length == 0.0 && state.ended.get()) {
        return Ok(0.0);
    }
    if state.object_mode.get() {
        return Ok(1.0);
    }
    if n.is_nan() {
        if state.flowing.get() == Flow::Flowing && length != 0.0 {
            let first = state.buffer.0.borrow().front().cloned();
            return length_of(&first.unwrap_or_default(), false);
        }
        return Ok(length);
    }
    if n <= length {
        return Ok(n);
    }
    Ok(if state.ended.get() { length } else { 0.0 })
}

/// Several chunks as one.
fn joined(state: &Readable, chunks: impl IntoIterator<Item = Value>) -> Value {
    if js::to_boolean(state.decoder.peek()) {
        let mut text = StringBuilder::default();
        for chunk in chunks {
            if let Value::String(chunk) = &chunk {
                text.push(chunk);
            }
        }
        return text.finish().into();
    }
    let mut bytes = Vec::new();
    for chunk in chunks {
        js::with_bytes(&chunk, |own| bytes.extend_from_slice(own));
    }
    buffer::create(bytes)
}

/// Takes `n` from the buffer.
fn take(n: f64, state: &Readable) -> Completion {
    let buffer = &state.buffer.0;
    if state.length.get() == 0.0 {
        return Ok(Value::Null);
    }
    if state.object_mode.get() {
        return Ok(buffer.borrow_mut().pop_front().unwrap_or_default());
    }
    if n == 0.0 || n.is_nan() || n >= state.length.get() {
        let mut all = buffer.take();
        return Ok(if all.len() == 1 {
            all.pop_front().unwrap_or_default()
        } else {
            joined(state, all)
        });
    }
    let mut parts = Vec::new();
    let mut rest = n;
    while rest > 0.0 {
        let Some(first) = buffer.borrow_mut().pop_front() else {
            break;
        };
        let length = length_of(&first, false)?;
        if length <= rest {
            parts.push(first);
            rest -= length;
            continue;
        }
        let slice = js::Method::member(&first, js::site!("slice"))?;
        parts.push(slice.call(&[0.into(), rest.into()], "chunk.slice")?);
        let left = slice.call(&[rest.into()], "chunk.slice")?;
        buffer.borrow_mut().push_front(left);
        rest = 0.0;
    }
    if parts.len() == 1 {
        return Ok(parts.pop().unwrap_or_default());
    }
    Ok(joined(state, parts))
}

/// `read(size)`.
pub fn read(call: &Call<'_>) -> Completion {
    let stream = call.this;
    let state = &readable_of!(stream).ok_or_else(not_a_stream)?;
    let mark = &state.high_water_mark;
    let asked = match call.borrowed(0) {
        Value::Undefined => f64::NAN,
        size => js::to_number(size)?.trunc(),
    };
    if asked > mark.get() && !state.object_mode.get() {
        let mut most = 1.0;
        while most < asked {
            most *= 2.0;
        }
        mark.set(most);
    }
    if asked != 0.0 {
        state.emitted_readable.set(false);
    }
    let length = &state.length;
    let is_full = if mark.get() == 0.0 {
        length.get() > 0.0
    } else {
        length.get() >= mark.get()
    };
    if asked == 0.0 && state.need_readable.get() && (is_full || state.ended.get()) {
        if length.get() == 0.0 && state.ended.get() {
            end_readable(stream, state);
        } else {
            emit_readable(stream, state);
        }
        return Ok(Value::Null);
    }
    let mut n = amount(asked, state)?;
    if n == 0.0 && state.ended.get() {
        if length.get() == 0.0 {
            end_readable(stream, state);
        }
        return Ok(Value::Null);
    }
    let is_wanted =
        state.need_readable.get() || length.get() == 0.0 || length.get() - n < mark.get();
    if is_wanted && !state.constructed.get() {
        state.need_readable.set(true);
    } else if is_wanted
        && !state.ended.get()
        && !state.reading.get()
        && !state.destroyed.get()
        && !js::to_boolean(state.errored.peek())
    {
        state.reading.set(true);
        state.sync.set(true);
        if length.get() == 0.0 {
            state.need_readable.set(true);
        }
        let result = js::Method::member(stream, js::site!("_read"))
            .and_then(|it| it.call(&[mark.get().into()], "stream._read"));
        if let Err(error) = result {
            fail(stream, error.into_value(), false)?;
        }
        state.sync.set(false);
        if !state.reading.get() {
            n = amount(asked, state)?;
        }
    }
    let chunk = if n > 0.0 {
        take(n, state)?
    } else {
        Value::Null
    };
    let has_chunk = !matches!(chunk, Value::Null);
    if has_chunk {
        length.update(|own| own - n);
        ReadableState::forget_writers(state);
    } else {
        state.need_readable.set(length.get() <= mark.get());
        n = 0.0;
    }
    if length.get() == 0.0 {
        if !state.ended.get() {
            state.need_readable.set(true);
        } else if !js::is_strictly_equal(asked, n) {
            end_readable(stream, state);
        }
    }
    if has_chunk && !js::to_boolean(state.errored.peek()) && !state.close_emitted.get() {
        state.data_emitted.set(true);
        emit!(stream, "data", chunk.clone())?;
    }
    Ok(chunk)
}

fn end_readable(stream: &Value, state: &Readable) {
    if state.end_emitted.get() {
        return;
    }
    state.ended.set(true);
    if state.is_ending.replace(true) {
        return;
    }
    let (stream, state) = (stream.clone(), state.clone());
    js::next_tick(move || {
        state.is_ending.set(false);
        if js::to_boolean(state.errored.peek())
            || state.close_emitted.get()
            || state.end_emitted.get()
            || state.length.get() > 0.0
        {
            return Ok(Value::Undefined);
        }
        state.end_emitted.set(true);
        emit!(&stream, "end")?;
        after_end(&stream, &state)
    });
}

/// What a stream does itself once it has emitted `end`.
fn after_end(stream: &Value, state: &Readable) -> Completion {
    let closes_other = js::to_boolean(&js::get_v_at(stream, js::site!("writable"))?)
        && js::is_strictly_equal(&js::get_v_at(stream, js::site!("allowHalfOpen"))?, false);
    if closes_other {
        let stream = stream.clone();
        js::next_tick(move || {
            if js::to_boolean(&js::get_v_at(&stream, js::site!("writable"))?)
                && !js::to_boolean(&js::get_v_at(&stream, js::site!("writableEnded"))?)
                && !js::to_boolean(&js::get_v_at(&stream, js::site!("destroyed"))?)
            {
                js::Method::member(&stream, js::site!("end"))?.call(&[], "stream.end")?;
            }
            Ok(Value::Undefined)
        });
    } else if state.auto_destroy.get() {
        let is_done = writable_of!(stream)
            .is_none_or(|it| it.auto_destroy.get() && (it.finished.get() || !it.writable.get()));
        if is_done {
            js::Method::member(stream, js::site!("destroy"))?.call(&[], "stream.destroy")?;
        }
    }
    Ok(Value::Undefined)
}

fn flow(stream: &Value, state: &Readable) -> Completion<()> {
    while state.flowing.get() == Flow::Flowing && !matches!(read_from!(stream)?, Value::Null) {}
    Ok(())
}

/// `update_listening(stream)`: after a listener for `readable` is gone.
pub fn update_listening(call: &Call<'_>) -> Completion {
    let stream = call.argument(0);
    js::next_tick(move || {
        let state = readable_of!(&stream).ok_or_else(not_a_stream)?;
        state
            .readable_listening
            .set(has_listeners!(&stream, "readable"));
        if state.resume_scheduled.get() && !state.is_paused.get() {
            state.flowing.set(Flow::Flowing);
        } else if has_listeners!(&stream, "data") {
            js::Method::member(&stream, js::site!("resume"))?.call(&[], "stream.resume")?;
        } else if !state.readable_listening.get() {
            state.flowing.set(Flow::Unknown);
        }
        Ok(Value::Undefined)
    });
    Ok(Value::Undefined)
}

/// `resume()`.
pub fn resume(call: &Call<'_>) -> Completion {
    let state = readable_of!(call.this).ok_or_else(not_a_stream)?;
    if state.flowing.get() != Flow::Flowing {
        state.flowing.set(if state.readable_listening.get() {
            Flow::Paused
        } else {
            Flow::Flowing
        });
        if !state.resume_scheduled.replace(true) {
            let (stream, state) = (call.this.clone(), state.clone());
            js::next_tick(move || {
                if !state.reading.get() {
                    read_from!(&stream, 0)?;
                }
                state.resume_scheduled.set(false);
                emit!(&stream, "resume")?;
                flow(&stream, &state)?;
                if state.flowing.get() == Flow::Flowing && !state.reading.get() {
                    read_from!(&stream, 0)?;
                }
                Ok(Value::Undefined)
            });
        }
    }
    state.is_paused.set(false);
    Ok(call.this.clone())
}

/// `pause()`.
pub fn pause(call: &Call<'_>) -> Completion {
    let state = readable_of!(call.this).ok_or_else(not_a_stream)?;
    if state.flowing.get() != Flow::Paused {
        state.flowing.set(Flow::Paused);
        emit!(call.this, "pause")?;
    }
    state.is_paused.set(true);
    Ok(call.this.clone())
}

/// `isPaused()`.
pub fn is_paused(call: &Call<'_>) -> Completion {
    let state = readable_of!(call.this).ok_or_else(not_a_stream)?;
    Ok((state.is_paused.get() || state.flowing.get() == Flow::Paused).into())
}

/// `on(event, listener)`.
pub fn on(call: &Call<'_>) -> Completion {
    let stream = call.this;
    let add = js::get_v_at(&super::shared().parent, js::site!("on"))?;
    js::call(&add, stream, call.arguments)?;
    let event = call.borrowed(0);
    if js::is_text(event, "data") {
        let state = readable_of!(stream).ok_or_else(not_a_stream)?;
        state
            .readable_listening
            .set(has_listeners!(stream, "readable"));
        if state.flowing.get() != Flow::Paused {
            js::Method::member(stream, js::site!("resume"))?.call(&[], "stream.resume")?;
        }
    } else if js::is_text(event, "readable") {
        let state = readable_of!(stream).ok_or_else(not_a_stream)?;
        if !state.end_emitted.get() && !state.readable_listening.get() {
            state.readable_listening.set(true);
            state.need_readable.set(true);
            state.flowing.set(Flow::Paused);
            state.emitted_readable.set(false);
            if state.length.get() > 0.0 {
                emit_readable(stream, &state);
            } else if !state.reading.get() {
                let stream = stream.clone();
                js::next_tick(move || read_from!(&stream, 0));
            }
        }
    }
    Ok(stream.clone())
}

/// `setEncoding(encoding)`.
pub fn set_encoding(call: &Call<'_>) -> Completion {
    let state = readable_of!(call.this).ok_or_else(not_a_stream)?;
    let decoder = super::decoder(call.borrowed(0))?;
    let encoding = js::get_v_at(&decoder, js::site!("encoding"))?;
    state.link_value(|it| &it.decoder, decoder);
    state.link_value(|it| &it.encoding, encoding);
    let chunks = state.buffer.0.take();
    let decoded: Vec<Value> = chunks
        .into_iter()
        .map(|chunk| decode(&state, chunk))
        .collect::<Completion<_>>()?;
    let text = joined(&state, decoded);
    let length = length_of(&text, false)?;
    if length > 0.0 {
        state.buffer.0.borrow_mut().push_back(text);
    }
    state.length.set(length);
    Ok(call.this.clone())
}

/// The getter `readable`.
pub fn get_readable(call: &Call<'_>) -> Completion {
    let is_readable = readable_of!(call.this).is_some_and(|it| {
        it.readable.get() && !it.destroyed.get() && !it.error_emitted.get() && !it.end_emitted.get()
    });
    Ok(is_readable.into())
}

/// The getter `readableAborted`.
pub fn get_readable_aborted(call: &Call<'_>) -> Completion {
    let state = readable_of!(call.this).ok_or_else(not_a_stream)?;
    let is_over = state.destroyed.get() || js::to_boolean(state.errored.peek());
    Ok((state.readable.get() && is_over && !state.end_emitted.get()).into())
}

/// The getter `readableEnded`.
pub fn emitted_end(call: &Call<'_>) -> Completion {
    Ok(readable_of!(call.this)
        .is_some_and(|it| it.end_emitted.get())
        .into())
}

/// `_write(chunk, encoding, callback)` of a transform.
pub fn transform_write(call: &Call<'_>) -> Completion {
    let state = readable_of!(call.this).ok_or_else(not_a_stream)?;
    let length = Value::from(state.length.get());
    let on_transformed = js::function_create(
        FunctionKind::Method,
        &js::key!("onTransformed"),
        2,
        js::captured([], [call.this, call.borrowed(2), &length], []),
        |call| {
            let [stream, callback, length] = call.values();
            if js::to_boolean(call.borrowed(0)) {
                return js::call(callback, &Value::Undefined, &call.arguments[..1]);
            }
            let value = call.borrowed(1);
            if !is_nullish(value) {
                js::Method::member(stream, js::site!("push"))?
                    .call(std::slice::from_ref(value), "stream.push")?;
            }
            let state = readable_of!(stream).ok_or_else(not_a_stream)?;
            let is_ended = writable_of!(stream).is_some_and(|it| it.ended.get());
            if is_ended
                || js::is_strictly_equal(length, state.length.get())
                || state.length.get() < state.high_water_mark.get()
            {
                return js::call(callback, &Value::Undefined, &[]);
            }
            state.link_value(|it| &it.transform_callback, callback.clone());
            Ok(Value::Undefined)
        },
    );
    let arguments = [call.argument(0), call.argument(1), on_transformed.into()];
    js::Method::member(call.this, js::site!("_transform"))?
        .call(&arguments, "stream._transform")?;
    Ok(Value::Undefined)
}

/// `_read()` of a transform.
pub fn transform_read(call: &Call<'_>) -> Completion {
    let state = readable_of!(call.this).ok_or_else(not_a_stream)?;
    let callback = state.transform_callback.get();
    if !callback.is_undefined() {
        state.link_value(|it| &it.transform_callback, Value::Undefined);
        js::call(&callback, &Value::Undefined, &[])?;
    }
    Ok(Value::Undefined)
}
