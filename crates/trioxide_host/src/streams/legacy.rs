//! What `node:stream` does for streams of the first kind, which only emit `data`.

use trioxide_ecma::{self as js, Binding, Call, Completion, FunctionKind, Object, Value};

use super::{fail, is_function, listen, unlisten};

/// A listener that keeps two streams and a flag.
fn listener([first, second]: [&Value; 2], flag: &Binding, length: u32, code: js::Code) -> Value {
    let captured = js::captured([flag], [first, second], []);
    js::function_create(FunctionKind::Method, &js::key!(""), length, captured, code).into()
}

/// `readable.wrap(stream)`: reads what another stream emits.
pub(super) fn wrap(call: &Call<'_>) -> Completion {
    let (own, stream) = (call.this, call.borrowed(0));
    let is_paused = Binding::new(false.into());
    let listener = |length, code| listener([own, stream], &is_paused, length, code);
    let on_data = listener(1, |call| {
        let ([is_paused], [own, stream]) = (call.captures(), call.values());
        let more =
            js::Method::member(own, js::site!("push"))?.call(&[call.argument(0)], "this.push")?;
        if !js::to_boolean(&more) && js::to_boolean(&js::get_v_at(stream, js::site!("pause"))?) {
            is_paused.initialize(true.into());
            js::Method::member(stream, js::site!("pause"))?.call(&[], "stream.pause")?;
        }
        Ok(Value::Undefined)
    });
    listen!(stream, "on", "data", &on_data);
    let on_end = listener(0, |call| {
        let [own, _] = call.values();
        js::Method::member(own, js::site!("push"))?.call(&[Value::Null], "this.push")?;
        Ok(Value::Undefined)
    });
    listen!(stream, "on", "end", &on_end);
    let on_error = listener(1, |call| {
        let [own, _] = call.values();
        fail(own, call.argument(0), false)?;
        Ok(Value::Undefined)
    });
    listen!(stream, "on", "error", &on_error);
    let on_close = listener(0, |call| {
        let [own, _] = call.values();
        js::Method::member(own, js::site!("destroy"))?.call(&[], "this.destroy")?;
        Ok(Value::Undefined)
    });
    listen!(stream, "on", "close", &on_close);
    listen!(stream, "on", "destroy", &on_close);
    let read = listener(0, |call| {
        let ([is_paused], [_, stream]) = (call.captures(), call.values());
        if js::to_boolean(&is_paused.value())
            && js::to_boolean(&js::get_v_at(stream, js::site!("resume"))?)
        {
            is_paused.initialize(false.into());
            js::Method::member(stream, js::site!("resume"))?.call(&[], "stream.resume")?;
        }
        Ok(Value::Undefined)
    });
    js::put_value_at(own, js::site!("_read"), read)?;
    // Its other methods work on this too.
    let names = stream.as_object().map(Object::own_property_keys);
    for key in names.transpose()?.unwrap_or_default() {
        if !js::get_v(own, &key)?.is_undefined() {
            continue;
        }
        let method = js::get_v(stream, &key)?;
        if is_function(&method) {
            let bound = js::Method::member(&method, js::site!("bind"))?
                .call(std::slice::from_ref(stream), "stream[i].bind")?;
            js::put_value(own, &key, bound)?;
        }
    }
    Ok(own.clone())
}

/// Whether a stream can be read or written.
macro_rules! is_set {
    ($stream:expr, $name:literal) => {
        js::to_boolean(&js::get_v_at($stream, js::site!($name))?)
    };
}

/// Calls a method of a stream, if it has it.
macro_rules! call_if_any {
    ($stream:expr, $name:literal) => {
        if is_function(&js::get_v_at($stream, js::site!($name))?) {
            js::Method::member($stream, js::site!($name))?.call(&[], $name)?;
        }
    };
}

/// `Stream.prototype.pipe(target, options)`, of streams that have neither `read` nor states.
pub(super) fn pipe(call: &Call<'_>) -> Completion {
    let (source, target, options) = (call.this, call.borrowed(0), call.borrowed(1));
    let is_ended = Binding::new(false.into());
    let listener = |length, code| listener([source, target], &is_ended, length, code);
    let on_data = listener(1, |call| {
        let [source, target] = call.values();
        if is_set!(target, "writable") {
            let more = js::Method::member(target, js::site!("write"))?
                .call(&[call.argument(0)], "dest.write")?;
            if js::is_strictly_equal(&more, false) {
                call_if_any!(source, "pause");
            }
        }
        Ok(Value::Undefined)
    });
    let on_drain = listener(0, |call| {
        let [source, _] = call.values();
        if is_set!(source, "readable") {
            call_if_any!(source, "resume");
        }
        Ok(Value::Undefined)
    });
    let ends = options.is_nullish()
        || !js::is_strictly_equal(&js::get_v_at(options, js::site!("end"))?, false);
    // Those that have no such listener ignore that one is removed.
    let on_end = listener(0, |call| {
        let ([is_ended], [_, target]) = (call.captures(), call.values());
        if !js::to_boolean(&is_ended.value()) {
            is_ended.initialize(true.into());
            js::Method::member(target, js::site!("end"))?.call(&[], "dest.end")?;
        }
        Ok(Value::Undefined)
    });
    let on_close = listener(0, |call| {
        let ([is_ended], [_, target]) = (call.captures(), call.values());
        if !js::to_boolean(&is_ended.value()) {
            is_ended.initialize(true.into());
            call_if_any!(target, "destroy");
        }
        Ok(Value::Undefined)
    });
    // It removes itself too, which it finds in this variable.
    let all = Binding::new(Value::Undefined);
    let cleanup: Value = js::function_create(
        FunctionKind::Method,
        &js::key!("cleanup"),
        0,
        js::captured([&all], [source, target], []),
        |call| {
            let ([all], [source, target]) = (call.captures(), call.values());
            remove_all(source, target, &all.value(), &call.function.into())?;
            Ok(Value::Undefined)
        },
    )
    .into();
    let on_error: Value = js::function_create(
        FunctionKind::Method,
        &js::key!("onerror"),
        1,
        js::captured([], [&cleanup], []),
        |call| {
            let [cleanup] = call.values();
            js::call(cleanup, &Value::Undefined, &[])?;
            let count = js::Method::member(call.this, js::site!("listenerCount"))?
                .call(&[js::string!("error")], "listenerCount")?;
            if js::is_strictly_equal(&count, 0.0) {
                js::Method::member(call.this, js::site!("emit"))?
                    .call(&[js::string!("error"), call.argument(0)], "emit")?;
            }
            Ok(Value::Undefined)
        },
    )
    .into();
    listen!(source, "on", "data", &on_data);
    listen!(target, "on", "drain", &on_drain);
    if ends {
        listen!(source, "on", "end", &on_end);
        listen!(source, "on", "close", &on_close);
    }
    listen!(source, "prependListener", "error", &on_error);
    listen!(target, "prependListener", "error", &on_error);
    all.initialize(
        js::create_array_from_list([on_data, on_drain, on_end, on_close, on_error]).into(),
    );
    listen!(source, "on", "end", &cleanup);
    listen!(source, "on", "close", &cleanup);
    listen!(target, "on", "close", &cleanup);
    js::Method::member(target, js::site!("emit"))?
        .call(&[js::string!("pipe"), source.clone()], "dest.emit")?;
    Ok(target.clone())
}

fn remove_all(source: &Value, target: &Value, all: &Value, cleanup: &Value) -> Completion<()> {
    let all = js::create_list_from_array_like(all)?;
    if let [on_data, on_drain, on_end, on_close, on_error] = &all[..] {
        unlisten!(source, "data", on_data);
        unlisten!(target, "drain", on_drain);
        unlisten!(source, "end", on_end);
        unlisten!(source, "close", on_close);
        unlisten!(source, "error", on_error);
        unlisten!(target, "error", on_error);
    }
    unlisten!(source, "end", cleanup);
    unlisten!(source, "close", cleanup);
    unlisten!(target, "close", cleanup);
    Ok(())
}

/// What happens when a stream of another library has an error, as one that something is piped to.
pub(super) fn fail_other(stream: &Value, error: Value, is_sync: bool) -> Completion<()> {
    let states = [
        js::get_v_at(stream, js::site!("_writableState"))?,
        js::get_v_at(stream, js::site!("_readableState"))?,
    ];
    let mut own = Vec::new();
    for state in states {
        if js::to_boolean(&state) {
            own.push(state);
        }
    }
    for state in &own {
        if is_set!(state, "destroyed") {
            return Ok(());
        }
    }
    for state in &own {
        if is_set!(state, "autoDestroy") {
            js::Method::member(stream, js::site!("destroy"))?.call(&[error], "stream.destroy")?;
            return Ok(());
        }
    }
    for state in &own {
        if !is_set!(state, "errored") {
            js::put_value_at(state, js::site!("errored"), error.clone())?;
        }
    }
    let stream = stream.clone();
    let emit = move || {
        for state in &own {
            if is_set!(state, "errorEmitted") {
                return Ok(Value::Undefined);
            }
        }
        for state in &own {
            js::put_value_at(state, js::site!("errorEmitted"), true.into())?;
        }
        js::Method::member(&stream, js::site!("emit"))?
            .call(&[js::string!("error"), error], "stream.emit")
    };
    if is_sync {
        js::next_tick(emit);
    } else {
        emit()?;
    }
    Ok(())
}
