//! The functions that do everything in one step, such as `gzip` and `gzipSync`.

use std::cell::RefCell;

use trioxide_ecma::{self as js, Attributes, Call, Completion, Method, Object, Value};

use super::{
    Format, create_stream, option, own_handle, process_now, read_options, stream::finish_now,
    too_large,
};
use crate::{
    buffer,
    common::{closure, is_function, is_instance, object},
    errors::{check_function, invalid_type},
};

/// The output of an engine until it ends.
type Output = RefCell<Vec<u8>>;

fn listen(engine: &Value, event: &str, listener: Value) -> Completion<()> {
    Method::member(engine, js::site!("on"))?.call(&[event.into(), listener], "engine.on")?;
    Ok(())
}

fn close(engine: &Value) -> Completion<()> {
    Method::member(engine, js::site!("close"))?.call(&[], "engine.close")?;
    Ok(())
}

/// Nothing hears of the end any more.
fn forget_end(engine: &Value) -> Completion<()> {
    let remove = Method::member(engine, js::site!("removeAllListeners"))?;
    remove.call(&[js::string!("end")], "engine.removeAllListeners")?;
    Ok(())
}

fn call_back(callback: &Value, values: &[Value]) -> Completion {
    js::call(callback, &Value::Undefined, values)?;
    Ok(Value::Undefined)
}

fn on_data(call: &Call<'_>) -> Completion {
    let [engine, callback, output] = call.values();
    let output: &Output = js::host_data(output).expect("the listeners have it");
    let length = {
        let mut output = output.borrow_mut();
        js::with_bytes(call.borrowed(0), |bytes| output.extend_from_slice(bytes));
        output.len()
    };
    let most = js::to_number(&js::get_v_at(engine, js::site!("_maxOutputLength"))?)?;
    #[expect(clippy::cast_precision_loss, reason = "there is less memory")]
    if length as f64 > most {
        close(engine)?;
        forget_end(engine)?;
        return call_back(callback, &[too_large(most).into_value()]);
    }
    Ok(Value::Undefined)
}

fn on_error(call: &Call<'_>) -> Completion {
    let [engine, callback] = call.values();
    forget_end(engine)?;
    call_back(callback, &[call.argument(0)])
}

fn on_end(call: &Call<'_>) -> Completion {
    let [engine, callback, output] = call.values();
    let output: &Output = js::host_data(output).expect("the listeners have it");
    let mut bytes = output.take();
    bytes.shrink_to_fit();
    let all = buffer::create(bytes);
    close(engine)?;
    let wants_engine = js::to_boolean(&js::get_v_at(engine, js::site!("_info"))?);
    let result = if wants_engine {
        with_engine(all, engine)
    } else {
        all
    };
    call_back(callback, &[Value::Null, result])
}

fn with_engine(buffer: Value, engine: &Value) -> Value {
    object([("buffer", buffer), ("engine", engine.clone())]).into()
}

/// Bytes of any kind as a Buffer that shares them, or what else it is.
fn to_chunk(data: &Value) -> Completion {
    if buffer::is_buffer(data)? || js::with_bytes(data, |_| ()).is_none() {
        return Ok(data.clone());
    }
    let is_buffer = is_instance(data, "ArrayBuffer")? || is_instance(data, "SharedArrayBuffer")?;
    let arguments = if is_buffer {
        vec![data.clone()]
    } else if is_instance(data, "Uint8Array")? {
        return Ok(data.clone());
    } else {
        vec![
            js::get_v_at(data, js::site!("buffer"))?,
            js::get_v_at(data, js::site!("byteOffset"))?,
            js::get_v_at(data, js::site!("byteLength"))?,
        ]
    };
    let class = buffer::constructor().into();
    Method::member(&class, js::site!("from"))?.call(&arguments, "Buffer.from")
}

pub(super) fn with_callback<F: Format>(call: &Call<'_>) -> Completion {
    let (mut options, mut callback) = (call.argument(1), call.argument(2));
    if is_function(&options) {
        callback = options;
        options = Object::new().into();
    }
    let engine = create_stream::<F>(&options)?;
    check_function(&callback, "callback")?;
    let output: Box<Output> = Box::default();
    let output = js::host_object(&Value::Null, output).into();
    listen(
        &engine,
        "data",
        closure("", [&engine, &callback, &output], on_data),
    )?;
    listen(
        &engine,
        "error",
        closure("", [&engine, &callback], on_error),
    )?;
    listen(
        &engine,
        "end",
        closure("", [&engine, &callback, &output], on_end),
    )?;
    let chunk = to_chunk(call.borrowed(0))?;
    Method::member(&engine, js::site!("end"))?.call(&[chunk], "engine.end")?;
    Ok(Value::Undefined)
}

pub(super) fn now<F: Format>(call: &Call<'_>) -> Completion {
    let (data, options) = (call.borrowed(0), call.borrowed(1));
    // Without someone to see the stream, there's no need for one.
    let engine = if js::to_boolean(&option(options, "info")?) {
        Some(create_stream::<F>(options)?)
    } else {
        None
    };
    let handle = match &engine {
        Some(engine) => own_handle(engine)?,
        None => F::create(options)?.handle,
    };
    let own = read_options::<F>(options)?;
    let text = match data {
        Value::String(text) => Some(buffer::create(text.to_string().into_bytes())),
        _ => None,
    };
    let data = text.as_ref().unwrap_or(data);
    if js::with_bytes(data, |_| ()).is_none() {
        let expected =
            "of type string or an instance of Buffer, TypedArray, DataView, or ArrayBuffer";
        return Err(invalid_type("buffer", expected, data));
    }
    if let Some(engine) = engine {
        let all = finish_now(&engine, data, own.finish)?;
        return Ok(with_engine(all, &engine));
    }
    let (output, _) = process_now(&handle, data, own.finish, own.chunk_size, own.most)?;
    Ok(buffer::create(output))
}

/// Adds the two functions of a format to an object.
pub(super) fn define<F: Format>(object: &Object, names: [&str; 2]) {
    let [later, now_name] = names;
    let functions = [
        (later, js::native_method(later, 3, with_callback::<F>)),
        (now_name, js::native_method(now_name, 2, now::<F>)),
    ];
    for (name, function) in functions {
        object.define_value(name, function, Attributes::ALL);
    }
}
