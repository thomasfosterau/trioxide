//! `node:os`: the computer and its system.

#[cfg(unix)]
#[path = "os/unix.rs"]
mod system;
#[cfg(windows)]
#[path = "os/windows.rs"]
mod system;

use std::path::PathBuf;

use trioxide_ecma::{self as js, Attributes, Call, Code, Completion, Object, Symbol, Throw, Value};

use crate::{
    buffer::{self, Encoding, decode},
    common::{get, object, process},
    errors::{self, check_integer},
};

/// What the system's own functions fail with: a code and libuv's number for it.
type Failure = (&'static str, i32);

/// One of the names that stay as they are.
fn name(of: fn(&Names) -> &String) -> Value {
    static NAMES: std::sync::LazyLock<Names> = std::sync::LazyLock::new(system::names);
    of(&NAMES).as_str().into()
}

/// The names of the system, as `uname` has them.
struct Names {
    kind: String,
    release: String,
    version: String,
    machine: String,
    host: String,
}

/// A processor, and how many milliseconds it spent on what.
struct Processor {
    model: String,
    /// In megahertz.
    speed: f64,
    user: f64,
    nice: f64,
    system: f64,
    idle: f64,
    interrupts: f64,
}

/// An address of a network interface.
struct Interface {
    name: String,
    address: String,
    mask: String,
    family: &'static str,
    /// The address of the hardware.
    hardware: String,
    is_internal: bool,
    /// The length of the mask, if it is one.
    prefix: Option<u32>,
    scope: Option<u32>,
}

/// The user a program runs as.
struct User {
    id: f64,
    group: f64,
    name: String,
    home: PathBuf,
    shell: Option<PathBuf>,
}

/// `ERR_SYSTEM_ERROR`, for a function that failed.
#[cold]
fn failed(call: &str, (code, number): Failure) -> Throw {
    let info = object([
        ("errno", number.into()),
        ("code", code.into()),
        ("message", errors::describe(code).into()),
        ("syscall", call.into()),
    ]);
    let error = errors::described("ERR_SYSTEM_ERROR", "A system error occurred", &info.into());
    error.map_or_else(|error| error, Throw::new)
}

fn architecture() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        "loongarch64" => "loong64",
        "powerpc64" => "ppc64",
        name => name,
    }
}

fn parallelism() -> u32 {
    let threads = std::thread::available_parallelism();
    let threads = threads.map_or(1, std::num::NonZero::get);
    u32::try_from(threads).unwrap_or(u32::MAX)
}

/// The first of these variables of the environment that isn't empty.
fn variable(names: &[&str]) -> Completion<Option<String>> {
    let env = get(&process()?, "env")?;
    for name in names {
        let value = get(&env, name)?;
        if js::to_boolean(&value) {
            return Ok(Some(js::to_string(&value)?.to_string()));
        }
    }
    Ok(None)
}

fn home(_: &Call<'_>) -> Completion {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    if let Some(own) = variable(&[name])? {
        return Ok(own.into());
    }
    let user = system::user().map_err(|error| failed("uv_os_get_passwd", error))?;
    Ok(text(&user.home).into())
}

fn temporary(_: &Call<'_>) -> Completion {
    let own = if cfg!(windows) {
        if let Some(own) = variable(&["TEMP", "TMP"])? {
            own
        } else {
            let root = variable(&["SystemRoot", "windir"])?;
            format!("{}\\temp", root.as_deref().unwrap_or("undefined"))
        }
    } else {
        let own = variable(&["TMPDIR", "TMP", "TEMP"])?;
        own.unwrap_or_else(|| "/tmp".to_owned())
    };
    let is_root = own.len() == 1 || own.ends_with(":\\");
    let end = if cfg!(windows) { '\\' } else { '/' };
    Ok(match own.strip_suffix(end) {
        Some(own) if !is_root => own.into(),
        _ => own.into(),
    })
}

fn text(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

fn processors() -> Value {
    let processors = system::processors().into_iter().map(|own| {
        let times = object([
            ("user", own.user.into()),
            ("nice", own.nice.into()),
            ("sys", own.system.into()),
            ("idle", own.idle.into()),
            ("irq", own.interrupts.into()),
        ]);
        let processor = object([
            ("model", own.model.into()),
            ("speed", own.speed.into()),
            ("times", times.into()),
        ]);
        processor.into()
    });
    js::create_array_from_list(processors).into()
}

/// An object for each address of each network interface, by the names of the interfaces.
fn interfaces() -> Value {
    let mut named: Vec<(String, Vec<Value>)> = Vec::new();
    for own in system::interfaces() {
        let cidr = own.prefix.map_or(Value::Null, |length| {
            format!("{}/{length}", own.address).into()
        });
        let entry = object([
            ("address", own.address.into()),
            ("netmask", own.mask.into()),
            ("family", own.family.into()),
            ("mac", own.hardware.into()),
            ("internal", own.is_internal.into()),
            ("cidr", cidr),
        ]);
        if let Some(scope) = own.scope {
            entry.define_value("scopeid", scope, Attributes::ALL);
        }
        match named.iter_mut().find(|(name, _)| *name == own.name) {
            Some((_, entries)) => entries.push(entry.into()),
            None => named.push((own.name, vec![entry.into()])),
        }
    }
    let result = Object::new();
    for (name, entries) in named {
        let entries = js::create_array_from_list(entries);
        result.define_value(name.as_str(), entries, Attributes::ALL);
    }
    result.into()
}

/// An argument that has to be an integer of 32 bits.
fn check_int32(value: &Value, name: &str) -> Completion<i32> {
    check_integer(value, name, f64::from(i32::MIN), f64::from(i32::MAX))?;
    js::to_int32(value)
}

fn priority(call: &Call<'_>) -> Completion {
    let process = match call.borrowed(0) {
        Value::Undefined => 0,
        process => check_int32(process, "pid")?,
    };
    let priority = system::priority(process);
    Ok(priority
        .map_err(|error| failed("uv_os_getpriority", error))?
        .into())
}

fn set_priority(call: &Call<'_>) -> Completion {
    let (process, priority) = match (call.borrowed(0), call.borrowed(1)) {
        (priority, Value::Undefined) => (0, priority),
        (process, priority) => (check_int32(process, "pid")?, priority),
    };
    check_integer(priority, "priority", -20.0, 19.0)?;
    let outcome = system::set_priority(process, js::to_int32(priority)?);
    outcome.map_err(|error| failed("uv_os_setpriority", error))?;
    Ok(Value::Undefined)
}

fn user(call: &Call<'_>) -> Completion {
    let user = system::user().map_err(|error| failed("uv_os_get_passwd", error))?;
    let options = call.borrowed(0);
    let encoding = if crate::common::is_object(options) {
        get(options, "encoding")?
    } else {
        Value::Undefined
    };
    let shown = |text: String| -> Completion {
        let Value::String(name) = &encoding else {
            return Ok(text.into());
        };
        if name.as_ascii() == Some("buffer") {
            return Ok(buffer::create(text.into_bytes()));
        }
        let Some(encoding) = Encoding::named(name) else {
            let bytes = buffer::create(text.into_bytes());
            return js::Method::member(&bytes, js::site!("toString"))?
                .call(&[name.clone().into()], "bytes.toString");
        };
        Ok(decode(text.as_bytes(), encoding).into())
    };
    let own = Object::create(None);
    let shell = user.shell.as_deref().map(text);
    for (name, value) in [
        ("uid", user.id.into()),
        ("gid", user.group.into()),
        ("username", shown(user.name)?),
        ("homedir", shown(text(&user.home))?),
        ("shell", shell.map_or(Ok(Value::Null), shown)?),
    ] {
        own.define_value(name, value, Attributes::ALL);
    }
    Ok(own.into())
}

/// libuv's number for an error of the system's.
#[cfg(feature = "util")]
pub(crate) fn number_of_error(name: &str) -> Option<i32> {
    let mut known = system::ERRORS.iter().chain(system::OTHER_ERRORS);
    let found = known.find(|(own, _)| *own == name);
    found.map(|(_, number)| -number)
}

#[cfg(feature = "child_process")]
fn name_of(names: &[(&'static str, i32)], number: i32) -> Option<&'static str> {
    let found = names.iter().find(|(_, own)| *own == number);
    found.map(|(name, _)| *name)
}

/// The name of an error, given libuv's number.
#[cfg(feature = "child_process")]
pub(crate) fn name_of_error(number: i32) -> &'static str {
    match number {
        -4054 => "ENOSYS",
        number => name_of(system::ERRORS, -number).unwrap_or("UNKNOWN"),
    }
}

#[cfg(feature = "child_process")]
pub(crate) fn name_of_signal(number: i32) -> Option<&'static str> {
    name_of(system::SIGNALS, number)
}

#[cfg(feature = "child_process")]
pub(crate) fn number_of_signal(name: &str) -> Option<i32> {
    let found = system::SIGNALS.iter().find(|(own, _)| *own == name);
    found.map(|(_, number)| *number)
}

const PRIORITIES: &[(&str, i32)] = &[
    ("PRIORITY_LOW", 19),
    ("PRIORITY_BELOW_NORMAL", 10),
    ("PRIORITY_NORMAL", 0),
    ("PRIORITY_ABOVE_NORMAL", -7),
    ("PRIORITY_HIGH", -14),
    ("PRIORITY_HIGHEST", -20),
];

/// `os.constants`.
pub(crate) fn constants() -> Completion<Object> {
    let table = |numbers: &[(&str, i32)]| {
        let table = Object::create(None);
        for (name, number) in numbers {
            table.define_value(*name, *number, Attributes::ALL);
        }
        table
    };
    let constants = table(&[("UV_UDP_REUSEADDR", 4)]);
    let signals = table(system::SIGNALS).into();
    let class = js::host_global_at(js::site!("Object"))?;
    let signals =
        js::Method::member(&class, js::site!("freeze"))?.call(&[signals], "Object.freeze")?;
    for (name, table) in [
        ("dlopen", table(system::LOADING).into()),
        ("errno", table(system::ERRORS).into()),
        ("signals", signals),
        ("priority", table(PRIORITIES).into()),
    ] {
        constants.define_value(name, table, Attributes::ALL);
    }
    Ok(constants)
}

/// `os.hostname()`.
#[cfg(feature = "test_runner")]
pub(crate) fn host_name() -> String {
    system::names().host
}

/// The functions, and whether `${os.name}` gives what the function does.
const FUNCTIONS: &[(&str, u32, bool, Code)] = &[
    ("arch", 0, true, |_| Ok(architecture().into())),
    (
        "availableParallelism",
        0,
        true,
        |_| Ok(parallelism().into()),
    ),
    ("cpus", 0, false, |_| Ok(processors())),
    ("endianness", 0, true, |_| Ok("LE".into())),
    ("freemem", 0, true, |_| Ok(system::memory()[1].into())),
    ("getPriority", 1, false, priority),
    ("homedir", 0, true, home),
    ("hostname", 0, true, |_| Ok(system::names().host.into())),
    ("loadavg", 0, false, |_| {
        Ok(js::create_array_from_list(system::load().map(Value::from)).into())
    }),
    ("networkInterfaces", 0, false, |_| Ok(interfaces())),
    ("platform", 0, true, |_| get(&process()?, "platform")),
    ("release", 0, true, |_| Ok(name(|names| &names.release))),
    ("setPriority", 2, false, set_priority),
    ("tmpdir", 0, true, temporary),
    ("totalmem", 0, true, |_| Ok(system::memory()[0].into())),
    ("type", 0, true, |_| Ok(name(|names| &names.kind))),
    ("userInfo", 1, false, user),
    ("uptime", 0, true, |_| Ok(system::uptime().into())),
    ("version", 0, true, |_| Ok(name(|names| &names.version))),
    ("machine", 0, true, |_| Ok(name(|names| &names.machine))),
];

fn make_exports() -> Completion<Object> {
    let own = Object::new();
    for (name, length, is_convertible, code) in FUNCTIONS {
        let function = js::native_method(*name, *length, *code);
        if *is_convertible && let Value::Object(object) = &function {
            let convert = js::native_method("", 0, *code);
            object.define_value(Symbol::to_primitive(), convert, Attributes::ALL);
        }
        own.define_value(*name, function, Attributes::ALL);
    }
    own.define_value("constants", constants()?, Attributes::ENUMERABLE);
    let fixed = Attributes {
        writable: false,
        ..Attributes::ALL
    };
    let (end, nothing) = if cfg!(windows) {
        ("\r\n", "\\\\.\\nul")
    } else {
        ("\n", "/dev/null")
    };
    own.define_value("EOL", end, fixed);
    own.define_value("devNull", nothing, fixed);
    Ok(own)
}

/// `node:os`.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(crate::exports!(make_exports()?).into())
}
