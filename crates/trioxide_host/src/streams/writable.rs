//! The writable side of streams.

use std::{cell::Cell, rc::Rc};

use trioxide_ecma::{
    self as js, Binding, Call, Completion, FunctionKind, Kept, Nullable, Throw, Value,
};

use super::{
    Writable, emit, fail, failure, is_nullish, length_of, not_a_stream, note_error, readable_of,
    state::{AfterWrite, Outstanding, Pending, WritableState},
    to_buffer, writable_of,
};
use crate::buffer::{self, Encoding};

/// `writable_state(options, isDuplex)`: a new `_writableState`.
pub fn writable_state(call: &Call<'_>) -> Completion {
    let state = WritableState::create(call.borrowed(0), js::to_boolean(call.borrowed(1)))?;
    Ok(js::face(&state).into())
}

/// Text in an encoding, as a `Buffer`.
pub(super) fn bytes_of(text: &Value, encoding: &Value) -> Completion {
    let (Value::String(text), Some(known)) = (text, Encoding::of_name(encoding)) else {
        return Err(failure!("unknownEncoding", encoding.clone())?);
    };
    Ok(buffer::create(buffer::encode(text, known)))
}

/// What became of a write.
enum Written {
    /// Whether there is room for more.
    Taken(bool),
    Failed(Value),
}

fn is_function(value: &Value) -> bool {
    value.as_object().is_some_and(js::Object::is_callable)
}

/// `write(chunk, encoding, callback)`.
pub fn write(call: &Call<'_>) -> Completion {
    let state = writable_of!(call.this).ok_or_else(not_a_stream)?;
    let [chunk, encoding, callback] = [0, 1, 2].map(|index| call.borrowed(index));
    let written = write_chunk(call.this, &state, chunk, encoding, callback)?;
    Ok(matches!(written, Written::Taken(true)).into())
}

fn write_chunk(
    stream: &Value,
    state: &Writable,
    chunk: &Value,
    encoding: &Value,
    callback: &Value,
) -> Completion<Written> {
    let (encoding, callback) = if is_function(encoding) {
        (&Value::Undefined, encoding)
    } else {
        (encoding, callback)
    };
    let mut encoding = if !js::to_boolean(encoding) {
        state.default_encoding.get()
    } else if !js::is_text(encoding, "buffer") && Encoding::of_name(encoding).is_none() {
        return Err(failure!("unknownEncoding", encoding.clone())?);
    } else {
        encoding.clone()
    };
    let callback = if is_function(callback) {
        callback.clone()
    } else {
        Value::Undefined
    };
    if matches!(chunk, Value::Null) {
        return Err(failure!("nullChunk")?);
    }
    let object_mode = state.object_mode.get();
    let mut chunk = chunk.clone();
    if !object_mode {
        if matches!(chunk, Value::String(_)) {
            if state.decode_strings.get() {
                chunk = bytes_of(&chunk, &encoding)?;
                encoding = js::string!("buffer");
            }
        } else {
            match to_buffer(&chunk)? {
                Some(buffer) => chunk = buffer,
                None => return Err(failure!("wrongChunk", chunk)?),
            }
            encoding = js::string!("buffer");
        }
    }
    let error = if state.ending.get() {
        Some(failure!("writeAfterEnd")?)
    } else if state.destroyed.get() {
        Some(failure!("destroyed", js::string!("write"))?)
    } else {
        None
    };
    if let Some(error) = error.map(Throw::into_value) {
        let reason = error.clone();
        js::next_tick(move || call_if_any(&callback, &[reason]));
        fail(stream, error.clone(), true)?;
        return Ok(Written::Failed(error));
    }
    state.pending_callbacks.update(|count| count + 1);
    let length = length_of(&chunk, object_mode)?;
    state.length.update(|own| own + length);
    let has_room = state.length.get() < state.high_water_mark.get();
    if !has_room {
        state.need_drain.set(true);
    }
    if state.writing.get()
        || state.corked.get() != 0
        || js::to_boolean(state.errored.peek())
        || !state.constructed.get()
    {
        if object_mode {
            state.note(&chunk);
        }
        state.note(&callback);
        state.buffered.0.borrow_mut().push_back(Pending {
            chunk,
            encoding,
            callback,
        });
    } else {
        start(stream, state, length, Outstanding::One(callback), |done| {
            js::Method::member(stream, js::site!("_write"))?
                .call(&[chunk, encoding, done], "stream._write")
        })?;
    }
    let is_fine = !js::to_boolean(state.errored.peek()) && !state.destroyed.get();
    Ok(Written::Taken(has_room && is_fine))
}

fn call_if_any(callback: &Value, arguments: &[Value]) -> Completion {
    if callback.is_undefined() {
        return Ok(Value::Undefined);
    }
    js::call(callback, &Value::Undefined, arguments)
}

/// Has `write` write so much. It gets what to call once it did.
fn start(
    stream: &Value,
    state: &Writable,
    length: f64,
    callbacks: Outstanding,
    write: impl FnOnce(Value) -> Completion,
) -> Completion<()> {
    state.write_length.set(length);
    let _old = state.outstanding.replace(callbacks);
    state.writing.set(true);
    state.sync.set(true);
    let done = js::function_create(
        FunctionKind::Method,
        &js::key!("onWrite"),
        1,
        js::captured(
            [],
            [stream],
            [Kept::of_cyclic(&Nullable::of(state.clone()))],
        ),
        |call| {
            let [stream] = call.values();
            let [state] = call.instances();
            on_write(stream, state.instance(), call.borrowed(0))?;
            Ok(Value::Undefined)
        },
    );
    let result = write(done.into());
    // Most writes are over by now, so that the collector never has to know of these.
    let outstanding = state.outstanding.borrow();
    let callbacks = outstanding.callbacks().to_vec();
    drop(outstanding);
    for callback in &callbacks {
        state.note(callback);
    }
    result?;
    state.sync.set(false);
    Ok(())
}

/// What `_write` and `_writev` call back.
fn on_write(stream: &Value, state: &Writable, error: &Value) -> Completion<()> {
    let callbacks = state.outstanding.take();
    if matches!(callbacks, Outstanding::None) {
        return fail(stream, failure!("calledTwice")?.into_value(), false);
    }
    let is_sync = state.sync.get();
    state.writing.set(false);
    let written = state.write_length.replace(0.0);
    state.length.update(|length| length - written);
    if js::to_boolean(error) {
        note_error(readable_of!(stream).as_ref(), Some(state), error);
        if !is_sync {
            return on_write_error(stream, state, error, &callbacks);
        }
        let (stream, state, error) = (stream.clone(), state.clone(), error.clone());
        js::next_tick(move || {
            on_write_error(&stream, &state, &error, &callbacks)?;
            Ok(Value::Undefined)
        });
        return Ok(());
    }
    if !state.buffered.is_empty() {
        flush(stream, state)?;
    }
    if !is_sync {
        return after_write(stream, state, 1, &callbacks);
    }
    let Some(callbacks) = state.after_write.join(callbacks) else {
        return Ok(());
    };
    let own = Rc::new(AfterWrite {
        count: Cell::new(1),
        callbacks,
    });
    state.after_write.set(&own);
    let (stream, state) = (stream.clone(), state.clone());
    js::next_tick(move || {
        state.after_write.leave(&own);
        after_write(&stream, &state, own.count.get(), &own.callbacks)?;
        Ok(Value::Undefined)
    });
    Ok(())
}

fn after_write(
    stream: &Value,
    state: &Writable,
    count: i32,
    callbacks: &Outstanding,
) -> Completion<()> {
    let is_drained = !state.ending.get()
        && state.length.get() == 0.0
        && state.need_drain.get()
        && !js::to_boolean(&js::get_v_at(stream, js::site!("destroyed"))?);
    if is_drained {
        state.need_drain.set(false);
        emit!(stream, "drain")?;
    }
    for _ in 0..count {
        state.pending_callbacks.update(|count| count - 1);
        callbacks.call(&Value::Null)?;
    }
    if state.destroyed.get() {
        fail_buffered(state)?;
    }
    maybe_finish(stream, state, false)
}

fn on_write_error(
    stream: &Value,
    state: &Writable,
    error: &Value,
    callbacks: &Outstanding,
) -> Completion<()> {
    state.pending_callbacks.update(|count| count - 1);
    callbacks.call(error)?;
    fail_buffered(state)?;
    fail(stream, error.clone(), false)
}

/// Tells everything that waits that it won't happen.
pub(super) fn fail_buffered(state: &Writable) -> Completion<()> {
    if state.writing.get() {
        return Ok(());
    }
    let reason = |method: Value| {
        let error = state.errored.get();
        if is_nullish(&error) {
            failure!("destroyed", method).map(Throw::into_value)
        } else {
            Ok(error)
        }
    };
    for pending in state.buffered.0.take() {
        let length = length_of(&pending.chunk, state.object_mode.get())?;
        state.length.update(|own| own - length);
        call_if_any(&pending.callback, &[reason(js::string!("write"))?])?;
    }
    if state.waiting.0.borrow().is_empty() {
        return Ok(());
    }
    call_finished(state, &reason(js::string!("end"))?)
}

/// Tells what waits for the end of the stream.
fn call_finished(state: &Writable, error: &Value) -> Completion<()> {
    for callback in state.waiting.0.take() {
        js::call(&callback, &Value::Undefined, std::slice::from_ref(error))?;
    }
    Ok(())
}

/// Writes what waited.
fn flush(stream: &Value, state: &Writable) -> Completion<()> {
    if state.corked.get() != 0
        || state.is_flushing.get()
        || state.destroyed.get()
        || !state.constructed.get()
        || state.buffered.is_empty()
    {
        return Ok(());
    }
    state.is_flushing.set(true);
    let is_together =
        state.buffered.len() > 1 && js::to_boolean(&js::get_v_at(stream, js::site!("_writev"))?);
    if is_together {
        let all = state.buffered.0.take();
        let others = i32::try_from(all.len() - 1).unwrap_or(i32::MAX);
        state.pending_callbacks.update(|count| count - others);
        let are_buffers = all.iter().all(|it| js::is_text(&it.encoding, "buffer"));
        let chunks = js::create_array_from_list(all.iter().map(|it| it.to_object().into()));
        let chunks = Value::from(chunks);
        js::put_value_at(&chunks, js::site!("allBuffers"), are_buffers.into())?;
        let callbacks = all.into_iter().map(|it| it.callback).collect();
        start(
            stream,
            state,
            state.length.get(),
            Outstanding::Many(callbacks),
            |done| {
                js::Method::member(stream, js::site!("_writev"))?
                    .call(&[chunks, done], "stream._writev")
            },
        )?;
    } else {
        while !state.writing.get() {
            let Some(next) = state.buffered.0.borrow_mut().pop_front() else {
                break;
            };
            let Pending {
                chunk,
                encoding,
                callback,
            } = next;
            let length = length_of(&chunk, state.object_mode.get())?;
            start(stream, state, length, Outstanding::One(callback), |done| {
                js::Method::member(stream, js::site!("_write"))?
                    .call(&[chunk, encoding, done], "stream._write")
            })?;
        }
    }
    state.is_flushing.set(false);
    Ok(())
}

fn needs_finish(state: &Writable) -> bool {
    state.ending.get()
        && !state.destroyed.get()
        && state.constructed.get()
        && state.length.get() == 0.0
        && !js::to_boolean(state.errored.peek())
        && state.buffered.is_empty()
        && !state.finished.get()
        && !state.writing.get()
        && !state.error_emitted.get()
        && !state.close_emitted.get()
}

/// Calls `_final`.
fn call_final(stream: &Value, state: &Writable) -> Completion<()> {
    let is_called = Binding::new(false.into());
    let done = js::function_create(
        FunctionKind::Method,
        &js::key!("onFinal"),
        1,
        js::captured(
            [&is_called],
            [stream],
            [Kept::of_cyclic(&Nullable::of(state.clone()))],
        ),
        |call| {
            let [is_called] = call.captures();
            let [stream] = call.values();
            let [state] = call.instances();
            on_final(is_called, stream, state.instance(), call.borrowed(0))?;
            Ok(Value::Undefined)
        },
    );
    state.sync.set(true);
    state.pending_callbacks.update(|count| count + 1);
    let result = js::Method::member(stream, js::site!("_final"))
        .and_then(|it| it.call(&[done.into()], "stream._final"));
    if let Err(error) = result {
        on_final(&is_called, stream, state, error.value())?;
    }
    state.sync.set(false);
    Ok(())
}

/// What `_final` calls back.
fn on_final(
    is_called: &Binding,
    stream: &Value,
    state: &Writable,
    error: &Value,
) -> Completion<()> {
    if js::to_boolean(&is_called.value()) {
        let error = if is_nullish(error) {
            failure!("calledTwice")?.into_value()
        } else {
            error.clone()
        };
        return fail(stream, error, false);
    }
    is_called.initialize(true.into());
    state.pending_callbacks.update(|count| count - 1);
    if js::to_boolean(error) {
        call_finished(state, error)?;
        return fail(stream, error.clone(), state.sync.get());
    }
    if needs_finish(state) {
        state.prefinished.set(true);
        emit!(stream, "prefinish")?;
        state.pending_callbacks.update(|count| count + 1);
        let (stream, state) = (stream.clone(), state.clone());
        js::next_tick(move || {
            finish(&stream, &state)?;
            Ok(Value::Undefined)
        });
    }
    Ok(())
}

fn maybe_finish(stream: &Value, state: &Writable, is_sync: bool) -> Completion<()> {
    if !needs_finish(state) {
        return Ok(());
    }
    if !state.prefinished.get() && !state.final_called.get() {
        if is_function(&js::get_v_at(stream, js::site!("_final"))?) {
            state.final_called.set(true);
            call_final(stream, state)?;
        } else {
            state.prefinished.set(true);
            emit!(stream, "prefinish")?;
        }
    }
    if state.pending_callbacks.get() != 0 {
        return Ok(());
    }
    if is_sync {
        state.pending_callbacks.update(|count| count + 1);
        let (stream, state) = (stream.clone(), state.clone());
        js::next_tick(move || {
            if needs_finish(&state) {
                finish(&stream, &state)?;
            } else {
                state.pending_callbacks.update(|count| count - 1);
            }
            Ok(Value::Undefined)
        });
    } else if needs_finish(state) {
        state.pending_callbacks.update(|count| count + 1);
        finish(stream, state)?;
    }
    Ok(())
}

fn finish(stream: &Value, state: &Writable) -> Completion<()> {
    state.pending_callbacks.update(|count| count - 1);
    state.finished.set(true);
    call_finished(state, &Value::Null)?;
    emit!(stream, "finish")?;
    if !state.auto_destroy.get() {
        return Ok(());
    }
    let is_done = readable_of!(stream)
        .is_none_or(|it| it.auto_destroy.get() && (it.end_emitted.get() || !it.readable.get()));
    if is_done {
        js::Method::member(stream, js::site!("destroy"))?.call(&[], "stream.destroy")?;
    }
    Ok(())
}

/// `end(chunk, encoding, callback)`.
pub fn end(call: &Call<'_>) -> Completion {
    let stream = call.this;
    let state = &writable_of!(stream).ok_or_else(not_a_stream)?;
    let undefined = &Value::Undefined;
    let [mut chunk, mut encoding, mut callback] = [0, 1, 2].map(|index| call.borrowed(index));
    if is_function(chunk) {
        [chunk, encoding, callback] = [undefined, undefined, chunk];
    } else if is_function(encoding) {
        [encoding, callback] = [undefined, encoding];
    }
    let mut error = None;
    if !is_nullish(chunk)
        && let Written::Failed(reason) = write_chunk(stream, state, chunk, encoding, undefined)?
    {
        error = Some(reason);
    }
    if state.corked.get() != 0 {
        state.corked.set(1);
        js::Method::member(stream, js::site!("uncork"))?.call(&[], "stream.uncork")?;
    }
    if error.is_none() && !js::to_boolean(state.errored.peek()) && !state.ending.get() {
        state.ending.set(true);
        maybe_finish(stream, state, true)?;
        state.ended.set(true);
    } else if state.finished.get() {
        error = Some(failure!("alreadyFinished")?.into_value());
    } else if state.destroyed.get() {
        error = Some(failure!("destroyed", js::string!("end"))?.into_value());
    }
    if is_function(callback) {
        if error.is_some() || state.finished.get() {
            let (callback, error) = (callback.clone(), error.unwrap_or(Value::Null));
            js::next_tick(move || js::call(&callback, &Value::Undefined, &[error]));
        } else {
            state.note(callback);
            state.waiting.0.borrow_mut().push(callback.clone());
        }
    }
    Ok(stream.clone())
}

/// `cork()`.
pub fn cork(call: &Call<'_>) -> Completion {
    let state = writable_of!(call.this).ok_or_else(not_a_stream)?;
    state.corked.update(|count| count + 1);
    Ok(Value::Undefined)
}

/// `uncork()`.
pub fn uncork(call: &Call<'_>) -> Completion {
    let state = writable_of!(call.this).ok_or_else(not_a_stream)?;
    if state.corked.get() != 0 {
        state.corked.update(|count| count - 1);
        if !state.writing.get() {
            flush(call.this, &state)?;
        }
    }
    Ok(Value::Undefined)
}

/// `continue_writing(stream)`: once a stream is constructed, does what waited for that.
pub fn continue_writing(call: &Call<'_>) -> Completion {
    let stream = call.borrowed(0);
    let state = writable_of!(stream).ok_or_else(not_a_stream)?;
    if !state.writing.get() {
        flush(stream, &state)?;
    }
    maybe_finish(stream, &state, false)?;
    Ok(Value::Undefined)
}

/// The getter `writable`.
pub fn get_writable(call: &Call<'_>) -> Completion {
    let is_writable = writable_of!(call.this).is_some_and(|it| {
        it.writable.get()
            && !it.destroyed.get()
            && !js::to_boolean(it.errored.peek())
            && !it.ending.get()
            && !it.ended.get()
    });
    Ok(is_writable.into())
}

/// The getter `writableNeedDrain`.
pub fn get_need_drain(call: &Call<'_>) -> Completion {
    let needs_drain = writable_of!(call.this)
        .is_some_and(|it| !it.destroyed.get() && !it.ending.get() && it.need_drain.get());
    Ok(needs_drain.into())
}

/// The getter `writableAborted`.
pub fn get_writable_aborted(call: &Call<'_>) -> Completion {
    let state = writable_of!(call.this).ok_or_else(not_a_stream)?;
    let is_over = state.destroyed.get() || js::to_boolean(state.errored.peek());
    Ok((state.writable.get() && is_over && !state.finished.get()).into())
}
