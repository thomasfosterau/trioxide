//! `node:child_process`.

mod child;
mod output;

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Value};

#[cfg(feature = "cluster")]
pub(crate) use self::child::numbered_error;
use self::child::{list_of_streams, signal_number};
use crate::{
    access::{call, get, is, put},
    common::{closure, is_instance, process},
    errors::{
        abort_error, check_boolean, check_object, check_string, invalid_type, invalid_value,
        out_of_range,
    },
    events, file_url, path,
};

const MOST_OUTPUT: u32 = 1024 * 1024;

/// Texts for the system can't have zeros.
fn check_nulls(value: &Value, name: &str) -> Completion<()> {
    if let Value::String(text) = value
        && text.index_of(&"\0".into(), 0).is_some()
    {
        let reason = "must be a string without null bytes";
        return Err(invalid_value(name, value, reason));
    }
    Ok(())
}

/// The path that a text, some bytes or a URL stands for.
fn check_path(path: &Value, name: &str) -> Completion {
    let path = if is_instance(path, "URL")? {
        file_url::path_of(path)?
    } else {
        path.clone()
    };
    if !matches!(path, Value::String(_)) && js::viewed_part(&path).is_none() {
        let expected = "of type string or an instance of Buffer or URL";
        return Err(invalid_type(name, expected, &path));
    }
    check_nulls(&path, name)?;
    Ok(js::to_string(&path)?.into())
}

/// Returns the number, or 0 if there is none.
fn check_timeout(timeout: &Value) -> Completion<f64> {
    match timeout {
        Value::Undefined | Value::Null => Ok(0.0),
        Value::Number(number) if js::is_integer(number.get()) && number.get() >= 0.0 => {
            Ok(number.get())
        }
        other => Err(out_of_range("timeout", "an unsigned integer", other)),
    }
}

fn check_size(size: &Value) -> Completion<()> {
    match size {
        Value::Undefined | Value::Null => Ok(()),
        Value::Number(number) if number.get() >= 0.0 => Ok(()),
        other => Err(out_of_range(
            "options.maxBuffer",
            "a positive number",
            other,
        )),
    }
}

/// The number of an option's signal, or `undefined`.
fn check_signal(signal: &Value) -> Completion {
    match signal {
        Value::Undefined | Value::Null => Ok(Value::Undefined),
        Value::String(_) | Value::Number(_) => Ok(signal_number(signal)?.into()),
        other => {
            let expected = "one of type string or number";
            Err(invalid_type("options.killSignal", expected, other))
        }
    }
}

fn check_identity(value: &Value, name: &str) -> Completion<()> {
    if value.is_nullish() || js::is_strictly_equal(value, f64::from(js::to_int32(value)?)) {
        return Ok(());
    }
    Err(invalid_type(name, "int32", value))
}

fn copy_of(options: &Value) -> Completion<Value> {
    let copy = Object::new();
    js::copy_data_properties(&copy, options, &[])?;
    Ok(copy.into())
}

fn array(list: impl IntoIterator<Item = Value>) -> Value {
    js::create_array_from_list(list).into()
}

/// Where the module is among the arguments, if they make this program run one of its own.
fn module_index(
    file: &Value,
    arguments: &[Value],
    directory: &Value,
    is_fork: bool,
) -> Completion<Option<usize>> {
    if !js::is_strictly_equal(file, &get!(&process()?, "execPath")) {
        return Ok(None);
    }
    for (index, argument) in arguments.iter().enumerate() {
        if js::to_string(argument)?.to_string().starts_with('-') {
            continue;
        }
        let place = [directory.clone(), js::to_string(argument)?.into()];
        let from = usize::from(directory.is_nullish());
        let path = path::resolved(&place[from..])?.to_string();
        let is_own = is_fork || js::has_process_module(&path);
        return Ok(is_own.then_some(index));
    }
    Ok(None)
}

/// The arguments of `spawn` as the options of `ChildProcess.prototype.spawn`.
fn normalize(file: &Value, arguments: &Value, options: &Value, is_fork: bool) -> Completion<Value> {
    if check_string(file, "file")?.is_empty() {
        return Err(invalid_value("file", file, "cannot be empty"));
    }
    check_nulls(file, "file")?;
    let mut given = options;
    let mut list = Vec::new();
    if js::is_array(arguments)? {
        list = js::create_list_from_array_like(arguments)?;
    } else if arguments.as_object().is_some_and(|it| !it.is_callable()) {
        given = arguments;
    } else if !arguments.is_nullish() {
        return Err(invalid_type("args", "of type object", arguments));
    }
    for (index, argument) in list.iter().enumerate() {
        check_nulls(argument, &format!("args[{index}]"))?;
    }
    if !given.is_undefined() {
        check_object(given, "options")?;
    }
    let options = copy_of(given)?;
    let mut directory = get!(&options, "cwd");
    if !directory.is_nullish() {
        directory = check_path(&directory, "options.cwd")?;
    }
    let check_flag = |value: &Value, name| {
        if !value.is_nullish() {
            check_boolean(value, name)?;
        }
        Ok(())
    };
    let detached = get!(&options, "detached");
    check_flag(&detached, "options.detached")?;
    check_identity(&get!(&options, "uid"), "options.uid")?;
    check_identity(&get!(&options, "gid"), "options.gid")?;
    let shell = get!(&options, "shell");
    if !matches!(
        shell,
        Value::Undefined | Value::Null | Value::Boolean(_) | Value::String(_)
    ) {
        let expected = "one of type boolean or string";
        return Err(invalid_type("options.shell", expected, &shell));
    }
    let own_name = get!(&options, "argv0");
    check_name(&own_name)?;
    check_flag(&get!(&options, "windowsHide"), "options.windowsHide")?;
    check_flag(
        &get!(&options, "windowsVerbatimArguments"),
        "options.windowsVerbatimArguments",
    )?;

    let mut file = file.clone();
    let mut own_module = None;
    if js::to_boolean(&shell) {
        check_nulls(&shell, "options.shell")?;
        let command = command_of(&file, &list)?;
        file = match shell {
            Value::String(_) => shell,
            _ => "/bin/sh".into(),
        };
        list = vec!["-c".into(), command.into()];
    } else {
        own_module = module_index(&file, &list, &directory, is_fork)?;
    }
    let name = match own_name {
        Value::String(_) => own_name,
        _ => file.clone(),
    };
    list.insert(0, name);

    let mut pairs = environment(&get!(&options, "env"))?;
    if let Some(index) = own_module {
        pairs.push(format!("TRIOXIDE_MODULE={index}").into());
    }
    put!(&options, "args", array(list));
    put!(&options, "cwd", directory);
    put!(&options, "detached", js::to_boolean(&detached));
    put!(&options, "envPairs", array(pairs));
    put!(&options, "file", file);
    Ok(options)
}

fn check_name(name: &Value) -> Completion<()> {
    if name.is_nullish() {
        return Ok(());
    }
    check_string(name, "options.argv0")?;
    check_nulls(name, "options.argv0")
}

/// The variables of an environment, each as `name=value`. As in Node, this has what the prototypes
/// do.
fn environment(given: &Value) -> Completion<Vec<Value>> {
    let own;
    let given = if js::to_boolean(given) {
        given
    } else {
        own = get!(&process()?, "env");
        &own
    };
    let mut pairs = Vec::new();
    let mut names = js::enumerate_object_properties(given)?;
    while let Some(name) = names.step_value()? {
        let value = js::get_element(given, &name)?;
        if value.is_undefined() {
            continue;
        }
        let shown = js::to_string(&name)?;
        for part in [&name, &value] {
            check_nulls(part, &format!("options.env['{shown}']"))?;
        }
        pairs.push(
            shown
                .concat(&"=".into())
                .concat(&js::to_string(&value)?)
                .into(),
        );
    }
    Ok(pairs)
}

/// A command as its error shows it.
fn command_of(file: &Value, arguments: &[Value]) -> Completion<String> {
    let mut command = js::to_string(file)?.to_string();
    for argument in arguments {
        command.push(' ');
        if !argument.is_nullish() {
            command.push_str(&js::to_string(argument)?.to_string());
        }
    }
    Ok(command)
}

/// `spawn(file, args, options)`.
fn spawn(call: &Call<'_>) -> Completion {
    let [file, arguments, options] = [0, 1, 2].map(|index| call.borrowed(index));
    start(&normalize(file, arguments, options, false)?)
}

/// A referenced timer.
fn set_timer(callback: Value, delay: f64) -> Completion {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it's in range"
    )]
    let delay = if delay > f64::from(i32::MAX) {
        1
    } else {
        delay as u64
    };
    let timer = js::set_host_timer(callback, delay);
    call!(&timer, "ref");
    Ok(timer)
}

/// Sends a child the signal of its options. A failure is an `error` event.
fn stop(child: &Value, signal: &Value, reason: Option<&Value>) -> Completion<()> {
    let kill = || {
        let is_sent = js::Method::member(child, js::site!("kill"))?
            .call(std::slice::from_ref(signal), "child.kill")?;
        if let Some(reason) = reason
            && js::to_boolean(&is_sent)
        {
            call!(child, "emit", "error", abort_error(Some(reason))?);
        }
        Ok(())
    };
    if let Err(error) = kill() {
        call!(child, "emit", "error", js::Throw::into_value(error));
    }
    Ok(())
}

fn start(options: &Value) -> Completion {
    let (signal, timeout) = (get!(options, "signal"), get!(options, "timeout"));
    let timeout = check_timeout(&timeout)?;
    events::waiting::check_signal(&signal, "options.signal")?;
    let kill_signal = check_signal(&get!(options, "killSignal"))?;
    let class = (&child::class()?.constructor).into();
    let child = js::evaluate_new(&class, &[], "ChildProcess")?;
    call!(&child, "spawn", options.clone());

    if timeout > 0.0 {
        let on_time = closure("", [&child, &kill_signal], |call| {
            let [child, signal] = call.values();
            stop(child, signal, None)?;
            Ok(Value::Undefined)
        });
        let timer = set_timer(on_time, timeout)?;
        let on_exit = closure("", [&timer], |call| {
            let [timer] = call.values();
            js::clear_host_timer(timer);
            Ok(Value::Undefined)
        });
        call!(&child, "once", "exit", on_exit);
    }
    if js::to_boolean(&signal) {
        let abort = closure("", [&child, &kill_signal, &signal], |call| {
            let [child, kill_signal, signal] = call.values();
            stop(child, kill_signal, Some(&get!(signal, "reason")))?;
            Ok(Value::Undefined)
        });
        if is!(&signal, "aborted") {
            js::next_tick(move || js::call(&abort, &Value::Undefined, &[]));
        } else {
            let listening = events::on_abort(&signal, abort)?;
            let on_exit = closure("", [&listening], |call| {
                let [listening] = call.values();
                events::dispose(listening)
            });
            call!(&child, "once", "exit", on_exit);
        }
    }
    Ok(child)
}

/// `fork(modulePath, args, options)`.
fn fork(call: &Call<'_>) -> Completion {
    start_module(call.borrowed(0), call.borrowed(1), call.borrowed(2))
}

/// The same for the library.
pub(crate) fn start_module<'t>(
    path: &Value,
    arguments: &'t Value,
    mut given: &'t Value,
) -> Completion {
    let path = check_path(path, "modulePath")?;
    let mut own = Vec::new();
    if js::is_array(arguments)? {
        own = js::create_list_from_array_like(arguments)?;
    } else if arguments.as_object().is_some_and(|it| !it.is_callable()) {
        given = arguments;
    } else if !arguments.is_nullish() {
        return Err(invalid_type("args", "an instance of Array", arguments));
    }
    if !given.is_nullish() {
        check_object(given, "options")?;
    }
    let options = copy_of(given)?;
    put!(&options, "shell", false);
    let process = process()?;
    if !is!(&options, "execPath") {
        put!(&options, "execPath", get!(&process, "execPath"));
    }
    let file = get!(&options, "execPath");
    check_nulls(&file, "options.execPath")?;
    let mut list = match get!(&options, "execArgv") {
        flags if js::to_boolean(&flags) => js::create_list_from_array_like(&flags)?,
        _ => js::create_list_from_array_like(&get!(&process, "execArgv"))?,
    };
    for (index, flag) in list.iter().enumerate() {
        check_nulls(flag, &format!("options.execArgv[{index}]"))?;
    }
    list.push(path);
    list.append(&mut own);
    let stdio = get!(&options, "stdio");
    let with_channel = |name: &Value| {
        let mut streams = list_of_streams(name)?;
        streams.push("ipc".into());
        Ok::<_, js::Throw>(array(streams))
    };
    if matches!(stdio, Value::String(_)) {
        put!(&options, "stdio", with_channel(&stdio)?);
    } else if !js::is_array(&stdio)? {
        let is_silent = is!(&options, "silent");
        let name = if is_silent { "pipe" } else { "inherit" };
        put!(&options, "stdio", with_channel(&name.into())?);
    } else {
        let list = js::create_list_from_array_like(&stdio)?;
        if !list.iter().any(|it| js::is_text(it, "ipc")) {
            return Err(js::coded_error(
                ErrorKind::Error,
                "ERR_CHILD_PROCESS_IPC_REQUIRED",
                "Forked processes must have an IPC channel, missing value 'ipc' in options.stdio",
            ));
        }
    }
    start(&normalize(&file, &array(list), &options, true)?)
}

/// `_forkChild()`, which Node runs in a program with a channel.
fn fork_child(_: &Call<'_>) -> Completion {
    let message = "A compiled program sets up its own channel";
    Err(js::Throw::new(
        js::error_object(ErrorKind::Error, message).into(),
    ))
}

/// `node:child_process`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        exports.define_functions(&[("_forkChild", 2, fork_child)]);
        let class = &child::class()?.constructor;
        exports.define_value("ChildProcess", class, Attributes::ALL);
        output::define(&exports);
        exports.define_functions(&[("fork", 1, fork), ("spawn", 3, spawn)]);
        exports.define_functions(&[("spawnSync", 3, output::spawn_sync)]);
        exports
    });
    Ok(exports.into())
}
