//! `native:os`: the computer and its system, for `node:os`.
//!
//! What fails is described by an array: the code of the error and its number.

#[cfg(unix)]
#[path = "os/unix.rs"]
mod system;
#[cfg(windows)]
#[path = "os/windows.rs"]
mod system;

use std::path::PathBuf;

use trioxide_ecma::{self as js, Call, Completion, Value};

fn list(values: impl IntoIterator<Item = Value>) -> Value {
    js::create_array_from_list(values).into()
}

/// What the system's own functions fail with: a code and libuv's number for it.
type Failure = (&'static str, i32);

fn failure((code, number): Failure) -> Value {
    list([code.into(), number.into()])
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

/// `names()`: the kind of system, its release, version, machine and host name.
pub fn names(_: &Call<'_>) -> Completion {
    let names = system::names();
    let names = [
        names.kind,
        names.release,
        names.version,
        names.machine,
        names.host,
    ];
    Ok(list(names.map(Value::from)))
}

/// `architecture()`: the one the program was compiled for, by Node's name.
pub fn architecture(_: &Call<'_>) -> Completion {
    let name = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        "loongarch64" => "loong64",
        "powerpc64" => "ppc64",
        "s390x" => "s390x",
        name => name,
    };
    Ok(name.into())
}

/// `processors()`: the model, speed and times of each in turn.
pub fn processors(_: &Call<'_>) -> Completion {
    let values = system::processors().into_iter().flat_map(|own| {
        let times = [own.user, own.nice, own.system, own.idle, own.interrupts];
        [own.model.into(), own.speed.into()]
            .into_iter()
            .chain(times.map(Value::from))
    });
    Ok(list(values))
}

/// `parallelism()`: how many threads run at once.
pub fn parallelism(_: &Call<'_>) -> Completion {
    let threads = std::thread::available_parallelism();
    let threads = threads.map_or(1, std::num::NonZero::get);
    Ok(u32::try_from(threads).unwrap_or(u32::MAX).into())
}

/// `memory()`: how much there is and how much of it is free, in bytes.
pub fn memory(_: &Call<'_>) -> Completion {
    Ok(list(system::memory().map(Value::from)))
}

/// `uptime()`: for how many seconds the system has run.
pub fn uptime(_: &Call<'_>) -> Completion {
    Ok(system::uptime().into())
}

/// `load()`: the average load over 1, 5 and 15 minutes.
pub fn load(_: &Call<'_>) -> Completion {
    Ok(list(system::load().map(Value::from)))
}

/// `interfaces()`: an array for each address of each network interface.
pub fn interfaces(_: &Call<'_>) -> Completion {
    let interfaces = system::interfaces().into_iter().map(|own| {
        list([
            own.name.into(),
            own.address.into(),
            own.mask.into(),
            own.family.into(),
            own.hardware.into(),
            own.is_internal.into(),
            own.prefix.map_or(Value::Null, Value::from),
            own.scope.map_or(Value::Undefined, Value::from),
        ])
    });
    Ok(list(interfaces))
}

/// `user()`: the id, group, name, home directory and shell of the program's user.
pub fn user(_: &Call<'_>) -> Completion {
    let path = |path: PathBuf| Value::from(path.to_string_lossy().into_owned());
    Ok(match system::user() {
        Ok(user) => list([
            user.id.into(),
            user.group.into(),
            user.name.into(),
            path(user.home),
            user.shell.map_or(Value::Null, path),
        ]),
        Err(own) => failure(own),
    })
}

/// `priority(process)`: how much a process gets of the processors.
pub fn priority(call: &Call<'_>) -> Completion {
    let process = js::to_int32(&call.argument(0))?;
    Ok(system::priority(process).map_or_else(failure, Value::from))
}

/// `set_priority(process, priority)`.
pub fn set_priority(call: &Call<'_>) -> Completion {
    let process = js::to_int32(&call.argument(0))?;
    let priority = js::to_int32(&call.argument(1))?;
    Ok(system::set_priority(process, priority).map_or_else(failure, |()| Value::Undefined))
}

fn pairs(pairs: &[(&'static str, i32)]) -> Value {
    list(pairs.iter().copied().map(failure))
}

/// `errors()`: the name and number of each error of the system's.
pub fn errors(_: &Call<'_>) -> Completion {
    Ok(pairs(system::ERRORS))
}

/// `other_errors()`: those that Node knows of but `os.constants` leaves out.
pub fn other_errors(_: &Call<'_>) -> Completion {
    Ok(pairs(system::OTHER_ERRORS))
}

/// `signals()`: the name and number of each signal.
pub fn signals(_: &Call<'_>) -> Completion {
    Ok(pairs(system::SIGNALS))
}

/// `loading()`: the flags for loading a library.
pub fn loading(_: &Call<'_>) -> Completion {
    Ok(pairs(system::LOADING))
}
