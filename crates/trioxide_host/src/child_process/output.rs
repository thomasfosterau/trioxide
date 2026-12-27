//! What runs programs for their output: `exec`, `execFile` and the functions that wait for the end.

use std::cell::{Cell, RefCell};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Deferred, ErrorKind, Face, FunctionKind, Header,
    Instance, Object, Throw, Value, ValueLink,
};

use super::{
    MOST_OUTPUT, check_name, check_nulls, check_signal, check_size, check_timeout, child,
    command_of, copy_of, normalize, set_timer,
};
use crate::{
    access::{call, get, is, put},
    buffer::{self, Encoding, byte_length},
    common::{closure, is_function, object, process},
    errors::{check_function, check_object, check_string},
    functions::function_of,
    hidden::state,
};

/// What is known of a program that runs for its output.
#[derive(Default)]
struct Running {
    header: Header,
    face: Face,
    child: ValueLink,
    /// `undefined` if the program gave none.
    callback: ValueLink,
    kill_signal: ValueLink,
    timer: ValueLink,
    error: ValueLink,
    /// The command, for its error.
    command: RefCell<String>,
    has_encoding: Cell<bool>,
    most: Cell<f64>,
    /// The parts of its output and of its errors, and their sizes.
    parts: [RefCell<Vec<Value>>; 2],
    sizes: [Cell<f64>; 2],
    is_killed: Cell<bool>,
    has_exited: Cell<bool>,
}

state!(
    Running,
    RUNNING,
    RUNNINGS,
    [child, callback, kill_signal, timer, error],
    |this, links| {
        for parts in &this.parts {
            if links.is_visiting() {
                parts.borrow().iter().for_each(|part| links.any(part));
            } else {
                let _old = parts.take();
            }
        }
    }
);

const STREAMS: [&str; 2] = ["stdout", "stderr"];

fn stream(child: &Value, index: usize) -> Completion {
    crate::common::get(child, STREAMS[index])
}

impl Running {
    fn destroy_streams(&self) -> Completion<()> {
        let child = self.child.get();
        for index in [0, 1] {
            let stream = stream(&child, index)?;
            if !stream.is_nullish() {
                call!(&stream, "destroy");
            }
        }
        Ok(())
    }

    /// What a stream gave: a text if it has an encoding, or a buffer.
    fn output(&self, index: usize) -> Completion {
        let parts = self.parts[index].take();
        let stream = stream(&self.child.get(), index)?;
        let is_text =
            self.has_encoding.get() || (!stream.is_nullish() && is!(&stream, "readableEncoding"));
        if is_text {
            let mut text = js::StringBuilder::default();
            for part in &parts {
                text.push(&js::to_string(part)?);
            }
            return Ok(text.finish().into());
        }
        let mut bytes = Vec::new();
        for part in &parts {
            js::with_bytes(part, |part| bytes.extend_from_slice(part));
        }
        Ok(buffer::create(bytes))
    }
}

/// Calls the callback, once the program and its streams are over.
fn finish(state: &Instance<Running>, code: Value, signal: Value) -> Completion<()> {
    if state.has_exited.replace(true) {
        return Ok(());
    }
    js::clear_host_timer(&state.timer.get());
    let callback = state.callback.get();
    if !js::to_boolean(&callback) {
        return Ok(());
    }
    let (stdout, stderr) = (state.output(0)?, state.output(1)?);
    let mut error = state.error.get();
    let nothing = Value::Undefined;
    let is_error = js::to_boolean(&error);
    if !is_error && js::is_strictly_equal(&code, 0.0) && matches!(signal, Value::Null) {
        js::call(&callback, &nothing, &[Value::Null, stdout, stderr])?;
        return Ok(());
    }
    let command = state.command.borrow().clone();
    if !is_error {
        let message = format!("Command failed: {command}\n{}", js::to_string(&stderr)?);
        let made = js::error_object(ErrorKind::Error, &message);
        let is_killed = state.is_killed.get() || is!(&state.child.get(), "killed");
        for (name, value) in [
            ("code", code),
            ("killed", is_killed.into()),
            ("signal", signal),
        ] {
            made.define_value(name, value, Attributes::ALL);
        }
        error = made.into();
    }
    put!(&error, "cmd", command);
    js::call(&callback, &nothing, &[error, stdout, stderr])?;
    Ok(())
}

fn kill(state: &Instance<Running>) -> Completion<()> {
    state.destroy_streams()?;
    state.is_killed.set(true);
    let kill = || {
        call!(&state.child.get(), "kill", state.kill_signal.get());
        Ok::<_, Throw>(())
    };
    if let Err(error) = kill() {
        state.link_value(|it| &it.error, error.into_value());
        finish(state, Value::Undefined, Value::Undefined)?;
    }
    Ok(())
}

/// Takes a part of what a program wrote.
fn on_data(state: &Instance<Running>, index: usize, chunk: &Value) -> Completion<()> {
    let stream = stream(&state.child.get(), index)?;
    let size = match (chunk, get!(&stream, "readableEncoding")) {
        (Value::String(text), Value::String(encoding)) => {
            let encoding = Encoding::named(&encoding).unwrap_or(Encoding::Utf8);
            byte_length(text, encoding)
        }
        (Value::String(text), _) => text.len(),
        (chunk, _) => js::with_bytes(chunk, <[u8]>::len).unwrap_or(0),
    };
    #[expect(clippy::cast_precision_loss, reason = "no part is as long")]
    let size = size as f64;
    let before = state.sizes[index].get();
    state.sizes[index].set(before + size);
    let most = state.most.get();
    if before + size <= most {
        state.parts[index].borrow_mut().push(chunk.clone());
        return Ok(());
    }
    let part = call!(chunk, "slice", 0, most - before);
    state.parts[index].borrow_mut().push(part);
    let error = js::coded_error(
        ErrorKind::Range,
        "ERR_CHILD_PROCESS_STDIO_MAXBUFFER",
        &format!("{} maxBuffer length exceeded", STREAMS[index]),
    );
    state.link_value(|it| &it.error, error.into_value());
    kill(state)
}

/// A listener that has the state.
macro_rules! listener {
    ($state:expr, |$own:ident, $call:ident| $act:expr) => {
        function_of(&js::key!(""), 0, $state, |$call| {
            let [state] = $call.instances();
            let $own: &Instance<Running> = state.instance();
            $act?;
            Ok(Value::Undefined)
        })
    };
}

/// The arguments of `execFile`: the file, its arguments, options and a callback.
struct Given {
    file: Value,
    arguments: Vec<Value>,
    options: Value,
    callback: Value,
}

fn read_file_arguments(call: &Call<'_>) -> Completion<Given> {
    let (mut options, mut callback) = (call.argument(2), call.argument(3));
    let mut arguments = Vec::new();
    match call.borrowed(1) {
        list if js::is_array(list)? => arguments = js::create_list_from_array_like(list)?,
        function if is_function(function) => {
            callback = function.clone();
            options = Value::Undefined;
        }
        own @ Value::Object(_) => {
            callback = options;
            options = own.clone();
        }
        _ => {}
    }
    if is_function(&options) {
        callback = std::mem::take(&mut options);
    } else if !options.is_nullish() {
        check_object(&options, "options")?;
    }
    if options.is_nullish() {
        options = Object::new().into();
    }
    if !callback.is_nullish() {
        check_function(&callback, "callback")?;
    }
    check_name(&get!(&options, "argv0"))?;
    Ok(Given {
        file: call.argument(0),
        arguments,
        options,
        callback,
    })
}

/// The command, options and callback of `exec`.
fn read_command(call: &Call<'_>) -> Completion<Given> {
    let command = call.argument(0);
    check_string(&command, "command")?;
    check_nulls(&command, "command")?;
    let (mut options, mut callback) = (call.argument(1), call.argument(2));
    if is_function(&options) {
        callback = std::mem::take(&mut options);
    }
    let options = copy_of(&options)?;
    let shell = get!(&options, "shell");
    if !matches!(shell, Value::String(_)) {
        put!(&options, "shell", true);
    }
    Ok(Given {
        file: command,
        arguments: Vec::new(),
        options,
        callback,
    })
}

fn run(given: Given) -> Completion {
    let Given {
        file,
        arguments,
        options: own,
        callback,
    } = given;
    if !callback.is_nullish() {
        check_function(&callback, "callback")?;
    }
    let options = object([
        ("encoding", "utf8".into()),
        ("timeout", 0.into()),
        ("maxBuffer", MOST_OUTPUT.into()),
        ("killSignal", "SIGTERM".into()),
        ("cwd", Value::Null),
        ("env", Value::Null),
        ("shell", false.into()),
    ]);
    js::copy_data_properties(&options, &own, &[])?;
    let options = Value::from(options);
    let timeout = check_timeout(&get!(&options, "timeout"))?;
    let most = get!(&options, "maxBuffer");
    check_size(&most)?;
    let kill_signal = check_signal(&get!(&options, "killSignal"))?;
    let own = object([
        ("cwd", get!(&options, "cwd")),
        ("env", get!(&options, "env")),
        ("gid", get!(&options, "gid")),
        ("shell", get!(&options, "shell")),
        ("signal", get!(&options, "signal")),
        ("uid", get!(&options, "uid")),
        ("windowsHide", is!(&options, "windowsHide").into()),
        (
            "windowsVerbatimArguments",
            is!(&options, "windowsVerbatimArguments").into(),
        ),
    ]);
    let command = command_of(&file, &arguments)?;
    let list = js::create_array_from_list(arguments).into();
    let child = super::start(&normalize(&file, &list, &own.into(), false)?)?;

    let encoding = get!(&options, "encoding");
    let has_encoding = matches!(&encoding, Value::String(name) if Encoding::named(name).is_some());
    let state = Running::default();
    state.command.replace(command);
    state.has_encoding.set(has_encoding);
    state.most.set(if most.is_nullish() {
        // As comparing with `null` and `undefined` does.
        if matches!(most, Value::Null) {
            0.0
        } else {
            f64::NAN
        }
    } else {
        js::to_number(&most)?
    });
    let state = state.put_into(&child);
    state.link_value(|it| &it.child, child.clone());
    state.link_value(|it| &it.callback, callback);
    state.link_value(|it| &it.kill_signal, kill_signal);
    if timeout > 0.0 {
        let on_time = listener!(&state, |state, _call| kill(state));
        state.link_value(|it| &it.timer, set_timer(on_time, timeout)?);
    }
    let on_part = [
        listener!(&state, |state, call| on_data(state, 0, call.borrowed(0))),
        listener!(&state, |state, call| on_data(state, 1, call.borrowed(0))),
    ];
    for (index, on_part) in on_part.into_iter().enumerate() {
        let stream = stream(&child, index)?;
        if !js::to_boolean(&stream) {
            continue;
        }
        if has_encoding {
            call!(&stream, "setEncoding", encoding.clone());
        }
        call!(&stream, "on", "data", on_part);
    }
    let on_close = listener!(&state, |state, call| {
        finish(state, call.argument(0), call.argument(1))
    });
    call!(&child, "addListener", "close", on_close);
    let on_error = listener!(&state, |state, call| {
        state.link_value(|it| &it.error, call.argument(0));
        state
            .destroy_streams()
            .and_then(|()| finish(state, Value::Undefined, Value::Undefined))
    });
    call!(&child, "addListener", "error", on_error);
    Ok(child)
}

/// `execFile(file, args, options, callback)`.
fn exec_file(call: &Call<'_>) -> Completion {
    run(read_file_arguments(call)?)
}

/// `exec(command, options, callback)`.
fn exec(call: &Call<'_>) -> Completion {
    run(read_command(call)?)
}

/// What `promisify` makes of one of these.
fn promised(own: &Value, call: &Call<'_>) -> Completion {
    let deferred = Deferred::new();
    let promise = deferred.promise();
    let callback = closure("", [&promise], |call| {
        let [promise] = call.values();
        let deferred = Deferred::of(promise);
        let (error, stdout, stderr) = (call.borrowed(0), call.argument(1), call.argument(2));
        if matches!(error, Value::Null) {
            let output = object([("stdout", stdout), ("stderr", stderr)]);
            deferred.resolve(output.into());
        } else {
            put!(error, "stdout", stdout);
            put!(error, "stderr", stderr);
            deferred.reject(error.clone());
        }
        Ok(Value::Undefined)
    });
    let mut arguments = call.arguments.to_vec();
    arguments.push(callback);
    let child = js::call(own, &Value::Undefined, &arguments)?;
    put!(&promise, "child", child);
    Ok(promise)
}

/// Adds `exec`, `execFile` and those that wait.
pub(super) fn define(exports: &Object) {
    let functions: [(&str, u32, js::Code); 2] = [("exec", 3, exec), ("execFile", 4, exec_file)];
    for (name, length, code) in functions {
        let own = js::native_method(name, length, code);
        let captured = js::captured([], [&own], []);
        let kind = FunctionKind::Method;
        let promised = js::function_create(kind, &name.into(), 0, captured, |call| {
            let [own] = call.values();
            promised(own, call)
        });
        if let Value::Object(own) = &own {
            let custom = js::shared_symbol("nodejs.util.promisify.custom");
            own.define_value(custom, promised, Attributes::NONE);
        }
        exports.define_value(name, own, Attributes::ALL);
    }
    exports.define_functions(&[
        ("execFileSync", 3, exec_file_sync),
        ("execSync", 2, exec_sync),
    ]);
}

/// `spawnSync(file, args, options)`.
pub(super) fn spawn_sync(call: &Call<'_>) -> Completion {
    run_sync(call.borrowed(0), call.borrowed(1), call.borrowed(2))
}

fn run_sync(file: &Value, arguments: &Value, given: &Value) -> Completion {
    let options = object([("maxBuffer", MOST_OUTPUT.into())]);
    let normal = normalize(file, arguments, given, false)?;
    js::copy_data_properties(&options, &normal, &[])?;
    let options = Value::from(options);
    check_timeout(&get!(&options, "timeout"))?;
    check_size(&get!(&options, "maxBuffer"))?;
    let signal = check_signal(&get!(&options, "killSignal"))?;
    put!(&options, "killSignal", signal);
    child::run(&options)
}

/// The output of a command, or its error.
fn output_of(result: &Value, command: &str, is_shown: bool) -> Completion {
    let stderr = get!(result, "stderr");
    if is_shown && js::to_boolean(&stderr) {
        call!(&get!(&process()?, "stderr"), "write", stderr.clone());
    }
    let mut error = get!(result, "error");
    if !js::to_boolean(&error) {
        if js::is_strictly_equal(&get!(result, "status"), 0.0) {
            return Ok(get!(result, "stdout"));
        }
        let mut message = format!("Command failed: {command}");
        if js::to_boolean(&stderr) && js::to_number(&get!(&stderr, "length"))? > 0.0 {
            message = format!("{message}\n{}", js::to_string(&stderr)?);
        }
        error = js::error_object(ErrorKind::Error, &message).into();
    }
    if let Value::Object(error) = &error {
        js::copy_data_properties(error, result, &[])?;
    }
    Err(Throw::new(error))
}

/// `execFileSync(file, args, options)`.
fn exec_file_sync(call: &Call<'_>) -> Completion {
    let given = read_file_arguments(call)?;
    let list = js::create_array_from_list(given.arguments.iter().cloned()).into();
    let result = run_sync(&given.file, &list, &given.options)?;
    let name = match get!(&given.options, "argv0") {
        name if js::to_boolean(&name) => name,
        _ => given.file.clone(),
    };
    let is_shown = !is!(&given.options, "stdio");
    output_of(&result, &command_of(&name, &given.arguments)?, is_shown)
}

/// `execSync(command, options)`.
fn exec_sync(call: &Call<'_>) -> Completion {
    let given = read_command(call)?;
    let result = run_sync(&given.file, &given.options, &Value::Undefined)?;
    let is_shown = !is!(&given.options, "stdio");
    output_of(&result, &command_of(&given.file, &[])?, is_shown)
}
