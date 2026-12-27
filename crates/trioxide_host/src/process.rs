//! `node:process`: what programs can ask of their process besides what the runtime's own object
//! has from the start.

#[cfg(feature = "env_file")]
pub mod env_file;
mod events;
#[cfg(feature = "finalization")]
pub mod finalization;
#[cfg(feature = "process_input")]
pub mod input;
#[cfg(not(feature = "process_system"))]
mod no_system;
#[cfg(feature = "process_output")]
pub mod output;
#[cfg(feature = "process_system")]
pub mod system;

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Value};

#[cfg(not(feature = "process_system"))]
use self::no_system as system;
use crate::{
    access::{call, get, put},
    common::{get, is_function, object, process},
    errors::{check_boolean, check_string, invalid_type},
    events as emitters, optional, warning,
};

/// The version of Node that the modules follow.
const NODE: &str = "22.24.0";

/// The signals that have the same number on every system that has them, and the others.
const SIGNALS: [(&str, i32); 14] = {
    let is_linux = cfg!(any(target_os = "linux", target_family = "wasm"));
    [
        ("SIGHUP", 1),
        ("SIGINT", 2),
        ("SIGQUIT", 3),
        ("SIGABRT", 6),
        ("SIGKILL", 9),
        ("SIGPIPE", 13),
        ("SIGALRM", 14),
        ("SIGTERM", 15),
        ("SIGUSR1", if is_linux { 10 } else { 30 }),
        ("SIGUSR2", if is_linux { 12 } else { 31 }),
        ("SIGCHLD", if is_linux { 17 } else { 20 }),
        ("SIGCONT", if is_linux { 18 } else { 19 }),
        ("SIGSTOP", if is_linux { 19 } else { 17 }),
        ("SIGWINCH", 28),
    ]
};

fn number_of(signal: &str) -> Option<i32> {
    let found = SIGNALS.iter().find(|(name, _)| *name == signal);
    found.map(|(_, number)| *number)
}

fn error(code: &str, message: &str) -> js::Throw {
    js::coded_error(ErrorKind::Error, code, message)
}

/// `chdir(directory)`.
fn change_directory(call: &Call<'_>) -> Completion {
    let directory = check_string(call.borrowed(0), "directory")?.to_string();
    if system::change_directory(&directory) {
        return Ok(Value::Undefined);
    }
    let from = js::to_string(&call!(&process()?, "cwd"))?;
    let message = format!("ENOENT: no such file or directory, chdir {from} -> '{directory}'");
    Err(error("ENOENT", &message))
}

/// `kill(pid, signal)`.
fn kill(call: &Call<'_>) -> Completion {
    let (pid, signal) = (call.borrowed(0), call.borrowed(1));
    // As Node has it, so that '12' is a number, too.
    let number = js::to_int32(pid)?;
    if !js::is_loosely_equal(pid, f64::from(number))? {
        return Err(invalid_type("pid", "of type number", pid));
    }
    let given = js::to_int32(signal)?;
    let own = if js::is_strictly_equal(signal, f64::from(given)) {
        Some(given)
    } else if js::to_boolean(signal) {
        number_of(&js::to_string(signal)?.to_string())
    } else {
        Some(15)
    };
    let Some(own) = own else {
        let message = format!("Unknown signal: {}", js::to_string(signal)?);
        let kind = ErrorKind::Type;
        return Err(js::coded_error(kind, "ERR_UNKNOWN_SIGNAL", &message));
    };
    let code = match system::kill(number, own) {
        0 => return Ok(true.into()),
        failed @ 1 => ("EPERM", failed),
        failed @ 3 => ("ESRCH", failed),
        failed => ("EINVAL", failed),
    };
    let error = js::error_object(ErrorKind::Error, &format!("kill {}", code.0));
    error.define_value("errno", -code.1, Attributes::ALL);
    error.define_value("code", code.0, Attributes::ALL);
    error.define_value("syscall", "kill", Attributes::ALL);
    Err(js::Throw::new(error.into()))
}

/// Calls a method of what has one, by its own name or that of the symbol that Node has for it.
fn call_if_there(it: &Value, name: &str) -> Completion {
    if it.is_nullish() {
        return Ok(Value::Undefined);
    }
    let symbol = js::shared_symbol(&format!("nodejs.{name}"));
    let mut own = js::get_v(it, &symbol.into())?;
    if !js::to_boolean(&own) {
        own = get(it, name)?;
    }
    if is_function(&own) {
        js::call(&own, it, &[])?;
    }
    Ok(Value::Undefined)
}

/// `assert(condition, message)`.
fn assert(call: &Call<'_>) -> Completion {
    if js::to_boolean(call.borrowed(0)) {
        return Ok(Value::Undefined);
    }
    let message = match call.argument(1) {
        message if js::to_boolean(&message) => js::to_string(&message)?.to_string(),
        _ => "assertion error".to_owned(),
    };
    Err(error("ERR_ASSERTION", &message))
}

/// `getBuiltinModule(id)`.
fn built_in_module(call: &Call<'_>) -> Completion {
    let id = check_string(call.borrowed(0), "id")?.to_string();
    let id = id.strip_prefix("node:").unwrap_or(&id);
    Ok(call!(&optional::built_in_modules()?, "get", id))
}

/// `emitWarning` of the module, which others may replace.
fn emit_warning() -> Completion {
    Ok(get!(&warning::exports_object().into(), "emitWarning"))
}

fn frozen<const N: usize>(properties: [(&str, Value); N]) -> Completion<Object> {
    let own = Object::new();
    for (name, value) in properties {
        own.define_value(name, value, Attributes::ENUMERABLE);
    }
    own.prevent_extensions()?;
    Ok(own)
}

fn features() -> Object {
    let own = Object::new();
    for (name, is_there) in [
        ("inspector", false),
        ("debug", false),
        ("uv", false),
        ("ipv6", true),
        ("tls_alpn", true),
        ("tls_sni", true),
        ("tls_ocsp", true),
        ("tls", true),
        ("openssl_is_boringssl", false),
        ("cached_builtins", true),
        ("require_module", true),
        ("typescript", false),
    ] {
        own.define_value(name, is_there, Attributes::ALL);
    }
    own
}

/// What `Object.assign` would put there: the properties that the module adds.
fn add_members(own: &Value) -> Completion<()> {
    let first = js::get_element_at(&get!(own, "argv"), 0)?;
    put!(own, "arch", system::architecture());
    put!(own, "argv0", first.clone());
    put!(own, "debugPort", 9229);
    put!(own, "domain", Value::Null);
    let config = [
        ("target_defaults", frozen([])?.into()),
        ("variables", frozen([])?.into()),
    ];
    put!(own, "config", frozen(config)?);
    put!(own, "execArgv", js::create_array_from_list([]));
    put!(own, "execPath", system::executable());
    put!(own, "features", features());
    put!(own, "ppid", system::parent());
    put!(own, "release", object([("name", "node".into())]));
    put!(own, "title", first);
    put!(own, "version", format!("v{NODE}"));
    let functions: [(&str, u32, js::Code); 3] = [
        ("chdir", 1, change_directory),
        ("kill", 2, kill),
        ("abort", 0, |_| system::abort()),
    ];
    for (name, length, code) in functions {
        js::put_value(own, &name.into(), js::native_method(name, length, code))?;
    }
    put!(own, "emitWarning", emit_warning()?);
    let flags = js::evaluate_new(&js::host_global_at(js::site!("Set"))?, &[], "Set")?;
    if let Value::Object(flags) = &flags {
        // Which flags `NODE_OPTIONS` may have: none, as nothing reads it.
        flags.prevent_extensions()?;
    }
    put!(own, "allowedNodeEnvironmentFlags", flags);
    let functions: [(&str, u32, js::Code); 8] = [
        ("assert", 2, assert),
        ("getBuiltinModule", 1, built_in_module),
        (
            "hasUncaughtExceptionCaptureCallback",
            0,
            events::has_capture,
        ),
        (
            "setUncaughtExceptionCaptureCallback",
            1,
            events::set_capture,
        ),
        ("openStdin", 0, |_| {
            let input = get!(&process()?, "stdin");
            call!(&input, "resume");
            Ok(input)
        }),
        ("ref", 1, |call| call_if_there(call.borrowed(0), "ref")),
        ("unref", 1, |call| call_if_there(call.borrowed(0), "unref")),
        ("setSourceMapsEnabled", 1, |call| {
            check_boolean(call.borrowed(0), "enabled")?;
            Ok(Value::Undefined)
        }),
    ];
    for (name, length, code) in functions {
        js::put_value(own, &name.into(), js::native_method(name, length, code))?;
    }
    put!(own, "sourceMapsEnabled", false);
    Ok(())
}

/// The streams, which are made when the program first asks for them. What isn't there as a stream
/// can only be written to.
const STREAMS: [(&str, &str, js::Code, js::Code); 3] = [
    (
        "stdin",
        "process/input",
        |_| stream(0),
        |call| replace_stream(0, call),
    ),
    (
        "stdout",
        "process/output",
        |_| stream(1),
        |call| replace_stream(1, call),
    ),
    (
        "stderr",
        "process/output",
        |_| stream(2),
        |call| replace_stream(2, call),
    ),
];

fn stream(index: usize) -> Completion {
    let (name, part, ..) = STREAMS[index];
    js::call(
        &optional::part(&part.into()),
        &Value::Undefined,
        &[name.into()],
    )
}

fn replace_stream(index: usize, call: &Call<'_>) -> Completion {
    if let Value::Object(own) = &process()? {
        own.define_value(STREAMS[index].0, call.argument(0), Attributes::ALL);
    }
    Ok(Value::Undefined)
}

fn start() -> Completion<Object> {
    let own = process()?;
    let Value::Object(object) = &own else {
        return Err(js::type_error("There is no process"));
    };
    let class = emitters::class()?;
    let emitter = get!(&(&class).into(), "prototype");
    let (_, prototype) = js::native_class("process", 0, None, |_| Ok(Value::Undefined))?;
    prototype.set_prototype_of(emitter.as_object().cloned())?;
    object.set_prototype_of(Some(prototype))?;
    emitters::start(&own, &Value::Undefined)?;
    add_members(&own)?;
    let versions = frozen([("node", NODE.into())])?;
    object.define_value("versions", versions, Attributes::ENUMERABLE);
    for (name, part, get, set) in STREAMS {
        if !optional::part(&part.into()).is_undefined() {
            object.define_accessor(name, get, Some(set), Attributes::ALL);
        }
    }
    events::define_exit_code(object, get!(&own, "exitCode"));
    let channel = optional::part(&js::text!("process/channel"));
    if !channel.is_undefined() {
        js::call(&channel, &Value::Undefined, &[])?;
    }
    for part in [
        "process/usage",
        "process/credentials",
        "process/environment",
        "process/finalization",
    ] {
        let part = optional::part(&part.into());
        if !part.is_undefined() {
            js::call(&part, &Value::Undefined, std::slice::from_ref(&own))?;
        }
    }
    events::listen(&own)?;
    Ok(object.clone())
}

/// `node:process`.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(crate::exports!(start()?).into())
}
