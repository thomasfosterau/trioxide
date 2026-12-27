//! `node:console`: consoles that write to streams of the program.

use std::{cell::RefCell, collections::HashMap};

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Method, Object, Value};

use crate::{
    common::{get, is_function, is_instance, object, process},
    errors::{check_integer, check_object, invalid_type, invalid_value},
    util::colors::has_colors,
};

/// What a console has beside its streams.
struct State {
    /// Whether it writes in colour, unless that depends on the stream.
    is_colored: Option<bool>,
    inspect_options: Value,
    group_indentation: usize,
    indentation: RefCell<String>,
    counts: RefCell<HashMap<js::JsString, u32>>,
    /// When its clocks started.
    starts: RefCell<HashMap<js::JsString, f64>>,
}

fn state(this: &Value) -> Completion<&State> {
    js::host_data(this).ok_or_else(|| js::type_error("Illegal invocation"))
}

thread_local! {
    /// Consoles are told by this mark, and the program's own has it too.
    static IS_CONSOLE: js::Symbol = js::Symbol::new(Some("kIsConsole".into()));
    /// Hears of errors that aren't the concern of who logs.
    static IGNORE: Value = js::native_method("ignore", 0, |_| Ok(Value::Undefined));
}

fn ignore() -> Value {
    IGNORE.with(Clone::clone)
}

/// How many listen for errors of a stream, if it can tell.
fn error_listeners(stream: &Value) -> Completion<Option<f64>> {
    let count = js::get_v_at(stream, js::site!("listenerCount"))?;
    if count.is_nullish() {
        return Ok(None);
    }
    let count = js::call(&count, stream, &[js::string!("error")])?;
    Ok(Some(js::to_number(&count)?))
}

fn hears_nothing(stream: &Value) -> Completion<bool> {
    Ok(error_listeners(stream)?.is_some_and(|count| count.total_cmp(&0.0).is_eq()))
}

fn ignore_error(stream: &Value) -> Completion<()> {
    let arguments = [js::string!("error"), ignore()];
    Method::member(stream, js::site!("once"))?.call(&arguments, "stream.once")?;
    Ok(())
}

/// The callback of a write, which hears of its error if nothing else does.
fn is_written(call: &Call<'_>) -> Completion {
    let [stream] = call.values();
    if js::to_boolean(call.borrowed(0)) {
        let state = js::get_v_at(stream, js::site!("_writableState"))?;
        let is_told = !state.is_nullish()
            && js::to_boolean(&js::get_v_at(&state, js::site!("errorEmitted"))?);
        if !is_told && hears_nothing(stream)? {
            ignore_error(stream)?;
        }
    }
    Ok(Value::Undefined)
}

fn write_quietly(stream: &Value, text: Value) -> Completion<()> {
    if hears_nothing(stream)? {
        ignore_error(stream)?;
    }
    let written = crate::common::closure("", [stream], is_written);
    Method::member(stream, js::site!("write"))?.call(&[text, written], "stream.write")?;
    Ok(())
}

fn put(this: &Value, stream: &Value, message: &str) -> Completion<()> {
    let indentation = state(this)?.indentation.borrow().clone();
    let text = if indentation.is_empty() {
        format!("{message}\n")
    } else {
        let message = message.replace('\n', &format!("\n{indentation}"));
        format!("{indentation}{message}\n")
    };
    let text = Value::from(text);
    if !js::to_boolean(&js::get_v_at(this, js::site!("_ignoreErrors"))?) {
        Method::member(stream, js::site!("write"))?.call(&[text], "stream.write")?;
        return Ok(());
    }
    let written = write_quietly(stream, text);
    let remove = js::get_v_at(stream, js::site!("removeListener"))?;
    if !remove.is_nullish() {
        js::call(&remove, stream, &[js::string!("error"), ignore()])?;
    }
    match written {
        // The program calls too deeply, which it has to know.
        Err(error) if is_instance(error.value(), "RangeError")? => Err(error),
        _ => Ok(()),
    }
}

fn stdout(this: &Value) -> Completion {
    js::get_v_at(this, js::site!("_stdout"))
}

fn stderr(this: &Value) -> Completion {
    js::get_v_at(this, js::site!("_stderr"))
}

/// How values are shown on a stream.
fn options_for(this: &Value, stream: &Value) -> Completion<Object> {
    let own = state(this)?;
    let is_colored = match own.is_colored {
        Some(is_colored) => is_colored,
        None => has_colors(stream)?,
    };
    let options = object([("colors", is_colored.into())]);
    js::copy_data_properties(&options, &own.inspect_options, &[])?;
    Ok(options)
}

fn shown(this: &Value, stream: &Value, values: &[Value]) -> Completion<String> {
    if let [Value::String(text)] = values {
        return Ok(text.to_string());
    }
    let options = options_for(this, stream)?.into();
    js::format_with_options(&options, values)
}

fn warn(message: String) -> Completion<()> {
    let process = process()?;
    let emit = Method::member(&process, js::site!("emitWarning"))?;
    emit.call(&[message.into()], "process.emitWarning")?;
    Ok(())
}

fn call_log(this: &Value, values: &[Value]) -> Completion<()> {
    Method::member(this, js::site!("log"))?.call(values, "this.log")?;
    Ok(())
}

fn log(call: &Call<'_>) -> Completion {
    let stream = stdout(call.this)?;
    let text = shown(call.this, &stream, call.arguments)?;
    put(call.this, &stream, &text)?;
    Ok(Value::Undefined)
}

fn write_error(call: &Call<'_>) -> Completion {
    let stream = stderr(call.this)?;
    let text = shown(call.this, &stream, call.arguments)?;
    put(call.this, &stream, &text)?;
    Ok(Value::Undefined)
}

fn dir(call: &Call<'_>) -> Completion {
    let stream = stdout(call.this)?;
    let options = object([("customInspect", false.into())]);
    js::copy_data_properties(&options, &options_for(call.this, &stream)?.into(), &[])?;
    js::copy_data_properties(&options, call.borrowed(1), &[])?;
    let text = js::inspect_with_options(call.borrowed(0), &options.into())?;
    put(call.this, &stream, &text)?;
    Ok(Value::Undefined)
}

/// The label of a counter or clock.
fn label(call: &Call<'_>) -> Completion<js::JsString> {
    match call.borrowed(0) {
        Value::Undefined => Ok("default".into()),
        label => js::to_string(label),
    }
}

fn time(call: &Call<'_>) -> Completion {
    let label = label(call)?;
    let starts = &state(call.this)?.starts;
    if starts.borrow().contains_key(&label) {
        warn(format!("Label '{label}' already exists for console.time()"))?;
    } else {
        starts.borrow_mut().insert(label, js::now());
    }
    Ok(Value::Undefined)
}

fn tell_time(call: &Call<'_>, name: &str, data: &[Value]) -> Completion<js::JsString> {
    let label = label(call)?;
    let start = state(call.this)?.starts.borrow().get(&label).copied();
    let Some(start) = start else {
        warn(format!("No such label '{label}' for console.{name}()"))?;
        return Ok(label);
    };
    let duration = js::format_duration(js::now() - start);
    let mut values = vec![js::string!("%s: %s"), label.clone().into(), duration.into()];
    values.extend_from_slice(data);
    call_log(call.this, &values)?;
    Ok(label)
}

fn time_end(call: &Call<'_>) -> Completion {
    let label = tell_time(call, "timeEnd", &[])?;
    state(call.this)?.starts.borrow_mut().remove(&label);
    Ok(Value::Undefined)
}

fn time_log(call: &Call<'_>) -> Completion {
    let data = call.arguments.get(1..).unwrap_or_default();
    tell_time(call, "timeLog", data)?;
    Ok(Value::Undefined)
}

fn trace(call: &Call<'_>) -> Completion {
    let message = shown(call.this, &stderr(call.this)?, call.arguments)?;
    let error = js::error_object(ErrorKind::Error, &message);
    let stack = js::to_string(&js::get_v_at(&error.into(), js::site!("stack"))?)?.to_string();
    let stack = match stack.strip_prefix("Error") {
        Some(rest) => format!("Trace{rest}"),
        None => stack,
    };
    Method::member(call.this, js::site!("error"))?.call(&[stack.into()], "this.error")?;
    Ok(Value::Undefined)
}

fn assert(call: &Call<'_>) -> Completion {
    if js::to_boolean(call.borrowed(0)) {
        return Ok(Value::Undefined);
    }
    let mut values = call.arguments.get(1..).unwrap_or_default().to_vec();
    match values.first_mut() {
        Some(Value::String(text)) => {
            let text = format!("Assertion failed: {text}");
            values[0] = text.into();
        }
        _ => values.insert(0, js::string!("Assertion failed")),
    }
    Method::member(call.this, js::site!("warn"))?.call(&values, "this.warn")?;
    Ok(Value::Undefined)
}

fn clear(call: &Call<'_>) -> Completion {
    let stream = stdout(call.this)?;
    if !js::to_boolean(&js::get_v_at(&stream, js::site!("isTTY"))?) {
        return Ok(Value::Undefined);
    }
    let environment = js::get_v_at(&process()?, js::site!("env"))?;
    let terminal = js::get_v_at(&environment, js::site!("TERM"))?;
    if matches!(&terminal, Value::String(name) if *name == *"dumb") {
        return Ok(Value::Undefined);
    }
    // To the start, and then all that is below.
    for sequence in ["\x1b[1;1H", "\x1b[0J"] {
        crate::common::write_to(&stream, sequence)?;
    }
    Ok(Value::Undefined)
}

fn count(call: &Call<'_>) -> Completion {
    let label = label(call)?;
    let count = {
        let mut counts = state(call.this)?.counts.borrow_mut();
        let count = counts.entry(label.clone()).or_default();
        *count += 1;
        *count
    };
    call_log(call.this, &[format!("{label}: {count}").into()])?;
    Ok(Value::Undefined)
}

fn count_reset(call: &Call<'_>) -> Completion {
    let label = label(call)?;
    let last = state(call.this)?.counts.borrow_mut().remove(&label);
    if last.is_none() {
        warn(format!("Count for '{label}' does not exist"))?;
    }
    Ok(Value::Undefined)
}

fn group(call: &Call<'_>) -> Completion {
    if !call.arguments.is_empty() {
        call_log(call.this, call.arguments)?;
    }
    let own = state(call.this)?;
    let more = " ".repeat(own.group_indentation);
    own.indentation.borrow_mut().push_str(&more);
    Ok(Value::Undefined)
}

fn group_end(call: &Call<'_>) -> Completion {
    let own = state(call.this)?;
    let mut indentation = own.indentation.borrow_mut();
    let rest = indentation.len().saturating_sub(own.group_indentation);
    indentation.truncate(rest);
    Ok(Value::Undefined)
}

fn table(call: &Call<'_>) -> Completion {
    let (data, columns) = (call.borrowed(0), call.borrowed(1));
    if !columns.is_undefined() && !js::is_array(columns)? {
        return Err(invalid_type("properties", "an instance of Array", columns));
    }
    if !crate::common::is_object(data) {
        call_log(call.this, std::slice::from_ref(data))?;
        return Ok(Value::Undefined);
    }
    let options = options_for(call.this, &stdout(call.this)?)?.into();
    let table = js::format_table(data, columns, &options)?;
    call_log(call.this, &[table.into()])?;
    Ok(Value::Undefined)
}

fn check_stream(stream: &Value, name: &str) -> Completion<()> {
    if !stream.is_nullish() && is_function(&js::get_v_at(stream, js::site!("write"))?) {
        return Ok(());
    }
    let message = format!("Console expects a writable stream instance for {name}");
    let kind = ErrorKind::Type;
    Err(js::coded_error(
        kind,
        "ERR_CONSOLE_WRITABLE_STREAM",
        &message,
    ))
}

/// What a console is made of: its options, or its streams and whether to ignore their errors.
fn given(call: &Call<'_>) -> Completion<Value> {
    let first = call.borrowed(0);
    if js::to_boolean(first) && !is_function(&js::get_v_at(first, js::site!("write"))?) {
        return Ok(first.clone());
    }
    Ok(object([
        ("stdout", first.clone()),
        ("stderr", call.argument(1)),
        ("ignoreErrors", call.argument(2)),
    ])
    .into())
}

fn construct(call: &Call<'_>) -> Completion {
    let options = given(call)?;
    let or = |name: &str, default: Value| -> Completion {
        let value = get(&options, name)?;
        Ok(if value.is_undefined() { default } else { value })
    };
    let stdout = get(&options, "stdout")?;
    let stderr = or("stderr", stdout.clone())?;
    let ignores_errors = js::to_boolean(&or("ignoreErrors", true.into())?);
    let color_mode = get(&options, "colorMode")?;
    let inspect_options = get(&options, "inspectOptions")?;
    let group_indentation = or("groupIndentation", 2.0.into())?;
    check_stream(&stdout, "stdout")?;
    check_stream(&stderr, "stderr")?;
    let is_colored = match &color_mode {
        Value::Undefined => None,
        Value::String(mode) if *mode == *"auto" => None,
        Value::Boolean(is_colored) => Some(is_colored.get()),
        mode => {
            let reason = "must be one of: 'auto', true, false";
            return Err(invalid_value("colorMode", mode, reason));
        }
    };
    check_integer(&group_indentation, "groupIndentation", 0.0, 1000.0)?;
    if !inspect_options.is_undefined() {
        check_object(&inspect_options, "options.inspectOptions")?;
        if !get(&inspect_options, "colors")?.is_undefined() && !color_mode.is_undefined() {
            return Err(js::coded_error(
                ErrorKind::Type,
                "ERR_INCOMPATIBLE_OPTION_PAIR",
                "Option \"options.inspectOptions.color\" cannot be used in combination with option \
                 \"colorMode\"",
            ));
        }
    }
    let default = with_class(|(_, prototype)| prototype.clone());
    let prototype = js::prototype_for(call, &default)?;
    let made = js::host_object(
        &prototype.into(),
        Box::new(State {
            is_colored,
            inspect_options,
            group_indentation: js::to_uint32(&group_indentation)? as usize,
            indentation: RefCell::default(),
            counts: RefCell::default(),
            starts: RefCell::default(),
        }),
    );
    let this = Value::from(&made);
    // Each has methods of its own, which work without it.
    for key in js::create_list_from_array_like(&js::object_keys(&default.into())?)? {
        let key = js::to_property_key(&key)?;
        let own = js::get_v(&this, &key)?;
        let bind = Method::member(&own, js::site!("bind"))?;
        let bound = bind.call(std::slice::from_ref(&this), "bind")?;
        if let Value::Object(bound) = &bound {
            bound.define_value("name", key.to_value(), Attributes::CONFIGURABLE);
        }
        js::put_value(&this, &key, bound)?;
    }
    made.define_value("_stdout", stdout, Attributes::HIDDEN);
    made.define_value("_stderr", stderr, Attributes::HIDDEN);
    made.define_value("_ignoreErrors", ignores_errors, Attributes::HIDDEN);
    mark(&made);
    made.define_value(
        js::Symbol::to_string_tag(),
        "console",
        Attributes::CONFIGURABLE,
    );
    Ok(made.into())
}

fn mark(console: &Object) {
    let mark = IS_CONSOLE.with(Clone::clone);
    console.define_value(mark, true, Attributes::HIDDEN);
}

fn with_class<T>(read: impl FnOnce(&(Object, Object)) -> T) -> T {
    thread_local!(static CLASS: (Object, Object) = make_class().expect("it extends nothing"));
    CLASS.with(read)
}

fn make_class() -> Completion<(Object, Object)> {
    let made = js::native_class("Console", 1, None, construct)?;
    let (class, prototype) = &made;
    prototype.define_functions(&[
        ("log", 0, log),
        ("warn", 0, write_error),
        ("dir", 2, dir),
        ("time", 0, time),
        ("timeEnd", 0, time_end),
        ("timeLog", 0, time_log),
        ("trace", 0, trace),
        ("assert", 1, assert),
        ("clear", 0, clear),
        ("count", 0, count),
        ("countReset", 0, count_reset),
        ("group", 0, group),
        ("groupEnd", 0, group_end),
        ("table", 2, table),
    ]);
    let own = Value::from(prototype);
    for (name, same) in [
        ("debug", "log"),
        ("info", "log"),
        ("dirxml", "log"),
        ("error", "warn"),
        ("groupCollapsed", "group"),
    ] {
        prototype.define_value(name, get(&own, same)?, Attributes::ALL);
    }
    class.define_symbol_method(js::Symbol::has_instance(), 1, |call| {
        let mark = IS_CONSOLE.with(Clone::clone);
        let is_marked = js::get_v(call.borrowed(0), &mark.into())?;
        Ok(js::to_boolean(&is_marked).into())
    });
    Ok(made)
}

/// `node:console`, which is the global `console`.
pub fn exports(_: &Call<'_>) -> Completion {
    let console = js::host_global_at(js::site!("console"))?;
    if let Value::Object(own) = &console {
        crate::exports!({
            mark(own);
            let class = with_class(|(class, _)| class.clone());
            own.define_value("Console", class, Attributes::ALL);
            own.clone()
        });
    }
    Ok(console)
}
